# Development

Guide for building, developing, testing, benchmarking, and fuzzing molcajete. Repository workflow rules (branching, commit format, issue/PR templates) live in [AGENTS.md](../AGENTS.md).

## Toolchain prerequisites

- **Rust `1.94` or later** (edition 2024) with `wasm32-unknown-unknown`:
  ```sh
  rustup target add wasm32-unknown-unknown
  ```
- **`wasm-bindgen-cli` `0.2.130`** (must match `wasm-bindgen = "=0.2.130"` in `Cargo.lock`):
  ```sh
  cargo install wasm-bindgen-cli --version 0.2.130 --locked
  ```
- **`bun`** (tested with `1.4.0`) for `web/`.
- **Optional tools**:
  - `wasm-opt` (`binaryen`) — shrinks `molcajete_client_bg.wasm` during `scripts/build-web.sh`.
  - **Node.js `22.15+`** — required for `node:zlib` Zstandard support in `tests/browser/` (`renderer.test.mjs`, `binary.test.mjs`).
  - **`ffmpeg`** (with `libx264` and `libsvtav1`) — required for `video.test.mjs`, `egfx-h264.test.mjs`, and `molcajeted` video encoding.
  - **C compiler** (`gcc`/`clang`/MSVC) — required for `ring` and `libzstd-sys` (plus a **C++ compiler** if building `molcajete-daemon` with `--features openh264`).
  - **Rust `nightly` + `cargo-fuzz`** — required for `scripts/fuzz.sh`.

## Building and UI development

### Full web + wasm build

`scripts/build-web.sh` compiles `molcajete-client` with `[profile.wasm-release]`, generates JS bindings into `web/public/pkg/`, optimizes with `wasm-opt` (if installed and `PROFILE != dev`), and runs `bun install --frozen-lockfile && bun run build` into `web/dist/`:

```sh
scripts/build-web.sh
```

Environment variables:
- `PROFILE` (default `wasm-release`): pass `dev` for unoptimized debug builds or `release`.
- `SKIP_UI=1`: builds only the WebAssembly package into `web/public/pkg/`, skipping `bun run build`.

### Working on `web/`

`web/` uses React, TypeScript, Vite, and the [Astryx](https://astryx.atmeta.com) design system. Follow [web/.claude/CLAUDE.md](../web/.claude/CLAUDE.md) for Astryx conventions (do not edit that generated file by hand).

```sh
SKIP_UI=1 scripts/build-web.sh          # build wasm glue once (or after crates/client changes)
cargo run -p molcajete-gateway -- --config gateway.toml
(cd web && bun run dev)                 # Vite dev server proxying /api and /websocket-tunnel
```

Set `MOLCAJETE_GATEWAY` when running `bun run dev` if the gateway is not on `http://127.0.0.1:8080`.

#### Localization (i18n)

- Translation catalogs live in `web/src/i18n/locales/en/` and `web/src/i18n/locales/ko/`, split by area (`common`, `auth`, `connections`, `admin`, `session`). TypeScript (`satisfies Record<MessageKey, string>`) and `web/src/i18n/i18n.test.ts` verify key and `{placeholder}` parity across locales.
- `I18nProvider` (`web/src/i18n/I18nProvider.tsx`) syncs the active locale (`localStorage` key `molcajete.locale`, defaulting to `navigator.languages` / `navigator.language`) with `<html lang>` and `@astryxdesign/core/i18n`'s `InternationalizationProvider` (loading `@astryxdesign/core/locales/ko-KR.generated.js` for Korean).
- To add a new locale: create `web/src/i18n/locales/<tag>/`, register it in `SUPPORTED_LOCALES` and `CATALOGS` in `web/src/i18n/index.ts`, load Astryx's matching `@astryxdesign/core/locales/<tag>.generated.js` catalog in `web/src/i18n/I18nProvider.tsx`, add it to `web/src/i18n/i18n.test.ts`, and run `(cd web && bun run check)`.

## Licenses

`scripts/licenses.sh <dir> [<web dist>]` collects the notices that ship with the images and archives: `LICENSE`, `NOTICE`, the font licenses and the notices of the Rust crates and, when given the built web UI, of the npm packages. It needs `cargo-about`:

```sh
cargo install cargo-about --version 0.9.3 --locked --features cli
scripts/build-web.sh
scripts/licenses.sh licenses web/dist
```

It fails, and so does CI, when a crate has a license that is not in `accepted` in `about.toml`. Review what the license asks for, then add it.

`scripts/image-sources.py` collects the Debian source packages of container images into one archive (about 1.2 GB for a release). The `Image sources` workflow runs it for every release and attaches the result; it can also be started by hand for the tag of an earlier release.

```sh
scripts/image-sources.py --output sources.tar ghcr.io/molcajete-dev/molcajeted:latest
```

## Checks and CI

CI (`.github/workflows/ci.yml`) runs on every pull request and push to `main`:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p molcajete-client --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
```

Before committing UI changes, also run the manual `web/` checks (`bun run format` fixes Prettier formatting):

```sh
(cd web && bun run check)               # tsc -b, eslint, prettier --check, bun test
```

## Rust integration tests

`cargo test --workspace` covers unit and fake-backed integration tests for `molcajete-protocol`, `molcajete-client`, `molcajete-gateway`, and `molcajete-daemon`. Optional live-service tests run when environment variables point to running test targets:

- **PostgreSQL / MySQL migrations & queries**: set `MOLCAJETE_TEST_POSTGRES_URL` and/or `MOLCAJETE_TEST_MYSQL_URL` when running `cargo test -p molcajete-gateway`.
- **OpenLDAP & Samba Active Directory**:
  ```sh
  docker compose -f docker/ldap/compose.yml up -d --build
  MOLCAJETE_TEST_OPENLDAP=$PWD/docker/ldap MOLCAJETE_TEST_AD=$PWD/docker/ldap \
    cargo test -p molcajete-gateway tests::ldap
  ```
- **SSH sessions in tmux** (ignored by default; needs `ssh` and `ssh-plain` from `docker/compose.yml`):
  ```sh
  cargo test -p molcajete-daemon ssh::live -- --ignored
  ```
- **Daemon benchmarks** (ignored by default):
  ```sh
  cargo test --release -p molcajete-daemon display::bench -- --ignored --nocapture --test-threads=1
  cargo test -p molcajete-daemon display::pacing::tests::table -- --ignored --nocapture
  ```

## Browser tests (`tests/browser`)

Build `web/public/pkg` first (`scripts/build-web.sh` or `SKIP_UI=1 scripts/build-web.sh`), then install dependencies (`playwright-core`):

```sh
(cd tests/browser && npm install && npm test)
```

### Automated `npm test` suites (headless Chromium)

| Test file | Coverage |
| --- | --- |
| `renderer.test.mjs` | 28 WebGL2 pixel tests vs reference semantics (`cfill` modes, unbounded clears, copies, `transfer` ROPs, PNG alpha, JPEG, atomic frames, layer tree, `arc`/clip/`lfill`/`stroke`/transform, cursor, zstd images at all depths, staging canvas). |
| `input.test.mjs` | Korean IME composition, click-while-composing flush, Windows AltGr, held modifiers, terminal touch gestures, desktop trackpad gestures, and mouse wheel notches/smooth deltas (including horizontal and high-resolution `wheel` forwarding when supported) in worker and main-thread modes. |
| `cursor.test.mjs` | CSS cursor resolution (`image-set`) and hotspot scaling across DPR values and fallback browsers. |
| `binary.test.mjs` | `molcajete-binary-v1` vs text tunnel across PNG, JPEG, zstd, PCM audio, H.264 video (if `ffmpeg` available), and `apply-us` replies. |
| `audio.test.mjs` | Page-shared `AudioContext`, suspended autoplay notification (`audio {blocked}`), and gesture unlock. |
| `playback.test.mjs` | `RecordingPlayer` seek/play pixel parity, wasm PNG seek decoder vs browser decoder, and WebGL context loss recovery. |
| `tunnel.test.mjs` | Disconnect/interrupt codes (`SESSION_CONFLICT`, etc.) and canvas preservation across reconnects. |
| `context.test.mjs` | `WEBGL_lose_context` recovery, `sync` answering while lost, and `refresh` redraw in worker and main-thread modes. |
| `visibility.test.mjs` | `page-visible` on `visibilitychange` and when connecting hidden, and reopening an EGFX stream after a decoding error, in worker and main-thread modes. |

### Standalone, E2E, and benchmark scripts

| Script | Purpose & requirements |
| --- | --- |
| `node video.test.mjs` | Decodes real H.264 and AV1 streams via WebCodecs (requires `ffmpeg` with `libx264`/`libsvtav1`). |
| `node egfx-h264.test.mjs` | Tests `video/x-molcajete-egfx-h264-v1` AVC420, AVC444v2 Main+Aux, cache/surface ops, and fallback (requires `ffmpeg` with `libx264`). |
| `node files.e2e.mjs` | SFTP upload/listing/download/large-file E2E against a running gateway, `molcajeted`, and SSH target (`GATEWAY`, `GATEWAY_USER`, `GATEWAY_PASSWORD`, `LARGE`, `MODES`, `TUNNEL`). |
| `node drive.e2e.mjs` | RDP shared-drive E2E against a running gateway, `molcajeted`, and an `xrdp` container with FUSE (`GATEWAY`, `CONNECTION`, `RDP_CONTAINER`, `DRIVE_NAME`). |
| `node record.mjs` | Captures `{t, data}` frames from a live WebSocket tunnel into JSON for deterministic replay. |
| `node replay-bench.mjs <file.json>` | Compares main-thread CPU cost across `guacamole-common-js` (`GUAC_COMMON_JS` required), `wasm-staged`, and `wasm-worker`. |
| `node bench.mjs [conn] [sec]` | Live comparison of stock `guacamole-common-js` vs `molcajete-client` (`GUAC_COMMON_JS` required). |
| `node present-bench.mjs` | Measures frame presentation latency across `worker`/`main` and `raf`/`early` modes. |
| `node seek-bench.mjs <file.guac> [repeat]` | Times loading and seeking through a repeated 1-hour `.guac` recording. |

## Fuzzing (`fuzz/`)

Every parser reading untrusted bytes has a libFuzzer target in `fuzz/fuzz_targets/` (excluded from the root Cargo workspace, compiled with Rust nightly):

| Target | Fuzzes | Additional invariants checked |
| --- | --- | --- |
| `parser` | `Parser` (`STRICT` & `LENIENT`) + `ServerInstruction::decode` | Whole vs split stream equivalence; encode/parse round-trip. |
| `records` | `RecordReader` + `binary::records` | Whole vs split stream equivalence and header bounds. |
| `zimage` | `zimage::Decoder` | `MAX_PIXELS`, opaque output, `dimensions()` parity, buffer-reuse determinism. |
| `video_frames` | `video::FrameReader` | Whole vs split reassembly and `MAX_FRAME_LEN`. |
| `handshake` | `molcajete_daemon::fuzzing::client` | Handshake negotiation and `InputDecoder`. |
| `rfb` | `molcajete_daemon::fuzzing::rfb` | VNC handshake, server messages, and ZRLE tile decoding. |
| `terminal` | `molcajete_daemon::fuzzing::terminal` | `alacritty_terminal` rendering, link scanning, and selection. |

Run all targets (60 s each by default, 512 MiB allocation limit):

```sh
scripts/fuzz.sh 60
scripts/fuzz.sh 30 parser zimage        # specific targets
```

Regenerate committed seeds under `fuzz/seeds/` after changing protocol encoders:

```sh
cargo run --manifest-path fuzz/Cargo.toml --example seeds
```

GitHub Actions (`.github/workflows/fuzz.yml`) runs every target weekly for 5 minutes with a cached corpus under `fuzz/corpus/` and uploads any crash inputs from `fuzz/artifacts/`.
