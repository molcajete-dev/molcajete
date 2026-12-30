//! The interactive part of an SSH session: remote output goes through the
//! terminal emulator and is rendered into the display at a bounded frame
//! rate; client input (keys, mouse, clipboard, resizes) is translated for
//! the remote side or handled locally (scrollback, selection, paste).

use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::index::Side;
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb as VteRgb};
use molcajete_protocol::{InstructionBuilder, Status};
use russh::{ChannelMsg, ChannelReadHalf};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::client::{Outgoing, PtySize};
use super::keys::{self, KeyOptions, Modifiers};
use super::link::{self, Link};
use super::mouse::{self, MouseAction};
use super::render::{Pointer, Renderer, TextCursor};
use super::settings::{self, Settings};
use super::terminal::{Size, Terminal};
use crate::display::Display;
use crate::files::{self, Transfers};
use crate::io::GuacWriter;
use crate::send_error;
use crate::session::{self, ClientEvent, Input, InputDecoder};

/// Frames the client may have in flight (sent, not yet acknowledged);
/// rendering pauses while this many are pending.
const MAX_UNACKED_FRAMES: u32 = 2;
/// Output arriving this soon after the first change joins the same frame.
const COALESCE: Duration = Duration::from_millis(3);
/// Interval of `nop` keepalives (and of forced frames for stalled clients).
pub const KEEPALIVE: Duration = Duration::from_secs(5);
/// Clicks closer than this (at the same cell) count as double/triple.
const MULTI_CLICK: Duration = Duration::from_millis(400);
/// Lines scrolled per wheel step.
const WHEEL_LINES: i32 = 3;

/// Pointer and selection state.
#[derive(Default)]
struct MouseState {
    mask: u32,
    cell: Option<(usize, usize, Side)>,
    selecting: bool,
    last_click: Option<(Instant, usize, usize)>,
    clicks: u8,
    /// Pointer image in use.
    pointer: Option<PointerKind>,
    /// Link under the pointer, as last told to the client.
    link: Option<Link>,
    /// Sub-step remainder from high-resolution `wheel` events.
    wheel_pending: i32,
}

/// Pointer images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerKind {
    /// Selecting text.
    Text,
    /// The application gets mouse events.
    Arrow,
    /// Over a link.
    Hand,
}

/// Instruction telling the client that nothing is selected any more, so
/// that a copy shortcut does not copy the previous selection. A selection
/// arrives as `clipboard`. Stock guacd never sends it, and clients that do
/// not know it ignore it.
fn selection_cleared() -> String {
    InstructionBuilder::new("selection").arg(0).finish()
}

pub struct Bridge {
    settings: Settings,
    terminal: Terminal,
    renderer: Renderer,
    display: Display,
    writer: GuacWriter,
    ssh: mpsc::UnboundedSender<Outgoing>,
    mods: Modifiers,
    mouse: MouseState,
    /// Latest clipboard contents received from the client.
    clipboard: String,
    dirty: bool,
    dirty_since: Instant,
    /// A `size` went out that no frame has ended yet. The client applies it
    /// at the end of a frame, also when the resize changed no pixel.
    resized: bool,
    /// SFTP, when the connection has it (`enable-sftp`).
    files: Option<Transfers>,
    /// The title the remote side set, if any (sent again to a client that
    /// attaches later).
    title: Option<String>,
    /// Where the text cursor is, as last told to the client.
    text_cursor: Option<TextCursor>,
}

impl Bridge {
    pub fn new(
        settings: Settings,
        renderer: Renderer,
        display: Display,
        writer: GuacWriter,
        ssh: mpsc::UnboundedSender<Outgoing>,
        files: Option<Transfers>,
    ) -> Self {
        let size = renderer.grid_size(display.width(), display.height());
        let mut bridge = Self {
            terminal: Terminal::new(size, settings.scrollback),
            settings,
            renderer,
            display,
            writer,
            ssh,
            mods: Modifiers::default(),
            mouse: MouseState::default(),
            clipboard: String::new(),
            dirty: true,
            dirty_since: Instant::now(),
            resized: false,
            files,
            title: None,
            text_cursor: None,
        };
        bridge.renderer.invalidate(size);
        bridge.set_pointer(PointerKind::Text);
        bridge
    }

    /// Current PTY size for a terminal size.
    pub fn pty_size(renderer: &Renderer, size: Size) -> PtySize {
        let m = renderer.metrics();
        PtySize {
            cols: size.cols as u32,
            rows: size.rows as u32,
            width: size.cols as u32 * m.width,
            height: size.rows as u32 * m.height,
        }
    }

    /// Runs until the shell exits or the client leaves.
    pub async fn run(
        mut self,
        mut channel: ChannelReadHalf,
        mut inputs: mpsc::Receiver<Input>,
        mut decoder: InputDecoder,
    ) -> anyhow::Result<()> {
        crate::resume::establish(&mut self.writer);
        let mut keepalive = tokio::time::interval(KEEPALIVE);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let deadline = self.frame_deadline();
            // Client input first so that it is never starved by a flood of
            // output; frames are rendered between events (see `settle`).
            tokio::select! {
                biased;
                ins = inputs.recv() => {
                    let Some(ins) = ins else {
                        debug!("client disconnected");
                        break;
                    };
                    let event = decoder.decode(&ins, self.writer.buffer());
                    match event {
                        Some(ClientEvent::Attached(attach)) => self.attached(&attach).await,
                        Some(event) => {
                            if !self.client_event(event) {
                                break;
                            }
                        }
                        None => {}
                    }
                }
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { data }) => self.output(&data),
                    Some(ChannelMsg::ExtendedData { data, .. }) => self.output(&data),
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        info!(exit_status, "remote command exited");
                    }
                    Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                        info!(signal = ?signal_name, "remote command killed");
                    }
                    Some(ChannelMsg::Failure) => {
                        let message = "The SSH server refused to start the session";
                        send_error(&mut self.writer, message, Status::UPSTREAM_ERROR).await;
                        break;
                    }
                    Some(ChannelMsg::Close) | None => {
                        debug!("SSH channel closed");
                        break;
                    }
                    _ => {}
                },
                reply = files::next_reply(&mut self.files) => {
                    reply.write(self.writer.buffer());
                }
                _ = sleep_until(deadline), if deadline.is_some() => {}
                _ = keepalive.tick() => {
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
                        match crate::resume::detach_current(&mut self.writer) {
                            crate::resume::Detach::Detached => self.detached(),
                            crate::resume::Detach::Expired => {
                                self.detached();
                                break;
                            }
                            crate::resume::Detach::NotResumable => break,
                        }
                    } else {
                        // A stalled client must not freeze the screen forever.
                        if self.dirty && self.display.unacked_frames() >= MAX_UNACKED_FRAMES {
                            self.render_frame();
                        }
                        self.writer.push("3.nop;");
                    }
                }
            }
            self.settle().await?;
        }
        // Show the final output (e.g. the shell's goodbye) before leaving.
        if self.dirty {
            self.render_frame();
        }
        self.writer.push("10.disconnect;");
        let _ = self.writer.flush().await;
        Ok(())
    }

    /// Handles terminal events, renders a frame when one is due and sends
    /// pending output to the client.
    async fn settle(&mut self) -> std::io::Result<()> {
        self.terminal_events();
        let now = Instant::now();
        if self.terminal.sync_deadline().is_some_and(|d| now >= d) {
            self.terminal.finish_sync();
            self.mark_dirty();
        }
        if self.frame_deadline().is_some_and(|d| now >= d) {
            self.render_frame();
        }
        if self.writer.pending() > 0 {
            self.writer.flush().await?;
        }
        Ok(())
    }

    /// When the next frame should be drawn, if one is needed and allowed.
    fn frame_deadline(&self) -> Option<Instant> {
        if !self.dirty {
            return None;
        }
        // Wait for the end of a synchronized update (DEC mode 2026).
        if let Some(sync) = self.terminal.sync_deadline() {
            return Some(sync);
        }
        // Wait for the client to catch up; its `sync` reply wakes us.
        if self.display.unacked_frames() >= MAX_UNACKED_FRAMES {
            return None;
        }
        // Shared pacing: at most ~30 fps while output keeps coming, slower when
        // the client lags; the first change after a pause goes out at once.
        Some(
            self.display
                .next_frame_at()
                .max(self.dirty_since + COALESCE),
        )
    }

    fn mark_dirty(&mut self) {
        if !self.dirty {
            self.dirty = true;
            self.dirty_since = Instant::now();
        }
    }

    fn render_frame(&mut self) {
        // Output may have moved or replaced the link under the pointer.
        self.update_link();
        let before = self.writer.pending();
        let (renderer, terminal, display, writer) = (
            &mut self.renderer,
            &self.terminal,
            &mut self.display,
            &mut self.writer,
        );
        // The client shows what a local IME composes at the text cursor.
        let text_cursor = renderer.text_cursor(terminal.term());
        if self.text_cursor != Some(text_cursor) {
            self.text_cursor = Some(text_cursor);
            *writer.buffer() += &text_cursor.instruction();
        }
        let (rows, stats) = tokio::task::block_in_place(|| {
            let rows = renderer.render(terminal.term(), display);
            (rows, display.flush(writer.buffer()))
        });
        let resized = std::mem::take(&mut self.resized);
        if self.writer.pending() > before || resized {
            self.display.sync(self.writer.buffer());
            debug!(
                rows,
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
                "frame sent"
            );
        }
        self.dirty = false;
    }

    fn output(&mut self, data: &[u8]) {
        self.terminal.feed(data);
        self.mark_dirty();
    }

    fn send(&self, bytes: Vec<u8>) {
        // A closed writer means the channel is going away; the read side
        // reports it.
        let _ = self.ssh.send(Outgoing::Data(bytes));
    }

    /// Acts on events raised by the terminal emulator.
    fn terminal_events(&mut self) {
        for event in self.terminal.take_events() {
            match event {
                Event::PtyWrite(text) => self.send(text.into_bytes()),
                Event::Title(title) => {
                    session::send_name(self.writer.buffer(), &title);
                    self.title = Some(title);
                }
                Event::ResetTitle => {
                    session::send_name(self.writer.buffer(), &self.settings.hostname);
                    self.title = None;
                }
                Event::ClipboardStore(_, text) if !self.settings.disable_copy => {
                    session::send_clipboard(self.writer.buffer(), &text);
                }
                Event::ColorRequest(index, format) => {
                    let color = match index {
                        0..=255 => Color::Indexed(index as u8),
                        257 => Color::Named(NamedColor::Background),
                        _ => Color::Named(NamedColor::Foreground),
                    };
                    let [r, g, b] = self
                        .renderer
                        .scheme()
                        .resolve(color, self.terminal.term().colors());
                    self.send(format(VteRgb { r, g, b }).into_bytes());
                }
                Event::TextAreaSizeRequest(format) => {
                    let size = self.terminal.size();
                    let m = self.renderer.metrics();
                    let window = WindowSize {
                        num_lines: size.rows as u16,
                        num_cols: size.cols as u16,
                        cell_width: m.width as u16,
                        cell_height: m.height as u16,
                    };
                    self.send(format(window).into_bytes());
                }
                _ => {}
            }
        }
    }

    /// Handles one client event; returns `false` to end the session.
    fn client_event(&mut self, event: ClientEvent) -> bool {
        match event {
            ClientEvent::Key { keysym, pressed } => self.key(keysym, pressed),
            ClientEvent::Mouse { x, y, mask } => self.pointer(x, y, mask),
            ClientEvent::Wheel { x, y, dy, .. } => self.pointer_wheel(x, y, dy),
            ClientEvent::Size { width, height } => self.resize(width, height),
            ClientEvent::Argv { name, value } if name == "font-size" => self.set_font_size(&value),
            ClientEvent::Clipboard(text) if !self.settings.disable_paste => self.clipboard = text,
            ClientEvent::Sync {
                timestamp,
                received,
            } => self.display.ack(timestamp, received),
            ClientEvent::File(event) => {
                if let Some(files) = &mut self.files {
                    files.event(event, self.writer.buffer());
                }
            }
            ClientEvent::Ack { stream, status, .. } => {
                if let Some(files) = &mut self.files {
                    files.ack(stream, status);
                }
            }
            ClientEvent::Refresh => {
                self.display.refresh(self.writer.buffer());
                self.mark_dirty();
            }
            ClientEvent::Disconnect => return false,
            ClientEvent::Detached => self.detached(),
            _ => {}
        }
        true
    }

    /// The client went away and the session is held for another
    /// ([`crate::resume`]): what it held down no longer is, and nothing
    /// more is encoded for it. The terminal goes on.
    fn detached(&mut self) {
        self.mods = Modifiers::default();
        self.mouse.mask = 0;
        self.mouse.selecting = false;
        self.mouse.wheel_pending = 0;
        self.display.detach();
        if let Some(files) = &mut self.files {
            files.detach();
        }
    }

    /// A client attached: it gets the title, the whole terminal and the
    /// pointer, and the terminal takes its size.
    async fn attached(&mut self, attach: &crate::resume::Attach) {
        if !crate::resume::take_over(&mut self.writer, attach).await {
            return;
        }
        let info = attach.info();
        let title = self.title.as_deref().unwrap_or(&self.settings.hostname);
        session::send_name(self.writer.buffer(), title);
        self.writer
            .buffer()
            .push_str(&molcajete_protocol::wheel::announce(true));
        session::attach_display(&mut self.display, info, self.writer.buffer());
        if let Some(files) = &mut self.files {
            files.attach(self.writer.buffer());
        }
        // The new client knows of no link under its pointer.
        self.mouse.link = None;
        self.mouse.cell = None;
        self.mouse.wheel_pending = 0;
        self.renderer.set_link(None);
        // Nor where the text cursor is.
        self.text_cursor = None;
        self.resize(info.width, info.height);
        self.resized = true;
        self.mark_dirty();
    }

    fn key(&mut self, keysym: u32, pressed: bool) {
        if self.mods.update(keysym, pressed) {
            // Shift lets the pointer bypass mouse reporting, links included.
            self.update_link();
            return;
        }
        if !pressed {
            return;
        }
        let mode = self.terminal.mode();
        let alt_screen = mode.contains(TermMode::ALT_SCREEN);
        // Local shortcuts: Shift+PgUp/PgDn scroll the history,
        // Ctrl+Shift+V pastes the clipboard (like guacd).
        if self.mods.shift && !self.mods.ctrl && !alt_screen && matches!(keysym, 0xFF55 | 0xFF56) {
            self.terminal.scroll_pages(keysym == 0xFF55);
            self.mark_dirty();
            return;
        }
        if self.mods.ctrl && self.mods.shift && matches!(keysym, 0x56 | 0x76) {
            self.paste();
            return;
        }
        if self.settings.read_only {
            return;
        }
        let options = KeyOptions {
            backspace: self.settings.backspace,
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            app_keypad: mode.contains(TermMode::APP_KEYPAD),
            linux: self.settings.linux_keys(),
        };
        if let Some(bytes) = keys::encode_key(keysym, self.mods, &options) {
            self.scroll_to_bottom();
            self.send(bytes);
        }
    }

    fn scroll_to_bottom(&mut self) {
        if self.terminal.display_offset() != 0 {
            self.terminal.scroll_to_bottom();
            self.mark_dirty();
        }
    }

    /// Sends the client clipboard to the remote side.
    fn paste(&mut self) {
        if self.settings.read_only || self.settings.disable_paste || self.clipboard.is_empty() {
            return;
        }
        let bracketed = self.terminal.mode().contains(TermMode::BRACKETED_PASTE);
        let data = paste_bytes(&self.clipboard, bracketed);
        self.scroll_to_bottom();
        self.send(data);
    }

    fn cell_at(&self, x: i32, y: i32) -> (usize, usize, Side) {
        let m = self.renderer.metrics();
        let size = self.terminal.size();
        let (x, y) = (x.max(0) as u32, y.max(0) as u32);
        let col = ((x / m.width) as usize).min(size.cols - 1);
        let row = ((y / m.height) as usize).min(size.rows - 1);
        let side = if x % m.width < m.width / 2 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    }

    fn pointer(&mut self, x: i32, y: i32, mask: u32) {
        let (col, row, side) = self.cell_at(x, y);
        let pressed = mask & !self.mouse.mask;
        let released = self.mouse.mask & !mask;
        self.mouse.mask = mask;
        let moved = self.mouse.cell.is_none_or(|(c, r, _)| (c, r) != (col, row));
        let side_changed = self.mouse.cell.is_none_or(|(_, _, s)| s != side);
        self.mouse.cell = Some((col, row, side));

        let mode = self.terminal.mode();
        let reporting = self.reporting();
        self.update_link();
        if reporting {
            self.report_mouse(pressed, released, moved, col, row, mode);
            return;
        }

        if pressed & mouse::WHEEL_UP != 0 {
            self.wheel(true);
        }
        if pressed & mouse::WHEEL_DOWN != 0 {
            self.wheel(false);
        }
        if pressed & mouse::LEFT != 0 {
            self.start_selection(col, row, side);
        } else if mask & mouse::LEFT != 0 && self.mouse.selecting && (moved || side_changed) {
            self.terminal.update_selection(col, row, side);
            self.mark_dirty();
        }
        if released & mouse::LEFT != 0 && self.mouse.selecting {
            self.finish_selection();
        }
        // Right or middle click pastes, like guacd.
        if released & (mouse::MIDDLE | mouse::RIGHT) != 0 {
            self.paste();
        }
    }

    fn report_mouse(
        &mut self,
        pressed: u32,
        released: u32,
        moved: bool,
        col: usize,
        row: usize,
        mode: TermMode,
    ) {
        let buttons = [
            mouse::LEFT,
            mouse::MIDDLE,
            mouse::RIGHT,
            mouse::WHEEL_UP,
            mouse::WHEEL_DOWN,
        ];
        let mut reports = Vec::new();
        for button in buttons {
            let Some(code) = mouse::button_code(button) else {
                continue;
            };
            if pressed & button != 0 {
                reports.push(MouseAction::Press(code));
            }
            if released & button != 0 {
                reports.push(MouseAction::Release(code));
            }
        }
        if reports.is_empty() && moved {
            let held = [mouse::LEFT, mouse::MIDDLE, mouse::RIGHT]
                .into_iter()
                .find(|b| self.mouse.mask & b != 0)
                .and_then(mouse::button_code);
            reports.push(MouseAction::Motion(held));
        }
        let bytes: Vec<u8> = reports
            .into_iter()
            .filter_map(|action| mouse::encode_report(action, col, row, self.mods, mode))
            .flatten()
            .collect();
        if !bytes.is_empty() {
            self.send(bytes);
        }
    }

    /// High-resolution vertical wheel event: scrolls by whole lines (40 units
    /// per line) or sends mouse-reporting wheel clicks (120 units per notch).
    fn pointer_wheel(&mut self, x: i32, y: i32, dy: i32) {
        if dy == 0 {
            return;
        }
        let (col, row, side) = self.cell_at(x, y);
        self.mouse.cell = Some((col, row, side));
        self.update_link();
        if self.reporting() {
            let clicks = take_wheel_steps(
                &mut self.mouse.wheel_pending,
                dy,
                molcajete_protocol::wheel::NOTCH,
            );
            if clicks != 0 {
                let code = if clicks < 0 { 64 } else { 65 };
                let mode = self.terminal.mode();
                let bytes: Vec<u8> = (0..clicks.unsigned_abs())
                    .filter_map(|_| {
                        mouse::encode_report(MouseAction::Press(code), col, row, self.mods, mode)
                    })
                    .flatten()
                    .collect();
                if !bytes.is_empty() {
                    self.send(bytes);
                }
            }
            return;
        }
        let step = molcajete_protocol::wheel::NOTCH / WHEEL_LINES;
        let lines = take_wheel_steps(&mut self.mouse.wheel_pending, dy, step);
        if lines != 0 {
            self.wheel_lines(lines);
        }
    }

    /// Wheel without mouse reporting: scroll the history, or send cursor
    /// keys to full-screen applications (alternate scroll mode, like
    /// xterm), so `less` and `man` scroll too.
    fn wheel(&mut self, up: bool) {
        self.wheel_lines(if up { -WHEEL_LINES } else { WHEEL_LINES });
    }

    /// Scrolls by `delta_lines` (negative = up, positive = down).
    fn wheel_lines(&mut self, delta_lines: i32) {
        let up = delta_lines < 0;
        let count = delta_lines.unsigned_abs() as usize;
        let mode = self.terminal.mode();
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            if self.settings.read_only {
                return;
            }
            let arrow = match (up, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.send(arrow.repeat(count));
        } else {
            self.terminal.scroll(-delta_lines);
            self.mark_dirty();
        }
    }

    fn start_selection(&mut self, col: usize, row: usize, side: Side) {
        let now = Instant::now();
        let repeated = self
            .mouse
            .last_click
            .is_some_and(|(t, c, r)| now.duration_since(t) <= MULTI_CLICK && (c, r) == (col, row));
        self.mouse.clicks = if repeated {
            self.mouse.clicks % 3 + 1
        } else {
            1
        };
        self.mouse.last_click = Some((now, col, row));
        let kind = match self.mouse.clicks {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.terminal.start_selection(kind, col, row, side);
        self.mouse.selecting = true;
        self.mark_dirty();
    }

    /// Copies the selection to the client clipboard when the button is
    /// released; a plain click clears it.
    fn finish_selection(&mut self) {
        self.mouse.selecting = false;
        match self.terminal.selection_text() {
            Some(text) => {
                if !self.settings.disable_copy {
                    session::send_clipboard(self.writer.buffer(), &text);
                }
            }
            None => {
                self.terminal.clear_selection();
                self.writer.push(&selection_cleared());
                self.mark_dirty();
            }
        }
    }

    /// Whether the application gets mouse events (Shift bypasses it).
    fn reporting(&self) -> bool {
        self.terminal.mode().intersects(TermMode::MOUSE_MODE)
            && !self.mods.shift
            && !self.settings.read_only
    }

    /// Finds the link under the pointer, tells the client when it changed,
    /// underlines it and picks the pointer image. Links are not offered
    /// while the application gets mouse events or a button is held.
    fn update_link(&mut self) {
        let reporting = self.reporting();
        let link = match self.mouse.cell {
            Some((col, row, _)) if !reporting && self.mouse.mask == 0 && !self.mouse.selecting => {
                self.terminal.link_at(col, row)
            }
            _ => None,
        };
        if link != self.mouse.link {
            self.writer.push(&link::instruction(link.as_ref()));
            self.renderer
                .set_link(link.as_ref().map(|link| (link.start, link.end)));
            self.mouse.link = link;
            self.mark_dirty();
        }
        self.set_pointer(if self.mouse.link.is_some() {
            PointerKind::Hand
        } else if reporting {
            PointerKind::Arrow
        } else {
            PointerKind::Text
        });
    }

    fn set_pointer(&mut self, kind: PointerKind) {
        if self.mouse.pointer == Some(kind) {
            return;
        }
        self.mouse.pointer = Some(kind);
        let p = match kind {
            PointerKind::Text => Pointer::ibeam(),
            PointerKind::Arrow => Pointer::arrow(),
            PointerKind::Hand => Pointer::hand(),
        }
        .for_dpi(self.renderer.dpi());
        self.display.set_cursor(
            p.hotspot_x,
            p.hotspot_y,
            p.width,
            p.height,
            &p.rgba,
            self.writer.buffer(),
        );
    }

    /// Changes the text size during the session (guacd's `font-size`, sent
    /// as `argv`): the display keeps its size and holds more or fewer
    /// cells.
    fn set_font_size(&mut self, value: &str) {
        let Some(size_pt) = settings::font_size(value) else {
            return;
        };
        if !self.renderer.set_font_size(size_pt) {
            return;
        }
        let size = self
            .renderer
            .grid_size(self.display.width(), self.display.height());
        if size != self.terminal.size() {
            self.terminal.resize(size);
        }
        // The cells have a new size in pixels even where their number stayed.
        let _ = self
            .ssh
            .send(Outgoing::Resize(Self::pty_size(&self.renderer, size)));
        self.renderer.invalidate(size);
        self.mark_dirty();
    }

    fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == (self.display.width(), self.display.height()) {
            return;
        }
        self.display.resize(width, height, self.writer.buffer());
        self.resized = true;
        let size = self.renderer.grid_size(width, height);
        if size != self.terminal.size() {
            self.terminal.resize(size);
            let _ = self
                .ssh
                .send(Outgoing::Resize(Self::pty_size(&self.renderer, size)));
        }
        self.renderer.invalidate(size);
        self.mark_dirty();
    }
}

/// Bytes sent for pasted text: bracketed (with ESC removed so the paste
/// cannot end the bracket early) or with newlines turned into carriage
/// returns, as typed.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let mut out = b"\x1b[200~".to_vec();
        out.extend(text.replace('\x1b', "").bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline.into()).await;
    }
}

fn take_wheel_steps(pending: &mut i32, delta: i32, step: i32) -> i32 {
    if delta == 0 {
        return 0;
    }
    if *pending != 0 && pending.signum() != delta.signum() {
        *pending = 0;
    }
    *pending += delta;
    let steps = *pending / step;
    *pending -= steps * step;
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_modes() {
        assert_eq!(paste_bytes("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(
            paste_bytes("ls\x1b[201~\n", true),
            b"\x1b[200~ls[201~\n\x1b[201~"
        );
    }

    #[test]
    fn wheel_steps_accumulate_and_reset_on_reversal() {
        let mut pending = 0;
        let line_step = molcajete_protocol::wheel::NOTCH / WHEEL_LINES;
        assert_eq!(line_step, 40);
        assert_eq!(take_wheel_steps(&mut pending, 20, line_step), 0);
        assert_eq!(take_wheel_steps(&mut pending, 20, line_step), 1);
        assert_eq!(take_wheel_steps(&mut pending, 120, line_step), 3);
        // Reversing direction clears the previous remainder.
        assert_eq!(take_wheel_steps(&mut pending, 30, line_step), 0);
        assert_eq!(take_wheel_steps(&mut pending, -30, line_step), 0);
        assert_eq!(take_wheel_steps(&mut pending, -10, line_step), -1);
        // Mouse-reporting mode accumulates full 120-unit notches.
        let mut reporting = 0;
        let notch = molcajete_protocol::wheel::NOTCH;
        assert_eq!(take_wheel_steps(&mut reporting, 60, notch), 0);
        assert_eq!(take_wheel_steps(&mut reporting, 60, notch), 1);
        assert_eq!(take_wheel_steps(&mut reporting, -240, notch), -2);
        assert_eq!(take_wheel_steps(&mut reporting, 0, notch), 0);
    }
}
