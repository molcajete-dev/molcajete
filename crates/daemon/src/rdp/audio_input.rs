//! Audio input: microphone capture from the Guacamole client (`audio`/`blob`/`end`),
//! forwarded to the RDP server over the `AUDIO_INPUT` dynamic virtual channel
//! (`MS-RDPEAI`).
//!
//! Each time the server opens the `AUDIO_INPUT` channel, [`AudioInputListener`]
//! creates a fresh [`RdpeaiClient`] backed by [`AudioInputHandler`]. Once the
//! server sends `MSG_SNDIN_OPEN`, [`AudioInputController::tick`] delivers fixed
//! `packet_size` 16-bit PCM packets on schedule—resampling and channel-converting
//! browser audio when active, and sending silence when muted or detached so the
//! remote capture stream never stalls.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ironrdp_dvc::{DvcChannelListener, DvcClientProcessor};
use ironrdp_pdu::pdu_other_err;
use ironrdp_rdpeai::CHANNEL_NAME;
use ironrdp_rdpeai::client::{AudioPacketSink, RdpeaiCaptureHandler, RdpeaiClient};
use ironrdp_rdpeai::pdu::{OpenReplyPdu, pcm_format};
use ironrdp_rdpeai::{AudioFormat, WaveFormat};
use ironrdp_svc::SvcMessage;
use molcajete_protocol::InstructionBuilder;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::io::Output;
use crate::session::AudioInputEvent;

/// Preferred sample rates in descending order.
const PREFERRED_RATES: [u32; 5] = [48_000, 44_100, 22_050, 16_000, 8_000];
/// Maximum buffered audio ahead of the packet timer (~250 ms).
const MAX_BUFFER_MS: usize = 250;

/// Channel used by DVC callbacks to send encoded SVC messages to the RDP writer.
pub type DvcUplinkTx = mpsc::Sender<Vec<SvcMessage>>;

/// State changes reported from [`AudioInputHandler`] to the RDP session loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioInputNotice {
    Open {
        rate: u32,
        channels: u16,
        packet_duration: Duration,
    },
    Closed,
}

#[derive(Debug, Clone, Copy)]
struct ClientAudioFormat {
    stream: i32,
    rate: u32,
    channels: u16,
    bits: u8,
}

struct ActiveCapture {
    rate: u32,
    channels: u16,
    /// Number of `i16` samples (all channels) per packet sent to `sink`.
    packet_samples: usize,
    sink: AudioPacketSink,
}

#[derive(Default)]
struct CaptureState {
    active: Option<ActiveCapture>,
    /// Interleaved 16-bit PCM already converted to `active.rate` and `active.channels`.
    pcm: VecDeque<i16>,
    /// Scratch buffer reused for each packet sent to `sink`.
    packet_bytes: Vec<u8>,
}

/// DVC listener that creates a fresh [`RdpeaiClient`] on every `AUDIO_INPUT`
/// channel open.
pub struct AudioInputListener {
    state: Arc<Mutex<CaptureState>>,
    notices: mpsc::UnboundedSender<AudioInputNotice>,
    uplink: DvcUplinkTx,
}

impl AudioInputListener {
    /// Creates the listener (for `DrdynvcClient`) and controller (for `Session`).
    pub fn pair(uplink: DvcUplinkTx) -> (Self, AudioInputController) {
        let state = Arc::new(Mutex::new(CaptureState::default()));
        let (notice_tx, notice_rx) = mpsc::unbounded_channel();
        let listener = Self {
            state: Arc::clone(&state),
            notices: notice_tx,
            uplink,
        };
        let controller = AudioInputController {
            state,
            notices: notice_rx,
            active_stream: None,
            capturing: None,
        };
        (listener, controller)
    }
}

impl DvcChannelListener for AudioInputListener {
    fn channel_name(&self) -> &str {
        CHANNEL_NAME
    }

    fn create(
        &mut self,
        _channel_id: ironrdp_dvc::DynamicChannelId,
    ) -> Option<Box<dyn DvcClientProcessor>> {
        let uplink = self.uplink.clone();
        let handler = AudioInputHandler {
            state: Arc::clone(&self.state),
            notices: self.notices.clone(),
            formats: default_formats(),
            capture_channels: 1,
        };
        Some(Box::new(RdpeaiClient::new(
            Box::new(handler),
            Box::new(move |_channel_id, messages| {
                uplink
                    .try_send(messages)
                    .map_err(|_| pdu_other_err!("AUDIO_INPUT uplink queue unavailable"))
            }),
        )))
    }
}

struct AudioInputHandler {
    state: Arc<Mutex<CaptureState>>,
    notices: mpsc::UnboundedSender<AudioInputNotice>,
    formats: Vec<AudioFormat>,
    capture_channels: u16,
}

impl RdpeaiCaptureHandler for AudioInputHandler {
    fn supported_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn choose_formats(&self, server_formats: &[AudioFormat]) -> Vec<AudioFormat> {
        let formats = preferred_formats(server_formats);
        if formats.is_empty() {
            warn!(
                ?server_formats,
                "RDP server offered no supported 16-bit PCM AUDIO_INPUT format"
            );
        }
        formats
    }

    fn open(
        &mut self,
        capture_format: &AudioFormat,
        encode_format: &AudioFormat,
        packet_size: usize,
        sink: AudioPacketSink,
    ) -> i32 {
        if !is_supported_pcm16(encode_format) || capture_format.n_channels == 0 || packet_size < 2 {
            warn!(
                ?capture_format,
                ?encode_format,
                packet_size,
                "refusing unsupported AUDIO_INPUT open format"
            );
            return OpenReplyPdu::E_FAIL;
        }
        let frames_per_packet = packet_size / (usize::from(capture_format.n_channels) * 2);
        if frames_per_packet == 0 {
            return OpenReplyPdu::E_FAIL;
        }
        let packet_samples = frames_per_packet * usize::from(encode_format.n_channels);
        let packet_duration =
            packet_duration_for(frames_per_packet, encode_format.n_samples_per_sec);
        let Ok(mut guard) = self.state.lock() else {
            return OpenReplyPdu::E_FAIL;
        };
        self.capture_channels = capture_format.n_channels;
        guard.pcm.clear();
        guard.active = Some(ActiveCapture {
            rate: encode_format.n_samples_per_sec,
            channels: encode_format.n_channels,
            packet_samples,
            sink,
        });
        let _ = self.notices.send(AudioInputNotice::Open {
            rate: encode_format.n_samples_per_sec,
            channels: encode_format.n_channels,
            packet_duration,
        });
        debug!(
            rate = encode_format.n_samples_per_sec,
            channels = encode_format.n_channels,
            frames_per_packet,
            "AUDIO_INPUT capture opened"
        );
        OpenReplyPdu::S_OK
    }

    fn set_format(&mut self, encode_format: &AudioFormat, packet_size: usize) -> bool {
        if !is_supported_pcm16(encode_format) || self.capture_channels == 0 || packet_size < 2 {
            return false;
        }
        let frames_per_packet = packet_size / (usize::from(self.capture_channels) * 2);
        if frames_per_packet == 0 {
            return false;
        }
        let packet_samples = frames_per_packet * usize::from(encode_format.n_channels);
        let packet_duration =
            packet_duration_for(frames_per_packet, encode_format.n_samples_per_sec);
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        let Some(active) = guard.active.as_mut() else {
            return false;
        };
        active.rate = encode_format.n_samples_per_sec;
        active.channels = encode_format.n_channels;
        active.packet_samples = packet_samples;
        guard.pcm.clear();
        let _ = self.notices.send(AudioInputNotice::Open {
            rate: encode_format.n_samples_per_sec,
            channels: encode_format.n_channels,
            packet_duration,
        });
        true
    }

    fn close(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.active = None;
            guard.pcm.clear();
        }
        let _ = self.notices.send(AudioInputNotice::Closed);
        debug!("AUDIO_INPUT capture closed");
    }
}

/// Session-side coordinator for browser microphone capture and `AUDIO_INPUT`
/// packet delivery.
pub struct AudioInputController {
    state: Arc<Mutex<CaptureState>>,
    notices: mpsc::UnboundedReceiver<AudioInputNotice>,
    active_stream: Option<ClientAudioFormat>,
    capturing: Option<(u32, u16, Duration)>,
}

impl AudioInputController {
    /// Announces that microphone redirection is supported by this session.
    pub fn write_ready(out: &mut Output) {
        *out += &InstructionBuilder::new("audio-input")
            .str_arg("ready")
            .finish();
    }

    /// Announces current audio-input state to a newly attached client.
    pub fn write_state(&self, out: &mut Output) {
        match self.capturing {
            Some((rate, channels, _)) => write_open(out, rate, channels),
            None => Self::write_ready(out),
        }
    }

    /// Drains channel state changes into `out` and reports whether the packet
    /// timer cadence changed (`Some(Some(dur))` to start/update, `Some(None)`
    /// to stop, `None` when unchanged).
    pub fn pump_notices(&mut self, out: &mut Output) -> Option<Option<Duration>> {
        let mut changed = None;
        while let Ok(notice) = self.notices.try_recv() {
            match notice {
                AudioInputNotice::Open {
                    rate,
                    channels,
                    packet_duration,
                } => {
                    let next = Some((rate, channels, packet_duration));
                    if self.capturing != next {
                        self.capturing = next;
                        write_open(out, rate, channels);
                        changed = Some(Some(packet_duration));
                    }
                }
                AudioInputNotice::Closed => {
                    if self.capturing.take().is_some() {
                        *out += &InstructionBuilder::new("audio-input")
                            .str_arg("closed")
                            .finish();
                        changed = Some(None);
                    }
                }
            }
        }
        changed
    }

    /// Handles an inbound Guacamole `audio`/`blob`/`end` event from the client.
    pub fn on_event(&mut self, event: AudioInputEvent) {
        match event {
            AudioInputEvent::Open {
                stream,
                rate,
                channels,
                bits,
            } => {
                self.active_stream = Some(ClientAudioFormat {
                    stream,
                    rate,
                    channels,
                    bits,
                });
                if let Ok(mut guard) = self.state.lock() {
                    guard.pcm.clear();
                }
            }
            AudioInputEvent::Data { stream, data } => {
                let Some(fmt) = self.active_stream else {
                    return;
                };
                if fmt.stream != stream {
                    return;
                }
                let Ok(mut guard) = self.state.lock() else {
                    return;
                };
                let Some(active) = guard.active.as_ref() else {
                    return;
                };
                let (dst_rate, dst_channels) = (active.rate, active.channels);
                push_converted_pcm(
                    &mut guard.pcm,
                    &data,
                    fmt.rate,
                    fmt.channels,
                    fmt.bits,
                    dst_rate,
                    dst_channels,
                );
            }
            AudioInputEvent::End { stream } => {
                if self.active_stream.is_some_and(|s| s.stream == stream) {
                    self.active_stream = None;
                    if let Ok(mut guard) = self.state.lock() {
                        guard.pcm.clear();
                    }
                }
            }
        }
    }

    /// Emits the next fixed-size PCM packet to the server, padding with silence
    /// when no browser microphone audio is buffered.
    pub fn tick(&mut self) {
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let CaptureState {
            active,
            pcm,
            packet_bytes,
        } = &mut *guard;
        let Some(active) = active.as_mut() else {
            return;
        };
        packet_bytes.clear();
        packet_bytes.reserve(active.packet_samples * 2);
        for _ in 0..active.packet_samples {
            let sample = pcm.pop_front().unwrap_or(0);
            packet_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        (active.sink)(packet_bytes.clone());
    }

    /// Clears the client's inbound audio stream on detach. Active capture
    /// continues sending silence until the client reattaches or the server
    /// closes the channel.
    pub fn detach(&mut self) {
        self.active_stream = None;
        if let Ok(mut guard) = self.state.lock() {
            guard.pcm.clear();
        }
    }
}

fn write_open(out: &mut Output, rate: u32, channels: u16) {
    *out += &InstructionBuilder::new("audio-input")
        .str_arg("open")
        .arg(rate)
        .arg(channels)
        .finish();
}

fn default_formats() -> Vec<AudioFormat> {
    PREFERRED_RATES
        .iter()
        .flat_map(|&rate| [1, 2].map(|channels| pcm_format(channels, rate, 16)))
        .collect()
}

fn is_supported_pcm16(format: &AudioFormat) -> bool {
    format.format == WaveFormat::PCM
        && format.bits_per_sample == 16
        && (1..=2).contains(&format.n_channels)
        && (8_000..=48_000).contains(&format.n_samples_per_sec)
}

fn preferred_formats(server_formats: &[AudioFormat]) -> Vec<AudioFormat> {
    let mut formats: Vec<AudioFormat> = server_formats
        .iter()
        .filter(|format| is_supported_pcm16(format))
        .cloned()
        .collect();
    formats.sort_by_key(|format| {
        let rate_rank = PREFERRED_RATES
            .iter()
            .position(|&rate| rate == format.n_samples_per_sec)
            .unwrap_or(PREFERRED_RATES.len());
        let ch_rank = match format.n_channels {
            1 => 0,
            2 => 1,
            _ => 2,
        };
        (
            rate_rank,
            std::cmp::Reverse(format.n_samples_per_sec),
            ch_rank,
        )
    });
    formats
}

fn packet_duration_for(frames_per_packet: usize, rate: u32) -> Duration {
    let secs = frames_per_packet as f64 / f64::from(rate.max(1));
    Duration::from_secs_f64(secs.clamp(0.005, 0.25))
}

fn push_converted_pcm(
    out: &mut VecDeque<i16>,
    raw: &[u8],
    src_rate: u32,
    src_channels: u16,
    bits: u8,
    dst_rate: u32,
    dst_channels: u16,
) {
    let src_ch = usize::from(src_channels.max(1));
    let dst_ch = usize::from(dst_channels.max(1));
    let bytes_per_sample = if bits == 8 { 1 } else { 2 };
    let frame_bytes = src_ch * bytes_per_sample;
    let src_frames = raw.len() / frame_bytes;
    if src_frames == 0 {
        return;
    }

    let read_sample = |frame: usize, ch: usize| -> i16 {
        let offset = frame * frame_bytes + ch * bytes_per_sample;
        if bits == 8 {
            i16::from(raw[offset] as i8) << 8
        } else {
            i16::from_le_bytes([raw[offset], raw[offset + 1]])
        }
    };

    if src_rate == dst_rate && src_ch == dst_ch {
        for frame in 0..src_frames {
            for ch in 0..dst_ch {
                out.push_back(read_sample(frame, ch));
            }
        }
    } else {
        let dst_frames = ((src_frames as u64 * u64::from(dst_rate)) / u64::from(src_rate.max(1)))
            .max(1) as usize;
        for df in 0..dst_frames {
            let pos = (df as f64) * (f64::from(src_rate) / f64::from(dst_rate.max(1)));
            let idx0 = (pos.floor() as usize).min(src_frames - 1);
            let idx1 = (idx0 + 1).min(src_frames - 1);
            let frac = pos - (idx0 as f64);

            let interp = |ch: usize| -> i16 {
                let s0 = f64::from(read_sample(idx0, ch));
                let s1 = f64::from(read_sample(idx1, ch));
                (s0 + (s1 - s0) * frac).round().clamp(-32768.0, 32767.0) as i16
            };

            match (src_ch, dst_ch) {
                (1, 2) => {
                    let s = interp(0);
                    out.push_back(s);
                    out.push_back(s);
                }
                (2, 1) => {
                    let mixed = (i32::from(interp(0)) + i32::from(interp(1))) / 2;
                    out.push_back(mixed as i16);
                }
                _ => {
                    for ch in 0..dst_ch {
                        out.push_back(interp(ch.min(src_ch - 1)));
                    }
                }
            }
        }
    }

    let max_samples = (usize::try_from(dst_rate).unwrap_or(48_000) * dst_ch * MAX_BUFFER_MS) / 1000;
    if out.len() > max_samples {
        let drop_frames = (out.len() - max_samples).div_ceil(dst_ch);
        let drop_samples = (drop_frames * dst_ch).min(out.len());
        out.drain(..drop_samples);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_core::{decode, encode_vec};
    use ironrdp_rdpeai::pdu::{FormatsPdu, OpenPdu, RdpeaiPdu, Version, VersionPdu};
    use molcajete_protocol::parse_all;

    fn unwrap_dvc(msg: ironrdp_dvc::DvcMessage) -> RdpeaiPdu {
        let bytes = encode_vec(msg.as_ref()).unwrap();
        decode(&bytes).unwrap()
    }

    #[test]
    fn negotiates_pcm16_formats_preferring_high_rates_and_mono() {
        let server = vec![
            pcm_format(2, 22_050, 16),
            pcm_format(1, 16_000, 16),
            pcm_format(2, 48_000, 16),
            pcm_format(1, 48_000, 16),
            AudioFormat {
                format: WaveFormat::ALAW,
                n_channels: 1,
                n_samples_per_sec: 8_000,
                n_avg_bytes_per_sec: 8_000,
                n_block_align: 1,
                bits_per_sample: 8,
                data: None,
            },
        ];
        let chosen = preferred_formats(&server);
        let summary: Vec<_> = chosen
            .iter()
            .map(|f| (f.n_samples_per_sec, f.n_channels))
            .collect();
        assert_eq!(
            summary,
            [(48_000, 1), (48_000, 2), (22_050, 2), (16_000, 1)]
        );
    }

    #[test]
    fn open_data_tick_and_silence_padding_round_trip() {
        let (uplink_tx, mut uplink_rx) = mpsc::channel(16);
        let (mut listener, mut controller) = AudioInputListener::pair(uplink_tx);
        let mut client = listener.create(7).unwrap();
        client.start(7).unwrap();

        let ver = client
            .process(
                7,
                &encode_vec(&RdpeaiPdu::Version(VersionPdu::new(Version::V1))).unwrap(),
            )
            .unwrap();
        assert_eq!(ver.len(), 1);

        let fmts = vec![pcm_format(1, 48_000, 16), pcm_format(2, 44_100, 16)];
        let fmt_replies = client
            .process(
                7,
                &encode_vec(&RdpeaiPdu::Formats(FormatsPdu::server(fmts.clone()))).unwrap(),
            )
            .unwrap();
        assert_eq!(fmt_replies.len(), 2);

        let open_pdu = RdpeaiPdu::Open(OpenPdu {
            frames_per_packet: 480, // 10 ms at 48 kHz
            initial_format: 0,
            capture_format: fmts[0].clone(),
        });
        let open_replies = client.process(7, &encode_vec(&open_pdu).unwrap()).unwrap();
        assert!(matches!(
            unwrap_dvc(open_replies.into_iter().nth(1).unwrap()),
            RdpeaiPdu::OpenReply(reply) if reply.result == OpenReplyPdu::S_OK
        ));

        let mut out = Output::text();
        let cadence = controller.pump_notices(&mut out);
        assert_eq!(cadence, Some(Some(Duration::from_millis(10))));
        let parsed = parse_all(&out).unwrap();
        assert_eq!(parsed[0].opcode, "audio-input");
        assert_eq!(parsed[0].args, ["open", "48000", "1"]);

        // Tick without client audio sends 480 zeroed 16-bit samples (960 bytes).
        controller.tick();
        let svc = uplink_rx.try_recv().unwrap();
        assert!(!svc.is_empty());

        // Feed mono 48kHz audio from browser and verify non-zero packet flows.
        controller.on_event(AudioInputEvent::Open {
            stream: 1,
            rate: 48_000,
            channels: 1,
            bits: 16,
        });
        let samples: Vec<u8> = (0..480i16).flat_map(|s| (s + 100).to_le_bytes()).collect();
        controller.on_event(AudioInputEvent::Data {
            stream: 1,
            data: samples,
        });
        controller.tick();
        let svc2 = uplink_rx.try_recv().unwrap();
        assert!(!svc2.is_empty());

        client.close(7);
        out.clear();
        assert_eq!(controller.pump_notices(&mut out), Some(None));
        assert_eq!(parse_all(&out).unwrap()[0].args, ["closed"]);
    }

    #[test]
    fn converts_channels_resamples_and_caps_buffer() {
        let mut pcm = VecDeque::new();
        // 8-bit mono at 24 kHz -> 16-bit stereo at 48 kHz
        let mono_l8 = vec![64u8; 240];
        push_converted_pcm(&mut pcm, &mono_l8, 24_000, 1, 8, 48_000, 2);
        assert_eq!(pcm.len(), 480 * 2);
        assert_eq!(pcm[0], 64i16 << 8);
        assert_eq!(pcm[1], 64i16 << 8);

        // Overflow (> 250 ms) trims oldest samples.
        let huge = vec![1u8; 48_000 * 2 * 2]; // 1s of stereo 16-bit 48k
        push_converted_pcm(&mut pcm, &huge, 48_000, 2, 16, 48_000, 2);
        assert!(pcm.len() <= (48_000 * 2 * MAX_BUFFER_MS) / 1000);
    }
}
