<p align="center">
  <img src="docs/logo/molcajete-mark.svg" alt="molcajete logo" width="150">
</p>

<h1 align="center">molcajete</h1>

<p align="center">
  Clientless remote desktop gateway in Rust (Apache Guacamole rewrite) with a GPU-accelerated WebGL2/WebAssembly browser client.
</p>

<p align="center">
  <a href="https://molcajete.pages.dev">Website &amp; Demos</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="https://github.com/molcajete-dev/molcajete/releases">Releases</a> ·
  <a href="docs/plugins.md">Plugins</a>
</p>

**molcajete** (the stone mortar guacamole is made in) is a Rust implementation of [Apache Guacamole](https://guacamole.apache.org/), the clientless remote desktop gateway, paired with a **GPU-accelerated browser client** written in Rust and compiled to WebAssembly.

| Component | Replaces | What it does |
| --- | --- | --- |
| `molcajete-protocol` | protocol code in `libguac` / `guacamole-common` / `guacamole-common-js` | Streaming parser, encoder, typed instructions, binary records, video framing, `zimage`, EGFX stream framing |
| `molcajete-client` (wasm) | `guacamole-common-js` (`Client`, `Display`, `Keyboard`, `Mouse`, …) | Dedicated Web Worker + `OffscreenCanvas` WebGL2 renderer, WebCodecs video & EGFX H.264 passthrough, input/IME, audio, recording playback |
| `molcajete-gateway` | Guacamole web application (`guacamole`, JDBC auth, tunnel, recording) | WebSocket tunnel, React/Astryx UI, PostgreSQL/MySQL/SQLite, OIDC, LDAP/AD, proxy auth, TOTP & passkeys, DB-backed throttling, recordings, history, audit log, API tokens, tickets, external protocol plugins |
| `molcajete-daemon` (`molcajeted`) | `guacd` + `libguac` + protocol plugins | VNC, SSH (with SFTP & CJK terminal), RDP (EGFX passthrough, audio, mic & camera redirection, shared drive, `rdp-relay`), jump hosts, session resume, video mode (AV1/H.265/H.264) |

Every boundary speaks the Guacamole protocol, so components mix freely with an existing deployment: `molcajete-gateway` can route some connections to stock `guacd` (for Telnet or Kubernetes, for example) and others to `molcajeted`.

## Demo

https://github.com/user-attachments/assets/87eb641b-aef1-48a2-82fa-17a094da91fd

*Recorded live session: RDP desktop running `glxgears`, WebGL2 worker stats overlay, H.264 video mode, and browser reload-and-resume. Watch the SSH terminal, [molcajete-sunshine](https://github.com/molcajete-dev/molcajete-sunshine), [molcajete-voxl](https://github.com/molcajete-dev/molcajete-voxl), and recording player demos on [molcajete.pages.dev](https://molcajete.pages.dev).*

| Connection list (`molcajeted` + stock `guacd`) | RDP session in WebGL2 worker (`H.264` video mode) |
| :---: | :---: |
| ![Connection list routing to molcajeted and stock guacd side by side](https://molcajete.pages.dev/media/connections.png) | ![RDP session running in WebGL2 worker thread with H.264 video mode](https://molcajete.pages.dev/media/stats.png) |

## Why molcajete?

| Area | Apache Guacamole | molcajete |
| --- | --- | --- |
| Browser renderer | Main-thread JS, 2D `<canvas>` per layer + CSS compositing | Dedicated Web Worker + `OffscreenCanvas` WebGL2 + WebCodecs (3–6× less main-thread CPU) |
| Server stack | Java/Tomcat web app + C `guacd` (fork per connection) | Rust `molcajete-gateway` + `tokio` `molcajeted` (interoperates with stock `guacd`) |
| Video & RDP | PNG / JPEG / WebP image tiles | HW AV1 / H.265 / H.264 (`VideoToolbox`, NVENC, QSV, VA-API, AMF) + zero-reencode MS-RDPEGFX H.264 passthrough |
| Reload resilience | Reloading the tab drops the session | Stateless HMAC resume token + daemon grace period (120 s RDP/VNC, 300 s SSH) |
| Protocol extensibility | In-process C protocol plugins | Guacamole protocol + isolated out-of-process `apiVersion: 1` plugins ([`molcajete-sunshine`](https://github.com/molcajete-dev/molcajete-sunshine), [`molcajete-voxl`](https://github.com/molcajete-dev/molcajete-voxl)) |

The reference client draws each layer on a 2D `<canvas>` on the page's main thread, composites with CSS, and reads pixels back with `getImageData` for raster operations. `molcajete-client` runs the WebSocket tunnel, parser, image/video decoding, and WebGL2 renderer **inside a dedicated Web Worker** backed by an `OffscreenCanvas`:

- **3–6× less main-thread CPU time** when replaying identical recorded updates (`tests/browser/replay-bench.mjs`), keeping the UI responsive regardless of screen churn;
- **Atomic frame execution**: instructions parse in WebAssembly and execute together per `sync`;
- **Zero-readback GPU rendering**: `ImageDecoder` uploads via GPU-to-GPU 2D staging (and synchronous `zstd` images decode directly in wasm), while `copy`, `cfill`, Porter–Duff channel masks, `transfer` ROPs, clipping, and paths run in WebGL2 shaders;
- **WebGL context recovery**: if the browser reclaims the GPU context, `molcajete-client` restores it and asks `molcajeted` (`refresh`) for a full frame without dropping the session;
- **Hardware-accelerated video**: `molcajeted` streams busy areas (or full-screen mode) as AV1, H.265, or H.264 decoded by WebCodecs `VideoDecoder`, and can pass MS-RDPEGFX H.264 (`AVC420` / `AVC444`) straight through to WebGL2 shaders.

## Features

- **Remote desktops and terminals**: VNC, RDP, and SSH via `molcajeted` or stock `guacd` (plus Telnet and Kubernetes via stock `guacd`). RDP supports dynamic window resizing, HiDPI display scaling, and opt-in browser microphone (`MS-RDPEAI`) and camera (`MS-RDPECAM`) redirection (camera redirection also works in IronRDP's web client); SSH bundles DejaVu Sans Mono, NanumGothicCoding for Korean/CJK text and Noto Emoji for monochrome emoji, with clickable links, an option to open in a named tmux session (split panes that are still there on the next connect), touch scrolling/selection/pinch-to-zoom, and mobile/desktop key bars with standalone PWA support on iPadOS and keyboard-capture full screen on desktop Chromium.
- **Sessions that survive a reload**: `molcajeted` holds dropped tunnels for a configurable grace period (default 120 s RDP/VNC, 300 s SSH) while pausing remote display updates, letting the same browser seamlessly reattach after reloads or short outages.
- **IronRDP's web client for RDP**: connections can open with [IronRDP](https://github.com/Devolutions/IronRDP)'s browser client (`rdp-relay`) using one-time credentials while keeping stored server passwords on `molcajeted`.
- **File transfer**: SFTP in SSH and a shared drive (`\\tsclient\<name>`) in RDP with drag-and-drop uploads, streaming disk downloads in Chrome/Edge, direction blocks, and `max-file-size` limits.
- **Video mode & EGFX passthrough**: hardware (`VideoToolbox`, NVENC, QSV, VA-API, AMF) or software (`libsvtav1`, `libx265`, `libx264`) video encoding for busy areas or full-screen mode, plus zero-reencode MS-RDPEGFX H.264 passthrough for compatible browsers.
- **Leaner transport**: `molcajete-binary-v1` carries image/video/audio payloads as raw bytes (~25% smaller on the wire) and `image/x-molcajete-zstd-v1` replaces lossless PNGs in wasm, falling back automatically to stock Guacamole text/PNG when needed.
- **Users, roles, groups, and folders**: `user`, `connection_manager`, and `admin` roles, hierarchical folder grants, and write-only AES-256-GCM encrypted credentials (`password`, `private-key`, `passphrase`, etc.).
- **Localized web UI**: English and Korean translations across pages, forms, and session controls (including Astryx components), with automatic browser language detection and live switching.
- **Enterprise authentication**: OpenID Connect (Keycloak, Authentik, Entra ID) with PKCE and role/group sync; Active Directory and OpenLDAP with nested groups; authenticating reverse proxies (trusted headers or signed JWTs such as Cloudflare Access and Pomerium); per-user or group-enforced TOTP and WebAuthn passkeys/security keys (including passwordless sign-in); and single-node or shared-database failed sign-in throttling.
- **Recordings, sharing, history, and audit**: automatic and on-demand session recordings (`guacenc`-compatible or compact molcajete format) with seekable browser playback; watch-only or interactive share links and admin shadowing; live session monitoring and policy enforcement; connection history and full field-diff audit log (secrets `[redacted]`) with CSV export and SIEM logging.
- **Observability**: JSON logs, Prometheus metrics across daemon, gateway, and browser client reports, continuous `pprof`/Pyroscope CPU profiling, Grafana Alloy config, and a Grafana dashboard.
- **External protocol plugins**: out-of-process `apiVersion: 1` HTTP/WebSocket/WebRTC plugins integrate additional streaming protocols without linking or bundling their code into `molcajete`, while inheriting gateway authentication, RBAC, AES-256-GCM secret encryption, audit logging, active session monitoring, and one-time tickets. See [External Protocol Plugins](docs/plugins.md) and the official [`molcajete-sunshine`](https://github.com/molcajete-dev/molcajete-sunshine) plugin (Sunshine / Apollo / Moonlight over WebRTC with WebSocket + WebCodecs fallback, licensed under `GPL-3.0-or-later`).

## Quick start

### Docker Compose (prebuilt images)

Multi-architecture images (`linux/amd64`, `linux/arm64`) are published to GHCR on every release:

```sh
curl -fsSLO https://raw.githubusercontent.com/molcajete-dev/molcajete/main/deploy/compose.yml
docker compose -f compose.yml up -d
# Check the generated initial admin password, then open http://127.0.0.1:8080
docker compose -f compose.yml logs gateway | grep password
```

### Native binaries (macOS, Windows, Linux)

- **macOS (Apple Silicon, VideoToolbox hardware encoding)**:
  ```sh
  brew install molcajete-dev/tap/molcajete
  brew services start molcajete   # reads $(brew --prefix)/etc/molcajete/molcajeted.toml
  brew install molcajete-dev/tap/molcajete-gateway && brew services start molcajete-gateway
  ```
- **Windows (x64, NVENC/QSV/AMF hardware encoding)**:
  ```powershell
  scoop bucket add molcajete https://github.com/molcajete-dev/scoop-bucket
  scoop install molcajete
  ```
  Scoop persists `molcajeted.toml` and `gateway.toml` across upgrades (`run-molcajeted.ps1` and `run-gateway.ps1` are also included in `molcajete-v*-x86_64-pc-windows-msvc.zip` on [GitHub Releases](https://github.com/molcajete-dev/molcajete/releases)). To run at boot, use `molcajeted service install` and `molcajete-gateway service install`; see [Windows services](docs/deployment.md#windows-services).
- **Linux (`x86_64` / `aarch64`)**: install via Homebrew on Linux or download the `.tar.gz` archive from [GitHub Releases](https://github.com/molcajete-dev/molcajete/releases) (includes `systemd/` units reading `/etc/molcajete/`).

`molcajete-gateway` ships with the web UI embedded and starts with built-in defaults when `gateway.toml` is absent, logging the generated `admin` password on first run.

### Build from source

Requirements: Rust `1.94+` with `wasm32-unknown-unknown`, `wasm-bindgen-cli` `0.2.130`, `bun`, and Docker (for test targets).

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked

# Test targets: stock guacd 1.6.0, X11/VNC, OpenSSH (with and without tmux), and xrdp (127.0.0.1:3390)
docker compose -f docker/compose.yml up -d --build

# Build wasm client and web UI into web/dist, then run the gateway
scripts/build-web.sh
cp gateway.example.toml gateway.toml
cargo run -p molcajete-gateway -- --config gateway.toml
# Open http://127.0.0.1:8080 and sign in as admin / change-me
```

To also serve the `vnc-rs`, `ssh-rs`, and `rdp-rs` connections in `gateway.example.toml` through `molcajeted`:

```sh
cargo run -p molcajete-daemon -- -l 4823
```

See [Getting Started](docs/getting-started.md) for Keycloak/LDAP/jump-host local stacks and an end-user session guide, or [Deployment](docs/deployment.md) for containers, Kubernetes, macOS, Windows, and Linux systemd.

## Embedding

Another application can embed sessions using an [API token](docs/api-and-embedding.md#api-tokens) and a [one-time session link](docs/api-and-embedding.md#one-time-session-links-and-iframe-embedding):

```sh
curl -H "Authorization: Bearer $MOLCAJETE_TOKEN" -H 'Content-Type: application/json' \
  -d '{}' https://molcajete.example.com/api/connections/office-pc/tickets
# {"url":"https://molcajete.example.com/#/ticket/3f9c…","ticket":"3f9c…","expiresAt":…}
```

```html
<iframe src="https://molcajete.example.com/#/ticket/3f9c…"
        allow="clipboard-read; clipboard-write; fullscreen" width="1280" height="800"></iframe>
```

Or mount `MolcajeteSession` directly on your own origin (see [API & Embedding](docs/api-and-embedding.md#standalone-javascript-client-embedding) for the full JS API and HTTP routes).

## Documentation

Start at [docs/README.md](docs/README.md) or jump straight to a topic:

- [Getting Started](docs/getting-started.md): local setup, Docker test stacks, and in-session features.
- [Authentication](docs/authentication.md): passwords, throttling, TOTP, passkeys, OIDC, LDAP/AD, proxy auth, and recovery.
- [Administration](docs/administration.md): roles, groups, folders, connections, jump hosts, file transfer, IronRDP, recordings, sessions, sharing, and audit log.
- [Configuration Reference](docs/configuration.md): gateway & `molcajeted` CLI flags, env vars, TOML schema, attributes, and parameters.
- [API & Embedding](docs/api-and-embedding.md): API tokens, one-time links, JS client embedding, complete JSON API, and WebSocket tunnel contract.
- [Deployment](docs/deployment.md): Docker, Kubernetes, macOS (VideoToolbox), Windows, reverse proxies, secret rotation, migrations, and mixed versions.
- [Observability](docs/observability.md): logs, Prometheus metrics, `pprof` profiling, browser reports, PromQL/LogQL queries, and Grafana stack.
- [Protocol Extensions](docs/protocol.md): Guacamole extensions, binary records, video framing, `zimage`, and EGFX H.264 passthrough.
- [External Protocol Plugins](docs/plugins.md): out-of-process protocol plugins, configuration, manifest schema, and iframe bridge.
- [Architecture](docs/architecture.md): crate internals, design decisions, benchmarks, known issues, and roadmap.
- [Development](docs/development.md): builds, UI checks, Rust tests, headless Chromium suites, benchmarks, and fuzzing.

## License

Licensed under the [Apache License 2.0](LICENSE); see [NOTICE](NOTICE). Keysym tables and protocol behaviour are derived from Apache Guacamole (Apache-2.0). Bundled fonts keep their own licenses: DejaVu Sans Mono ([`crates/daemon/assets/fonts/LICENSE`](crates/daemon/assets/fonts/LICENSE)) NanumGothicCoding ([`crates/daemon/assets/fonts/OFL-NanumGothicCoding.txt`](crates/daemon/assets/fonts/OFL-NanumGothicCoding.txt)) and Noto Emoji ([`crates/daemon/assets/fonts/OFL-NotoEmoji.txt`](crates/daemon/assets/fonts/OFL-NotoEmoji.txt)).

The notices of the third-party Rust crates and npm packages are in `licenses/` in the release archives and in `/usr/share/doc/molcajete/` in the container images.

`molcajeted` executes `ffmpeg` as a separate process without linking its libraries (unless built optionally with `--features openh264`). The release archives do not include `ffmpeg`. The `molcajeted` container image does: Debian's build, with `libx264` and `libx265`, under the GPL. The source packages of the Debian packages in both images are attached to each release as `molcajete-v<version>-image-sources.tar`. Check codec licensing applicable to your distribution of `ffmpeg` or OpenH264.

Apache, Apache Guacamole, and Guacamole are trademarks of The Apache Software Foundation. molcajete is an independent project, not affiliated with or endorsed by The Apache Software Foundation.
