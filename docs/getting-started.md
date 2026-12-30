# Getting Started

This guide covers running molcajete locally from source against Docker test targets and using a remote desktop or terminal session in the browser.

> [!TIP]
> If you only want to run molcajete without compiling from source, see [Deployment](deployment.md) for prebuilt multi-arch Docker images (`ghcr.io/molcajete-dev/molcajete-gateway`, `ghcr.io/molcajete-dev/molcajeted`) and native binaries for macOS, Windows, and Linux.

## Local quick start

### Prerequisites

- **Rust `1.94` or later** (edition 2024) with the `wasm32-unknown-unknown` target
- **`wasm-bindgen-cli` `0.2.130`** (must match `wasm-bindgen = "=0.2.130"` in `Cargo.lock`)
- **`bun`** (for building `web/`, tested with `1.4.0`)
- **Docker** with Compose (for test targets)
- **Optional**: `wasm-opt` (`binaryen`) for smaller `.wasm` bundles, `ffmpeg` on `PATH` for `molcajeted` video mode, and a C compiler (`ring` / `libzstd-sys`)

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

### Start test targets and the gateway

`docker/compose.yml` starts stock `guacd` (`guacamole/guacd:1.6.0`), an X11 desktop over VNC (`secret`), an OpenSSH server with tmux (`guac` / `guac`) and one without (`ssh-plain`, `127.0.0.1:2223`), and an xrdp desktop (`ubuntu` / `ubuntu`, published on `127.0.0.1:3390` to avoid colliding with Windows RDP on `3389`):

```sh
docker compose -f docker/compose.yml up -d --build

# Build the wasm client and React UI into web/dist
scripts/build-web.sh

cp gateway.example.toml gateway.toml
cargo run -p molcajete-gateway -- --config gateway.toml
```

Open `http://127.0.0.1:8080` and sign in as `admin` / `change-me`.

- By default the gateway stores users, groups, and connections in SQLite at `./molcajete.db`.
- `[[users]]` and `[[connections]]` in `gateway.toml` are imported once when that username or connection id does not exist yet; subsequent edits happen in the web UI.
- The web UI follows your browser language (English or Korean) and can be switched at any time on the sign-in page or from the sidebar **Account** menu.

### Run `molcajeted` alongside stock `guacd`

To route the `*-rs` connections from `gateway.example.toml` (`vnc-rs`, `ssh-rs`, `rdp-rs`) through molcajete's own Rust daemon instead of stock `guacd`, start `molcajeted` on port `4823`:

```sh
cargo run -p molcajete-daemon -- -l 4823
```

Any connection can also be switched between daemons in the web UI under *Advanced → guacd host / port* (see [Administration](administration.md#connections)).

## Optional local test environments

The repository includes pre-wired Docker Compose stacks for testing jump hosts, OpenID Connect, and LDAP/Active Directory:

| Stack | Command | Endpoints & credentials | Gateway config |
| --- | --- | --- | --- |
| **SSH jump hosts** | `docker compose -f docker/jump/compose.yml up -d --build` | `bastion1` on `127.0.0.1:2231`, internal `bastion2`, internal `vnc:5900`, `ssh:2222`, `rdp:3389`; bastion user `jump` / `jump` | Configure `jump-hosts = "jump@127.0.0.1:2231, jump@bastion2"` on `*-rs` connections |
| **Keycloak (OIDC)** | `docker compose -f docker/keycloak/compose.yml up -d` | Keycloak `http://localhost:18180` (`admin` / `admin`); realm `molcajete`; users `alice` / `alice-password` (`molcajete-admins`), `bob` / `bob-password` (`staff`) | `cargo run -p molcajete-gateway -- --config docker/keycloak/gateway.keycloak.toml` (`http://localhost:18083`, local `admin` / `admin-password`) |
| **OpenLDAP & Samba AD** | `docker compose -f docker/ldap/compose.yml up -d --build` | OpenLDAP on `127.0.0.1:13389` (StartTLS) / `13636` (LDAPS); Samba AD on `127.0.0.1:23389` / `23636` (LDAPS); users `alice` / `alice-password`, `bob` / `bob-password`, disabled `dave` / `dave-password` (AD), `carol (ops)` / `carol-password` (OpenLDAP) | `docker/ldap/gateway.openldap.toml` or `docker/ldap/gateway.ad.toml` (`http://localhost:18084`, local `admin` / `admin-password`) |

## In a session

### Session menu and controls

Press **Ctrl+Alt+Shift** (or tap the menu button) to open the session menu:

- **Files**: opens the file transfer panel for SSH (SFTP) and RDP (shared drive) connections when file transfer is enabled. Dragging files directly onto the session also uploads them.
- **Clipboard**: syncs clipboard text automatically when copying or pasting is allowed, with a per-connection **Sync clipboard automatically** switch and a manual **Clipboard** text field as a fallback.
  - On browsers that support the `clipboard-read` permission (such as Chrome and Edge over HTTPS or `localhost`), granting access once sends local clipboard changes to the remote session automatically on focus and interaction.
  - Text copied on the remote side is written to the local clipboard automatically (or offered via a **Copy** toast when the browser blocks background writes).
  - On browsers without background clipboard read access or over plain HTTP, use the **Clipboard** text field in the session menu.
- **Display** (VNC / RDP):
  - **Remote scale** (RDP): Automatic (matches browser `devicePixelRatio` × 96 DPI) or a fixed scale from 100% to 300%, remembered per connection in `localStorage`.
  - **Resize to window** (RDP): keeps the remote desktop sized to the browser viewport via Display Control. A page in the background leaves the size alone and catches up when it is visible again. Disabled when the server does not support Display Control.
  - **Fit**: *Fit to window* scales the remote screen down to fit without enlarging; *Native (1:1)* displays one remote pixel per device pixel.
  - **Stream the whole screen as video**: shown when video mode is available (VNC/RDP with `molcajeted` and a supported browser video codec, unless `force-lossless` is set). Switches the session between busy-area detection (`auto`) and full-screen video (`full-screen`) for games, CAD, or 3D viewports.
  - **Show key bar**: toggles the bottom modifier/navigation key bar for the current desktop session.
  - **Capture keyboard (full screen)**: shown on desktop Chromium browsers that support the Keyboard Lock API (for non-read-only sessions). Enters full screen and forwards browser-reserved shortcuts such as `Cmd+W`, `Cmd+T`, `Cmd+N`, and `Cmd+Q` (`Ctrl+W`, etc. elsewhere) to the remote session. Hold **Esc** or turn the switch off in the session menu to exit; OS-level shortcuts such as `Cmd+Tab` and `Cmd+Space` may still be handled by macOS.
  - **Compose Korean on the remote computer**: switches IME handling so physical keys go straight to the remote host's own IME (remembered per connection).
- **Terminal** (SSH / Telnet / Kubernetes):
  - **Text size**: adjusts terminal font size (6–18 pt) immediately over `argv` and remembers it per connection.
  - **Show terminal keys**: toggles the bottom terminal key bar.
- **Show performance stats**: overlays live client metrics (mode `worker` or `main`, display resolution, active video codec such as `egfx-h264`, `av1`, `h265`, or `h264`, received image formats, FPS, paints/s, lag, present latency, round-trip time, and queued ops).
- **Recording**: starts or stops an on-demand recording when enabled for the connection (or shows that the session is always recorded).
- **Sharing**: creates, copies, or revokes *Can watch* / *Can watch and control* links (`#/join/<token>`) and lists connected viewers.
- **Ctrl+Alt+Del** and **Disconnect**: sends Ctrl+Alt+Del (when not read-only) or terminates the session immediately.

### File transfer and large downloads

- Drag files anywhere onto an active SSH or RDP session to upload into your home directory (SSH, when under the SFTP root) or the top of the shared drive (RDP).
- In **Chrome and Edge**, downloads stream straight to disk via the File System Access API (`showSaveFilePicker`) with bounded memory.
- In **Firefox and Safari**, downloads are buffered in memory as `Blob` chunks until completion; the panel warns before downloading files larger than **1 GiB**.

### Terminals, touch devices, and key bars

- **Copy & paste**: selecting text in an SSH terminal sends it to the clipboard; `Cmd+C` (macOS) or `Ctrl+Shift+C` (elsewhere) re-copies the active selection (`Ctrl+C` remains interrupt). `Cmd+V` / `Ctrl+Shift+V` paste without triggering browser permission prompts.
- **Clickable links**: `Cmd+click` (macOS) or `Ctrl+click` (elsewhere) opens underlined URLs (`http://`, `https://`, `mailto:`) in a new tab without sending the click to the remote shell.
- **Touch gestures (desktops)**: on touch devices, RDP and VNC sessions default to **Trackpad** mode—drag with one finger to move the pointer, tap to left-click, tap with two fingers to right-click, tap with three fingers to middle-click, touch and hold (500 ms) then drag to drag items or select text, and drag with two fingers to scroll (including horizontal and smooth scrolling when connected to `molcajeted`, and likewise for trackpads such as the iPad Magic Keyboard). A keyboard button attached to the floating menu button toggles the on-screen keyboard, scaling the desktop locally above the keyboard without changing the remote resolution, and you can switch between **Trackpad** and **Direct touch** in the session menu (*Display & input* → *Touch mode*).
- **Touch gestures (terminals)**: drag to scroll, touch and hold (500 ms) to select text, tap to focus and open the on-screen keyboard, and pinch with two fingers to change text size.
- **Key bars**:
  - **Terminal key bar** (shown automatically on touch devices): `Esc`, `Tab`, `Ctrl`, arrows (auto-repeat on hold), `Alt`, paste, `|` `/` `-` `~`, `Home`, `End`, `PgUp`, `PgDn`, keyboard toggle, and session menu button.
  - **Desktop key bar** (configured per connection with *Show key bar by default* or toggled in the menu): `Cmd`, `Ctrl`, `Alt`, `Shift`, `Esc`, `Tab`, arrows, `Home`, `End`, `PgUp`, `PgDn`, `Del`, keyboard toggle, and session menu button.
  - **Function keys**: both bars have a second row with `F1` to `F12`, for tablet keyboards without them. Scroll the bar up or down, with a finger or a trackpad, or tap **Fn** to switch rows. A modifier held on the first row applies to them, so `Alt` and then `F4` sends `Alt+F4`.
  - Tapping a modifier (`Ctrl`, `Alt`, `Shift`, `Cmd`) once holds it for the next key press (`once`); tapping again locks it (`locked`); tapping a third time releases it (`off`).
- **Standalone web app (iPadOS / mobile)**: adding molcajete to the Home Screen launches it in `standalone` display mode, where the pages and remote sessions fill the screen below the status bar without the system blur over their top, and without Safari's tab bar so shortcuts like `Cmd+T` and `Cmd+N` reach the remote session.
- **Keyboard capture full screen (desktop Chromium)**: turning on **Capture keyboard (full screen)** in the session menu enters JavaScript full screen (`requestFullscreen()`) and locks keyboard shortcuts so `Cmd+W`, `Cmd+T`, `Cmd+N`, `Cmd+Q` (`Ctrl+W`, etc. elsewhere) reach the remote desktop or terminal. Browser-initiated full screen (F11 or the green window button) does not activate the lock. Hold **Esc** to exit full screen and release the lock; OS-level shortcuts such as `Cmd+Tab` and `Cmd+Space` may still be taken by macOS. Outside capture mode, closing or reloading the tab while connected prompts for confirmation before leaving the session.

### tmux sessions and Claude Code agent teams

An SSH connection with *Open in tmux session* (`tmux-session`) set opens in that tmux session instead of the login shell. Opening the connection again attaches to the same session, with everything that was running in it.

- **Prerequisite**: tmux on the remote host (3.2 or later for true colour). Without it the terminal prints `molcajete: tmux was not found on this host; starting a shell instead` and continues in the login shell.
- **Mouse and clipboard**: molcajete does not change tmux's options. Add these to `~/.tmux.conf` on the remote host so that a click selects a pane, the wheel scrolls the pane under the pointer, borders can be dragged, and text copied in tmux or by an application inside it reaches the local clipboard:
  ```
  set -g mouse on
  set -g set-clipboard on
  ```
  Hold `Shift` while dragging to select text with molcajete instead of tmux.
- **Scrollback**: tmux draws on the alternate screen, so `Shift+PgUp` / `Shift+PgDn` have no history to show. Scroll with the wheel (`mouse on`) or tmux's copy mode (`Ctrl+B` `[`).
- **Claude Code agent teams**: Claude Code shows each teammate in its own pane only [inside tmux](https://code.claude.com/docs/en/agent-teams#choose-a-display-mode). Set `tmux-session` on the connection, set `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1` on the remote host, and start `claude` in the terminal (with `--teammate-mode tmux` when the panes do not open). The teammates' panes open in the same terminal, and are still there when the connection is opened again.

### Audio autoplay

Browsers block audio playback until a user gesture activates the `AudioContext`. When molcajete opens a session from a bookmark or reload and audio arrives before a gesture, a non-blocking banner (*Click or press a key to turn on sound*) appears until you click, tap, or press any key.

### Reloading and resuming sessions

With `molcajeted`, closing the tab, reloading the page, experiencing a brief network drop, or restarting the gateway does not immediately kill the remote session:

- `molcajeted` holds the detached session for a grace period (default **120 s** for RDP/VNC, **300 s** for SSH) while asking the remote RDP/VNC server to pause screen updates.
- The browser automatically reconnects with backoff showing *Reconnecting…* over the last frame. Re-opening the same connection in the same browser before the grace period expires reattaches to the running desktop or shell.
- Clicking **Disconnect** in the session menu ends the session immediately.

### Session URL diagnostic parameters

Append query parameters to a session URL (such as `/#/connect/rdp-rs?main&png`) in one browser tab to isolate client behavior or compare paths:

| Parameter | Effect |
| --- | --- |
| `?main` | Run `molcajete-client` on the main thread instead of a Web Worker. |
| `?text` | Force the `guacamole` text WebSocket subprotocol (base64 blobs) instead of `molcajete-binary-v1`. |
| `?png` | Do not advertise `image/x-molcajete-zstd-v1`; receive lossless updates as PNG. |
| `?direct` | Bypass the 2D `OffscreenCanvas` staging step when uploading browser-decoded images to WebGL2. |
| `?staged` | Force 2D `OffscreenCanvas` staging for all browser-decoded images and video frames. |
