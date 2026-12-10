//! Tests against the OpenSSH servers of `docker/compose.yml`: `ssh`, which
//! has tmux (127.0.0.1:2222), and `ssh-plain`, which has not
//! (127.0.0.1:2223). Both take guac / guac.
//!
//!   cargo test -p molcajete-daemon ssh::live -- --ignored

use std::time::Duration;

use alacritty_terminal::event::Event;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, Rgb};
use russh::client::Msg;
use russh::{Channel, ChannelMsg};

use super::client::{self, Credentials, PtySize, SshHandle};
use super::keys::Modifiers;
use super::mouse::{self, MouseAction};
use super::settings::Settings;
use super::terminal::{Size, Terminal};
use crate::handshake::{ClientInfo, Params};
use crate::jump::Chain;

const SIZE: Size = Size {
    cols: 100,
    rows: 30,
};
const TIMEOUT: Duration = Duration::from_secs(15);
const BORDER: char = '│';

/// A session as `connect_and_run` opens it, with the terminal emulator but
/// without a display.
struct Session {
    terminal: Terminal,
    channel: Channel<Msg>,
    /// Clipboard contents the remote side set (OSC 52).
    clipboard: Vec<String>,
    _handle: SshHandle,
}

impl Session {
    async fn open(port: u16, tmux_session: &str) -> Self {
        let params: Params = [
            ("hostname", "127.0.0.1".to_owned()),
            ("port", port.to_string()),
            ("username", "guac".to_owned()),
            ("password", "guac".to_owned()),
            ("tmux-session", tmux_session.to_owned()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect::<std::collections::HashMap<_, _>>()
        .into();
        let settings = Settings::from_params(&params, &ClientInfo::default());
        let mut handle = client::connect(&settings, &Chain::default())
            .await
            .expect("is the server of docker/compose.yml running?");
        let credentials = Credentials {
            username: "guac",
            password: Some("guac"),
            private_key: None,
            passphrase: None,
        };
        client::authenticate(&mut handle, &credentials)
            .await
            .unwrap();
        let command = settings.startup().unwrap();
        let size = PtySize {
            cols: SIZE.cols as u32,
            rows: SIZE.rows as u32,
            width: 0,
            height: 0,
        };
        let channel = client::open_session(&handle, &settings, command.as_deref(), size)
            .await
            .unwrap();
        Self {
            terminal: Terminal::new(SIZE, 100),
            channel,
            clipboard: Vec::new(),
            _handle: handle,
        }
    }

    async fn send(&self, text: &str) {
        self.channel.data(text.as_bytes()).await.unwrap();
    }

    /// Reports a button as the session does for a pointer at this cell.
    async fn mouse(&self, button: u32, pressed: bool, col: usize, row: usize) {
        let code = mouse::button_code(button).unwrap();
        let action = if pressed {
            MouseAction::Press(code)
        } else {
            MouseAction::Release(code)
        };
        let mode = self.terminal.mode();
        let report = mouse::encode_report(action, col, row, Modifiers::default(), mode);
        self.channel
            .data(&report.expect("the mouse is reported")[..])
            .await
            .unwrap();
    }

    async fn click(&self, col: usize, row: usize) {
        self.mouse(mouse::LEFT, true, col, row).await;
        self.mouse(mouse::LEFT, false, col, row).await;
    }

    /// Feeds the terminal with one message from the server. `false` when
    /// the channel closed.
    async fn step(&mut self) -> bool {
        match self.channel.wait().await {
            Some(ChannelMsg::Data { data }) => self.terminal.feed(&data),
            Some(ChannelMsg::ExtendedData { data, .. }) => self.terminal.feed(&data),
            Some(ChannelMsg::Failure) => panic!("the server refused the exec request"),
            Some(ChannelMsg::Close) | None => return false,
            Some(_) => {}
        }
        for event in self.terminal.take_events() {
            match event {
                Event::PtyWrite(reply) => self.send(&reply).await,
                Event::ClipboardStore(_, text) => self.clipboard.push(text),
                _ => {}
            }
        }
        true
    }

    /// Reads output until `done` holds.
    async fn wait_for(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let reading = async {
            while !done(self) {
                assert!(self.step().await, "the channel closed before {what}");
            }
        };
        if tokio::time::timeout(TIMEOUT, reading).await.is_err() {
            panic!(
                "timed out waiting for {what}; the screen:\n{}",
                self.screen()
            );
        }
    }

    async fn wait_for_close(&mut self) {
        let closing = async { while self.step().await {} };
        if tokio::time::timeout(TIMEOUT, closing).await.is_err() {
            panic!("the channel stayed open; the screen:\n{}", self.screen());
        }
    }

    fn screen(&self) -> String {
        (0..SIZE.rows)
            .map(|row| self.terminal.row_text(row) + "\n")
            .collect()
    }

    fn cell(&self, col: usize, row: usize) -> (char, Color) {
        let cell = &self.terminal.term().grid()[Line(row as i32)][Column(col)];
        (cell.c, cell.fg)
    }

    /// The column of the border between two panes side by side: the one
    /// that holds a vertical line in every row above the status line.
    fn border(&self) -> Option<usize> {
        (0..SIZE.cols).find(|&col| (0..SIZE.rows - 1).all(|row| self.cell(col, row).0 == BORDER))
    }

    /// Whether a row has `text` in the columns `from..to`.
    fn shows(&self, text: &str, from: usize, to: usize) -> bool {
        (0..SIZE.rows).any(|row| {
            let cells: String = (from..to).map(|col| self.cell(col, row).0).collect();
            cells.contains(text)
        })
    }
}

#[tokio::test]
#[ignore = "needs the `ssh` server from docker/compose.yml on 127.0.0.1:2222 (guac / guac)"]
async fn tmux_session_splits_and_is_attached_again() {
    // Short enough for the status line to show it whole.
    let name = format!("t{}", std::process::id() % 100_000);
    let mut first = Session::open(2222, &name).await;
    let status = format!("[{name}]");
    first
        .wait_for("tmux's status line", |s| {
            s.terminal.row_text(SIZE.rows - 1).contains(&status)
        })
        .await;

    // The arithmetic keeps the typed command from matching its output.
    first.send("echo left-$((40+2))\r").await;
    first
        .wait_for("the first pane's output", |s| {
            s.shows("left-42", 0, SIZE.cols)
        })
        .await;
    first.send("\x02%").await;
    first
        .wait_for("the border between the panes", |s| s.border().is_some())
        .await;
    let border = first.border().unwrap();
    assert!((SIZE.cols / 2 - 2..=SIZE.cols / 2 + 2).contains(&border));

    first.send("echo right-$((40+3))\r").await;
    first
        .wait_for("the second pane's output", |s| {
            s.shows("right-43", border + 1, SIZE.cols)
        })
        .await;
    assert!(first.shows("left-42", 0, border));
    assert!(!first.shows("right-43", 0, border));
    assert_eq!(first.border(), Some(border));

    // True colour reaches the terminal as it is, not as the nearest of
    // 256 colours.
    first
        .send("printf '\\033[38;2;1;2;3mrgb-%s\\033[m\\n' ok\r")
        .await;
    first
        .wait_for("true colour text", |s| {
            s.shows("rgb-ok", border + 1, SIZE.cols)
        })
        .await;
    let row = (0..SIZE.rows)
        .find(|&row| first.terminal.row_text(row).ends_with("rgb-ok"))
        .unwrap();
    let col = first.terminal.row_text(row).chars().count() - "rgb-ok".chars().count();
    assert_eq!(
        first.cell(col, row),
        ('r', Color::Spec(Rgb { r: 1, g: 2, b: 3 }))
    );

    // With `set-clipboard on`, what an application copies goes through.
    first
        .send("tmux set -s set-clipboard on; printf '\\033]52;c;aGVsbG8=\\a'\r")
        .await;
    first
        .wait_for("the clipboard", |s| !s.clipboard.is_empty())
        .await;
    assert_eq!(first.clipboard, ["hello"]);

    // With `mouse on`, tmux asks for the mouse reports the terminal
    // sends: a click selects the pane under it, and the wheel scrolls
    // that pane (copy mode, which shows its position in the corner).
    first.send("tmux set -g mouse on\r").await;
    first
        .wait_for("mouse reporting", |s| {
            let mode = s.terminal.mode();
            mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE)
        })
        .await;
    first.click(2, 5).await;
    first.send("echo click-$((1+1))\r").await;
    first
        .wait_for("the clicked pane's output", |s| {
            s.shows("click-2", 0, border)
        })
        .await;
    first.mouse(mouse::WHEEL_UP, true, border + 3, 5).await;
    first
        .wait_for("copy mode in the scrolled pane", |s| {
            s.shows("[0/", border + 1, SIZE.cols)
        })
        .await;
    assert!(!first.shows("[0/", 0, border));
    // The wheel did not select the pane; keys go to it after a click.
    first.click(border + 3, 5).await;
    first.send("q").await;
    first
        .wait_for("the end of copy mode", |s| {
            !s.shows("[0/", border + 1, SIZE.cols)
        })
        .await;

    // Opening the connection again shows the same session.
    let mut second = Session::open(2222, &name).await;
    second
        .wait_for("both panes in the second connection", |s| {
            s.border() == Some(border)
                && s.shows("left-42", 0, border)
                && s.shows("right-43", border + 1, SIZE.cols)
        })
        .await;

    second.send(&format!("tmux kill-session -t {name}\r")).await;
    second.wait_for_close().await;
    first.wait_for_close().await;
}

#[tokio::test]
#[ignore = "needs the `ssh-plain` server from docker/compose.yml on 127.0.0.1:2223 (guac / guac)"]
async fn tmux_session_without_tmux_starts_a_shell() {
    let mut session = Session::open(2223, "main").await;
    session
        .wait_for("the notice", |s| {
            s.shows("molcajete: tmux was not found on this host", 0, SIZE.cols)
        })
        .await;
    session.send("echo shell-$((1+1)); exit\r").await;
    session
        .wait_for("the shell's output", |s| s.shows("shell-2", 0, SIZE.cols))
        .await;
    session.wait_for_close().await;
}
