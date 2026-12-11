//! Camera redirection over the `MS-RDPECAM` dynamic virtual channels.
//!
//! Registers an empty [`EnumerationClient`] when the RDP connection opens, and
//! advertises or removes a virtual camera device when the browser sends an
//! `argv` `"camera"` JSON control payload. Encoded H.264 (Annex B) or MJPEG
//! frames arrive over a Guacamole `"camera"` `pipe` stream and answer the
//! server's `SampleRequest`s via [`CameraSink`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ironrdp_dvc::DrdynvcClient;
use ironrdp_pdu::pdu_other_err;
use ironrdp_rdpecam::{
    CameraBackend, CameraRedirectionSession, DeviceDescriptor, EnumerationClient, ErrorCode,
    MediaFormat, MediaType, SampleDelivery, SampleSink, SampleUplink, StartStreamInfo,
    StreamDescription,
};
use ironrdp_session::ActiveStage;
use ironrdp_svc::SvcMessage;
use molcajete_protocol::InstructionBuilder;
use molcajete_protocol::camera::FrameReader;
use serde::Deserialize;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::audio_input::DvcUplinkTx;
use crate::io::Output;
use crate::session::CameraInputEvent;

const DEFAULT_CAMERA_NAME: &str = "Browser camera";
const STREAM_INDEX: u8 = 0;
/// Maximum queued H.264 frames before restarting capture for a fresh keyframe.
const ORDERED_HELD_MAX: usize = 30;
const SIZES: [(u32, u32, u32); 5] = [
    (640, 480, 30),
    (640, 480, 15),
    (1280, 720, 30),
    (1280, 720, 15),
    (320, 240, 15),
];

/// Camera stream state changes forwarded to the Guacamole client.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CameraNotice {
    Start {
        width: u32,
        height: u32,
        fps: f64,
        h264: bool,
    },
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CameraSpec {
    name: String,
    h264: bool,
}

#[derive(Debug, Deserialize)]
struct CameraArgv {
    enabled: bool,
    #[serde(default)]
    h264: bool,
    #[serde(default)]
    name: Option<String>,
}

fn sanitize_name(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(128)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        DEFAULT_CAMERA_NAME.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn parse_camera_argv(value: &str) -> Option<Option<CameraSpec>> {
    let parsed: CameraArgv = serde_json::from_str(value).ok()?;
    if !parsed.enabled {
        return Some(None);
    }
    Some(Some(CameraSpec {
        name: sanitize_name(parsed.name.as_deref()),
        h264: parsed.h264,
    }))
}

const fn media_type(format: MediaFormat, width: u32, height: u32, fps: u32) -> MediaType {
    MediaType {
        format,
        width,
        height,
        frame_rate_numerator: fps,
        frame_rate_denominator: 1,
        pixel_aspect_ratio_numerator: 1,
        pixel_aspect_ratio_denominator: 1,
        flags: MediaType::DECODING_REQUIRED,
    }
}

fn formats(h264: bool) -> &'static [MediaFormat] {
    if h264 {
        &[MediaFormat::H264, MediaFormat::Mjpg]
    } else {
        &[MediaFormat::Mjpg]
    }
}

fn media_types(h264: bool) -> Vec<MediaType> {
    formats(h264)
        .iter()
        .flat_map(|&format| {
            SIZES
                .iter()
                .map(move |&(width, height, fps)| media_type(format, width, height, fps))
        })
        .collect()
}

struct Restart {
    notices: mpsc::UnboundedSender<CameraNotice>,
    start: CameraNotice,
}

impl Restart {
    fn send(&self) {
        let _ = self.notices.send(CameraNotice::Stop);
        let _ = self.notices.send(self.start);
    }
}

#[derive(Default)]
struct Frames {
    sink: Option<SampleSink>,
    held: VecDeque<Vec<u8>>,
    restart: Option<Restart>,
}

fn flush(sink: &SampleSink, held: &mut VecDeque<Vec<u8>>, restart: Option<&Restart>) -> bool {
    let mut sent = false;
    while sink.pending_requests(STREAM_INDEX) > 0 {
        let Some(sample) = held.front() else {
            break;
        };
        match sink.send_sample(STREAM_INDEX, sample.clone()) {
            SampleDelivery::Sent => {
                held.pop_front();
                sent = true;
            }
            SampleDelivery::Rejected => {
                held.pop_front();
                if let Some(restart) = restart {
                    warn!("RDP server rejected held H.264 camera frame; restarting capture");
                    held.clear();
                    restart.send();
                }
                break;
            }
            _ => break,
        }
    }
    sent && held.is_empty()
}

/// Sets `constraint_set1_flag` on plain Baseline SPS NALs (`profile_idc` 66)
/// so Windows RDPECAM accepts encoders that emit `42 00 <level>`.
fn normalize_baseline_sps(frame: &mut [u8]) {
    let mut i = 0;
    while i + 3 < frame.len() {
        let start = if frame[i] == 0 && frame[i + 1] == 0 {
            if frame[i + 2] == 1 {
                Some(i + 3)
            } else if frame[i + 2] == 0 && frame[i + 3] == 1 {
                Some(i + 4)
            } else {
                None
            }
        } else {
            None
        };
        let Some(start) = start else {
            i += 1;
            continue;
        };
        if start + 3 < frame.len()
            && (frame[start] & 0x9F) == 7
            && frame[start + 1] == 0x42
            && frame[start + 3] != 0
        {
            frame[start + 2] |= 0x40;
        }
        i = start + 1;
    }
}

#[derive(Clone, Default)]
struct CameraSink(Arc<Mutex<Frames>>);

impl CameraSink {
    fn push(&self, mut sample: Vec<u8>) -> bool {
        let Ok(mut guard) = self.0.lock() else {
            return false;
        };
        let Frames {
            sink,
            held,
            restart,
        } = &mut *guard;
        let Some(sink) = sink.as_ref() else {
            return false;
        };
        match restart {
            None => held.clear(),
            Some(restart) if held.len() >= ORDERED_HELD_MAX => {
                warn!("RDPECAM sample queue full; dropping held H.264 frames and restarting");
                held.clear();
                restart.send();
                return false;
            }
            Some(_) => normalize_baseline_sps(&mut sample),
        }
        held.push_back(sample);
        flush(sink, held, restart.as_ref())
    }

    fn send_held(&self) {
        let Ok(mut guard) = self.0.lock() else {
            return;
        };
        let Frames {
            sink,
            held,
            restart,
        } = &mut *guard;
        if let Some(sink) = sink.as_ref() {
            flush(sink, held, restart.as_ref());
        }
    }

    fn start(&self, sink: SampleSink, restart: Option<Restart>) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = Frames {
                sink: Some(sink),
                held: VecDeque::new(),
                restart,
            };
        }
    }

    fn clear(&self) -> bool {
        let Ok(mut guard) = self.0.lock() else {
            return false;
        };
        std::mem::take(&mut *guard).sink.is_some()
    }
}

struct RemoteCamera {
    h264: bool,
    current_media_type: MediaType,
    sink: CameraSink,
    notices: mpsc::UnboundedSender<CameraNotice>,
}

impl RemoteCamera {
    fn new(h264: bool, sink: CameraSink, notices: mpsc::UnboundedSender<CameraNotice>) -> Self {
        let (w, h, fps) = SIZES[0];
        Self {
            h264,
            current_media_type: media_type(formats(h264)[0], w, h, fps),
            sink,
            notices,
        }
    }
}

impl CameraBackend for RemoteCamera {
    fn activate(&mut self) -> Result<(), ErrorCode> {
        Ok(())
    }

    fn deactivate(&mut self) -> Result<(), ErrorCode> {
        self.shutdown();
        Ok(())
    }

    fn streams(&mut self) -> Result<Vec<StreamDescription>, ErrorCode> {
        Ok(vec![StreamDescription::color(true, false)])
    }

    fn media_types(&mut self, stream_index: u8) -> Result<Vec<MediaType>, ErrorCode> {
        if stream_index != STREAM_INDEX {
            return Err(ErrorCode::InvalidStreamNumber);
        }
        Ok(media_types(self.h264))
    }

    fn current_media_type(&mut self, stream_index: u8) -> Result<MediaType, ErrorCode> {
        if stream_index != STREAM_INDEX {
            return Err(ErrorCode::InvalidStreamNumber);
        }
        Ok(self.current_media_type)
    }

    fn start_streams(
        &mut self,
        streams: &[StartStreamInfo],
        sink: SampleSink,
    ) -> Result<(), ErrorCode> {
        let [stream] = streams else {
            return Err(ErrorCode::InvalidRequest);
        };
        if stream.stream_index != STREAM_INDEX {
            return Err(ErrorCode::InvalidStreamNumber);
        }
        let mt = stream.media_type;
        let h264 = match mt.format {
            MediaFormat::H264 if self.h264 => true,
            MediaFormat::Mjpg => false,
            _ => return Err(ErrorCode::InvalidMediaType),
        };
        self.current_media_type = mt;
        let fps = f64::from(mt.frame_rate_numerator) / f64::from(mt.frame_rate_denominator.max(1));
        let start = CameraNotice::Start {
            width: mt.width,
            height: mt.height,
            fps,
            h264,
        };
        let restart = h264.then(|| Restart {
            notices: self.notices.clone(),
            start,
        });
        self.sink.start(sink, restart);
        let _ = self.notices.send(start);
        debug!(
            width = mt.width,
            height = mt.height,
            fps,
            h264,
            "RDPECAM stream started"
        );
        Ok(())
    }

    fn stop_streams(&mut self) -> Result<(), ErrorCode> {
        if self.sink.clear() {
            let _ = self.notices.send(CameraNotice::Stop);
            debug!("RDPECAM stream stopped");
        }
        Ok(())
    }

    fn sample_requested(&mut self, stream_index: u8) {
        if stream_index == STREAM_INDEX {
            self.sink.send_held();
        }
    }

    fn shutdown(&mut self) {
        if self.sink.clear() {
            let _ = self.notices.send(CameraNotice::Stop);
            debug!("RDPECAM stream shut down");
        }
    }
}

/// Session-side controller for `MS-RDPECAM` device enumeration and browser
/// camera frame ingestion.
pub struct CameraController {
    session: CameraRedirectionSession,
    uplink: SampleUplink,
    notice_tx: mpsc::UnboundedSender<CameraNotice>,
    notice_rx: mpsc::UnboundedReceiver<CameraNotice>,
    sink: CameraSink,
    reader: FrameReader,
    active_stream: Option<i32>,
    generation: u32,
    advertised: Option<(String, CameraSpec)>,
    desired: Option<CameraSpec>,
    current_start: Option<CameraNotice>,
}

impl CameraController {
    pub fn new(uplink_tx: DvcUplinkTx) -> Self {
        let (notice_tx, notice_rx) = mpsc::unbounded_channel();
        let uplink: SampleUplink = Arc::new(move |_channel_id, messages| {
            uplink_tx
                .try_send(messages)
                .map_err(|_| pdu_other_err!("RDPECAM uplink queue unavailable"))
        });
        Self {
            session: CameraRedirectionSession::new(),
            uplink,
            notice_tx,
            notice_rx,
            sink: CameraSink::default(),
            reader: FrameReader::new(),
            active_stream: None,
            generation: 0,
            advertised: None,
            desired: None,
            current_start: None,
        }
    }

    /// Creates the initial empty `EnumerationClient` registered on `DrdynvcClient`.
    pub fn enumeration_client(&self) -> EnumerationClient {
        self.session
            .enumeration_client(Vec::new())
            .expect("empty camera list is valid")
    }

    /// Announces that camera redirection is supported by this session.
    pub fn write_ready(out: &mut Output) {
        *out += &InstructionBuilder::new("camera").str_arg("ready").finish();
    }

    /// Announces current camera state to a newly attached client.
    pub fn write_state(&self, out: &mut Output) {
        Self::write_ready(out);
        if let Some(notice) = self.current_start {
            write_notice(out, notice);
        }
    }

    /// Applies a browser `argv` `"camera"` JSON update.
    pub fn handle_argv(&mut self, value: &str) {
        let Some(next) = parse_camera_argv(value) else {
            warn!("ignoring malformed camera argv payload");
            return;
        };
        if next.is_none() {
            self.sink.clear();
            self.reader.clear();
            self.active_stream = None;
            self.current_start = None;
        }
        self.desired = next;
    }

    /// Handles an inbound Guacamole `"camera"` `pipe`/`blob`/`end` event.
    pub fn on_event(&mut self, event: CameraInputEvent) {
        match event {
            CameraInputEvent::Open { stream, .. } => {
                self.active_stream = Some(stream);
                self.reader.clear();
            }
            CameraInputEvent::Data { stream, data } => {
                if self.active_stream != Some(stream) {
                    return;
                }
                self.reader.feed(&data);
                loop {
                    match self.reader.next_frame() {
                        Ok(Some(frame)) => {
                            let _ = self.sink.push(frame);
                        }
                        Ok(None) => break,
                        Err(err) => {
                            warn!(error = %err, "dropping corrupt camera frame");
                            break;
                        }
                    }
                }
            }
            CameraInputEvent::End { stream } => {
                if self.active_stream == Some(stream) {
                    self.active_stream = None;
                    self.reader.clear();
                }
            }
        }
    }

    /// Drains start/stop notices from the backend into `out`.
    pub fn pump_notices(&mut self, out: &mut Output) {
        while let Ok(notice) = self.notice_rx.try_recv() {
            match notice {
                CameraNotice::Start { .. } => self.current_start = Some(notice),
                CameraNotice::Stop => self.current_start = None,
            }
            write_notice(out, notice);
        }
    }

    /// Reconciles `desired` camera state with `EnumerationClient` and returns
    /// any DVC `SvcMessage` batches that must be sent to the server.
    pub fn sync_enumeration(
        &mut self,
        stage: &mut ActiveStage,
    ) -> anyhow::Result<Vec<Vec<SvcMessage>>> {
        let mut outgoing = Vec::new();
        {
            let Some(enum_ref) = stage.get_dvc::<EnumerationClient>() else {
                // Channel closed or reopened; drop stale advertised tracking.
                self.advertised = None;
                return Ok(outgoing);
            };
            if let Some((channel_name, _)) = &self.advertised
                && !enum_ref
                    .processor()
                    .advertised_channels()
                    .any(|ch| ch == channel_name)
            {
                self.advertised = None;
            }
        }

        let needs_remove = match (&self.advertised, &self.desired) {
            (Some((_, current)), Some(wanted)) => current != wanted,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if needs_remove && let Some((channel_name, _)) = self.advertised.take() {
            self.sink.clear();
            self.current_start = None;
            if let Some(mut enum_mut) = stage.get_dvc_mut::<EnumerationClient>() {
                let msgs = enum_mut.processor_mut().remove_device(&channel_name)?;
                if !msgs.is_empty() {
                    outgoing.push(msgs);
                }
                info!(channel = %channel_name, "removed redirected browser camera");
            }
        }

        if self.advertised.is_none()
            && let Some(spec) = self.desired.clone()
        {
            self.generation = self.generation.wrapping_add(1);
            let channel_name = format!("RDCamera_Device_{}", self.generation);
            let descriptor = DeviceDescriptor::new(spec.name.clone(), channel_name.clone())?;
            let device = self.session.select_device(descriptor)?;
            let sink = self.sink.clone();
            let notices = self.notice_tx.clone();
            let h264 = spec.h264;
            let listener = device.listener(
                move || Some(RemoteCamera::new(h264, sink.clone(), notices.clone())),
                Arc::clone(&self.uplink),
            );
            if let Some(drdynvc) = stage.get_svc_processor_mut::<DrdynvcClient>() {
                drdynvc.attach_listener(listener);
            }
            if let Some(mut enum_mut) = stage.get_dvc_mut::<EnumerationClient>() {
                let msgs = enum_mut.processor_mut().add_device(device)?;
                if !msgs.is_empty() {
                    outgoing.push(msgs);
                }
                self.advertised = Some((channel_name.clone(), spec));
                info!(channel = %channel_name, h264, "advertised redirected browser camera");
            }
        }

        Ok(outgoing)
    }

    /// Stops any active camera capture and clears desired state on client detach.
    pub fn detach(&mut self) {
        self.desired = None;
        self.sink.clear();
        self.reader.clear();
        self.active_stream = None;
        self.current_start = None;
    }
}

fn write_notice(out: &mut Output, notice: CameraNotice) {
    match notice {
        CameraNotice::Start {
            width,
            height,
            fps,
            h264,
        } => {
            *out += &InstructionBuilder::new("camera")
                .str_arg("start")
                .arg(width)
                .arg(height)
                .str_arg(
                    format!("{fps:.2}")
                        .trim_end_matches('0')
                        .trim_end_matches('.'),
                )
                .str_arg(if h264 { "h264" } else { "mjpeg" })
                .finish();
        }
        CameraNotice::Stop => {
            *out += &InstructionBuilder::new("camera").str_arg("stop").finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_core::{decode, encode_vec};
    use ironrdp_dvc::DvcProcessor as _;
    use ironrdp_rdpecam::pdu::{DeviceMessage, DevicePdu, EnumerationPdu, ProtocolVersion};
    use molcajete_protocol::camera::{self, CameraCodec};
    use molcajete_protocol::parse_all;

    #[test]
    fn parses_and_sanitizes_camera_argv() {
        assert_eq!(parse_camera_argv("not-json"), None);
        assert_eq!(parse_camera_argv(r#"{"enabled":false}"#), Some(None));
        assert_eq!(
            parse_camera_argv(r#"{"enabled":true,"h264":true,"name":"  My\nCam\t "}"#),
            Some(Some(CameraSpec {
                name: "MyCam".into(),
                h264: true,
            }))
        );
        assert_eq!(
            parse_camera_argv(r#"{"enabled":true,"name":"   "}"#),
            Some(Some(CameraSpec {
                name: DEFAULT_CAMERA_NAME.into(),
                h264: false,
            }))
        );
    }

    #[test]
    fn mjpeg_replaces_held_frame_while_h264_restarts_on_overflow() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (uplink_tx, _uplink_rx) = mpsc::channel(8);
        let controller = CameraController::new(uplink_tx);
        let session = &controller.session;
        let desc = DeviceDescriptor::new("Cam".into(), "RDCamera_Device_1".into()).unwrap();
        let device = session.select_device(desc).unwrap();

        let mut enum_client = controller.enumeration_client();
        enum_client.start(1).unwrap();
        enum_client
            .process(
                1,
                &encode_vec(&EnumerationPdu::SelectVersionResponse(ProtocolVersion::V1)).unwrap(),
            )
            .unwrap();
        enum_client.add_device(device.clone()).unwrap();

        let sink = controller.sink.clone();
        let notice_tx = tx.clone();
        let mut listener = device.listener(
            move || Some(RemoteCamera::new(true, sink.clone(), notice_tx.clone())),
            Arc::clone(&controller.uplink),
        );
        let mut dev = ironrdp_dvc::DvcChannelListener::create(&mut listener, 2).unwrap();
        dev.start(2).unwrap();
        let activate = encode_vec(&DeviceMessage::new(
            ProtocolVersion::V1,
            DevicePdu::ActivateDeviceRequest,
        ))
        .unwrap();
        dev.process(2, &activate).unwrap();

        let mt = media_type(MediaFormat::H264, 640, 480, 30);
        let start = encode_vec(&DeviceMessage::new(
            ProtocolVersion::V1,
            DevicePdu::StartStreamsRequest(vec![StartStreamInfo {
                stream_index: 0,
                media_type: mt,
            }]),
        ))
        .unwrap();
        dev.process(2, &start).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            CameraNotice::Start {
                width: 640,
                height: 480,
                h264: true,
                ..
            }
        ));

        // Queue ORDERED_HELD_MAX frames without any SampleRequest, then one more triggers restart.
        for _ in 0..ORDERED_HELD_MAX {
            assert!(!controller.sink.push(vec![0, 0, 0, 1, 0x65]));
        }
        assert!(!controller.sink.push(vec![0, 0, 0, 1, 0x65]));
        assert_eq!(rx.try_recv().unwrap(), CameraNotice::Stop);
        assert!(matches!(
            rx.try_recv().unwrap(),
            CameraNotice::Start { h264: true, .. }
        ));
    }

    #[test]
    fn frame_reader_delivers_camera_samples_to_server() {
        let (uplink_tx, mut uplink_rx) = mpsc::channel(16);
        let mut controller = CameraController::new(uplink_tx);
        let (tx, _rx) = (controller.notice_tx.clone(), &controller.notice_rx);
        let desc = DeviceDescriptor::new("Cam".into(), "RDCamera_Device_1".into()).unwrap();
        let device = controller.session.select_device(desc).unwrap();

        let mut enum_client = controller.enumeration_client();
        enum_client.start(1).unwrap();
        enum_client
            .process(
                1,
                &encode_vec(&EnumerationPdu::SelectVersionResponse(ProtocolVersion::V1)).unwrap(),
            )
            .unwrap();
        enum_client.add_device(device.clone()).unwrap();

        let sink = controller.sink.clone();
        let mut listener = device.listener(
            move || Some(RemoteCamera::new(false, sink.clone(), tx.clone())),
            Arc::clone(&controller.uplink),
        );
        let mut dev = ironrdp_dvc::DvcChannelListener::create(&mut listener, 2).unwrap();
        dev.start(2).unwrap();
        dev.process(
            2,
            &encode_vec(&DeviceMessage::new(
                ProtocolVersion::V1,
                DevicePdu::ActivateDeviceRequest,
            ))
            .unwrap(),
        )
        .unwrap();
        dev.process(
            2,
            &encode_vec(&DeviceMessage::new(
                ProtocolVersion::V1,
                DevicePdu::StartStreamsRequest(vec![StartStreamInfo {
                    stream_index: 0,
                    media_type: media_type(MediaFormat::Mjpg, 640, 480, 30),
                }]),
            ))
            .unwrap(),
        )
        .unwrap();

        // Request one sample.
        dev.process(
            2,
            &encode_vec(&DeviceMessage::new(
                ProtocolVersion::V1,
                DevicePdu::SampleRequest(0),
            ))
            .unwrap(),
        )
        .unwrap();

        let mut framed = Vec::new();
        assert!(camera::write_frame(b"\xff\xd8hello\xff\xd9", &mut framed));
        controller.on_event(CameraInputEvent::Open {
            stream: 5,
            codec: CameraCodec::Mjpeg,
        });
        controller.on_event(CameraInputEvent::Data {
            stream: 5,
            data: framed[..3].to_vec(),
        });
        assert!(uplink_rx.try_recv().is_err());
        controller.on_event(CameraInputEvent::Data {
            stream: 5,
            data: framed[3..].to_vec(),
        });
        assert!(uplink_rx.try_recv().is_ok());

        let mut out = Output::text();
        controller.pump_notices(&mut out);
        let ins = parse_all(&out).unwrap();
        assert_eq!(ins[0].opcode, "camera");
        assert_eq!(ins[0].args, ["start", "640", "480", "30", "mjpeg"]);
        let _ = decode::<DeviceMessage>(&[]); // ensure decode import stays exercised
    }

    #[test]
    fn normalizes_plain_baseline_h264_sps() {
        let mut four_byte = vec![0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x00, 0x1f, 0xe9];
        normalize_baseline_sps(&mut four_byte);
        assert_eq!(
            four_byte,
            vec![0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x40, 0x1f, 0xe9]
        );

        let mut three_byte = vec![0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1f, 0xab];
        normalize_baseline_sps(&mut three_byte);
        assert_eq!(
            three_byte,
            vec![0x00, 0x00, 0x01, 0x67, 0x42, 0x40, 0x1f, 0xab]
        );

        let mut multi_nal = vec![
            0x00, 0x00, 0x00, 0x01, 0x09, 0xf0, 0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1f,
            0x88, 0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80, 0x00, 0x00, 0x01, 0x65, 0x88,
        ];
        normalize_baseline_sps(&mut multi_nal);
        assert_eq!(multi_nal[12], 0x40);
        assert_eq!(multi_nal[5], 0xf0);
        assert_eq!(multi_nal[20], 0xce);
        assert_eq!(multi_nal[27], 0x88);

        let mut main_profile = vec![0x00, 0x00, 0x00, 0x01, 0x27, 0x4d, 0x00, 0x1f];
        normalize_baseline_sps(&mut main_profile);
        assert_eq!(
            main_profile,
            vec![0x00, 0x00, 0x00, 0x01, 0x27, 0x4d, 0x00, 0x1f]
        );

        let mut constrained = vec![0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0xe0, 0x1f];
        normalize_baseline_sps(&mut constrained);
        assert_eq!(
            constrained,
            vec![0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0xe0, 0x1f]
        );

        let mut empty = Vec::new();
        normalize_baseline_sps(&mut empty);
        assert!(empty.is_empty());

        let mut truncated = vec![0x00, 0x00, 0x01, 0x27, 0x42, 0x00];
        normalize_baseline_sps(&mut truncated);
        assert_eq!(truncated, vec![0x00, 0x00, 0x01, 0x27, 0x42, 0x00]);
    }

    #[test]
    fn h264_stream_normalizes_plain_baseline_sps_before_uplink() {
        let (uplink_tx, mut uplink_rx) = mpsc::channel(16);
        let mut controller = CameraController::new(uplink_tx);
        let tx = controller.notice_tx.clone();
        let desc = DeviceDescriptor::new("Cam".into(), "RDCamera_Device_1".into()).unwrap();
        let device = controller.session.select_device(desc).unwrap();

        let mut enum_client = controller.enumeration_client();
        enum_client.start(1).unwrap();
        enum_client
            .process(
                1,
                &encode_vec(&EnumerationPdu::SelectVersionResponse(ProtocolVersion::V1)).unwrap(),
            )
            .unwrap();
        enum_client.add_device(device.clone()).unwrap();

        let sink = controller.sink.clone();
        let mut listener = device.listener(
            move || Some(RemoteCamera::new(true, sink.clone(), tx.clone())),
            Arc::clone(&controller.uplink),
        );
        let mut dev = ironrdp_dvc::DvcChannelListener::create(&mut listener, 2).unwrap();
        dev.start(2).unwrap();
        dev.process(
            2,
            &encode_vec(&DeviceMessage::new(
                ProtocolVersion::V1,
                DevicePdu::ActivateDeviceRequest,
            ))
            .unwrap(),
        )
        .unwrap();
        dev.process(
            2,
            &encode_vec(&DeviceMessage::new(
                ProtocolVersion::V1,
                DevicePdu::StartStreamsRequest(vec![StartStreamInfo {
                    stream_index: 0,
                    media_type: media_type(MediaFormat::H264, 1280, 720, 30),
                }]),
            ))
            .unwrap(),
        )
        .unwrap();
        dev.process(
            2,
            &encode_vec(&DeviceMessage::new(
                ProtocolVersion::V1,
                DevicePdu::SampleRequest(0),
            ))
            .unwrap(),
        )
        .unwrap();

        let h264_au = [
            0x00, 0x00, 0x00, 0x01, 0x27, 0x42, 0x00, 0x1f, 0xe9, 0x00, 0x00, 0x00, 0x01, 0x65,
            0x88,
        ];
        let mut framed = Vec::new();
        assert!(camera::write_frame(&h264_au, &mut framed));
        controller.on_event(CameraInputEvent::Open {
            stream: 7,
            codec: CameraCodec::H264,
        });
        controller.on_event(CameraInputEvent::Data {
            stream: 7,
            data: framed,
        });

        let messages = uplink_rx.try_recv().expect("expected H.264 uplink sample");
        let encoded: Vec<u8> = messages
            .iter()
            .flat_map(|msg| msg.encode_unframed_pdu().unwrap())
            .collect();
        assert!(
            encoded.windows(4).any(|w| w == [0x27, 0x42, 0x40, 0x1f]),
            "expected Constrained Baseline SPS in uplink payload"
        );
        assert!(
            !encoded.windows(4).any(|w| w == [0x27, 0x42, 0x00, 0x1f]),
            "plain Baseline SPS should not be sent unmodified"
        );
    }
}
