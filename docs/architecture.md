# Architecture

This document explains how molcajete is structured internally, how each crate works, and what was measured against Apache Guacamole (`guacamole-server` / `guacamole-client`). Wire specifications of protocol extensions live in [Protocol Extensions](protocol.md).

## 1. High-level comparison

In Apache Guacamole, the browser client (`guacamole-common-js`) runs on the page's main thread using one HTML `<canvas>` per layer and CSS compositing, while `guacd` forks one C process per connection:

```text
Apache Guacamole:
  browser (JS main thread, 2D <canvas> per layer) ◀─ WS text ─▶ Java web app ◀─ TCP 4822 ─▶ guacd (C, fork per conn)

molcajete:
  browser (Web Worker + OffscreenCanvas + WebGL2 + WebCodecs)
      ◀─ WS binary/text ─▶ molcajete-gateway (Rust, axum)
      ◀─ TCP 4822 ───────▶ molcajeted (Rust, tokio tasks) ──▶ VNC / SSH / RDP
```

Workspace layout:

| Path | Crate / artifact | Responsibility |
| --- | --- | --- |
| `crates/protocol` | `molcajete-protocol` | Platform-independent parser, encoder, typed instructions, binary/video/EGFX framing, `zimage` decoder (`wasm32`-clean). |
| `crates/client` | `molcajete-client` | WebAssembly browser client (`MolcajeteClient`): WebGL2 renderer, WebCodecs video & EGFX, input/IME, audio, tunnel, recording index. |
| `crates/gateway` | `molcajete-gateway` | `axum` server: UI hosting, JSON API, auth (local, TOTP, WebAuthn, OIDC, LDAP, `header_auth`, tokens, tickets), RBAC, multi-DB sqlx layer, WebSocket ↔ daemon relay, recording, audit, history. |
| `crates/daemon` | `molcajete-daemon` (`molcajeted`) | `tokio` Guacamole daemon: VNC (custom RFB), SSH (`alacritty_terminal` + `russh` + SFTP), RDP (`IronRDP` + EGFX + passthrough + `MS-RDPEAI` mic + `MS-RDPECAM` camera + `rdp-relay`), shared display pipeline, video encoders, jump hosts, resume, sharing. |
| `crates/telemetry` | `molcajete-telemetry` | Shared `tracing` JSON/text logging, Prometheus metrics recorder & bucket definitions, and Unix `pprof` CPU profiling server. |
| `crates/service` | `molcajete-service` | The `service` subcommand that installs and controls the binaries as Windows services, and their connection to the service control manager. |
| `web/` | React + Astryx UI | Management UI, session pages, `molcajete.js` / `molcajete-worker.js` / `molcajete-player.js` / `molcajete-files.js`, and vendored IronRDP web client. |
| `tests/browser/` | Chromium test suite | Headless Chromium pixel, input, cursor, binary, audio, playback, context-loss, video, EGFX, E2E, and benchmark suites. |
| `fuzz/` | `molcajete-fuzz` | 7 libFuzzer targets for untrusted parsers and protocol decoders. |

## 2. Browser client (`molcajete-client` and `web/public`)

### 2.1 Worker architecture (`client.rs`, `molcajete-worker.js`)

By default (`MolcajeteClient::new_offscreen`), WebSocket I/O, Guacamole parsing, image/video decoding, and WebGL2 rendering run inside a dedicated Web Worker drawing to a transferred `OffscreenCanvas`. Only input event capture (via a hidden `textarea.guac-input-sink`, which follows the text cursor of an SSH terminal, with `div.guac-preedit` showing there what a local IME is composing), CSS cursor/layout updates, Web Audio playback, and the React UI remain on the main thread. Browsers without `OffscreenCanvas` (or `?main`) run the exact same `MolcajeteClient::new` on the main thread via `scope.rs` abstractions.

All callbacks borrow `Rc<RefCell<Inner>>` through `with_inner`, draining queued JS events only after releasing the borrow so re-entrant calls cannot panic. While connected, `Inner.keepalive` holds a strong self-reference so JS garbage collection never drops an active session.

### 2.2 WebGL2 renderer and context recovery (`gl/`)

- **Context & textures**: `alpha: false`, `premultipliedAlpha: true`, `desynchronized: true`, `powerPreference: "high-performance"`. Each layer/buffer is an `RGBA8` premultiplied-alpha texture + framebuffer allocated in 64 px increments (`ALLOC_GRANULARITY`, top-row-first; Y-flipped only on final canvas composite).
- **Shaders (`gl/shaders.rs`)**:
  - `BASIC_FRAGMENT`: disjoint solid rects, texture blits/copies, and final layer-tree composite (`LINEAR` only when scaled non-integer or `< 1.0`, otherwise `NEAREST`; translucent parent layers flatten into off-screen `group_targets`).
  - `MASKED_FRAGMENT`: `lyon_tessellation`-flattened paths (`arc`, `curve`, `line`, `clip`, `cstroke`, `lfill`/`lstroke`) rendered into `R8` coverage/clip masks, including two-pass clearing for unbounded Porter–Duff modes (`SRC`, `IN`, `OUT`, `RIN`, `RATOP`) used by terminals.
  - `TRANSFER_FRAGMENT`: executes all 16 bitwise `transfer` ROPs on un-premultiplied 8-bit channels on the GPU (`SRC` fast-paths to `gl.blitFramebuffer`).
  - **Cursor readback**: copies cursor layer into a texture and reads back asynchronously via `PIXEL_PACK_BUFFER` + `fenceSync`, updating CSS `cursor: image-set(... <density>x)` only when layer generation, rect, or hotspot changed (downscaling in 2D canvas if `image-set` cursor isn't supported).
- **Lost WebGL context (`webglcontextlost` / `webglcontextrestored`)**: calls `preventDefault()`, drops GPU handles without touching WebGL objects until restored, continues advancing frame state and answering `sync` so the server never stalls, and on restore recompiles shaders, recreates empty layer textures, emits `context-lost: false`, and either sends `7.refresh;` (`molcajeted` resends the entire screen) or rewinds and seeks the recording player back to the current timestamp.

### 2.3 Frame queue, image decoding, and video (`display/`, `image.rs`, `video.rs`, `egfx.rs`)

- **Atomic frames (`display/frames.rs`)**: operations queue up to `Op::Sync`; each frame tracks its pending `ImageSlot` count in O(1) and executes atomically once all its images/video frames finish, compositing once per `requestAnimationFrame`.
- **Image decode paths**:
  1. **Browser `ImageDecoder`** (`colorSpaceConversion: "none"`) for PNG/JPEG/WebP on Chromium, reading the first `2 KiB` in wasm for PNG/WebP opacity so opaque `OVER`/`SRC` draws upload directly to the layer texture. Uploaded through a reusable 2D `OffscreenCanvas` staging surface (`use_staging = !image.video && has_image_decoder()`) so Chromium transfers GPU-to-GPU instead of stalling the worker thread on synchronous CPU→WebGL uploads (`?direct` disables staging; `?staged` forces it). Falls back to `Blob` + `createImageBitmap` if `ImageDecoder` is absent.
  2. **In-wasm `zimage` (`zstd`)**: zero async waits; decoded synchronously during frame execution into a reused pixel buffer and uploaded directly via `texSubImage2D`.
  3. **In-wasm PNG (`png` crate) & JPEG (`zune-jpeg`)**: used automatically during recording seeks (`!presenting`) and on browsers lacking `ImageDecoder` (such as Safari, avoiding slow `Blob` + `createImageBitmap` overhead).
- **WebCodecs `VideoDecoder`**: negotiates `video/av1` (`av01.0.08M.08`), `video/h265` (`hvc1.1.6.L120.90`), and `video/h264` (`avc1.64002A`) with `optimizeForLatency: true`, bypassing 2D canvas staging because decoded `VideoFrame`s are already GPU-backed and opaque.
- **EGFX H.264 passthrough (`egfx.rs`, `gl/egfx.rs`)**: when `VideoDecoder` and `VideoFrame.prototype.copyTo` exist, advertises `video/x-molcajete-egfx-h264-v1`. Extracts `avc1.PPCCLL` dynamically from SPS NALs, decodes with `hardwareAcceleration: "prefer-software"` (avoiding GPU-to-CPU readback latency on `copyTo` while keeping all color math on the GPU), uploads `NV12`/`I420` planes into pooled `Uint8Array` buffers → `R8`/`RG8` textures, and executes MS-RDPEGFX 3.3.8.3.1–3.3.8.3.3 full-range BT.709 conversion, AVC444v1/v2 luma+chroma combination, reverse chroma filtering, surface copies, and 256 MiB surface/cache management in WebGL2 shaders before blitting to `layer 0` on `Commit`. When the decoder fails, the client drops the stream and rejects it with the browser's error; `molcajeted` (`rdp/recovery.rs`) starts it again once the page is visible.

### 2.4 Tunnel, input, audio, playback, and file transfer

- **Tunnel (`tunnel.rs`)**: offers `molcajete-binary-v1, guacamole`, parses binary records via typed-array views with zero-copy views for images/video, sends `nop` every `5 s` and gateway `ping` every `1 s`, flags `unstable` after `1.5 s` tunnel silence or `7 s` daemon silence, and disconnects/triggers reconnect backoff after `15 s` silence (`interrupted`).
- **Input (`input/`)**: tracks pressed keys by physical `code` so `keyup` matches `keydown` keysyms regardless of modifier release order; syncs modifier flags (`ctrl`, `alt`, `shift`, `meta`, `altGraph`) to repair lost Safari `keyup`s; intercepts Windows `ControlLeft` + `AltRight` (`AltGraph`) sequences so AltGr characters don't trigger Ctrl shortcuts; supports browser IME `compositionend`, pointer-click composition flushing (`finish_composition`), remote Korean IME (`readOnly` input sink + US layout scancode translation + macOS short Caps Lock → `XK_Hangul`), `WheelAccumulator` (reading `deltaMode` before deltas; sending two-axis high-resolution `wheel` deltas in 120-unit `WHEEL_DELTA` steps via `push_units` when `molcajeted` announces `wheel,1;`, or falling back to discrete vertical `mouse` clicks for stock `guacd`—RDP emits `VERTICAL_WHEEL`/`HORIZONTAL_WHEEL` PDUs, VNC accumulates 4-way scroll clicks, and SSH scrolls line-by-line), and held modifiers (`off`/`once`/`locked`) for touch key bars.
- **Audio (`audio.rs`, `PcmPlayer`)**: forwards `audio/L8` and `audio/L16` PCM streams to one page-level `AudioContext` created on the session-opening click (`50–300 ms` jitter buffer) and reports `audio {blocked}` if suspended.
- **Playback (`recording.rs`, `molcajete-player.js`)**: indexes `.guac` files in 1 MiB chunks (`~0.3 s` for a 330 MB file); forward seeks disable canvas presentation (`set_presenting(false)`), decode PNGs in wasm, and process 4 MiB / 64-frame batches; backward seeks rewind and replay from `0`.
- **File transfer (`molcajete-files.js`)**: runs in the worker (`File.slice` 1 MiB chunks → 16 KiB blobs, max 16 unacked, max 2 concurrent uploads); downloads stream directly to disk via `showSaveFilePicker` (`8 MiB` unacked buffer cap) on Chromium or fold into 64 MiB `Blob`s elsewhere.

## 3. Gateway (`molcajete-gateway`)

- **Tunnel relay (`tunnel.rs`, `guacd.rs`)**: accepts `connection`, `join`, `shadow`, `ticket`, and `ironrdp` queries; bridges `molcajeted` (`framing="binary"`), transcoded stock `guacd` (`framing="transcoded"`), or text tunnels (`framing="text"`), batching server→client frames up to `64 KiB` and enforcing `15 s` write / `30 s` idle browser read timeouts.
- **Stateless resume (`resume.rs`)**: signs `HMAC-SHA256(resume_key, user_id | conn_id | resume_id | sha256(stored_params))` (excluding `param.*` browser overrides). Browser tabs coordinate `resume` IDs via Web Locks + `localStorage` + `sessionStorage`.
- **Authentication (`auth.rs`, `throttle.rs`, `mfa.rs`, `webauthn.rs`, `oidc/`, `ldap.rs`, `header_auth.rs`, `tokens.rs`, `tickets.rs`)**:
  - Sessions store SHA-256 cookie hashes; Argon2id hashing runs under a CPU-bounded semaphore; `same_origin_guard` protects cookie-mutating routes.
  - `[auth.throttle]` supports sliding windows in memory or across replicas in SQL (`molcajete_signin_*`).
  - `mfa.rs` + `webauthn.rs` store 5-minute single-use ceremonies and pending logins in SQL (`molcajete_mfa_login`, `molcajete_webauthn_ceremony`) so multi-step auth works across replicas.
  - `directory::sign_in` unifies account creation, linking, renaming, and group/role synchronization for OIDC, LDAP, and `header_auth`.
- **Database & secrets (`db/`, `secrets.rs`)**: single SQL codebase over `sqlx::Any` (rewriting `?` → `$n` for PostgreSQL, using `BIGINT` and string IDs across SQLite, PostgreSQL, and MySQL/MariaDB), 12 per-dialect migrations, recursive `WITH RECURSIVE` folder reachability query (`db/grants.rs`), and AES-256-GCM credential/TOTP sealing (`enc:v1:<key-id>:...`) with associated data.
- **Recording (`recording.rs`, `sessions/record.rs`)**: automatic recordings tee the owner stream; on-demand recordings join the live daemon session via read-only `select,<guacd_id>` while reading owner input from `record::Slot`, normalizing binary blobs into 6048-byte base64 text instructions, excluding file transfers, and stripping `egfx_stream` (plus `zimage`/video unless `record-molcajete-formats` is set).
- **Live registry, sharing, audit, history (`sessions/`, `audit.rs`)**: `Registry` holds active tunnels and share links in memory, runs `policy::enforce` after permission/role mutations, writes `molcajete_connection_history` on close, and logs/stores `molcajete_audit_log` diffs with recursive secret redaction (`sensitive::redact`).
- **IronRDP relay & vendored package (`ironrdp.rs`, `web/vendor/iron-remote-desktop-rdp/`)**: issues 60 s one-time credentials (`Grants`) and relays binary RDCleanPath/RDP WebSocket messages. Uses a vendored build of `@devolutions/iron-remote-desktop-rdp` (from `molcajete-dev/IronRDP` `master`, including `Devolutions/IronRDP#2324`) so leftover bytes after the connection sequence (Windows 11 `DRDYNVC` Capabilities Request) are preserved and EGFX v8 works.

## 4. Daemon (`molcajeted`)

- **Task model (`lib.rs`, `session.rs`, `resume.rs`)**: one `tokio` task per session (vs `guacd` forking a process). Supports up to 64 inbound streams (`16 MiB` limit), 15 s ack/write timeouts, and detached session holding with `malloc_trim(0)` heap trimming plus RDP `SuppressOutputPdu` / VNC update suppression when no client or viewer is attached.
- **Shared display pipeline (`display/`)**: maintains authoritative `pixels` and client-mirror `sent` buffers over `64×64` tiles:
  1. Single-pass `RegionDiff` (64-byte `memcmp` per dirty row).
  2. Scroll detection (4-lane FNV-1a row hashes, min 8 rows).
  3. 2D rolling polynomial hash move detection (full search `<= 512 px`, `127×127` sampling every `384 px` above that).
  4. Cost-based rect merging (`IMAGE_OVERHEAD_BYTES = 1024`, max `1 MP`).
  5. Parallel encoding on a bounded rayon pool (`encode-{i}`, rectangles `> 512 KiPx` split into horizontal strips): solid `cfill`, `zimage` (indexed or RGB level 3 when `>= 75%` horizontal pixel runs), indexed/RGB PNG (DEFLATE level 4), JPEG quality 80 for hot (`>= 128×128`, `heat >= 3.0`) or freshly updated non-flat (`>= 256×256`, `heat > 0.25`) regions, and idle lossless refinement (`heat <= 0.25`, up to `4 MP`/flush). The same shared pool (`--encode-threads`) also decodes RemoteFX Progressive regions of at least 16 tiles side by side via `ironrdp_graphics::progressive::TileExecutor`.
- **Pacing (`display/pacing.rs`)**: `Pacing::DESKTOP` (`16 ms` floor, `8 MiB/s` byte budget with `250 ms` burst) and `Pacing::TERMINAL` (`33 ms` floor, `66 ms` pause after `> 32 KiB` frames); `apply-us` reporting clients pace by median of last 8 apply times (`<= 1 s`), leaving RTT pipelining to `MAX_UNACKED_FRAMES` (3 in-flight for RDP/VNC, 2 for SSH).
- **Video mode (`display/video.rs`, `display/video_worker.rs`, `video/`)**: promotes busy regions (`>= 6` tiles with `motion >= 8.0`, or `>= 128` tiles with `motion >= 2.0` sustained `1 s`, `>= 192×192`, `>= 50%` density, `> 256` colors) or full-screen mode (`>= 6` changed tiles) onto layer `1` (`stream 101`) using VideoToolbox (macOS), `ffmpeg` HW (`nvenc`, `qsv`, `vaapi`, `amf`), `ffmpeg` SW (`libsvtav1`, `libx265`, `libx264`), or `openh264`, with `NEON`/`AVX2`/scalar incremental dirty-tile BT.709 RGBA→YUV420 conversion, an off-thread latest-wins encoding worker (`VideoWorker`), 300 kbps–16 Mbps rate targets with bidirectional backpressure-driven adaptive bitrates (live updates on VideoToolbox, plus skipped-frame doubling when uncongested), and lossless redraw after `1 s` idle.
- **Protocols**:
  - **VNC (`vnc/`)**: pure-Rust RFB 3.3/3.7/3.8 client (`None`/`VncAuth`, Raw/CopyRect/Hextile/ZRLE/RRE, Cursor/DesktopSize/ExtendedDesktopSize/LastRect, `8192×8192` cap).
  - **SSH (`ssh/`)**: `russh` + `alacritty_terminal`, bundled `DejaVu Sans Mono` + `NanumGothicCoding` CJK fallback + `Noto Emoji` monochrome emoji fallback, `3 ms` coalesce, OSC 8 & URL link detection, selection/clipboard, SFTP file transfer channel.
  - **RDP (`rdp/`)**: IronRDP (temporarily patched in `Cargo.toml` to `Devolutions/IronRDP` `master` at `7df5a214` until an upstream release carries `TileExecutor`) + `rustls` (TLS/NLA, no RC4/bulk compression), dedicated `rdp-gfx` worker thread with persistent ZGFX decompressor, parallel RemoteFX Progressive tile decoding on the shared rayon pool (`>= 16` tiles/region), MS-RDPEGFX H.264 passthrough with dynamic V10.3+ protocol-reset switching between `Passthrough` and `ServerDecode` (users who join the connection, or an on-demand recording, no longer take the owner out of passthrough on V10.3+ with a local H.264 decoder: a protocol reset starts an `rdp-gfx-sidecar` thread that decodes the same messages with its own `GraphicsPipelineClient` and publishes RGBA tiles to the shared screen, and it ends when the last user leaves; without a decoder, a reset-capable version or when it falls behind, the channel switches to `ServerDecode` as before), Display Control (`500 ms` debounce), `CLIPRDR` newline normalization (default `windows`), `RDPSND` + `AUDIO_PLAYBACK_DVC` audio, `RDPDR` (`NixRdpdrBackend` / `WindowsRdpdrBackend` + UTF-8 device name rewrite + dedicated notify thread on Windows), and `rdp-relay` RDCleanPath/CredSSP proxy.
- **Jump hosts (`jump/`)**: up to 4 chained `russh` `direct-tcpip` tunnels behind unified `Upstream` stream abstraction.
- **Sharing (`share.rs`)**: each joined viewer (`select,$<id>`) runs an independent task, `Display`, pacing clock, and video encoder fed by `64×64` dirty tile bitmaps from the owner's `Shared` screen so slow viewers never throttle the owner.

## 5. Benchmarks and measurements

All figures below were measured directly in the repository's test harnesses (`tests/browser/` and `molcajete-daemon` `display::bench` / `pacing` / `rdp::bench`).

### 5.1 Browser client vs. stock `guacamole-common-js` (`replay-bench.mjs`)

Deterministic replay of 12 s of continuous xterm scrolling over base64 PNG (CDP `TaskDuration` summed over 12 s; Chromium ANGLE → D3D12 on Intel Graphics, WSL2, 3 runs):

| Recording | `guacamole-common-js` | wasm, main-thread WebGL | **wasm, worker + `OffscreenCanvas`** |
| --- | --- | --- | --- |
| `guacd` 1.6 (7.7 MiB) | 418 – 1,007 ms | 4,529 – 4,921 ms | **111 – 152 ms** |
| `molcajeted` (33 MiB) | 806 – 862 ms | 4,206 – 4,713 ms | **179 – 183 ms** (one run 762 ms) |

Main-thread WebGL was slower than stock 2D `<canvas>` because Chromium uploads CPU-backed decoded images to WebGL synchronously on the calling thread; moving decoding and WebGL into a Web Worker cuts main-thread time by **3–6×**.

### 5.2 `zstd` images in the client (Chromium 1228, Apple M4 GPU)

| Replay | Measure | PNG | `zstd` |
| --- | --- | --- | --- |
| `list`, `?main`, back-to-back | Time until all frames applied | 0.35–0.40 s | **0.26–0.28 s** |
| `list`, `?main`, back-to-back | Avg frame lag (`sync` → applied) | 3.9–5.7 ms | **0.48–0.50 ms** |
| `pages`, `?main`, back-to-back | Avg frame lag | 13.4–17.0 ms | **0.72–0.86 ms** |
| `list`, worker, recorded timing (25 s) | Avg frame lag | 1.05–1.56 ms | 1.35–1.48 ms |
| `pages`, worker, recorded timing (20 s) | Avg frame lag | 1.91–2.04 ms | **1.43–1.62 ms** |

### 5.3 Wire volume, binary tunnel, and `molcajeted` frame build

- **Binary tunnel (`display::bench` on 5K framebuffer, PNG)**: `scroll` 44.2 kB → **33.1 kB** (−25.1%), `drag` 66.9 kB → **50.3 kB** (−24.9%), `page` 1151.1 kB → **861.8 kB** (−25.1%), `scatter` 173.6 kB → **130.7 kB** (−24.7%).
- **5120×2654 frame build (`display::bench`, Apple M4, 5 pool threads, median ms/frame)**:

| Scenario | Flush, PNG client | Flush, `zstd` client | Pixel phase, PNG / `zstd` |
| --- | ---: | ---: | ---: |
| `page` (full page text) | 33.3 ms | **22.2 ms** | 24.7 / 13.5 ms |
| `scatter` (40 small rects) | 6.6 ms | **5.5 ms** | 2.8 / 1.7 ms |
| `scroll` (document scroll) | 10.3 ms | **8.8 ms** | 2.5 / 1.0 ms |
| `drag` (window over wallpaper) | 6.4 ms | **6.2 ms** | 2.0 / 1.8 ms |
| `corners` (two small rects) | 1.5 ms | **0.9 ms** | 1.1 / 0.5 ms |

- **1920×1080 cold non-flat repaints (`display::bench::repaint`, 10 runs)**:
  - `menu` (640×700): lossless **12.22 ms** avg (473.0 kB) vs JPEG **3.36 ms** avg (40.8 kB).
  - `full` (1920×1080): lossless **17.70 ms** avg (1933.6 kB) vs JPEG **7.36 ms** avg (180.2 kB).

### 5.4 Apply-time pacing (`display::pacing::tests::table`, 8 s continuous updates)

| Client profile | fps (stock / reporting) | Max unacked | Bytes sent |
| --- | --- | --- | --- |
| Desktop, fast (2 ms RTT + 1 ms apply, 20 kB) | 62.5 / 62.5 | 1 / 1 | 10.00 / 10.00 MB |
| Desktop, slow (20 ms RTT, 500 ms every 25th frame, 5 kB) | 15.9 / **29.0** | 3 / 3 | 0.64 / 1.16 MB |
| Desktop, far (100 ms RTT + 5 ms apply, 5 kB) | 10.0 / **28.8** | 3 / 3 | 0.40 / 1.15 MB |
| Desktop, heavy (50 ms RTT + 20 ms apply, 40 kB) | 14.5 / **42.8** | 2 / 3 | 4.64 / 13.68 MB |
| SSH flood (50 kB, 30 ms RTT) | 15.2 / 15.2 | 1 / 1 | 6.10 / 6.10 MB |

### 5.5 Video mode (640×360 `mandelbrot` over 10 s)

| Path | Images only | H.264 (x264) | H.265 (x265) | AV1 (SVT-AV1) | `guacd` 1.6 |
| --- | --- | --- | --- | --- | --- |
| VNC, Linux Chromium | 6.36 MiB (13.6 fps) | 1.01 MiB (15.9 fps) | — | **0.59 MiB** (18.1 fps) | 4.43 MiB (12.4 fps) |
| RDP (`xrdp`), Linux Chromium | 7.64 MiB (16.6 fps) | 1.19 MiB (25.0 fps) | — | **0.53 MiB** (20.2 fps) | 12.36 MiB (24.9 fps) |
| VNC, Windows Chrome (HW decode) | 6.76 MiB (14.5 fps) | 0.79 MiB (12.7 fps) | 0.65 MiB (12.0 fps) | **0.44 MiB** (10.5 fps) | — |

### 5.6 Recording seek and file transfer

- **Seeking (`seek-bench.mjs`, 1 h of 1280×800 xterm scrolling 20×/s, Apple M4 GPU, worker)**:
  - `molcajeted` `zstd` (`record-molcajete-formats`, 152 MB): **2.8 s** to end, 1.4 s back to middle.
  - `molcajeted` PNG (default recorded format, 200 MB): **5.0 s** to end, 2.4 s back to middle.
  - Stock `guacd` 1.6 PNG/WebP (327 MB): **16.2 s** to end, 8.0 s back to middle.
- **File transfer (`files.e2e.mjs`, local SSH on Apple M4, headless Chromium, binary tunnel)**:
  - **Download 4 GiB (worker, File System Access)**: **36 s** (**113 MiB/s**), max 527 MiB browser RSS, terminal kept 10 median / 9 min fps.
  - **Upload 4 GiB (worker)**: **69 s** (**59 MiB/s**), max 495 MiB browser RSS, terminal kept 10 median / 7 min fps.

## 6. Known issues and roadmap

### Tracked GitHub issues

- **#221**: Continuous scrolling at 3840×2160 can stall up to ~1 s intermittently in EGFX passthrough sessions.
- **#206**: Key press input still reaches the screen 14–23 ms later through molcajete than through IronRDP's web client.
- **#175**: An RDP session allocates ~400 MB/s of frame buffers at 3840×2160 with AVC444.
- **#156**: `web/vendor/iron-remote-desktop-rdp` uses a vendored IronRDP build until an upstream release includes `Devolutions/IronRDP#2324`.
- **#95**: Decode AVC444 frames faster than 16 ms on the RDP session loop.
- **#94**: Windows progressive updates dropped at IronRDP's region clipping work limit.
- **#63**: Edge cases older remote-desktop projects have solved (keyboard layouts, AltGr, dead keys, stuck keys, clipboard fallbacks).

### Future work (untracked)

1. **Daemon protocols & IronRDP**: Telnet and Kubernetes in `molcajeted`; SSH agent forwarding, italics, and color emoji; RDP RemoteApp, AAC/Opus audio, Kerberos, and bulk compression; H.264 and interactive NLA credential prompts in IronRDP's web client.
2. **Input**: Desktop touch/multi-touch and on-screen keyboard.
3. **Gateway**: TLS between gateway and `molcajeted`, HTTP tunnel fallback, ephemeral connections bundled with one-time tickets, general per-IP API/tunnel rate limiting, and external secret stores (Vault / OpenBao).
4. **Recordings**: Keyframe checkpoints for instant backward seeks, audio recording/playback, keystroke inspection UI, and standalone `molcajeted` recording.
5. **Renderer & encoding**: WebGPU backend (`copyExternalImageToTexture` / `importExternalTexture`), batched solid fills, offloading frame building off the session task, adaptive link-rate pacing, lossy WebP, GPU shader palette expansion for indexed `zimage`, and client→server binary upload/clipboard streams.
6. **Video & file transfer**: Real-hardware verification of NVENC/QSV/VA-API/AMF, multi-region video, Service Worker streaming downloads for Firefox/Safari, directory sync (`showDirectoryPicker`), SFTP over VNC/RDP, `${GUAC_USERNAME}` per-user drive templates, and panel folder management.
