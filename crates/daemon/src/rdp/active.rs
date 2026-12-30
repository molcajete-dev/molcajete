//! The active session: server graphics, pointer and clipboard go to the
//! Guacamole client; client input goes to the server.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ironrdp_cliprdr::CliprdrClient;
use ironrdp_connector::ConnectionResult;
use ironrdp_connector::connection_activation::{
    ConnectionActivationFactory, ConnectionActivationState,
};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::pdu::MonitorLayoutEntry;
use ironrdp_dvc::{DrdynvcClient, DvcMessage};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_pdu::Action;
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_pdu::input::InputEventPdu;
use ironrdp_pdu::input::fast_path::FastPathInputEvent;
use ironrdp_pdu::rdp::capability_sets::InputFlags;
use ironrdp_pdu::rdp::headers::ShareDataPdu;
use ironrdp_pdu::rdp::suppress_output::SuppressOutputPdu;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_svc::{ChannelFlags, SvcMessage, SvcProcessorMessages};
use ironrdp_tokio::{FramedWrite as _, TokioFramed, single_sequence_step_read, split_tokio_framed};
use molcajete_protocol::camera::ARGV_NAME as CAMERA_ARGV;
use molcajete_protocol::video::MIMETYPE_EGFX_H264;
use molcajete_protocol::{InstructionBuilder, Status};
use tokio::io::{ReadHalf, WriteHalf};
use tokio::sync::mpsc;
use tokio::time::sleep_until;
use tracing::{debug, info, warn};

use super::audio::AudioOutput;
use super::audio_input::AudioInputController;
use super::camera::CameraController;
use super::clipboard::{self, GuacClipboard};
use super::connect::{RdpFramed, RdpStream};
use super::display_control::{self, DisplayControlStatus};
use super::drive::DriveBackend;
use super::gfx::{Decoded, Frames, GraphicsChannel, PassthroughTransition};
use super::graphics::{self, Area, Cursor};
use super::keyboard::Keyboard;
use super::mouse::Mouse;
use super::pacing::FramePacer;
use super::rdpdr_channel::RdpdrChannel;
use super::recovery::{self, Recovery};
use super::settings::{self, ResizeMethod, Settings};
use super::slow_path;
use crate::display::{Display, ImageFormats, Pacing, VIDEO_MODE, VideoMode};
use crate::files::{self, Transfers};
use crate::handshake::ClientInfo;
use crate::io::GuacWriter;
use crate::remote::{DecodeTime, WriteCause, Writes};
use crate::send_error;
use crate::session::{self, ClientEvent, Input, InputDecoder};

/// Frames the client may lag behind before frames are held back.
const MAX_UNACKED_FRAMES: u32 = 2;
/// Dedicated stream index carrying MS-RDPEGFX H.264 passthrough commands
/// (`100` is clipboard, `101` is `Display` video mode).
const EGFX_STREAM: i32 = 102;
/// Quiet period before a client size change is applied to the session.
const RESIZE_DELAY: Duration = Duration::from_millis(500);
/// Retry interval while the Display Control channel is not open yet.
const RESIZE_RETRY: Duration = Duration::from_secs(1);
const KEEPALIVE: Duration = Duration::from_secs(5);
/// How often the drive's backend is asked for requests it completed on its
/// own threads (see [`DriveBackend::DEFERS_COMPLETIONS`]).
const DRIVE_POLL: Duration = Duration::from_millis(50);

/// Client input that arrived while the connection was being established.
#[derive(Debug, Default)]
pub struct EarlyInput {
    pub clipboard: Option<String>,
    pub size: Option<(u32, u32)>,
}

enum Flow {
    Continue,
    End,
}

struct PendingResize {
    width: u32,
    height: u32,
    due: tokio::time::Instant,
}

impl PendingResize {
    /// What is left to do once the page is hidden: a new scale at the
    /// `current` size, or nothing. iPadOS lays a page out for its app
    /// switcher just before it hides it, and the client sends the size it
    /// has once it is visible again. It does not send the scale again.
    fn without_size(self, current: (u32, u32), rescales: bool) -> Option<Self> {
        rescales.then_some(Self {
            width: current.0,
            height: current.1,
            due: self.due,
        })
    }
}

pub struct Session<'a> {
    settings: &'a Settings,
    writer: &'a mut GuacWriter,
    stage: ActiveStage,
    image: DecodedImage,
    rdp_reader: TokioFramed<ReadHalf<RdpStream>>,
    rdp_writer: TokioFramed<WriteHalf<RdpStream>>,
    activation: ConnectionActivationFactory,
    display: Display,
    pacer: FramePacer,
    keyboard: Keyboard,
    mouse: Mouse,
    fastpath_input: bool,
    refresh_rect_support: bool,
    suppress_output_support: bool,
    /// Whether the server was asked to stop sending graphics
    /// ([`Session::update_display_suppression`]).
    updates_suppressed: bool,
    resize: Option<PendingResize>,
    /// The last size the server was asked for. The desktop keeps the one it
    /// had until the server has answered.
    asked_size: Option<(u32, u32)>,
    /// Starts as the connection's `resize-method`; the client can change it
    /// (`argv`).
    resize_method: ResizeMethod,
    /// Requested DPI, from the connection or the client (`argv`).
    dpi: u32,
    /// DPI the client announced in the handshake, for "follow the client".
    client_dpi: u32,
    /// Desktop scale factor the server was last given.
    scale: u32,
    display_control: DisplayControlStatus,
    audio: Option<AudioOutput>,
    audio_input: Option<AudioInputController>,
    camera: Option<CameraController>,
    dvc_uplink: mpsc::Receiver<Vec<SvcMessage>>,
    audio_input_interval: Option<tokio::time::Interval>,
    /// The drive's files for the client (`enable-drive`).
    files: Option<Transfers>,
    /// Whether the drive's backend has completions to collect.
    poll_drive: bool,
    /// What the graphics pipeline's decoding thread produces, while the
    /// server has the channel open.
    pipeline: Option<mpsc::UnboundedReceiver<Decoded>>,
    decode_time: DecodeTime,
    /// Frames the server marked the end of.
    server_frames: metrics::Counter,
    /// Writes to the server, by what caused them.
    writes: Writes,
    /// Time spent copying graphics updates into the display since the
    /// last server PDU was decoded.
    copy_time: Duration,
    /// Whether the current client may negotiate MS-RDPEGFX H.264 passthrough
    /// on channel creation/recreation.
    passthrough_enabled: Arc<AtomicBool>,
    /// Whether MS-RDPEGFX passthrough currently drives the client display.
    passthrough_active: bool,
    /// What the metrics show of passthrough in this session.
    passthrough_metrics: PassthroughMetrics,
    /// Where a return from server-side decoding to passthrough stands.
    passthrough_return: PassthroughReturn,
    /// What becomes of a passthrough stream the client could not decode.
    recovery: Recovery,
    /// Whether the client's page is hidden
    /// ([`molcajete_protocol::page_visible`]).
    page_hidden: bool,
    /// Whether `EGFX_STREAM` has been opened toward the attached client.
    egfx_stream_open: bool,
    /// Completed passthrough `FrameAcknowledge` replies held back while
    /// `display.unacked_frames() > MAX_UNACKED_FRAMES`.
    held_gfx_acks: VecDeque<(u32, DvcMessage)>,
    /// Whether the channel decodes on the side for the users who joined,
    /// while passthrough goes on for this session's own client.
    sidecar_active: bool,
}

/// The metrics of MS-RDPEGFX H.264 passthrough: the sessions it drives now,
/// the server's frames it passed to clients, and the switches to and from
/// server-side decoding. A passthrough session sends no image or video of
/// molcajeted's own, so the display's metrics do not show it.
struct PassthroughMetrics {
    /// This session counts in `sessions`.
    active: bool,
    sessions: metrics::Gauge,
    frames: metrics::Counter,
    bytes: metrics::Counter,
}

impl PassthroughMetrics {
    fn new() -> Self {
        Self {
            active: false,
            sessions: metrics::gauge!("molcajeted_egfx_passthrough_sessions"),
            frames: metrics::counter!("molcajeted_egfx_passthrough_frames_total"),
            bytes: metrics::counter!("molcajeted_egfx_passthrough_bytes_total"),
        }
    }

    fn set_active(&mut self, active: bool) {
        if active != self.active {
            if active {
                self.sessions.increment(1.0);
            } else {
                self.sessions.decrement(1.0);
            }
            self.active = active;
        }
    }

    fn frame(&self, bytes: usize) {
        self.frames.increment(1);
        self.bytes.increment(bytes as u64);
    }

    /// The client gets a new stream after its decoder failed.
    fn restart() {
        metrics::counter!("molcajeted_egfx_passthrough_restarts_total").increment(1);
    }

    /// A switch `to` server-side decoding or back to passthrough.
    fn switch(to: &'static str, reason: &'static str) {
        metrics::counter!(
            "molcajeted_egfx_passthrough_switches_total",
            "to" => to,
            "reason" => reason,
        )
        .increment(1);
    }
}

impl Drop for PassthroughMetrics {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

/// The `reason` label of a switch to server-side decoding.
fn fallback_reason_label(reason: &str) -> &'static str {
    match reason {
        "viewer joined" => "viewer_joined",
        "client rejected stream" => "client_rejected_stream",
        "attached client does not support passthrough" => "client_unsupported",
        "passthrough disallowed before activation" => "disallowed_before_activation",
        _ => "other",
    }
}

/// A session whose passthrough gave way to server-side decoding (a user
/// joined, a recording started) goes back to it once nobody but its own
/// client looks at the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PassthroughReturn {
    /// Nothing asked of the channel.
    Idle,
    /// The channel was asked and has not answered.
    Requested,
    /// The channel cannot: asking again waits for a new channel or client.
    Unavailable,
}

impl<'a> Session<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        settings: &'a Settings,
        info: &ClientInfo,
        writer: &'a mut GuacWriter,
        result: ConnectionResult,
        framed: RdpFramed,
        audio: Option<AudioOutput>,
        audio_input: Option<AudioInputController>,
        camera: Option<CameraController>,
        dvc_uplink: mpsc::Receiver<Vec<SvcMessage>>,
        files: Option<Transfers>,
        passthrough_enabled: Arc<AtomicBool>,
    ) -> Self {
        let (rdp_reader, rdp_writer) = split_tokio_framed(framed);
        let size = result.desktop_size;
        debug!(input_flags = ?result.input_flags, "server input capabilities");
        let dynamic_channels = result
            .static_channels
            .get_channel_id_by_type::<DrdynvcClient>()
            .is_some();
        let stage = ActiveStageBuilder {
            static_channels: result.static_channels,
            user_channel_id: result.user_channel_id,
            io_channel_id: result.io_channel_id,
            message_channel_id: result.message_channel_id,
            share_id: result.share_id,
            compression_type: result.compression_type,
            enable_server_pointer: result.enable_server_pointer,
            pointer_software_rendering: result.pointer_software_rendering,
        }
        .build();
        Self {
            settings,
            writer,
            stage,
            image: DecodedImage::new(PixelFormat::RgbA32, size.width, size.height),
            rdp_reader,
            rdp_writer,
            activation: result.activation_factory,
            display: {
                let mut display = Display::new(
                    ImageFormats::from_mimetypes(&info.image),
                    settings.force_lossless,
                )
                .with_protocol("rdp")
                .with_pacing(Pacing::DESKTOP)
                .with_async_video();
                session::enable_video(&mut display, info);
                display
            },
            pacer: FramePacer::new(Instant::now()),
            keyboard: Keyboard::new(
                settings.layout,
                result.input_flags.contains(InputFlags::UNICODE),
            ),
            mouse: Mouse::default(),
            fastpath_input: supports_fastpath(result.input_flags),
            refresh_rect_support: result.refresh_rect_support,
            suppress_output_support: result.suppress_output_support,
            updates_suppressed: false,
            resize: None,
            asked_size: None,
            resize_method: settings.resize_method,
            dpi: settings.dpi,
            client_dpi: info.dpi,
            scale: settings.desktop_scale_factor(),
            display_control: DisplayControlStatus::new(dynamic_channels, Instant::now()),
            audio,
            audio_input,
            camera,
            dvc_uplink,
            audio_input_interval: None,
            poll_drive: DriveBackend::DEFERS_COMPLETIONS && files.is_some(),
            files,
            decode_time: DecodeTime::new("rdp"),
            server_frames: crate::remote::frames("rdp"),
            writes: Writes::new("rdp"),
            pipeline: None,
            copy_time: Duration::ZERO,
            passthrough_enabled,
            passthrough_active: false,
            passthrough_metrics: PassthroughMetrics::new(),
            passthrough_return: PassthroughReturn::Idle,
            recovery: Recovery::new(),
            page_hidden: false,
            egfx_stream_open: false,
            held_gfx_acks: VecDeque::new(),
            sidecar_active: false,
        }
    }

    /// Runs the session until either side ends it. Failures on the RDP side
    /// are reported to the client as an upstream error.
    pub async fn run(
        mut self,
        inputs: &mut mpsc::Receiver<Input>,
        decoder: &mut InputDecoder,
        early: EarlyInput,
    ) {
        match self.event_loop(inputs, decoder, early).await {
            Ok(()) => {}
            // A closed tab or browser: nobody to tell.
            Err(err) if crate::io::is_client_gone(&err) => {
                info!(reason = %err, "RDP session ended");
            }
            Err(err) => {
                warn!(error = %err, "RDP session ended with an error");
                send_error(self.writer, "RDP connection error", Status::UPSTREAM_ERROR).await;
            }
        }
    }

    async fn event_loop(
        &mut self,
        inputs: &mut mpsc::Receiver<Input>,
        decoder: &mut InputDecoder,
        early: EarlyInput,
    ) -> anyhow::Result<()> {
        info!(
            width = self.image.width(),
            height = self.image.height(),
            fastpath_input = self.fastpath_input,
            graphics_pipeline_offered = self.settings.gfx,
            "RDP session active"
        );
        crate::resume::establish(self.writer);
        session::send_name(self.writer.buffer(), &self.settings.hostname);
        self.display.resize(
            u32::from(self.image.width()),
            u32::from(self.image.height()),
            self.writer.buffer(),
        );
        self.set_cursor(&Cursor::arrow(self.scale));
        self.update_display_control();
        self.writer
            .buffer()
            .push_str(&molcajete_protocol::wheel::announce(true));
        if self.audio_input.is_some() {
            AudioInputController::write_ready(self.writer.buffer());
        }
        if self.camera.is_some() {
            CameraController::write_ready(self.writer.buffer());
        }
        self.writer.flush().await?;
        if let Some(text) = early.clipboard {
            self.client_clipboard(text).await?;
        }
        if let Some((width, height)) = early.size {
            self.request_resize(width, height);
        }

        let mut keepalive = tokio::time::interval(KEEPALIVE);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut drive_poll = tokio::time::interval(DRIVE_POLL);
        drive_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let can_flush =
                self.pacer.is_dirty() && self.display.unacked_frames() <= MAX_UNACKED_FRAMES;
            let flush_at =
                tokio::time::Instant::from_std(self.pacer.earliest(self.display.next_frame_at()));
            let resize_at = self.resize.as_ref().map(|r| r.due);
            // Housekeeping without new updates: ending an idle video,
            // refining lossy areas that calmed down.
            let idle_at = if self.passthrough_active {
                None
            } else {
                self.display
                    .idle_deadline()
                    .map(tokio::time::Instant::from_std)
            };
            let video_notify = (!self.passthrough_active)
                .then(|| self.display.video_notify())
                .flatten();
            let flow = tokio::select! {
                biased;
                ins = inputs.recv() => match ins {
                    Some(ins) => self.client_instruction(&ins, decoder).await?,
                    None => {
                        debug!("client disconnected");
                        Flow::End
                    }
                },
                () = session::video_ready(&video_notify), if video_notify.is_some() => {
                    let drain = self.display.drain_video(self.writer.buffer());
                    if drain.needs_flush {
                        self.send_frame().await?;
                    } else if self.writer.pending() > 0 {
                        self.display.sync(self.writer.buffer());
                        self.writer.flush().await?;
                    }
                    Flow::Continue
                }
                decoded = next_decoded(&mut self.pipeline) => match decoded {
                    Some(decoded) => self.pipeline_decoded(decoded).await?,
                    None => {
                        // The channel is gone. One the server opens again
                        // is picked up with its first PDU.
                        self.pipeline = None;
                        self.passthrough_return = PassthroughReturn::Idle;
                        if self.passthrough_active {
                            self.leave_passthrough();
                            self.held_gfx_acks.clear();
                        }
                        Flow::Continue
                    }
                },
                // A frame that came whole goes out when it is due, whatever
                // the server is sending meanwhile: on a large desktop PDUs
                // are almost always ready, and the frame would wait for the
                // server's next one and go out merged with it.
                _ = sleep_until(flush_at), if can_flush && self.pacer.pending_is_whole() => {
                    self.send_frame().await?;
                    Flow::Continue
                }
                pdu = self.rdp_reader.read_pdu() => match pdu {
                    Ok((action, payload)) => self.server_pdu(action, &payload).await?,
                    Err(err) => {
                        if err.kind() == std::io::ErrorKind::UnexpectedEof {
                            info!("RDP server closed the connection");
                        } else {
                            warn!(error = %err, "RDP connection lost");
                            send_error(self.writer, "RDP connection lost", Status::UPSTREAM_ERROR)
                                .await;
                        }
                        Flow::End
                    }
                },
                reply = files::next_reply(&mut self.files) => {
                    reply.write(self.writer.buffer());
                    Flow::Continue
                }
                _ = sleep_until(flush_at), if can_flush => {
                    self.send_frame().await?;
                    Flow::Continue
                }
                _ = sleep_until(resize_at.unwrap_or_else(tokio::time::Instant::now)),
                    if resize_at.is_some() => {
                    self.apply_resize().await?;
                    Flow::Continue
                }
                _ = sleep_until(idle_at.unwrap_or_else(tokio::time::Instant::now)),
                    if idle_at.is_some() && !can_flush => {
                    self.send_frame().await?;
                    Flow::Continue
                }
                _ = drive_poll.tick(), if self.poll_drive => {
                    self.pump_drive().await?;
                    Flow::Continue
                }
                Some(messages) = self.dvc_uplink.recv() => {
                    let frame = self.stage.encode_dvc_messages(messages)?;
                    self.write_rdp(&frame, WriteCause::Other).await?;
                    Flow::Continue
                }
                _ = tick_interval(&mut self.audio_input_interval), if self.audio_input_interval.is_some() => {
                    if let Some(audio_input) = &mut self.audio_input {
                        audio_input.tick();
                    }
                    Flow::Continue
                }
                _ = keepalive.tick() => {
                    self.update_display_control();
                    // The last user who joined may have left.
                    self.update_display_suppression().await?;
                    self.sync_viewer_sidecar().await?;
                    self.return_to_passthrough();
                    if !self.display.is_detached()
                        && self
                            .display
                            .oldest_unacked_age(Instant::now())
                            .is_some_and(|age| age >= session::CLIENT_ACK_TIMEOUT)
                    {
                        warn!(
                            unacked = self.display.unacked_frames(),
                            timeout_s = session::CLIENT_ACK_TIMEOUT.as_secs(),
                            "client stopped acknowledging frames; dropping the connection"
                        );
                        match crate::resume::detach_current(self.writer) {
                            crate::resume::Detach::Detached => {
                                self.client_detached().await?;
                                Flow::Continue
                            }
                            crate::resume::Detach::Expired => {
                                self.client_detached().await?;
                                Flow::End
                            }
                            crate::resume::Detach::NotResumable => Flow::End,
                        }
                    } else {
                        // A stalled client must not hold back changes forever.
                        if self.pacer.is_dirty() {
                            self.send_frame().await?;
                        }
                        self.writer.push("3.nop;");
                        Flow::Continue
                    }
                }
            };
            if self.writer.pending() > 0 {
                self.writer.flush().await?;
            }
            if matches!(flow, Flow::End) {
                return Ok(());
            }
        }
    }

    /// Encodes pending display changes and ends the frame.
    async fn send_frame(&mut self) -> std::io::Result<()> {
        let started = Instant::now();
        if self.passthrough_active {
            if !self.writer.buffer().is_empty() {
                self.display.sync(self.writer.buffer());
                self.writer.flush().await?;
            }
            self.pacer.frame_sent(started);
            return Ok(());
        }
        let display = &mut self.display;
        let out = self.writer.buffer();
        let stats = tokio::task::block_in_place(|| display.flush(out));
        if !out.is_empty() {
            display.sync(out);
        }
        let flushed = Instant::now();
        self.writer.flush().await?;
        self.pacer.frame_sent(started);
        debug!(
            images = stats.images,
            fills = stats.fills,
            bytes = stats.bytes,
            png_images = stats.png.count,
            png_bytes = stats.png.bytes,
            jpeg_images = stats.jpeg.count,
            jpeg_bytes = stats.jpeg.bytes,
            zstd_images = stats.zstd.count,
            zstd_bytes = stats.zstd.bytes,
            video_frames = stats.video.count,
            video_bytes = stats.video.bytes,
            largest_image_px = stats.largest_image_pixels,
            flush_ms = millis(flushed - started),
            write_ms = millis(flushed.elapsed()),
            "frame sent"
        );
        Ok(())
    }

    fn set_cursor(&mut self, cursor: &Cursor) {
        self.display.set_cursor(
            cursor.hotspot_x,
            cursor.hotspot_y,
            cursor.width,
            cursor.height,
            &cursor.rgba,
            self.writer.buffer(),
        );
        // Cursor instructions take effect with the next frame.
        self.pacer.mark_dirty(Instant::now());
    }

    async fn write_rdp(&mut self, frame: &[u8], cause: WriteCause) -> std::io::Result<()> {
        if frame.is_empty() {
            return Ok(());
        }
        self.writes.written(cause);
        self.rdp_writer.write_all(frame).await
    }

    async fn server_pdu(&mut self, action: Action, payload: &[u8]) -> anyhow::Result<Flow> {
        let received_at = self.rdp_reader.last_read_at();
        let started = Instant::now();
        let outputs = match self
            .stage
            .process(&mut self.image, action, payload, received_at)
        {
            Ok(outputs) => outputs,
            Err(err) => {
                warn!(error = %err, "failed to process RDP data");
                send_error(self.writer, "RDP protocol error", Status::UPSTREAM_ERROR).await;
                return Ok(Flow::End);
            }
        };
        let decoded = started.elapsed();
        let frame_ended = ends_server_frame(action, &outputs);
        let flow = self.stage_outputs(outputs, WriteCause::Response).await?;
        self.attach_pipeline();
        if frame_ended {
            if !self.pacer.marks_frames() {
                info!("the RDP server marks its frames; frames follow its boundaries");
            }
            self.pacer.server_frame_ended();
            self.server_frames.increment(1);
        }
        self.decode_time
            .record(decoded + std::mem::take(&mut self.copy_time));
        if let Flow::End = flow {
            return Ok(flow);
        }
        if self.stage.take_bitmap_recovery_request() {
            self.request_redraw().await?;
        }
        self.pump_clipboard().await?;
        self.pump_media().await?;
        // Sound goes out with this iteration's flush, regardless of frames.
        if let Some(audio) = &mut self.audio {
            audio.pump(self.writer.buffer());
        }
        let now = Instant::now();
        let due = self.display.next_frame_at();
        // Where the server ended a frame, what is pending is whole and goes
        // out at once: its next frame may already be arriving, and the loop
        // reads what is ready before it sends a frame. (Frames of the
        // graphics pipeline end in `pipeline_decoded`.)
        if ((frame_ended && self.pacer.due_at_frame_end(now, due)) || self.pacer.overdue(now, due))
            && self.display.unacked_frames() <= MAX_UNACKED_FRAMES
        {
            self.send_frame().await?;
        }
        Ok(flow)
    }

    /// Acts on what the stage made of a PDU or of input; `cause` is why its
    /// frames for the server are written.
    async fn stage_outputs(
        &mut self,
        outputs: Vec<ActiveStageOutput>,
        cause: WriteCause,
    ) -> anyhow::Result<Flow> {
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(frame) => self.write_rdp(&frame, cause).await?,
                ActiveStageOutput::GraphicsUpdate(rect) => {
                    let (width, height) = (
                        u32::from(self.image.width()),
                        u32::from(self.image.height()),
                    );
                    if let Some(area) = Area::clipped(&rect, width, height)
                        && let Some(source) = graphics::source_at(
                            self.image.data(),
                            self.image.stride(),
                            self.image.pixel_format(),
                            area,
                        )
                    {
                        let started = Instant::now();
                        self.display
                            .put_image(area.x, area.y, area.width, area.height, &source);
                        let now = Instant::now();
                        self.copy_time += now - started;
                        self.pacer.graphics_updated(now);
                    }
                }
                ActiveStageOutput::PointerDefault => self.set_cursor(&Cursor::arrow(self.scale)),
                ActiveStageOutput::PointerHidden => self.set_cursor(&Cursor::hidden()),
                ActiveStageOutput::PointerBitmap(pointer) => match Cursor::from_pointer(&pointer) {
                    Some(cursor) => self.set_cursor(&cursor),
                    None => debug!("ignoring malformed pointer bitmap"),
                },
                ActiveStageOutput::DeactivateAll => {
                    if let Flow::End = self.reactivate().await? {
                        return Ok(Flow::End);
                    }
                }
                ActiveStageOutput::Terminate(reason) => {
                    info!(%reason, "RDP session terminated by the server");
                    return Ok(Flow::End);
                }
                ActiveStageOutput::ServerRedirection(_) => {
                    send_error(
                        self.writer,
                        "The RDP server redirected the session, which is not supported",
                        Status::UPSTREAM_ERROR,
                    )
                    .await;
                    return Ok(Flow::End);
                }
                ActiveStageOutput::LogonErrors(errors) => debug!(?errors, "logon notification"),
                _ => {}
            }
        }
        Ok(Flow::Continue)
    }

    /// Starts listening to the graphics pipeline's decoding thread once the
    /// server has opened the channel. A channel it opens again is a new one
    /// with a thread of its own, which replaces the one listened to: what
    /// that still had to say belonged to the closed channel.
    fn attach_pipeline(&mut self) {
        if let Some(decoded) = self
            .stage
            .get_dvc_mut::<GraphicsChannel>()
            .and_then(|mut channel| channel.processor_mut().take_decoded())
        {
            self.pipeline = Some(decoded);
        }
    }

    fn open_egfx_stream(&mut self) {
        if !self.egfx_stream_open && !self.display.is_detached() {
            *self.writer.buffer() += &InstructionBuilder::new("video")
                .arg(EGFX_STREAM)
                .arg(0)
                .str_arg(MIMETYPE_EGFX_H264)
                .finish();
            self.egfx_stream_open = true;
        }
    }

    fn close_egfx_stream(&mut self) {
        if self.egfx_stream_open {
            if !self.display.is_detached() {
                *self.writer.buffer() += &InstructionBuilder::new("end").arg(EGFX_STREAM).finish();
            }
            self.egfx_stream_open = false;
        }
    }

    async fn send_dvc_messages(
        &mut self,
        channel_id: u32,
        replies: Vec<DvcMessage>,
    ) -> anyhow::Result<()> {
        if replies.is_empty() {
            return Ok(());
        }
        let messages =
            ironrdp_dvc::encode_dvc_messages(channel_id, replies, ChannelFlags::empty())?;
        let frame = self.stage.encode_dvc_messages(messages)?;
        self.write_rdp(&frame, WriteCause::Response).await?;
        Ok(())
    }

    async fn drain_held_gfx_acks(&mut self, force: bool) -> anyhow::Result<()> {
        if self.held_gfx_acks.is_empty() {
            return Ok(());
        }
        if !force && self.display.unacked_frames() > MAX_UNACKED_FRAMES {
            return Ok(());
        }
        while let Some((channel_id, first)) = self.held_gfx_acks.pop_front() {
            let mut batch = vec![first];
            while self
                .held_gfx_acks
                .front()
                .is_some_and(|(next_id, _)| *next_id == channel_id)
            {
                let (_, ack) = self.held_gfx_acks.pop_front().expect("checked front");
                batch.push(ack);
            }
            self.send_dvc_messages(channel_id, batch).await?;
        }
        Ok(())
    }

    /// Keeps the side decoder of the channel in step with the users who
    /// joined the connection: started once the first of them has joined,
    /// ended when the last has left. The owner's client keeps the server's
    /// own stream meanwhile. A channel that has no way to decode on the side
    /// goes to server-side decoding instead.
    async fn sync_viewer_sidecar(&mut self) -> anyhow::Result<()> {
        if !self.passthrough_active {
            self.sidecar_active = false;
            return Ok(());
        }
        let viewers = self.display.has_viewers();
        if viewers && !self.sidecar_active {
            let size = self.current_size();
            let setup = self.display.share_setup();
            let share = self.display.share_handle();
            self.display.publish_cursor_to_viewers();
            if let Some(share) = share
                && let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>()
            {
                channel
                    .processor_mut()
                    .start_sidecar(share, setup, Some(size));
                self.sidecar_active = true;
                info!("decoding EGFX on the side for the users who joined, passthrough goes on");
            } else {
                self.fallback_passthrough_to_server_decode(false, "viewer joined")
                    .await?;
            }
        } else if !viewers && self.sidecar_active {
            self.stop_sidecar();
        }
        Ok(())
    }

    fn stop_sidecar(&mut self) {
        if !self.sidecar_active {
            return;
        }
        self.sidecar_active = false;
        if let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>() {
            channel.processor_mut().stop_sidecar();
        }
        info!("stopped decoding EGFX on the side, no user is joined any more");
    }

    /// The client's decoder failed, and the client dropped the stream.
    async fn egfx_stream_failed(&mut self, status: Status, message: &str) -> anyhow::Result<()> {
        if !self.passthrough_active {
            return Ok(());
        }
        let action = self.recovery.failed(Instant::now(), !self.page_hidden);
        warn!(
            status = status.code(),
            reason = message,
            page_hidden = self.page_hidden,
            ?action,
            "client could not decode the EGFX passthrough stream"
        );
        // The client has no such stream any more: no `end` for it.
        self.egfx_stream_open = false;
        match action {
            recovery::Action::Restart => self.restart_passthrough(),
            recovery::Action::Wait => {}
            recovery::Action::GiveUp => {
                self.fallback_passthrough_to_server_decode(true, "client rejected stream")
                    .await?;
                return Ok(());
            }
        }
        // Nothing waits for a client that draws no frames.
        self.drain_held_gfx_acks(true).await
    }

    /// Has the server send the desktop from the start, for a new stream:
    /// the channel answers with `Active`, or with `ServerDecode` when it
    /// cannot be reset.
    fn restart_passthrough(&mut self) {
        PassthroughMetrics::restart();
        if let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>() {
            channel.processor_mut().request_protocol_reset();
        }
    }

    /// The client's page was hidden or is visible again.
    async fn page_visible(&mut self, visible: bool) -> anyhow::Result<()> {
        if self.page_hidden != visible {
            return Ok(());
        }
        self.page_hidden = !visible;
        debug!(visible, "client page visibility");
        let now = Instant::now();
        if !visible {
            self.drop_pending_size();
            self.recovery.page_hidden(now);
        }
        if visible
            && self.passthrough_active
            && self.recovery.page_shown(now) == recovery::Action::Restart
        {
            self.restart_passthrough();
        }
        self.update_display_suppression().await
    }

    fn leave_passthrough(&mut self) {
        self.recovery.settled();
        self.close_egfx_stream();
        self.sidecar_active = false;
        if self.passthrough_active {
            self.set_passthrough_active(false);
            self.display.exit_passthrough(self.writer.buffer());
        }
    }

    fn set_passthrough_active(&mut self, active: bool) {
        self.passthrough_active = active;
        self.passthrough_metrics.set_active(active);
    }

    /// Asks the channel to go back to passthrough when the session decodes
    /// on the server side only because somebody else was looking: its
    /// client may use passthrough, is attached, and no user is joined any
    /// more. The channel answers with a transition: `Returning` and, after
    /// the server has confirmed the reset, `Active`.
    fn return_to_passthrough(&mut self) {
        if self.passthrough_active
            || self.passthrough_return != PassthroughReturn::Idle
            || self.pipeline.is_none()
            || !self.passthrough_enabled.load(Ordering::Acquire)
            || self.display.is_detached()
            || self.display.has_viewers()
        {
            return;
        }
        if let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>() {
            channel.processor_mut().switch_to_passthrough();
            self.passthrough_return = PassthroughReturn::Requested;
        }
    }

    async fn fallback_passthrough_to_server_decode(
        &mut self,
        disable_permanently: bool,
        reason: &'static str,
    ) -> anyhow::Result<()> {
        if disable_permanently {
            self.passthrough_enabled.store(false, Ordering::Release);
        }
        if !self.passthrough_active {
            return Ok(());
        }
        info!(reason, "switching EGFX passthrough to server decode");
        PassthroughMetrics::switch("server_decode", fallback_reason_label(reason));
        self.leave_passthrough();
        self.drain_held_gfx_acks(true).await?;
        let fallback_size = self.current_size();
        if let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>() {
            channel
                .processor_mut()
                .switch_to_server_decode(Some(fallback_size));
        }
        Ok(())
    }

    /// Acts on what the decoding thread made of the channel's messages:
    /// `first` and whatever else is ready. The replies go to the server
    /// (the acknowledgement of a frame lets it send the next one) and the
    /// frames into the display. The pipeline hands over nothing of a frame
    /// before the server ended it, so what arrives here is always whole
    /// frames, and several that are ready go out as one.
    async fn pipeline_decoded(&mut self, first: Decoded) -> anyhow::Result<Flow> {
        let arrived = Instant::now();
        let waited = arrived.saturating_duration_since(first.decoded_at);
        let mut next = Some(first);
        let mut frame_ended = false;
        let (mut results, mut frames_drawn, mut passthrough_sent) = (0u32, 0u32, 0u32);
        while let Some(decoded) = next {
            results += 1;
            let replies = match decoded.replies {
                Ok(replies) => replies,
                Err(error) => {
                    warn!(%error, "failed to process RDP graphics pipeline data");
                    send_error(self.writer, "RDP protocol error", Status::UPSTREAM_ERROR).await;
                    return Ok(Flow::End);
                }
            };
            if !replies.is_empty() {
                self.send_dvc_messages(decoded.channel_id, replies).await?;
            }
            if let Some(transition) = decoded.transition {
                match transition {
                    PassthroughTransition::Returning => {
                        info!(
                            reason = "no viewers left",
                            "switching server decode back to EGFX passthrough"
                        );
                        PassthroughMetrics::switch("passthrough", "no_viewers_left");
                    }
                    PassthroughTransition::Busy => {
                        // Still negotiating: the next sync or keepalive asks again.
                        self.passthrough_return = PassthroughReturn::Idle;
                    }
                    PassthroughTransition::Unavailable => {
                        debug!("the channel cannot go back to EGFX passthrough");
                        self.passthrough_return = PassthroughReturn::Unavailable;
                    }
                    PassthroughTransition::Active => {
                        self.passthrough_return = PassthroughReturn::Idle;
                        self.recovery.settled();
                        if !self.passthrough_enabled.load(Ordering::Acquire) {
                            self.set_passthrough_active(true);
                            self.fallback_passthrough_to_server_decode(
                                false,
                                "passthrough disallowed before activation",
                            )
                            .await?;
                        } else {
                            self.set_passthrough_active(true);
                            self.display.enter_passthrough(self.writer.buffer());
                            self.close_egfx_stream();
                            self.open_egfx_stream();
                            // Users who joined before passthrough began get
                            // their pictures decoded on the side.
                            self.sync_viewer_sidecar().await?;
                        }
                    }
                    PassthroughTransition::ServerDecode { needs_redraw } => {
                        self.passthrough_return = PassthroughReturn::Idle;
                        if self.sidecar_active {
                            // The channel gave up the side decoder (no
                            // protocol reset, no H.264 decoder, or it fell
                            // behind): the server decodes for everyone.
                            PassthroughMetrics::switch(
                                "server_decode",
                                fallback_reason_label("viewer joined"),
                            );
                        } else if self.recovery.is_pending() {
                            // No protocol reset: no new stream either.
                            PassthroughMetrics::switch(
                                "server_decode",
                                fallback_reason_label("client rejected stream"),
                            );
                        }
                        self.leave_passthrough();
                        self.drain_held_gfx_acks(true).await?;
                        if needs_redraw {
                            self.request_redraw().await?;
                        }
                    }
                }
            }
            if !decoded.passthrough.is_empty() || !decoded.frame_acks.is_empty() {
                self.sync_viewer_sidecar().await?;
                if !self.passthrough_active
                    || self.display.is_detached()
                    || self.recovery.is_pending()
                {
                    self.send_dvc_messages(decoded.channel_id, decoded.frame_acks)
                        .await?;
                } else {
                    for frame in decoded.passthrough {
                        self.open_egfx_stream();
                        if let Some((width, height)) = frame.resized
                            && (width, height) != (self.image.width(), self.image.height())
                        {
                            info!(width, height, "RDP graphics pipeline output resized");
                            self.image = DecodedImage::new(PixelFormat::RgbA32, width, height);
                            self.display.resize(
                                u32::from(width),
                                u32::from(height),
                                self.writer.buffer(),
                            );
                            self.display.clear_dirty();
                        }
                        self.writer.buffer().blob(EGFX_STREAM, &frame.ops);
                        self.display.record_passthrough_frame(frame.ops.len());
                        self.passthrough_metrics.frame(frame.ops.len());
                        self.display.sync(self.writer.buffer());
                        self.writer.flush().await?;
                        self.pacer.frame_sent(Instant::now());
                        passthrough_sent += 1;
                        debug!(
                            frame_id = frame.frame_id,
                            bytes = frame.ops.len(),
                            unacked = self.display.unacked_frames(),
                            waited_ms = millis(waited),
                            "passthrough frame sent"
                        );
                    }
                    for ack in decoded.frame_acks {
                        if self.held_gfx_acks.is_empty()
                            && self.display.unacked_frames() <= MAX_UNACKED_FRAMES
                        {
                            self.send_dvc_messages(decoded.channel_id, vec![ack])
                                .await?;
                        } else {
                            self.held_gfx_acks.push_back((decoded.channel_id, ack));
                        }
                    }
                }
            }
            if let Some(frames) = decoded.frames {
                self.draw_pipeline_frames(&frames);
                frame_ended = true;
                frames_drawn += 1;
            }
            next = self
                .pipeline
                .as_mut()
                .and_then(|pipeline| pipeline.try_recv().ok());
        }
        let now = Instant::now();
        let due = self.pacer.earliest(self.display.next_frame_at());
        let unacked = self.display.unacked_frames();
        let send = frame_ended
            && self
                .pacer
                .due_at_frame_end(now, self.display.next_frame_at())
            && unacked <= MAX_UNACKED_FRAMES;
        if frame_ended {
            debug!(
                results,
                frames = frames_drawn,
                // The first result waited this long for the session loop.
                waited_ms = millis(waited),
                handle_ms = millis(now - arrived),
                due_in_ms = millis(due.saturating_duration_since(now)),
                unacked,
                send,
                "pipeline frames drawn"
            );
        } else if passthrough_sent > 0 {
            debug!(
                results,
                frames = passthrough_sent,
                waited_ms = millis(waited),
                handle_ms = millis(now - arrived),
                held_acks = self.held_gfx_acks.len(),
                unacked,
                "passthrough frames handled"
            );
        }
        if send {
            self.send_frame().await?;
        }
        Ok(Flow::Continue)
    }

    /// Moves frames the graphics pipeline completed into the display.
    fn draw_pipeline_frames(&mut self, frames: &Frames) {
        let started = Instant::now();
        // The server announces the output size of the pipeline separately
        // from the desktop size of the reactivation; they are the same
        // unless the pipeline spans more than the one monitor asked for.
        if let Some((width, height)) = frames.resized
            && (width, height) != (self.image.width(), self.image.height())
        {
            info!(width, height, "RDP graphics pipeline output resized");
            self.image = DecodedImage::new(PixelFormat::RgbA32, width, height);
            self.display
                .resize(u32::from(width), u32::from(height), self.writer.buffer());
        }
        frames.draw(&mut self.display);
        let now = Instant::now();
        self.decode_time.record(now - started);
        // A frame of the server ended here.
        self.pacer.mark_dirty(now);
    }

    /// Runs the Deactivation-Reactivation Sequence (e.g. after a resize).
    async fn reactivate(&mut self) -> anyhow::Result<Flow> {
        debug!("deactivation-reactivation sequence");
        let mut sequence = self.activation.create();
        let mut buf = WriteBuf::new();
        loop {
            let written =
                single_sequence_step_read(&mut self.rdp_reader, &mut sequence, &mut buf).await?;
            if written.size().is_some() {
                self.rdp_writer.write_all(buf.filled()).await?;
            }
            match sequence.connection_activation_state() {
                ConnectionActivationState::Finalized {
                    desktop_size,
                    share_id,
                    input_flags,
                    static_channel_chunk_size,
                    enable_server_pointer,
                    pointer_software_rendering,
                    refresh_rect_support,
                    suppress_output_support,
                    ..
                } => {
                    if !self.stage.reactivate(
                        sequence.io_channel_id(),
                        sequence.user_channel_id(),
                        share_id,
                        enable_server_pointer,
                        pointer_software_rendering,
                        static_channel_chunk_size,
                    ) {
                        anyhow::bail!("server sent an invalid virtual channel chunk size");
                    }
                    info!(
                        width = desktop_size.width,
                        height = desktop_size.height,
                        "RDP session reactivated"
                    );
                    self.image = DecodedImage::new(
                        PixelFormat::RgbA32,
                        desktop_size.width,
                        desktop_size.height,
                    );
                    self.display.resize(
                        u32::from(desktop_size.width),
                        u32::from(desktop_size.height),
                        self.writer.buffer(),
                    );
                    if self.passthrough_active {
                        self.display.clear_dirty();
                    }
                    self.pacer.mark_dirty(Instant::now());
                    self.fastpath_input = supports_fastpath(input_flags);
                    self.keyboard
                        .set_unicode_support(input_flags.contains(InputFlags::UNICODE));
                    self.keyboard.forget_locks();
                    self.refresh_rect_support = refresh_rect_support;
                    self.suppress_output_support = suppress_output_support;
                    // What was asked of the previous activation does not
                    // carry over.
                    self.updates_suppressed = false;
                    self.update_display_suppression().await?;
                    return Ok(Flow::Continue);
                }
                ConnectionActivationState::Redirected { .. } => {
                    send_error(
                        self.writer,
                        "The RDP server redirected the session, which is not supported",
                        Status::UPSTREAM_ERROR,
                    )
                    .await;
                    return Ok(Flow::End);
                }
                _ => {}
            }
        }
    }

    /// Asks the server to repaint everything after a bitmap was dropped.
    async fn request_redraw(&mut self) -> anyhow::Result<()> {
        let frames = self.stage.request_full_redraw(
            self.image.width(),
            self.image.height(),
            self.refresh_rect_support,
            self.suppress_output_support,
        )?;
        for frame in frames {
            self.write_rdp(&frame, WriteCause::Other).await?;
        }
        Ok(())
    }

    async fn client_instruction(
        &mut self,
        ins: &Input,
        decoder: &mut InputDecoder,
    ) -> anyhow::Result<Flow> {
        match decoder.decode(ins, self.writer.buffer()) {
            Some(event) => self.client_event(event).await,
            None => Ok(Flow::Continue),
        }
    }

    async fn client_event(&mut self, event: ClientEvent) -> anyhow::Result<Flow> {
        let read_only = self.settings.read_only;
        match event {
            ClientEvent::Mouse { x, y, mask } if !read_only => {
                let max_x = i32::from(self.image.width().saturating_sub(1));
                let max_y = i32::from(self.image.height().saturating_sub(1));
                // Both values are clamped into the u16 desktop range.
                let (x, y) = (x.clamp(0, max_x) as u16, y.clamp(0, max_y) as u16);
                let events = self
                    .mouse
                    .update(x, y, mask)
                    .into_iter()
                    .map(FastPathInputEvent::MouseEvent)
                    .collect();
                self.send_input(events).await?;
            }
            ClientEvent::Wheel { x, y, dx, dy } if !read_only => {
                let max_x = i32::from(self.image.width().saturating_sub(1));
                let max_y = i32::from(self.image.height().saturating_sub(1));
                let (x, y) = (x.clamp(0, max_x) as u16, y.clamp(0, max_y) as u16);
                let events = self
                    .mouse
                    .wheel(x, y, dx, dy)
                    .into_iter()
                    .map(FastPathInputEvent::MouseEvent)
                    .collect();
                self.send_input(events).await?;
            }
            ClientEvent::Key { keysym, pressed } if !read_only => {
                let events = self.keyboard.key(keysym, pressed);
                self.send_input(events).await?;
            }
            ClientEvent::Size { width, height } => self.request_resize(width, height),
            ClientEvent::Argv { name, value } => {
                if name == CAMERA_ARGV {
                    if let Some(camera) = &mut self.camera {
                        camera.handle_argv(&value);
                    }
                    self.pump_media().await?;
                } else {
                    self.client_parameter(&name, &value);
                }
            }
            ClientEvent::Clipboard(text) if self.settings.accepts_paste() => {
                self.client_clipboard(text).await?;
            }
            ClientEvent::Sync {
                timestamp,
                received,
            } => {
                self.sync_viewer_sidecar().await?;
                self.display.ack(timestamp, received);
                self.drain_held_gfx_acks(false).await?;
                // A user who joins wakes the session this way.
                self.update_display_suppression().await?;
                // And the last one who left gives passthrough back.
                self.return_to_passthrough();
            }
            ClientEvent::File(event) => {
                if let Some(files) = &mut self.files {
                    files.event(event, self.writer.buffer());
                }
            }
            ClientEvent::AudioInput(event) => {
                if let Some(audio_input) = &mut self.audio_input {
                    audio_input.on_event(event);
                }
            }
            ClientEvent::CameraInput(event) => {
                if let Some(camera) = &mut self.camera {
                    camera.on_event(event);
                }
                self.pump_media().await?;
            }
            ClientEvent::Ack {
                stream,
                status,
                message,
            } => {
                let audio = self.audio.as_mut().is_some_and(|a| a.ack(stream, status));
                let file = !audio && self.files.as_mut().is_some_and(|f| f.ack(stream, status));
                if !audio && !file {
                    if stream == EGFX_STREAM {
                        if status.is_error() {
                            self.egfx_stream_failed(status, &message).await?;
                        }
                    } else {
                        self.display
                            .stream_ack(stream, status, self.writer.buffer());
                    }
                }
            }
            ClientEvent::PageVisible(visible) => self.page_visible(visible).await?,
            ClientEvent::Refresh => {
                if self.passthrough_active {
                    self.close_egfx_stream();
                    self.display.refresh(self.writer.buffer());
                    self.display.clear_dirty();
                    if let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>() {
                        channel.processor_mut().request_protocol_reset();
                    }
                } else {
                    self.display.refresh(self.writer.buffer());
                    self.pacer.mark_dirty(Instant::now());
                }
            }
            ClientEvent::Disconnect => return Ok(Flow::End),
            ClientEvent::Detached => self.client_detached().await?,
            ClientEvent::Attached(attach) => self.client_attached(&attach).await?,
            _ => {}
        }
        Ok(Flow::Continue)
    }

    /// The client went away and the session is held for another
    /// ([`crate::resume`]): what it held down is let go of, the server
    /// stops sending graphics, and nothing more is encoded for it.
    async fn client_detached(&mut self) -> anyhow::Result<()> {
        if !self.settings.read_only {
            let mut events: Vec<FastPathInputEvent> = self.keyboard.release_all();
            events.extend(
                self.mouse
                    .release_all()
                    .into_iter()
                    .map(FastPathInputEvent::MouseEvent),
            );
            self.send_input(events).await?;
        }
        self.egfx_stream_open = false;
        self.recovery = Recovery::new();
        self.page_hidden = false;
        self.drain_held_gfx_acks(true).await?;
        self.display.detach();
        self.update_display_suppression().await?;
        if let Some(audio) = &mut self.audio {
            audio.detach();
        }
        if let Some(audio_input) = &mut self.audio_input {
            audio_input.detach();
        }
        if let Some(camera) = &mut self.camera {
            camera.detach();
        }
        self.pump_media().await?;
        if let Some(files) = &mut self.files {
            files.detach();
        }
        self.resize = None;
        Ok(())
    }

    /// Asks the server to stop sending graphics while nobody looks at the
    /// desktop (no client attached or its page hidden, and no user joined),
    /// and to send them again once somebody does. A held session would
    /// otherwise decode every frame of a changing desktop, the graphics
    /// pipeline's included, for nobody. The server repaints the whole desktop
    /// when updates are allowed again, which replaces what changed
    /// meanwhile. A server that does not support it keeps sending, and the
    /// display keeps its framebuffer current.
    async fn update_display_suppression(&mut self) -> anyhow::Result<()> {
        // A hidden page counts only for a client that may use passthrough.
        // The gateway takes that away from a session it records from the
        // start, and the recording goes on while the page is hidden.
        let unseen = self.display.is_detached()
            || (self.page_hidden && self.passthrough_enabled.load(Ordering::Acquire));
        let suppress = unseen && !self.display.has_viewers();
        if !self.suppress_output_support || suppress == self.updates_suppressed {
            return Ok(());
        }
        let allow = (!suppress).then(|| (self.image.width(), self.image.height()));
        let frame = suppress_output(&self.stage, allow)?;
        self.write_rdp(&frame, WriteCause::Other).await?;
        self.updates_suppressed = suppress;
        info!(suppressed = suppress, "RDP display updates");
        Ok(())
    }

    /// A client attached: it gets everything a new one would, then the
    /// whole screen, and the desktop follows its size and DPI.
    async fn client_attached(&mut self, attach: &crate::resume::Attach) -> anyhow::Result<()> {
        if !crate::resume::take_over(self.writer, attach).await {
            return Ok(());
        }
        let info = attach.info();
        let out = self.writer.buffer();
        session::send_name(out, &self.settings.hostname);
        session::attach_display(&mut self.display, info, out);
        let eligible = self.settings.gfx
            && !self.settings.force_lossless
            && session::video_allows_h264()
            && session::client_supports_egfx_h264(info);
        // Users who are joined keep passthrough off for now, not for good:
        // it comes back when the last of them has left.
        self.passthrough_enabled.store(eligible, Ordering::Release);
        self.passthrough_return = PassthroughReturn::Idle;
        // A client that takes the session over starts afresh as well.
        self.recovery = Recovery::new();
        self.page_hidden = false;
        self.egfx_stream_open = false;
        if self.passthrough_active {
            if eligible {
                self.display.enter_passthrough(self.writer.buffer());
                if let Some(mut channel) = self.stage.get_dvc_mut::<GraphicsChannel>() {
                    channel.processor_mut().request_protocol_reset();
                }
            } else {
                self.fallback_passthrough_to_server_decode(
                    false,
                    "attached client does not support passthrough",
                )
                .await?;
            }
        }
        let out = self.writer.buffer();
        if let Some(available) = self.display_control.reported() {
            out.push_str(&display_control::instruction(available));
        }
        out.push_str(&molcajete_protocol::wheel::announce(true));
        if let Some(audio) = &mut self.audio {
            audio.attach(&info.audio);
        }
        if let Some(audio_input) = &self.audio_input {
            audio_input.write_state(out);
        }
        if let Some(camera) = &self.camera {
            camera.write_state(out);
        }
        if let Some(files) = &mut self.files {
            files.attach(out);
        }
        self.pacer.mark_dirty(Instant::now());
        // Follow the client's DPI unless the connection fixed one.
        let follows_client = self.dpi == self.client_dpi;
        self.client_dpi = info.dpi;
        if follows_client && info.dpi != self.dpi {
            self.request_scale(info.dpi);
        }
        self.request_resize(info.width, info.height);
        self.update_display_suppression().await
    }

    async fn send_input(&mut self, events: Vec<FastPathInputEvent>) -> anyhow::Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        if self.fastpath_input {
            let outputs = self
                .stage
                .process_fastpath_input(&mut self.image, &events)?;
            self.stage_outputs(outputs, WriteCause::Input).await?;
        } else {
            let pdu = InputEventPdu(events.iter().filter_map(slow_path::input_event).collect());
            let mut buf = WriteBuf::new();
            self.stage
                .encode_static(&mut buf, ShareDataPdu::Input(pdu))?;
            self.write_rdp(buf.filled(), WriteCause::Input).await?;
        }
        Ok(())
    }

    fn clipboard_backend(&mut self) -> Option<&mut GuacClipboard> {
        self.stage
            .get_svc_processor_mut::<CliprdrClient>()?
            .downcast_backend_mut::<GuacClipboard>()
    }

    async fn client_clipboard(&mut self, text: String) -> anyhow::Result<()> {
        if let Some(backend) = self.clipboard_backend() {
            backend.set_local_text(text);
        }
        self.pump_clipboard().await
    }

    /// Carries out what the clipboard backend asked for.
    async fn pump_clipboard(&mut self) -> anyhow::Result<()> {
        let Some(cliprdr) = self.stage.get_svc_processor_mut::<CliprdrClient>() else {
            return Ok(());
        };
        let actions = match cliprdr.downcast_backend_mut::<GuacClipboard>() {
            Some(backend) => backend.take_actions(),
            None => return Ok(()),
        };
        if actions.is_empty() {
            return Ok(());
        }
        let mut remote_text = None;
        let messages = match clipboard::messages_for(cliprdr, actions, &mut remote_text) {
            Ok(messages) => messages,
            Err(err) => {
                warn!(error = %err, "clipboard request failed");
                Vec::new()
            }
        };
        for messages in messages {
            let frame = self.stage.process_svc_processor_messages(messages)?;
            self.write_rdp(&frame, WriteCause::Other).await?;
        }
        if let Some(text) = remote_text
            && !self.settings.disable_copy
        {
            session::send_clipboard(self.writer.buffer(), &text);
        }
        Ok(())
    }

    /// Pumps audio-input and camera DVC notices/hotplugs to the client and server.
    async fn pump_media(&mut self) -> anyhow::Result<()> {
        if let Some(audio_input) = &mut self.audio_input
            && let Some(next_cadence) = audio_input.pump_notices(self.writer.buffer())
        {
            self.audio_input_interval = next_cadence.map(|period| {
                let mut interval = tokio::time::interval(period);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                interval
            });
        }
        if let Some(camera) = &mut self.camera {
            let messages = camera.sync_enumeration(&mut self.stage)?;
            for batch in messages {
                let frame = self.stage.encode_dvc_messages(batch)?;
                self.write_rdp(&frame, WriteCause::Other).await?;
            }
        }
        if let Some(camera) = &mut self.camera {
            camera.pump_notices(self.writer.buffer());
        }
        Ok(())
    }

    /// Sends what the drive's backend completed on its own threads: locks
    /// that had to wait, directory change notifications.
    async fn pump_drive(&mut self) -> anyhow::Result<()> {
        let Some(channel) = self.stage.get_svc_processor_mut::<RdpdrChannel>() else {
            return Ok(());
        };
        let messages = match channel.rdpdr_mut().poll_deferred_messages() {
            Ok(messages) => messages,
            Err(err) => {
                warn!(error = %err, "drive completions failed");
                return Ok(());
            }
        };
        if messages.is_empty() {
            return Ok(());
        }
        let frame = self
            .stage
            .process_svc_processor_messages(SvcProcessorMessages::<RdpdrChannel>::new(messages))?;
        self.write_rdp(&frame, WriteCause::Response).await?;
        Ok(())
    }

    /// A connection parameter changed by the client during the session.
    fn client_parameter(&mut self, name: &str, value: &str) {
        match name {
            "resize-method" => {
                self.resize_method = ResizeMethod::parse(Some(value));
                info!(resize_method = ?self.resize_method, "client changed the resize method");
            }
            "dpi" => {
                let dpi = settings::parse_dpi(Some(value)).unwrap_or(self.client_dpi);
                info!(dpi, "client changed the DPI");
                self.request_scale(dpi);
            }
            VIDEO_MODE => self
                .display
                .set_video_mode(VideoMode::from_param(Some(value)), self.writer.buffer()),
            _ => debug!(name, "parameter cannot be changed during the session"),
        }
    }

    /// Tells the client whether the display can change during the session,
    /// once that is known or when it changed.
    fn update_display_control(&mut self) {
        let ready = self.stage.display_control_ready();
        if let Some(available) = self.display_control.update(ready, Instant::now()) {
            info!(available, "Display Control availability");
            self.writer.push(&display_control::instruction(available));
        }
    }

    fn current_size(&self) -> (u32, u32) {
        (
            u32::from(self.image.width()),
            u32::from(self.image.height()),
        )
    }

    /// Asks for a new scale at the size the desktop has or is about to get.
    fn request_scale(&mut self, dpi: u32) {
        self.dpi = dpi;
        if self.resize.is_none() && settings::desktop_scale_factor(dpi) == self.scale {
            return;
        }
        let (width, height) = self
            .resize
            .as_ref()
            .map_or_else(|| self.current_size(), |r| (r.width, r.height));
        self.resize = Some(PendingResize {
            width,
            height,
            due: tokio::time::Instant::now() + RESIZE_DELAY,
        });
    }

    fn request_resize(&mut self, width: u32, height: u32) {
        if self.resize_method != ResizeMethod::DisplayUpdate {
            return;
        }
        let (width, height) = MonitorLayoutEntry::adjust_display_size(width, height);
        if self.resize.is_none()
            && keeps_size((width, height), self.current_size(), self.asked_size)
        {
            return;
        }
        self.resize = Some(PendingResize {
            width,
            height,
            due: tokio::time::Instant::now() + RESIZE_DELAY,
        });
    }

    /// Forgets a size that was not applied yet when the page was hidden.
    fn drop_pending_size(&mut self) {
        let Some(pending) = self.resize.take() else {
            return;
        };
        let current = self.current_size();
        if (pending.width, pending.height) != current {
            info!(
                width = pending.width,
                height = pending.height,
                "page hidden; dropping its pending size"
            );
        }
        let rescales = settings::desktop_scale_factor(self.dpi) != self.scale;
        self.resize = pending.without_size(current, rescales);
    }

    /// Sends a pending size or scale change over the Display Control channel.
    async fn apply_resize(&mut self) -> anyhow::Result<()> {
        let Some(pending) = self.resize.take() else {
            return Ok(());
        };
        self.update_display_control();
        match self.stage.display_control_ready() {
            Some(false) if !self.display_control.is_unavailable() => {
                self.resize = Some(PendingResize {
                    due: tokio::time::Instant::now() + RESIZE_RETRY,
                    ..pending
                });
            }
            None | Some(false) => {
                debug!("Display Control channel unavailable; display change ignored");
            }
            Some(true) => {
                let scale = settings::desktop_scale_factor(self.dpi);
                let size = (pending.width, pending.height);
                if keeps_size(size, self.current_size(), self.asked_size) && scale == self.scale {
                    return Ok(());
                }
                if let Some(frame) =
                    self.stage
                        .encode_resize(pending.width, pending.height, Some(scale), None)
                {
                    debug!(
                        width = pending.width,
                        height = pending.height,
                        scale,
                        "requesting desktop layout"
                    );
                    self.write_rdp(&frame?, WriteCause::Other).await?;
                    self.asked_size = Some(size);
                    self.scale = scale;
                }
            }
        }
        Ok(())
    }
}

/// Whether the desktop, `current` now, stays at `size` without asking the
/// server: it has that size, and the server was `asked` for no other one that
/// it may still be about to apply.
fn keeps_size(size: (u32, u32), current: (u32, u32), asked: Option<(u32, u32)>) -> bool {
    size == current && asked.is_none_or(|asked| asked == size)
}

/// Whether the PDU that produced `outputs` ended a frame of the server.
///
/// IronRDP handles Frame Marker surface commands itself and reports nothing
/// about them, but it answers every frame end with a Frame Acknowledge, and
/// that is the only response a fast-path update ever produces.
fn ends_server_frame(action: Action, outputs: &[ActiveStageOutput]) -> bool {
    matches!(action, Action::FastPath)
        && outputs
            .iter()
            .any(|o| matches!(o, ActiveStageOutput::ResponseFrame(frame) if !frame.is_empty()))
}

/// A Suppress Output PDU: `None` stops the server's display updates,
/// `Some((width, height))` lets them through again for the whole desktop.
fn suppress_output(stage: &ActiveStage, allow: Option<(u16, u16)>) -> anyhow::Result<Vec<u8>> {
    let desktop_rect = allow.map(|(width, height)| InclusiveRectangle {
        left: 0,
        top: 0,
        right: width.saturating_sub(1),
        bottom: height.saturating_sub(1),
    });
    let mut buf = WriteBuf::new();
    stage.encode_static(
        &mut buf,
        ShareDataPdu::SuppressOutput(SuppressOutputPdu { desktop_rect }),
    )?;
    Ok(buf.into_inner())
}

fn millis(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 10_000.0).round() / 10.0
}

/// The next result of the graphics pipeline's decoding thread; `None` when
/// the channel it belongs to is gone. For `select!` in the session loop
/// (never ready while the server has no channel open).
async fn next_decoded(pipeline: &mut Option<mpsc::UnboundedReceiver<Decoded>>) -> Option<Decoded> {
    match pipeline {
        Some(pipeline) => pipeline.recv().await,
        None => std::future::pending().await,
    }
}

async fn tick_interval(interval: &mut Option<tokio::time::Interval>) {
    match interval {
        Some(interval) => {
            interval.tick().await;
        }
        None => std::future::pending().await,
    }
}

fn supports_fastpath(flags: InputFlags) -> bool {
    flags.intersects(InputFlags::FASTPATH_INPUT | InputFlags::FASTPATH_INPUT_2)
}

#[cfg(test)]
mod tests {
    use ironrdp_svc::StaticChannelSet;

    use super::*;

    /// The value of every metric `body` recorded, by name and labels.
    fn recorded(body: impl FnOnce()) -> Vec<(String, String)> {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        metrics::with_local_recorder(&recorder, body);
        let mut values: Vec<_> = snapshotter
            .snapshot()
            .into_vec()
            .into_iter()
            .map(|(key, _, _, value)| {
                let key = key.key();
                let mut labels: Vec<_> = key
                    .labels()
                    .map(|l| format!("{}={}", l.key(), l.value()))
                    .collect();
                labels.sort();
                let value = match value {
                    DebugValue::Counter(n) => n.to_string(),
                    DebugValue::Gauge(g) => g.into_inner().to_string(),
                    DebugValue::Histogram(h) => format!("{} samples", h.len()),
                };
                (format!("{}{{{}}}", key.name(), labels.join(",")), value)
            })
            .collect();
        values.sort();
        values
    }

    #[test]
    fn passthrough_metrics_count_sessions_frames_and_switches() {
        let values = recorded(|| {
            let mut first = PassthroughMetrics::new();
            let mut second = PassthroughMetrics::new();
            first.set_active(true);
            first.set_active(true);
            second.set_active(true);
            first.frame(1000);
            first.frame(500);
            // A viewer joins the first session and leaves again.
            PassthroughMetrics::switch("server_decode", fallback_reason_label("viewer joined"));
            first.set_active(false);
            PassthroughMetrics::switch("passthrough", "no_viewers_left");
            first.set_active(true);
            // The second session ends while passthrough drives it; the first
            // is still open when the values are read.
            drop(second);
            std::mem::forget(first);
        });
        let get = |name: &str| {
            values
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(get("molcajeted_egfx_passthrough_sessions{}"), Some("1"));
        assert_eq!(get("molcajeted_egfx_passthrough_frames_total{}"), Some("2"));
        assert_eq!(
            get("molcajeted_egfx_passthrough_bytes_total{}"),
            Some("1500")
        );
        assert_eq!(
            get(
                "molcajeted_egfx_passthrough_switches_total{reason=viewer_joined,to=server_decode}"
            ),
            Some("1")
        );
        assert_eq!(
            get(
                "molcajeted_egfx_passthrough_switches_total{reason=no_viewers_left,to=passthrough}"
            ),
            Some("1")
        );
    }

    #[test]
    fn every_fallback_reason_has_its_own_label() {
        for (reason, label) in [
            ("viewer joined", "viewer_joined"),
            ("client rejected stream", "client_rejected_stream"),
            (
                "attached client does not support passthrough",
                "client_unsupported",
            ),
            (
                "passthrough disallowed before activation",
                "disallowed_before_activation",
            ),
            ("something new", "other"),
        ] {
            assert_eq!(fallback_reason_label(reason), label);
        }
    }

    #[test]
    fn a_size_is_kept_only_when_no_other_one_is_under_way() {
        let (landscape, portrait) = ((2732, 1878), (2048, 2562));
        assert!(keeps_size(landscape, landscape, None));
        assert!(keeps_size(landscape, landscape, Some(landscape)));
        // The server was asked for portrait and has not answered yet.
        assert!(!keeps_size(landscape, landscape, Some(portrait)));
        assert!(!keeps_size(portrait, landscape, None));
        // Asked for before, but the desktop has another size.
        assert!(!keeps_size(portrait, landscape, Some(portrait)));
    }

    #[test]
    fn a_hidden_page_leaves_only_a_pending_scale() {
        let due = tokio::time::Instant::now();
        let pending = || PendingResize {
            width: 2048,
            height: 2562,
            due,
        };
        assert!(pending().without_size((2732, 1878), false).is_none());
        let left = pending()
            .without_size((2732, 1878), true)
            .expect("the scale is still to be applied");
        assert_eq!((left.width, left.height, left.due), (2732, 1878, due));
    }

    /// A fast-path update PDU holding one Frame Marker surface command.
    fn frame_marker(end: bool, frame_id: u32) -> Vec<u8> {
        // Surface command: cmdType (frame marker), frameAction, frameId.
        let mut command = vec![0x04, 0x00, u8::from(end), 0x00];
        command.extend_from_slice(&frame_id.to_le_bytes());
        // Update: code (surface commands, not fragmented or compressed), size.
        let mut update = vec![0x04];
        update.extend_from_slice(&(command.len() as u16).to_le_bytes());
        update.extend_from_slice(&command);
        // PDU: fast-path action, total length.
        let mut pdu = vec![0x00, (update.len() + 2) as u8];
        pdu.extend_from_slice(&update);
        pdu
    }

    fn stage() -> ActiveStage {
        ActiveStageBuilder {
            static_channels: StaticChannelSet::new(),
            user_channel_id: 1001,
            io_channel_id: 1003,
            message_channel_id: None,
            share_id: 1,
            compression_type: None,
            enable_server_pointer: true,
            pointer_software_rendering: false,
        }
        .build()
    }

    #[test]
    fn a_frame_end_is_told_from_a_frame_begin() {
        let mut stage = stage();
        let mut image = DecodedImage::new(PixelFormat::RgbA32, 64, 64);
        let mut process = |pdu: &[u8]| {
            let outputs = stage
                .process(&mut image, Action::FastPath, pdu, None)
                .expect("valid PDU");
            ends_server_frame(Action::FastPath, &outputs)
        };
        assert!(!process(&frame_marker(false, 7)));
        assert!(process(&frame_marker(true, 7)));
        assert!(!process(&frame_marker(false, 8)));
    }

    #[test]
    fn display_updates_are_suppressed_and_allowed_for_the_whole_desktop() {
        // The PDU ends the frame, after the Share Data Header's pduType2
        // (Suppress Output) and its compression fields.
        let suppress_output_pdu = |frame: &[u8], pdu: &[u8]| {
            frame.ends_with(pdu) && frame[frame.len() - pdu.len() - 4] == 0x23
        };
        let stage = stage();
        // allowDisplayUpdates off and its padding, without a rectangle.
        let suppress = suppress_output(&stage, None).expect("encoded");
        assert!(suppress_output_pdu(&suppress, &[0, 0, 0, 0]));
        // On, for the inclusive rectangle of the whole desktop.
        let allow = suppress_output(&stage, Some((3840, 2160))).expect("encoded");
        let mut pdu = vec![1, 0, 0, 0];
        for value in [0u16, 0, 3839, 2159] {
            pdu.extend_from_slice(&value.to_le_bytes());
        }
        assert!(suppress_output_pdu(&allow, &pdu));
    }
}
