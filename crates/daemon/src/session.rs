//! Building blocks shared by the protocol implementations (VNC, SSH, RDP):
//! reading client instructions in a background task, decoding them into
//! [`ClientEvent`]s (including reassembly of inbound `clipboard` / `argv`
//! streams), and a few common outbound messages.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use base64::Engine;
use molcajete_protocol::camera::{self, CameraCodec};
use molcajete_protocol::video::VideoCodec;
use molcajete_protocol::{
    Instruction, InstructionBuilder, Status, apply_time, page_visible, refresh, wheel,
};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tracing::info;

use crate::display::{Display, ImageFormats, SyncReply};
use crate::files::FileEvent;
use crate::handshake::ClientInfo;
use crate::io::{GuacReader, GuacWriter, Output};
use crate::resume::{Attach, Control};
use crate::video::VideoEncoders;

/// Characters kept of the message of an `ack`.
const MAX_ACK_MESSAGE: usize = 200;

/// Input from the Guacamole client, already decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    /// Pointer position and button mask (1 left, 2 middle, 4 right,
    /// 8 wheel up, 16 wheel down).
    Mouse {
        x: i32,
        y: i32,
        mask: u32,
    },
    /// High-resolution or horizontal wheel event (`molcajete_protocol::wheel`).
    Wheel {
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
    },
    /// X11 keysym pressed or released.
    Key {
        keysym: u32,
        pressed: bool,
    },
    /// The client display changed size (pixels).
    Size {
        width: u32,
        height: u32,
    },
    /// Complete clipboard contents sent by the client.
    Clipboard(String),
    /// A value for a parameter requested with `required`.
    Argv {
        name: String,
        value: String,
    },
    /// The client finished drawing the frame with this timestamp.
    /// `received` says when that reached us, which can be well before the
    /// session loop gets to it (while it builds the next frame, for
    /// example), and how long the client took to apply the frame if it
    /// reports that.
    Sync {
        timestamp: i64,
        received: SyncReply,
    },
    /// The client lost what it had drawn and asks for the whole screen
    /// again ([`molcajete_protocol::refresh`]).
    Refresh,
    /// The client acknowledged (or rejected) data of an outbound stream.
    Ack {
        stream: i32,
        status: Status,
        /// What the client says about it, for the log.
        message: String,
    },
    /// The client's page is hidden, or visible again
    /// ([`molcajete_protocol::page_visible`]).
    PageVisible(bool),
    /// File transfer (see [`crate::files`]), for sessions that accept it.
    File(FileEvent),
    /// Inbound microphone stream (`audio`/`blob`/`end`), when enabled.
    AudioInput(AudioInputEvent),
    /// Inbound camera pipe (`pipe "camera"`/`blob`/`end`), when enabled.
    CameraInput(CameraInputEvent),
    Disconnect,
    /// The client's connection ended; the session is held without it
    /// ([`crate::resume`]). Only sessions that may be resumed get it.
    Detached,
    /// A client took the session (back): write to it from now on with
    /// [`crate::resume::take_over`] and send it the whole screen.
    Attached(Attach),
}

/// Inbound audio stream events from the Guacamole client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioInputEvent {
    Open {
        stream: i32,
        rate: u32,
        channels: u16,
        bits: u8,
    },
    Data {
        stream: i32,
        data: Vec<u8>,
    },
    End {
        stream: i32,
    },
}

/// Inbound camera pipe events from the Guacamole client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraInputEvent {
    Open { stream: i32, codec: CameraCodec },
    Data { stream: i32, data: Vec<u8> },
    End { stream: i32 },
}

enum InboundKind {
    Clipboard,
    Argv(String),
}

struct Inbound {
    kind: InboundKind,
    data: Vec<u8>,
}

/// An instruction from the client and when it was read from the socket.
pub struct Input {
    pub instruction: Instruction,
    pub received: Instant,
    /// Passed on from a user who joined the connection (see
    /// [`crate::share`]): what it owes in return (stream acknowledgements)
    /// went to that user already and is not sent to this client.
    pub from_viewer: bool,
    /// Not an instruction but news of the client's connection
    /// ([`crate::resume`]).
    pub control: Option<Control>,
}

impl Deref for Input {
    type Target = Instruction;

    fn deref(&self) -> &Instruction {
        &self.instruction
    }
}

/// Most streams a client may have open towards molcajeted at once (libguac
/// allows 64 per user).
const MAX_INBOUND_STREAMS: usize = 64;

/// Most data buffered for a client's open streams together. A clipboard of
/// a few megabytes is plausible; a stream that never ends is not, and would
/// otherwise grow until the daemon runs out of memory.
const MAX_INBOUND_BYTES: usize = 16 * 1024 * 1024;

/// How long the oldest unacknowledged frame may go unanswered before the
/// client is considered stalled and dropped.
pub const CLIENT_ACK_TIMEOUT: Duration = Duration::from_secs(15);

/// Turns raw client instructions into [`ClientEvent`]s.
#[derive(Default)]
pub struct InputDecoder {
    streams: HashMap<i32, Inbound>,
    /// File transfer is accepted (see [`InputDecoder::accept_files`]).
    files: bool,
    /// Open upload streams, whose data is passed on as it arrives instead
    /// of being collected.
    uploads: HashSet<i32>,
    /// Inbound microphone streams are accepted.
    audio_input: bool,
    audio_streams: HashSet<i32>,
    /// Inbound camera pipes are accepted.
    camera: bool,
    camera_streams: HashSet<i32>,
}

impl InputDecoder {
    /// Decodes `put`, `file` and `get` into [`ClientEvent::File`] instead of
    /// refusing them.
    pub fn accept_files(&mut self) {
        self.files = true;
    }

    /// Decodes inbound `audio` streams into [`ClientEvent::AudioInput`] instead
    /// of refusing them.
    pub fn accept_audio_input(&mut self) {
        self.audio_input = true;
    }

    /// Decodes inbound `pipe` streams named `"camera"` into
    /// [`ClientEvent::CameraInput`] instead of refusing them.
    pub fn accept_camera(&mut self) {
        self.camera = true;
    }

    /// Decodes one instruction. Acknowledgements owed to the client are
    /// appended to `out`.
    pub fn decode(&mut self, ins: &Input, out: &mut Output) -> Option<ClientEvent> {
        match &ins.control {
            Some(Control::Detached) => {
                // What the client was sending is not coming any more.
                self.streams.clear();
                self.uploads.clear();
                self.audio_streams.clear();
                self.camera_streams.clear();
                return Some(ClientEvent::Detached);
            }
            Some(Control::Attached(attach)) => return Some(ClientEvent::Attached(attach.clone())),
            None => {}
        }
        let mut elsewhere;
        let out = if ins.from_viewer {
            elsewhere = Output::text();
            &mut elsewhere
        } else {
            out
        };
        let int = |i: usize| ins.arg(i).trim().parse::<i64>().ok();
        match ins.opcode.as_str() {
            "mouse" => Some(ClientEvent::Mouse {
                x: int(0)?.clamp(0, i32::MAX as i64) as i32,
                y: int(1)?.clamp(0, i32::MAX as i64) as i32,
                mask: int(2).unwrap_or(0).clamp(0, u32::MAX as i64) as u32,
            }),
            wheel::OPCODE => {
                let x = int(0)?.clamp(0, i32::MAX as i64) as i32;
                let y = int(1)?.clamp(0, i32::MAX as i64) as i32;
                let dx = int(2)?.clamp(-wheel::MAX_UNITS as i64, wheel::MAX_UNITS as i64) as i32;
                let dy = int(3)?.clamp(-wheel::MAX_UNITS as i64, wheel::MAX_UNITS as i64) as i32;
                (dx != 0 || dy != 0).then_some(ClientEvent::Wheel { x, y, dx, dy })
            }
            "key" => Some(ClientEvent::Key {
                keysym: int(0)?.clamp(0, u32::MAX as i64) as u32,
                pressed: ins.arg(1) == "1",
            }),
            "size" => {
                let (w, h) = (int(0)?, int(1)?);
                (w > 0 && h > 0).then(|| ClientEvent::Size {
                    width: w.min(8192) as u32,
                    height: h.min(8192) as u32,
                })
            }
            "sync" => int(0).map(|timestamp| ClientEvent::Sync {
                timestamp,
                received: SyncReply {
                    at: ins.received,
                    apply: apply_time::parse_reply(ins.arg(2)),
                },
            }),
            "ack" => Some(ClientEvent::Ack {
                stream: int(0)? as i32,
                status: Status::parse(ins.arg(2))?,
                message: ins.arg(1).chars().take(MAX_ACK_MESSAGE).collect(),
            }),
            "disconnect" => Some(ClientEvent::Disconnect),
            refresh::OPCODE => Some(ClientEvent::Refresh),
            page_visible::OPCODE => page_visible::parse(ins.arg(0)).map(ClientEvent::PageVisible),
            "clipboard" => {
                let stream = int(0)? as i32;
                if !self.may_open(stream, out) {
                    return None;
                }
                self.abandon_stream(stream);
                self.streams.insert(
                    stream,
                    Inbound {
                        kind: InboundKind::Clipboard,
                        data: Vec::new(),
                    },
                );
                ack(out, stream, "OK", Status::SUCCESS);
                None
            }
            "argv" => {
                let stream = int(0)? as i32;
                if !self.may_open(stream, out) {
                    return None;
                }
                self.abandon_stream(stream);
                let name = ins.arg(2).to_owned();
                self.streams.insert(
                    stream,
                    Inbound {
                        kind: InboundKind::Argv(name),
                        data: Vec::new(),
                    },
                );
                ack(out, stream, "OK", Status::SUCCESS);
                None
            }
            "audio" if self.audio_input && !ins.from_viewer => {
                let stream = int(0)? as i32;
                let Some((rate, channels, bits)) = parse_audio_mimetype(ins.arg(1)) else {
                    ack(
                        out,
                        stream,
                        "Unsupported audio format",
                        Status::CLIENT_BAD_TYPE,
                    );
                    return None;
                };
                if !self.may_open(stream, out) {
                    return None;
                }
                self.streams.remove(&stream);
                self.abandon_stream(stream);
                self.audio_streams.insert(stream);
                ack(out, stream, "OK", Status::SUCCESS);
                Some(ClientEvent::AudioInput(AudioInputEvent::Open {
                    stream,
                    rate,
                    channels,
                    bits,
                }))
            }
            "pipe" if self.camera && !ins.from_viewer && ins.arg(2) == camera::PIPE_NAME => {
                let stream = int(0)? as i32;
                let Some(codec) = CameraCodec::from_mimetype(ins.arg(1)) else {
                    ack(
                        out,
                        stream,
                        "Unsupported camera format",
                        Status::CLIENT_BAD_TYPE,
                    );
                    return None;
                };
                if !self.may_open(stream, out) {
                    return None;
                }
                self.streams.remove(&stream);
                self.abandon_stream(stream);
                self.camera_streams.insert(stream);
                ack(out, stream, "OK", Status::SUCCESS);
                Some(ClientEvent::CameraInput(CameraInputEvent::Open {
                    stream,
                    codec,
                }))
            }
            "blob" if self.audio_streams.contains(&(int(0)? as i32)) => {
                let stream = int(0)? as i32;
                let b64 = base64::engine::general_purpose::STANDARD;
                match b64.decode(ins.arg(1).as_bytes()) {
                    Ok(data) => {
                        ack(out, stream, "OK", Status::SUCCESS);
                        Some(ClientEvent::AudioInput(AudioInputEvent::Data {
                            stream,
                            data,
                        }))
                    }
                    Err(_) => {
                        self.audio_streams.remove(&stream);
                        ack(out, stream, "Invalid base64", Status::CLIENT_BAD_REQUEST);
                        Some(ClientEvent::AudioInput(AudioInputEvent::End { stream }))
                    }
                }
            }
            "end" if self.audio_streams.contains(&(int(0)? as i32)) => {
                let stream = int(0)? as i32;
                self.audio_streams.remove(&stream);
                Some(ClientEvent::AudioInput(AudioInputEvent::End { stream }))
            }
            "blob" if self.camera_streams.contains(&(int(0)? as i32)) => {
                let stream = int(0)? as i32;
                let b64 = base64::engine::general_purpose::STANDARD;
                match b64.decode(ins.arg(1).as_bytes()) {
                    Ok(data) => {
                        ack(out, stream, "OK", Status::SUCCESS);
                        Some(ClientEvent::CameraInput(CameraInputEvent::Data {
                            stream,
                            data,
                        }))
                    }
                    Err(_) => {
                        self.camera_streams.remove(&stream);
                        ack(out, stream, "Invalid base64", Status::CLIENT_BAD_REQUEST);
                        Some(ClientEvent::CameraInput(CameraInputEvent::End { stream }))
                    }
                }
            }
            "end" if self.camera_streams.contains(&(int(0)? as i32)) => {
                let stream = int(0)? as i32;
                self.camera_streams.remove(&stream);
                Some(ClientEvent::CameraInput(CameraInputEvent::End { stream }))
            }
            "blob" if self.uploads.contains(&(int(0)? as i32)) => {
                let stream = int(0)? as i32;
                let b64 = base64::engine::general_purpose::STANDARD;
                match b64.decode(ins.arg(1).as_bytes()) {
                    Ok(data) => Some(ClientEvent::File(FileEvent::Data { stream, data })),
                    Err(_) => {
                        self.uploads.remove(&stream);
                        ack(out, stream, "Invalid base64", Status::CLIENT_BAD_REQUEST);
                        Some(ClientEvent::File(FileEvent::End {
                            stream,
                            aborted: true,
                        }))
                    }
                }
            }
            "end" if self.uploads.contains(&(int(0)? as i32)) => {
                let stream = int(0)? as i32;
                self.uploads.remove(&stream);
                Some(ClientEvent::File(FileEvent::End {
                    stream,
                    aborted: false,
                }))
            }
            "file" | "put" if self.files => {
                let put = ins.opcode == "put";
                let (stream, object, name) = if put {
                    (int(1)? as i32, Some(int(0)? as i32), ins.arg(3))
                } else {
                    (int(0)? as i32, None, ins.arg(2))
                };
                if !self.may_open(stream, out) {
                    return None;
                }
                // A stream index the client reuses starts over.
                self.streams.remove(&stream);
                self.abandon_stream(stream);
                self.uploads.insert(stream);
                Some(ClientEvent::File(FileEvent::Open {
                    stream,
                    object,
                    name: name.to_owned(),
                }))
            }
            "get" if self.files => Some(ClientEvent::File(FileEvent::Get {
                object: int(0)? as i32,
                name: ins.arg(1).to_owned(),
            })),
            "blob" => {
                let stream = int(0)? as i32;
                let data = ins.arg(1);
                let buffered: usize = self.streams.values().map(|s| s.data.len()).sum();
                // Base64 decodes to at most three bytes for every four.
                if self.streams.contains_key(&stream)
                    && buffered + data.len() / 4 * 3 > MAX_INBOUND_BYTES
                {
                    self.streams.remove(&stream);
                    ack(out, stream, "Too much data", Status::CLIENT_OVERRUN);
                    return None;
                }
                match self.streams.get_mut(&stream) {
                    Some(inbound) => {
                        let b64 = base64::engine::general_purpose::STANDARD;
                        if b64.decode_vec(data.as_bytes(), &mut inbound.data).is_ok() {
                            ack(out, stream, "OK", Status::SUCCESS);
                        } else {
                            ack(out, stream, "Invalid base64", Status::CLIENT_BAD_REQUEST);
                        }
                    }
                    None => ack(out, stream, "No such stream", Status::CLIENT_BAD_REQUEST),
                }
                None
            }
            "end" => {
                let stream = int(0)? as i32;
                let inbound = self.streams.remove(&stream)?;
                let text = String::from_utf8_lossy(&inbound.data).into_owned();
                Some(match inbound.kind {
                    InboundKind::Clipboard => ClientEvent::Clipboard(text),
                    InboundKind::Argv(name) => ClientEvent::Argv { name, value: text },
                })
            }
            "file" | "pipe" | "audio" => {
                if let Some(stream) = int(0) {
                    ack(out, stream as i32, "Unsupported", Status::UNSUPPORTED);
                }
                None
            }
            // `put,<object>,<stream>,...`
            "put" => {
                if let Some(stream) = int(1) {
                    ack(out, stream as i32, "Unsupported", Status::UNSUPPORTED);
                }
                None
            }
            _ => None,
        }
    }

    /// A stream index the client reuses for something else is dropped from
    /// any streaming handler so incomplete uploads, audio or camera streams
    /// do not leak.
    fn abandon_stream(&mut self, stream: i32) {
        self.uploads.remove(&stream);
        self.audio_streams.remove(&stream);
        self.camera_streams.remove(&stream);
    }

    /// Whether the client may open (or reopen) `stream`; acknowledges the
    /// refusal if not.
    fn may_open(&self, stream: i32, out: &mut Output) -> bool {
        let open = self.streams.len()
            + self.uploads.len()
            + self.audio_streams.len()
            + self.camera_streams.len();
        if open < MAX_INBOUND_STREAMS
            || self.streams.contains_key(&stream)
            || self.uploads.contains(&stream)
            || self.audio_streams.contains(&stream)
            || self.camera_streams.contains(&stream)
        {
            return true;
        }
        ack(out, stream, "Too many streams", Status::CLIENT_TOO_MANY);
        false
    }
}

fn parse_audio_mimetype(mimetype: &str) -> Option<(u32, u16, u8)> {
    let mut parts = mimetype.split([';', ',']).map(str::trim);
    let base = parts.next()?;
    let bits = if base.eq_ignore_ascii_case("audio/L16") {
        16
    } else if base.eq_ignore_ascii_case("audio/L8") {
        8
    } else {
        return None;
    };
    let mut rate = 44_100u32;
    let mut channels = 2u16;
    for param in parts {
        if let Some((key, value)) = param.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            if key.eq_ignore_ascii_case("rate") {
                let parsed = value.parse::<u32>().ok()?;
                if !(8_000..=192_000).contains(&parsed) {
                    return None;
                }
                rate = parsed;
            } else if key.eq_ignore_ascii_case("channels") {
                let parsed = value.parse::<u16>().ok()?;
                if !(1..=2).contains(&parsed) {
                    return None;
                }
                channels = parsed;
            }
        }
    }
    Some((rate, channels, bits))
}

/// Reads client instructions in a background task. The channel closes when
/// the client disconnects.
///
/// In a connection others may join, the channel also carries the input of
/// the joined users who may control it ([`crate::share`]). In a session
/// that may be resumed, it carries the instructions of whichever client is
/// attached, and [`ClientEvent::Detached`] and [`ClientEvent::Attached`]
/// ([`crate::resume`]).
pub fn spawn_reader(mut reader: GuacReader) -> (mpsc::Receiver<Input>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel::<Input>(512);
    if let Some(shared) = crate::share::current() {
        shared.set_input(tx.clone());
    }
    if let Some(hub) = crate::resume::current() {
        let task = hub.first_reader(reader, tx);
        return (rx, task);
    }
    let task = tokio::spawn(async move {
        while let Ok(Some(instruction)) = reader.next().await {
            let input = Input {
                instruction,
                received: Instant::now(),
                from_viewer: false,
                control: None,
            };
            if tx.send(input).await.is_err() {
                break;
            }
        }
    });
    (rx, task)
}

pub fn ack(out: &mut Output, stream: i32, message: &str, status: Status) {
    *out += &InstructionBuilder::new("ack")
        .arg(stream)
        .str_arg(message)
        .arg(status.code())
        .finish();
}

/// Stream index used for clipboard data sent to the client.
const CLIPBOARD_STREAM: i32 = 100;

/// Sends text to the client clipboard.
pub fn send_clipboard(out: &mut Output, text: &str) {
    *out += &InstructionBuilder::new("clipboard")
        .arg(CLIPBOARD_STREAM)
        .str_arg("text/plain")
        .finish();
    out.blob(CLIPBOARD_STREAM, text.as_bytes());
    *out += &InstructionBuilder::new("end")
        .arg(CLIPBOARD_STREAM)
        .finish();
}

/// Asks the client for missing parameters (e.g. credentials); the answers
/// arrive as [`ClientEvent::Argv`]. Requires protocol version 1.3.0 or later.
pub fn send_required(out: &mut Output, names: &[&str]) {
    *out += &InstructionBuilder::new("required").args(names).finish();
}

/// Sends `required` for `names` and waits until the client answered every
/// one, keeping the connection alive with `nop`s. Other input is dropped.
/// `None` if the client left.
pub async fn ask_required(
    inputs: &mut mpsc::Receiver<Input>,
    decoder: &mut InputDecoder,
    writer: &mut GuacWriter,
    names: &[&str],
) -> std::io::Result<Option<Vec<(String, String)>>> {
    const KEEPALIVE: Duration = Duration::from_secs(5);
    send_required(writer.buffer(), names);
    writer.flush().await?;
    let mut answers: Vec<(String, String)> = Vec::new();
    let mut keepalive =
        tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE);
    while answers.len() < names.len() {
        tokio::select! {
            ins = inputs.recv() => {
                let Some(ins) = ins else { return Ok(None) };
                match decoder.decode(&ins, writer.buffer()) {
                    Some(ClientEvent::Disconnect) => return Ok(None),
                    Some(ClientEvent::Argv { name, value }) if names.contains(&name.as_str()) => {
                        answers.retain(|(n, _)| *n != name);
                        answers.push((name, value));
                    }
                    _ => {}
                }
            }
            _ = keepalive.tick() => writer.push("3.nop;"),
        }
        if writer.pending() > 0 {
            writer.flush().await?;
        }
    }
    Ok(Some(answers))
}

/// Sets the connection name shown by the client.
pub fn send_name(out: &mut Output, name: &str) {
    *out += &InstructionBuilder::new("name").str_arg(name).finish();
}

/// Video encoders found at startup or reload, and the codecs the operator allows.
struct VideoSetup {
    encoders: Arc<VideoEncoders>,
    allowed: Vec<VideoCodec>,
}

static VIDEO: RwLock<Option<Arc<VideoSetup>>> = RwLock::new(None);

/// Registers the video encoders of this machine (or replaces them on reload).
pub fn init_video(encoders: VideoEncoders, allowed: Vec<VideoCodec>) {
    let next = (!allowed.is_empty()).then(|| {
        Arc::new(VideoSetup {
            encoders: Arc::new(encoders),
            allowed,
        })
    });
    *VIDEO.write().unwrap_or_else(|e| e.into_inner()) = next;
}

/// Disables video mode for new sessions (`--video none`).
pub fn clear_video() {
    *VIDEO.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Whether the daemon allows H.264 video (not disabled via `--video none`
/// and `h264` not omitted from `--video`).
pub fn video_allows_h264() -> bool {
    VIDEO
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.allowed.contains(&VideoCodec::H264))
}

/// Whether the client advertised support for MS-RDPEGFX H.264 passthrough in
/// its `video` handshake instruction.
pub fn client_supports_egfx_h264(info: &ClientInfo) -> bool {
    info.video
        .iter()
        .any(|m| m == molcajete_protocol::video::MIMETYPE_EGFX_H264)
}

/// Turns on video mode for busy screen areas, with the most efficient codec
/// that the client can decode (from the `video` handshake instruction) and
/// this server can encode.
pub fn enable_video(display: &mut Display, info: &ClientInfo) {
    let Some(setup) = VIDEO.read().unwrap_or_else(|e| e.into_inner()).clone() else {
        return;
    };
    let offered: Vec<VideoCodec> = info
        .video
        .iter()
        .filter_map(|m| VideoCodec::from_mimetype(m))
        .collect();
    let available = setup.encoders.available();
    // In the operator's order of preference, each with the largest area it
    // can encode in real time.
    let codecs: Vec<(VideoCodec, u64)> = setup
        .allowed
        .iter()
        .filter(|c| offered.contains(c) && available.contains(c))
        .map(|&c| (c, setup.encoders.realtime_pixels(c)))
        .collect();
    if codecs.is_empty() {
        return;
    }
    info!(codecs = ?codecs.iter().map(|c| c.0).collect::<Vec<_>>(), "video mode available");
    let encoders = Arc::clone(&setup.encoders);
    display.enable_video(codecs, Box::new(move |config| encoders.create(config)));
}

/// Waits for an off-thread video encoder notification, or pends when no async
/// video stream is active.
pub async fn video_ready(notify: &Option<Arc<Notify>>) {
    match notify {
        Some(n) => n.notified().await,
        None => std::future::pending().await,
    }
}

/// Sends a client that just attached to a held session ([`crate::resume`])
/// what `display` shows: its size and cursor now, the whole framebuffer
/// with the next flush, in the formats this client accepts.
pub fn attach_display(display: &mut Display, info: &ClientInfo, out: &mut Output) {
    display.attach(ImageFormats::from_mimetypes(&info.image), out);
    enable_video(display, info);
}

#[cfg(test)]
mod tests {
    use super::*;
    use molcajete_protocol::parse_all;
    use std::time::Duration;

    fn ins(text: &str) -> Input {
        Input {
            instruction: parse_all(text).unwrap().remove(0),
            received: Instant::now(),
            from_viewer: false,
            control: None,
        }
    }

    #[test]
    fn decodes_input_events() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        assert_eq!(
            d.decode(&ins("5.mouse,2.10,2.20,1.5;"), &mut out),
            Some(ClientEvent::Mouse {
                x: 10,
                y: 20,
                mask: 5
            })
        );
        assert_eq!(
            d.decode(&ins(&wheel::instruction(15, 25, -33, 120)), &mut out),
            Some(ClientEvent::Wheel {
                x: 15,
                y: 25,
                dx: -33,
                dy: 120,
            })
        );
        assert_eq!(
            d.decode(&ins(&wheel::instruction(15, 25, 5000, -5000)), &mut out),
            Some(ClientEvent::Wheel {
                x: 15,
                y: 25,
                dx: wheel::MAX_UNITS,
                dy: -wheel::MAX_UNITS,
            })
        );
        assert_eq!(
            d.decode(&ins(&wheel::instruction(15, 25, 0, 0)), &mut out),
            None
        );
        assert_eq!(d.decode(&ins("5.wheel,2.10,2.20,2.30;"), &mut out), None);
        assert_eq!(d.decode(&ins("5.wheel,2.10,2.20,1.x,1.1;"), &mut out), None);
        assert_eq!(
            d.decode(&ins("3.key,5.65293,1.1;"), &mut out),
            Some(ClientEvent::Key {
                keysym: 0xFF0D,
                pressed: true
            })
        );
        // Stock clients: the timestamp, perhaps a frame count.
        for text in ["4.sync,3.123;", "4.sync,3.123,1.1;"] {
            let sync = ins(text);
            assert_eq!(
                d.decode(&sync, &mut out),
                Some(ClientEvent::Sync {
                    timestamp: 123,
                    received: sync.received.into(),
                }),
                "{text}"
            );
        }
        // A molcajete client adds the time it took to apply the frame.
        let sync = ins(&apply_time::sync_reply(
            123,
            1,
            Duration::from_micros(17_500),
        ));
        assert_eq!(
            d.decode(&sync, &mut out),
            Some(ClientEvent::Sync {
                timestamp: 123,
                received: SyncReply {
                    at: sync.received,
                    apply: Some(Duration::from_micros(17_500)),
                },
            })
        );
        assert_eq!(d.decode(&ins("4.size,1.0,3.768;"), &mut out), None);
        assert_eq!(
            d.decode(&ins(&refresh::request()), &mut out),
            Some(ClientEvent::Refresh)
        );
        assert!(out.is_empty());
    }

    #[test]
    fn page_visibility_is_an_event() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        for visible in [false, true] {
            assert_eq!(
                d.decode(&ins(&page_visible::instruction(visible)), &mut out),
                Some(ClientEvent::PageVisible(visible))
            );
        }
        assert_eq!(d.decode(&ins("12.page-visible,1.7;"), &mut out), None);
        assert!(out.is_empty());
    }

    #[test]
    fn the_message_of_an_ack_is_kept_up_to_a_length() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        let ack = InstructionBuilder::new("ack")
            .arg(3)
            .str_arg(&"가".repeat(MAX_ACK_MESSAGE + 1))
            .arg(Status::CLIENT_BAD_TYPE.code())
            .finish();
        assert_eq!(
            d.decode(&ins(&ack), &mut out),
            Some(ClientEvent::Ack {
                stream: 3,
                status: Status::CLIENT_BAD_TYPE,
                message: "가".repeat(MAX_ACK_MESSAGE),
            })
        );
    }

    #[test]
    fn reassembles_clipboard_and_argv_streams() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        assert_eq!(
            d.decode(&ins("9.clipboard,1.3,10.text/plain;"), &mut out),
            None
        );
        assert_eq!(d.decode(&ins("4.blob,1.3,4.7ZWc;"), &mut out), None);
        assert_eq!(d.decode(&ins("4.blob,1.3,4.6riA;"), &mut out), None);
        assert_eq!(
            d.decode(&ins("3.end,1.3;"), &mut out),
            Some(ClientEvent::Clipboard("한글".into()))
        );
        assert_eq!(parse_all(&out).unwrap().len(), 3, "acks: {out}");

        out.clear();
        d.decode(&ins("4.argv,1.4,10.text/plain,8.password;"), &mut out);
        d.decode(&ins("4.blob,1.4,4.c2Vj;"), &mut out);
        assert_eq!(
            d.decode(&ins("3.end,1.4;"), &mut out),
            Some(ClientEvent::Argv {
                name: "password".into(),
                value: "sec".into()
            })
        );
    }

    fn statuses(out: &Output) -> Vec<String> {
        parse_all(out)
            .unwrap()
            .iter()
            .map(|a| a.arg(2).to_owned())
            .collect()
    }

    /// A client cannot make molcajeted buffer more than `MAX_INBOUND_BYTES`
    /// by sending a stream that never ends.
    #[test]
    fn inbound_data_is_bounded() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        d.decode(&ins("9.clipboard,1.1,10.text/plain;"), &mut out);
        // 24 KiB of base64 per blob, 18 KiB decoded.
        let blob = format!("4.blob,1.1,24576.{};", "A".repeat(24 * 1024));
        let mut accepted = 0;
        loop {
            out.clear();
            d.decode(&ins(&blob), &mut out);
            if statuses(&out) != ["0"] {
                break;
            }
            accepted += 18 * 1024;
        }
        assert!(accepted <= MAX_INBOUND_BYTES, "{accepted}");
        assert!(accepted + 18 * 1024 > MAX_INBOUND_BYTES, "{accepted}");
        assert_eq!(statuses(&out), [Status::CLIENT_OVERRUN.code().to_string()]);
        // The stream is gone.
        assert_eq!(d.decode(&ins("3.end,1.1;"), &mut out), None);
        // A new one may start.
        out.clear();
        d.decode(&ins("9.clipboard,1.2,10.text/plain;"), &mut out);
        d.decode(&ins("4.blob,1.2,4.aGk=;"), &mut out);
        assert_eq!(statuses(&out), ["0", "0"]);
        assert_eq!(
            d.decode(&ins("3.end,1.2;"), &mut out),
            Some(ClientEvent::Clipboard("hi".into()))
        );
    }

    #[test]
    fn file_streams_are_refused_unless_accepted() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        assert_eq!(
            d.decode(&ins("4.file,1.2,10.text/plain,5.a.txt;"), &mut out),
            None
        );
        assert_eq!(
            d.decode(&ins("3.put,1.0,1.3,10.text/plain,2./a;"), &mut out),
            None
        );
        assert_eq!(d.decode(&ins("3.get,1.0,1./;"), &mut out), None);
        let acks = parse_all(&out).unwrap();
        let refused: Vec<_> = acks.iter().map(|a| (a.arg(0), a.arg(2))).collect();
        assert_eq!(refused, [("2", "256"), ("3", "256")]);
    }

    #[test]
    fn file_streams_pass_data_through() {
        let mut d = InputDecoder::default();
        d.accept_files();
        let mut out = Output::text();
        let file = |e: FileEvent| Some(ClientEvent::File(e));
        assert_eq!(
            d.decode(&ins("3.put,1.0,1.3,10.text/plain,6./a.txt;"), &mut out),
            file(FileEvent::Open {
                stream: 3,
                object: Some(0),
                name: "/a.txt".into()
            })
        );
        assert_eq!(
            d.decode(&ins("4.blob,1.3,4.aGk=;"), &mut out),
            file(FileEvent::Data {
                stream: 3,
                data: b"hi".to_vec()
            })
        );
        assert_eq!(
            d.decode(&ins("3.end,1.3;"), &mut out),
            file(FileEvent::End {
                stream: 3,
                aborted: false
            })
        );
        // The task acknowledges, not the decoder.
        assert!(out.is_empty(), "{out}");
        assert_eq!(
            d.decode(&ins("4.file,1.4,10.text/plain,5.b.txt;"), &mut out),
            file(FileEvent::Open {
                stream: 4,
                object: None,
                name: "b.txt".into()
            })
        );
        assert_eq!(
            d.decode(&ins("4.blob,1.4,3.!!!;"), &mut out),
            file(FileEvent::End {
                stream: 4,
                aborted: true
            })
        );
        assert_eq!(
            statuses(&out),
            [Status::CLIENT_BAD_REQUEST.code().to_string()]
        );
        assert_eq!(
            d.decode(&ins("3.get,1.0,4./dir;"), &mut out),
            file(FileEvent::Get {
                object: 0,
                name: "/dir".into()
            })
        );
        // Clipboard streams are collected as before.
        out.clear();
        d.decode(&ins("9.clipboard,1.5,10.text/plain;"), &mut out);
        d.decode(&ins("4.blob,1.5,4.aGk=;"), &mut out);
        assert_eq!(
            d.decode(&ins("3.end,1.5;"), &mut out),
            Some(ClientEvent::Clipboard("hi".into()))
        );
    }

    #[test]
    fn open_inbound_streams_are_bounded() {
        let mut d = InputDecoder::default();
        let mut out = Output::text();
        for stream in 0..MAX_INBOUND_STREAMS {
            let argv = format!(
                "4.argv,{}.{stream},10.text/plain,4.name;",
                stream.to_string().len()
            );
            d.decode(&ins(&argv), &mut out);
        }
        assert!(statuses(&out).iter().all(|status| status == "0"));
        out.clear();
        d.decode(&ins("9.clipboard,3.999,10.text/plain;"), &mut out);
        assert_eq!(statuses(&out), [Status::CLIENT_TOO_MANY.code().to_string()]);
        // Reopening one that is open, or opening one after another ended,
        // is fine.
        out.clear();
        d.decode(&ins("9.clipboard,1.0,10.text/plain;"), &mut out);
        d.decode(&ins("3.end,1.1;"), &mut out);
        d.decode(&ins("9.clipboard,3.999,10.text/plain;"), &mut out);
        assert_eq!(statuses(&out), ["0", "0"]);
    }

    #[test]
    fn detects_egfx_h264_capability_from_client_info() {
        let mut info = ClientInfo::default();
        assert!(!client_supports_egfx_h264(&info));
        info.video.push("video/h264".into());
        assert!(!client_supports_egfx_h264(&info));
        info.video
            .push(molcajete_protocol::video::MIMETYPE_EGFX_H264.into());
        assert!(client_supports_egfx_h264(&info));
    }

    #[test]
    fn video_reload_applies_to_next_display_without_changing_existing_one() {
        let info = ClientInfo {
            video: vec!["video/h264".into(), "video/h265".into()],
            ..Default::default()
        };

        init_video(
            VideoEncoders::for_test(vec![VideoCodec::H265, VideoCodec::H264]),
            vec![VideoCodec::H264],
        );
        let mut first = Display::new(ImageFormats::default(), false);
        enable_video(&mut first, &info);
        assert_eq!(first.video_codecs(), vec![VideoCodec::H264]);
        assert!(video_allows_h264());

        init_video(
            VideoEncoders::for_test(vec![VideoCodec::H265, VideoCodec::H264]),
            vec![VideoCodec::H265],
        );
        let mut second = Display::new(ImageFormats::default(), false);
        enable_video(&mut second, &info);
        assert_eq!(first.video_codecs(), vec![VideoCodec::H264]);
        assert_eq!(second.video_codecs(), vec![VideoCodec::H265]);
        assert!(!video_allows_h264());

        clear_video();
        let mut third = Display::new(ImageFormats::default(), false);
        enable_video(&mut third, &info);
        assert!(third.video_codecs().is_empty());
        assert_eq!(first.video_codecs(), vec![VideoCodec::H264]);
    }

    #[test]
    fn audio_and_camera_streams_require_opt_in_and_reject_viewers() {
        let audio_open = InstructionBuilder::new("audio")
            .arg(1)
            .str_arg("audio/L16;rate=48000,channels=1")
            .finish();
        let camera_open = InstructionBuilder::new("pipe")
            .arg(2)
            .str_arg("video/x-molcajete-camera-v1;codec=h264")
            .str_arg("camera")
            .finish();
        let bad_audio = InstructionBuilder::new("audio")
            .arg(1)
            .str_arg("audio/ogg")
            .finish();

        let mut d = InputDecoder::default();
        let mut out = Output::text();
        assert_eq!(d.decode(&ins(&audio_open), &mut out), None);
        assert_eq!(d.decode(&ins(&camera_open), &mut out), None);
        assert_eq!(statuses(&out), ["256", "256"]);

        d.accept_audio_input();
        d.accept_camera();
        out.clear();

        // Joined viewers cannot open audio or camera streams.
        let mut viewer_audio = ins(&audio_open);
        viewer_audio.from_viewer = true;
        assert_eq!(d.decode(&viewer_audio, &mut out), None);

        // Unsupported audio mimetype is refused.
        assert_eq!(d.decode(&ins(&bad_audio), &mut out), None);
        assert_eq!(statuses(&out), [Status::CLIENT_BAD_TYPE.code().to_string()]);

        // Owner opens audio and camera streams.
        out.clear();
        assert_eq!(
            d.decode(&ins(&audio_open), &mut out),
            Some(ClientEvent::AudioInput(AudioInputEvent::Open {
                stream: 1,
                rate: 48_000,
                channels: 1,
                bits: 16,
            }))
        );
        assert_eq!(
            d.decode(&ins("4.blob,1.1,4.AQID;"), &mut out),
            Some(ClientEvent::AudioInput(AudioInputEvent::Data {
                stream: 1,
                data: vec![1, 2, 3],
            }))
        );
        assert_eq!(
            d.decode(&ins("3.end,1.1;"), &mut out),
            Some(ClientEvent::AudioInput(AudioInputEvent::End { stream: 1 }))
        );
        assert_eq!(statuses(&out), ["0", "0"]);

        out.clear();
        assert_eq!(
            d.decode(&ins(&camera_open), &mut out),
            Some(ClientEvent::CameraInput(CameraInputEvent::Open {
                stream: 2,
                codec: CameraCodec::H264,
            }))
        );
        assert_eq!(
            d.decode(&ins("4.blob,1.2,4.AQID;"), &mut out),
            Some(ClientEvent::CameraInput(CameraInputEvent::Data {
                stream: 2,
                data: vec![1, 2, 3],
            }))
        );
        assert_eq!(
            d.decode(&ins("3.end,1.2;"), &mut out),
            Some(ClientEvent::CameraInput(CameraInputEvent::End {
                stream: 2
            }))
        );
        assert_eq!(statuses(&out), ["0", "0"]);

        // Detached clears open streams.
        d.decode(
            &ins(&InstructionBuilder::new("audio")
                .arg(3)
                .str_arg("audio/L16")
                .finish()),
            &mut out,
        );
        d.decode(
            &Input {
                instruction: Instruction::new("nop", Vec::<&str>::new()),
                received: Instant::now(),
                from_viewer: false,
                control: Some(Control::Detached),
            },
            &mut out,
        );
        assert_eq!(d.decode(&ins("3.end,1.3;"), &mut out), None);
    }
}
