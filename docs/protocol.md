# Protocol Extensions

molcajete speaks the standard Apache Guacamole protocol (`VERSION_1_0_0` through `VERSION_1_5_0`) between every pair of components, layering optional extensions on top in ways that stock Guacamole peers (`guacd`, `guacamole-common-js`, and the stock Java web application) ignore or negotiate away cleanly.

## Guacamole protocol baseline

- **Framing**: `<LEN>.<VALUE>` elements joined by `,` and terminated by `;` (for example `4.size,1.0,4.1024,3.768;`).
- **Length semantics**: `LEN` counts **Unicode scalar values (code points)**, not UTF-8 bytes, matching `libguac`, `guacamole-common`, and `guacamole-common-js`.
- **Parser limits (`crates/protocol/src/parser.rs`)**:
  - `Limits::STRICT` (applied to untrusted browser → gateway and client → `molcajeted` input): `32,768` bytes max (`8192 * 4`), `128` elements max, `5` length digits max (matching `libguac`). Text `blob` instructions carry at most `6048` raw bytes per instruction.
  - `Limits::LENIENT` (trusted server → client streams): `16 MiB` max instruction, `4096` elements, `9` length digits.
- **Handshake**:
  ```text
  select,<protocol|id> -> args,VERSION_1_5_0,<names...> -> size/audio/video/image/timezone/name -> connect,VERSION_1_5_0,<values...> -> ready,<id>[,resumed]
  ```
- **WebSocket tunnel contract**: subprotocol `guacamole`, whole instructions per message, initial internal instruction `0.,36.<uuid>;`, keepalive ping `0.,4.ping,<ts>;` echoed by the gateway without reaching the daemon, and decimal Guacamole status code in the WebSocket close reason.
- **What `guacd` actually sends**: screen traffic consists almost exclusively of `img` (PNG/JPEG/WebP), `copy`, `rect`/`cfill`, `size`/`move`/`shade`/`dispose`, `cursor`, and `sync` (with composite modes `OVER`, `SRC`, `ROUT`, and `RATOP`).

## Negotiated extensions summary

| Extension | Negotiation / signal | Participants | Stock / fallback behavior |
| --- | --- | --- | --- |
| **Binary record tunnel** | WebSocket subprotocol `molcajete-binary-v1`; `molcajete-binary` arg last in `args` | Gateway, `molcajeted`, client | Base64 `blob` instructions in text WebSocket messages |
| **zstd images** | `image/x-molcajete-zstd-v1` in handshake `image` | Client, `molcajeted` | PNG |
| **Video mode** | `video/av1`, `video/h265`, `video/h264` in handshake `video` | Client, `molcajeted` | PNG / JPEG images only |
| **EGFX H.264 passthrough** | `video/x-molcajete-egfx-h264-v1` in handshake `video` | Client, gateway, `molcajeted` | Server-side EGFX decode into images/video |
| **Apply-time reports** | `sync,<ts>,<frames>,apply-us;` | Client, `molcajeted` | Pacing by smoothed `sync` RTT |
| **Refresh request** | `7.refresh;` (client → server) | Client, `molcajeted` | Ignored by stock `guacd` |
| **Page visibility** | `page-visible,<0\|1>;` (client → server) | Client, `molcajeted` | Ignored by stock `guacd` |
| **High-resolution / horizontal wheel** | `wheel,<0\|1>;` (server → client) | Client, `molcajeted` | Discrete vertical `mouse` scroll clicks |
| **Session resume** | `molcajete-resume` arg (before `molcajete-binary`); `ready,<id>,resumed`; `resume-timeout` | Gateway, `molcajeted` | Session ends when tunnel closes |
| **RDP relay** | `select,rdp-relay` with `relay-username`/`relay-password` | Gateway, `molcajeted` | Stock `guacd` rejects with `UNSUPPORTED` |
| **Display control & terminal hints** | `display-control`, `video-mode`, `link`, `selection`, `text-cursor`, `param.*` | Client, gateway, `molcajeted` | Ignored; menu changes take effect on next connect |
| **Microphone & camera redirection** | `audio-input`, `camera`, `argv` `"camera"`, `pipe` `"camera"` (`video/x-molcajete-camera-v1`) | Client, gateway, `molcajeted` | Feature switches disabled; `audio-input` / `camera` ignored |
| **File transfer hints** | Extra `filesystem` flags, `get-error`, `size=` listing param, `max-file-size` | Client, `molcajeted` | Works without sizes, direction hints, or error codes |

## Binary record framing (`molcajete_protocol::binary`)

Between `molcajeted`, gateway, and `molcajete-client`, server → client traffic is framed into binary records rather than wrapping binary payloads in base64 text (~25% smaller on the wire; client → server remains Guacamole text):

```text
record = tag (u8) | length (u32 LE) | body (length bytes)

tag 0x00 (TAG_INSTRUCTIONS)  UTF-8 Guacamole instructions (without `blob` instructions)
tag 0x01 (TAG_BLOB)          stream index (u32 LE) + raw payload bytes (equivalent to blob,<stream>,<base64>)
other                        skipped by readers for forward compatibility
```

- **Limits**: writers cap records at `64 KiB` (`MAX_WRITTEN_RECORD = 65536`, max blob payload `65527` bytes) so slow links still receive bounded messages within the 15 s keepalive window; readers accept up to `16 MiB` (`MAX_RECORD_BODY`). `RecordWriter::blob_aligned` splits PCM audio only on whole sample-frame boundaries.
- **Framing boundaries**: on TCP (daemon → gateway), records follow immediately after `ready`'s semicolon. Over WebSocket (`molcajete-binary-v1`), every binary message holds one or more complete records (typically one batch up to ~64 KiB).

## Video framing (`molcajete_protocol::video`)

Each `video` stream (`video/av1`, `video/h265`, `video/h264`) carries sequential access/temporal units prefixed by a 9-byte big-endian header (`FRAME_HEADER_LEN = 9`):

```text
payload_len (u32 BE) | timestamp_ms (u32 BE, wrapping) | flags (u8; bit 0 = key frame) | payload
```

- Payload contains one H.264/H.265 Annex B access unit or one AV1 low-overhead OBU temporal unit; key frames carry in-band codec configuration (SPS/PPS/VPS or sequence header).
- `FrameReader` reassembles frames across `blob` boundaries up to `MAX_FRAME_LEN = 64 MiB`.

## zstd images (`molcajete_protocol::zimage`)

Mimetype `image/x-molcajete-zstd-v1` carries opaque lossless indexed or RGB pixel rectangles inside a single RFC 8878 Zstandard frame:

```text
kind (u8: 0 = indexed, 1 = RGB)
width (u16 LE, >= 1)
height (u16 LE, >= 1)
[if indexed]
  colors_minus_1 (u8)
  palette (colors * 3 RGB bytes)
[zstd frame]
  indexed: row-major packed indices (1, 2, 4, or 8 bpp MSB-first, byte-padded per row)
  RGB:     width * height * 3 bytes top-to-bottom
```

- **Bounds**: `MAX_PIXELS = 2^25` (`33,554,432` pixels), `MAX_WINDOW = 8 MiB` (unless single-segment frame), no dictionaries, exact decompressed byte count required, no trailing data. Out-of-range palette indices decode black. Rejected images are skipped without stalling the frame.
- **Why Zstandard over raw indexed/RGB**: compared across recorded RDP sessions (`list`: 1194 images, 72.6 MP; `pages`: 49 images, 14.1 MP) and synthetic `display::bench` workloads on Apple M4:

| Candidate | Bytes (`list` / `pages` / `bench page`) | Encode ms/MP (`list` / `page`) | Wasm decode ms/MP (`list` / `page`) | Wasm decoder size |
| --- | --- | --- | --- | --- |
| PNG DEFLATE level 4 (baseline) | 100% / 100% / 100% | 4.96 / 6.82 | `ImageDecoder` 1.38 / 0.88 (8x: 0.67 / 0.27) | none |
| QOI | 240% / 1024% / 239% | 1.05 / 1.22 | 0.72 / 0.75 | 4 kB |
| Indexed/RGB + LZ4 | 128% / 122% / 165% | 1.46 / 2.15 | 0.74 / 0.84 | 9 kB |
| **Indexed/RGB + zstd level 3** | **96% / 65% / 94%** | **1.64 / 2.55** | **2.10 / 2.90 (`ruzstd`)** | **45 kB** |
| Indexed/RGB + DEFLATE level 4 | 98% / 86% / 100% | 4.03 / 6.64 | 1.31 / 1.35 | 20 kB |
| Adaptive-filtered RGB + zstd level 1 | 225% / 150% / 164% | 8.83 / 8.11 | 6.46 / 6.05 | 45 kB |

Zstandard level 3 matches or beats PNG bytes (~35% smaller on `pages`) at ~40% of PNG's server encode CPU time, while allowing synchronous in-wasm decode without async `ImageDecoder` promises or 2D staging copies.

## EGFX H.264 passthrough (`molcajete_protocol::egfx_stream`)

Mimetype `video/x-molcajete-egfx-h264-v1` allows `molcajeted` to forward MS-RDPEGFX H.264 (`AVC420` and `AVC444`/`AVC444v2`) frames straight to the browser's `VideoDecoder` and WebGL2 shaders on layer `0` (`stream 102`).

Each record in the `video` stream is big-endian length-prefixed (`u32 BE` `record_len = 1 + payload.len()`, max `64 MiB`):

| Tag | Operation | Purpose |
| --- | --- | --- |
| `0x01` | `ResetGraphics` | Resize/reset output dimensions (`width`, `height`). |
| `0x02` | `CreateSurface` | Allocate persistent EGFX surface (`surface_id`, `width`, `height`). |
| `0x03` | `DeleteSurface` | Free EGFX surface. |
| `0x04` | `MapSurface` | Map surface onto layer `0` (`origin_x`, `origin_y`, `target_width`, `target_height`; `0/0` = 1:1). |
| `0x05` | `Avc420` | H.264 Annex B frame + dirty rects (`flags` bit 0 = `key`). |
| `0x06` | `Avc444` | H.264 Annex B frame + `version` (`V1=1` \| `V2=2`), `view` (`Main=0` \| `Aux=1`), `key`, dirty rects. |
| `0x07` | `SolidFill` | Solid `rgba` fill across rects on a surface. |
| `0x08` | `SurfaceToSurface` | Surface copy (`src_surface_id`, `dst_surface_id`, `src_rect`, `dst_points`). |
| `0x09` | `SurfaceToCache` | Cache surface tile into `cache_slot`. |
| `0x0A` | `CacheToSurface` | Blit cached tile to `dst_points`. |
| `0x0B` | `EvictCache` | Evict cache slot. |
| `0x0C` | `BitmapZstd` | Non-H.264 EGFX fallback rect encoded as a `zimage`. |
| `0x0D` | `Commit` | Present mapped surfaces to layer `0` (followed by `sync`). |

The gateway always strips `video/x-molcajete-egfx-h264-v1` during handshake when recording a session so recordings use standard frame instructions.

## Apply-time, refresh, resume, and extended instructions

- **Apply-time reports (`apply_time`)**: `molcajeted` appends `apply-us` as the 3rd argument of `sync` (`sync,<ts>,<frames>,apply-us;`). `molcajete-client` replies with `sync,<ts>,<frames>,<microseconds>;` (clamped at `60 s`) measuring decode + draw time excluding queueing behind earlier frames. Stock clients ignore the extra argument.
- **Refresh (`refresh`)**: `7.refresh;` (client → server, no args) asks `molcajeted` to resend the full display and cursor after a WebGL context restore without reconnecting the tunnel.
- **Page visibility (`page_visible`)**: `12.page-visible,1.<0|1>;` (client → server) says that the client's page was hidden or is visible again. A client counts as visible until it says otherwise; one that connects while hidden sends `0` once connected. For an RDP client that may use EGFX passthrough, `molcajeted` has the server stop sending graphics while the page is hidden and nobody has joined. An `ack` with an error status for the passthrough stream makes `molcajeted` start the stream again after a protocol reset, once the page is visible; the third failure of a visible page within 60 s ends passthrough until a client attaches again. A failure within 2 s before the page is hidden, and the first one within 2 s after it is visible again, do not count: the browser took the decoder away in the background.
- **High-resolution / horizontal wheel (`wheel`)**: `5.wheel,1.<0|1>;` (server → client) announces support for two-axis, sub-notch wheel input. Interactive (non-read-only) sessions on `molcajeted` send `wheel,1;` on connect, attach, and share join; stock `guacd` and read-only viewers never receive it, so clients fall back to standard `mouse` vertical scroll button clicks. When supported, the client sends `wheel,<x>,<y>,<dx>,<dy>;` with pointer coordinates in display pixels and signed deltas in `WHEEL_DELTA` units (`120` per standard notch, clamped to `[-1200, 1200]` per instruction; signs match DOM `WheelEvent`, `+dx` right and `+dy` down). RDP forwards `VERTICAL_WHEEL` (negated `-dy`) and `HORIZONTAL_WHEEL` (`+dx`) chunked to `[-240, 240]`, VNC accumulates both axes into 4-way scroll clicks (`0x08`/`0x10` vertical, `0x20`/`0x40` horizontal), and SSH scrolls in whole lines (`40` units/line) or mouse-reporting clicks (`120` units/notch). Both server and client `wheel` instructions are omitted from recordings.
- **Session resume (`resume`)**: `molcajete-resume` (handshake arg before `molcajete-binary`) carries a stateless HMAC-SHA256 resume key from the gateway; `molcajeted` responds with `ready,<id>,resumed;` when reattaching to a held session. `resume-timeout` overrides the daemon grace period per connection.
- **RDP relay (`rdp-relay`)**: `select,rdp-relay` asks `molcajeted` for an RDCleanPath/TLS/CredSSP proxy for IronRDP's web client, using `relay-username` and `relay-password` as one-time browser credentials while authenticating upstream with stored credentials.
- **Session control & file hints (`ServerInstruction`)**:
  - `display-control,<0|1>;`: whether RDP Display Control is active.
  - `video-mode,<auto|full-screen|"">;`: current video mode (`""` when disabled). Client switches via `argv` stream `video-mode`.
  - `link,<url|"">;` and `selection,<0|1>;`: hovered hyperlink and selection state from `molcajeted`'s SSH terminal.
  - `text-cursor,<visible 0|1>,<x>,<y>,<width>,<height>,<fg>,<bg>;`: the cell of the text cursor of `molcajeted`'s SSH terminal in display pixels, and the terminal's default colours as `rrggbb`. Sent when any of them changes (the cursor moved, the font size or the display changed) and to a client that attaches. `visible` is `0` while the history is scrolled far enough to move the cursor's row out of view; an application hiding the cursor does not clear it. `molcajete-client` puts its input sink there, so that the IME's own window opens next to the cursor, and draws over it what a local IME is composing (`.guac-preedit`) until the composition ends. That text exists on the page only: it is in no recording and no shared view.
- **RDP microphone redirection (`audio-input`, `MS-RDPEAI`)**: when `enable-audio-input` is set (and `read-only` is false), `molcajeted` registers the `AUDIO_INPUT` dynamic virtual channel and emits server hints to the owner client:
  - `audio-input,ready;`: channel is open and idle.
  - `audio-input,open,<rate>,<channels>;`: remote app opened the capture stream with the negotiated sample rate and channel count.
  - `audio-input,closed;`: remote app closed capture.
  - The owner client streams 16-bit PCM (`audio/L16;rate=<rate>,channels=<channels>` or `audio/L8;...`) via standard client→server `audio` + `blob` + `end` instructions. Joined viewers and `read-only` sessions are rejected. Both `audio-input` and `camera` instructions are ignored when writing recordings.
- **RDP camera redirection (`camera`, `MS-RDPECAM`)**: when `enable-camera` is set (and `read-only` is false), `molcajeted` registers the `RDPECAM` dynamic virtual channels:
  - `camera,ready;`: camera control/device channels are available.
  - The client attaches or detaches a virtual camera by writing JSON to `argv` stream `"camera"`: `{"enabled": bool, "h264"?: bool, "name"?: string}`.
  - When a remote app opens the virtual camera, `molcajeted` sends `camera,start,<width>,<height>,<fps>,<h264|mjpeg>;` and stops capture with `camera,stop;`.
  - The client opens an outbound `pipe` (`pipe,<stream>,video/x-molcajete-camera-v1;codec=<h264|mjpeg>,camera;`) carrying length-prefixed frames (`[u32 BE length][payload]`, max `4 MiB` per frame; H.264 requires Annex B start codes). Joined viewers and `read-only` sessions are rejected.
  - `filesystem,<obj>,<name>,<download 0|1>,<upload 0|1>;`, `get-error,<obj>,<name>,<status>,<msg>;`, and `size=<bytes>` mimetype parameters in directory listings.
  - `param.dpi`, `param.resize-method`, `param.font-size` in `/websocket-tunnel` query strings allow per-browser overrides on connect.
