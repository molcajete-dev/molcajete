# Observability

`molcajete-gateway` and `molcajeted` share `molcajete-telemetry`: structured JSON logging, Prometheus metrics covering every stage of the frame pipeline, continuous CPU profiling (`pprof` / Pyroscope), and browser client performance reports. Telemetry is off by default and incurs zero overhead until enabled.

## Options and endpoints

| Flag | Environment variable | Applies to | Default / behavior |
| --- | --- | --- | --- |
| `--log-format text\|json` | `MOLCAJETE_LOG_FORMAT` | both | `text` (container images set `json`). JSON flattens event fields and includes the active `span`. |
| `--telemetry-listen ADDR` | `MOLCAJETE_TELEMETRY_LISTEN` | both | Disabled by default. Serves `/metrics` (Prometheus text) and `/healthz`. |
| `--profiling` | `MOLCAJETE_PROFILING` | both | Adds `/debug/pprof/profile` and `/debug/pprof/flamegraph` to the telemetry listener (Unix + `profiling` feature; no-op without `--telemetry-listen`; fails startup on Windows). |
| `--client-reports` | `MOLCAJETE_CLIENT_REPORTS` | gateway | Enables `POST /api/telemetry/client` and browser `molcajete_client_*` metrics. |
| | `RUST_LOG` | both | Defaults: `info,tower_http=warn,pprof=warn` (gateway), `info,pprof=warn` (`molcajeted`). |

Keeping `--telemetry-listen` on a separate port (`9100` for gateway, `9101` for `molcajeted` in `deploy/compose.yml` and `deploy/k8s/`) ensures reverse proxies never expose metrics or CPU profiles externally.

## CPU profiling (`pprof`)

When `--profiling` and `--telemetry-listen` are active on Unix:

| Endpoint | Query parameters | Content type / output |
| --- | --- | --- |
| `/debug/pprof/profile` | `seconds` (`1–300`, default `10`), `frequency` Hz (`1–1000`, default `99`) | `application/octet-stream` (pprof protobuf for `go tool pprof` / Pyroscope) |
| `/debug/pprof/flamegraph` | `seconds` (`1–300`, default `10`), `frequency` Hz (`1–1000`, default `99`) | `image/svg+xml` (SVG flamegraph) |

```sh
curl -o gw.svg 'http://127.0.0.1:9100/debug/pprof/flamegraph?seconds=30'
curl -o daemon.pb 'http://127.0.0.1:9101/debug/pprof/profile?seconds=30&frequency=199'
go tool pprof -http=:0 daemon.pb
```

Notes:
- Only one profile runs at a time per process (concurrent requests return `409 Conflict`).
- Unix release archives and container images are built with `[profile.profiling]` (`debug = "line-tables-only"`) so inlined Rust frames resolve to source lines without replacing binaries, and incur zero sampling overhead while `profiling = false`.
- When `telemetry_listen` is configured at startup, `profiling = true` / `false` in `molcajeted.toml` or `gateway.toml` can be toggled live via `SIGHUP` (`404 Not Found` while disabled).
- Symbolization loads binary line tables (~150 MiB RSS on first profile) and buffers samples in `/tmp`.
- Idle processes produce empty profiles (omitted by Pyroscope).

## Prometheus metrics

Both binaries export `molcajete_build_info{service, version}` (`service="gateway"` or `"molcajeted"`, value `1`).

Histogram bucket families (`crates/telemetry/src/lib.rs`):
- Default latencies: `0.25 ms` to `10 s` (`0.00025, 0.0005, 0.001, 0.002, 0.004, 0.008, 0.016, 0.033, 0.066, 0.1, 0.25, 0.5, 1, 2.5, 5, 10`)
- `*_duration_seconds`: `1 s` to `8 h` (`28800`)
- `*_interval_seconds`: `5 ms` to `1 s` (includes `0.014`, `0.02`, `0.03`, `0.04`, `0.06` boundaries near 60/30/15 fps)
- `*_bytes`: `256 B` to `16 MiB`
- `*_fps`: `1` to `144`
- `*_ops`, `*_frames`, `*_images`: `0` to `1024`

### `molcajeted` metrics

| Metric | Type | Labels | Meaning |
| --- | --- | --- | --- |
| `molcajeted_connections_active` | Gauge | `protocol` | Active owner connections (`vnc`, `ssh`, `rdp`, `rdp-relay`). |
| `molcajeted_connections_total` | Counter | `protocol`, `result` | Ended connections by `result`: `ok`, `error`, `handshake_failed`, `unsupported` (`protocol="unknown"` if early failure). |
| `molcajeted_session_duration_seconds` | Histogram | `protocol` | Session duration. |
| `molcajeted_joined_users_active` | Gauge | `protocol` | Active share-link and shadowing viewers (each maintains its own `Display`). |
| `molcajeted_sessions_detached` | Gauge | `protocol` | Detached sessions currently held in memory awaiting resume. |
| `molcajeted_sessions_expired_total` | Counter | `protocol` | Detached sessions dropped after grace timeout or `--resume-max-detached` overflow. |
| `molcajeted_sessions_resumed_total` | Counter | `protocol`, `from` | Resumed sessions (`from="detached"` or `from="attached"` takeover). |
| `molcajeted_sent_bytes_total` | Counter | `protocol` | Bytes written to the gateway socket. |
| `molcajeted_socket_write_seconds` | Histogram | `protocol` | Blocking time writing to the gateway (backpressure indicator). |
| `molcajeted_remote_received_bytes_total` | Counter | `protocol` | Bytes read from remote target (`rdp`, `rdp-relay`, `vnc`). |
| `molcajeted_remote_frames_total` | Counter | `protocol` | `rdp` Frame Marker ends (zero for classic bitmap-only servers; EGFX uses `molcajeted_rdp_gfx_frames_total`). |
| `molcajeted_remote_writes_total` | Counter | `protocol`, `cause` | `rdp` TLS writes to server by `cause`: `response`, `input`, `other`. |
| `molcajeted_remote_decode_seconds` | Histogram | `protocol` | `rdp` PDU decode + copy into `Display` on the session loop. |
| `molcajeted_frame_flush_seconds` | Histogram | `protocol` | Total CPU time per `Display::flush`. |
| `molcajeted_flush_phase_seconds` | Histogram | `protocol`, `phase` | CPU time per flush phase: `video`, `scroll`, `moves`, `pixels`, `refine`. |
| `molcajeted_copies_total` | Counter | `protocol`, `phase` | `copy` instructions emitted by `scroll` and `moves` detection. |
| `molcajeted_frames_total` | Counter | `protocol` | `sync` frames sent. |
| `molcajeted_frame_encoded_bytes` | Histogram | `protocol` | Encoded image bytes per frame. |
| `molcajeted_frame_images` | Histogram | `protocol` | Encoded images per frame (excluding fills/copies). |
| `molcajeted_frame_interval_seconds` | Histogram | `protocol` | Inter-frame interval within active runs (gaps >= 1 s omitted). |
| `molcajeted_client_ack_seconds` | Histogram | `protocol` | Time from sending `sync` to receiving client's `sync` reply (network + browser). |
| `molcajeted_client_apply_seconds` | Histogram | `protocol` | Client-reported `apply-us` decode/draw time (excluding earlier-frame queueing). |
| `molcajeted_client_ack_wait_seconds` | Histogram | `protocol` | Time an arrived `sync` reply waited for the session loop. |
| `molcajeted_unacked_frames` | Histogram | `protocol` | In-flight unacknowledged frames when sending a frame. |
| `molcajeted_image_encode_seconds` | Histogram | `protocol`, `format` | Encode duration per rectangle (`png`, `jpeg`, `zstd`). |
| `molcajeted_image_encoded_bytes` | Histogram | `protocol`, `format` | Encoded byte size per rectangle (`png`, `jpeg`, `zstd`). |
| `molcajeted_image_bytes_total` | Counter | `protocol`, `format` | Total encoded image bytes (`png`, `jpeg`, `zstd`). |
| `molcajeted_image_pixels_total` | Counter | `protocol`, `format` | Total pixels encoded (`png`, `jpeg`, `zstd`). |
| `molcajeted_video_streams_total` | Counter | `codec`, `mode` | Video stream starts (`codec`: `av1`, `h265`, `h264`; `mode`: `auto`, `full-screen`). |
| `molcajeted_video_failures_total` | Counter | | Video encoder errors (3 in one session disables video mode). |
| `molcajeted_video_encode_seconds` | Histogram | `codec`, `mode`, `key` | Per-frame video encode time (`key`: `true` \| `false`). |
| `molcajeted_video_encode_phase_seconds` | Histogram | `codec`, `phase` | Steps of an ffmpeg video encode: `convert` (RGBA to YUV of the changed rectangles), `copy` (handing the picture to the writer thread), `wait` (until the packet is back); these add up to the encode time. `pipe` is the writer thread putting the picture into ffmpeg's stdin and overlaps `wait`. |
| `molcajeted_video_frame_bytes` | Histogram | `codec`, `mode`, `key` | Per-frame video payload bytes. |
| `molcajeted_video_frames_skipped_total` | Counter | `codec` | Frames dropped by rate control (e.g. VideoToolbox). |
| `molcajeted_video_bitrate_raises_total` | Counter | `codec` | Bitrate increases from encoder skip starvation or congestion recovery. |
| `molcajeted_video_bitrate_drops_total` | Counter | `codec` | Bitrate reductions triggered by client/network backpressure. |
| `molcajeted_rdp_gfx_frames_total` | Counter | | MS-RDPEGFX frames decoded and acknowledged by the daemon. |
| `molcajeted_rdp_gfx_frame_decode_seconds` | Histogram | | Decode duration on the `rdp-gfx` thread before acknowledging to the RDP server. |
| `molcajeted_rdp_gfx_pixels_total` | Counter | `codec` | Pixels decoded on EGFX (`avc420`, `avc444`, `progressive`, `remotefx`, `clearcodec`, `planar`, `uncompressed`, `alpha`). |
| `molcajeted_egfx_passthrough_sessions` | Gauge | | RDP sessions currently passing MS-RDPEGFX H.264 straight to the browser. |
| `molcajeted_egfx_passthrough_frames_total` | Counter | | Frames forwarded via EGFX passthrough. |
| `molcajeted_egfx_passthrough_bytes_total` | Counter | | Bytes forwarded via EGFX passthrough. |
| `molcajeted_egfx_passthrough_restarts_total` | Counter | | New passthrough streams asked for after the client's decoder failed (iPadOS takes it away from an app in the background). |
| `molcajeted_egfx_passthrough_switches_total` | Counter | `to`, `reason` | Passthrough mode transitions (`to`: `server_decode` \| `passthrough`; `reason`: `viewer_joined` (only when a joined user or recording cannot be served by the side decoder: pre-V10.3 server, no local H.264 decoder, or the side decoder failed or fell behind), `client_rejected_stream` (the decoder of a visible page failed three times within 60 s, not counting failures as the page is hidden or shown, or the server cannot reset the channel), `client_unsupported`, `disallowed_before_activation`, `no_viewers_left`, `other`). |

### `molcajete-gateway` metrics

| Metric | Type | Labels | Meaning |
| --- | --- | --- | --- |
| `molcajete_gateway_tunnels_active` | Gauge | `connection`, `protocol` | Currently open WebSocket tunnels. |
| `molcajete_gateway_tunnels_total` | Counter | `connection`, `protocol`, `status` | Closed tunnels by decimal Guacamole status code. |
| `molcajete_gateway_tunnels_rejected_total` | Counter | `reason` | Pre-handshake rejections: `unknown_connection`, `credentials`, `join`, `ironrdp_grant`. |
| `molcajete_gateway_tunnels_resumed_total` | Counter | `connection`, `protocol` | Tunnels reattached to a held `molcajeted` session (`resumed=true`). |
| `molcajete_gateway_tunnel_duration_seconds` | Histogram | `connection`, `protocol` | Tunnel lifetime. |
| `molcajete_gateway_handshake_seconds` | Histogram | `connection`, `protocol` | Daemon handshake duration (including target connect). |
| `molcajete_gateway_handshake_failures_total` | Counter | `connection`, `protocol` | Failed daemon handshakes. |
| `molcajete_gateway_relayed_bytes_total` | Counter | `connection`, `protocol`, `direction` | Bytes relayed (`to_browser` as read from daemon, `to_guacd`). |
| `molcajete_gateway_recording_failures_total` | Counter | `connection`, `protocol` | Sessions rejected because recording file creation failed. |
| `molcajete_gateway_sessions_ended_total` | Counter | `reason` | Sessions terminated by gateway (`admin`, `user_disabled`, `user_deleted`, `access_revoked`, `owner_left`, `link_revoked`). |
| `molcajete_gateway_audit_write_failures_total` | Counter | | Audit rows that failed to persist to DB (still logged to stdout). |
| `molcajete_gateway_history_write_failures_total` | Counter | | Connection history rows that failed to persist to DB. |
| `molcajete_gateway_logins_throttled_total` | Counter | `reason` | Refused sign-ins (`address`, `username`, `busy`, `code`). |
| `molcajete_gateway_mfa_failures_total` | Counter | | Failed TOTP, recovery-code, or WebAuthn passkey verifications. |
| `molcajete_gateway_ldap_requests_total` | Counter | `outcome` | LDAP attempts (`accepted`, `unknown_user`, `wrong_password`, `directory_unavailable`, `directory_error`). |
| `molcajete_gateway_ldap_request_seconds` | Histogram | | End-to-end LDAP sign-in latency. |
| `molcajete_gateway_header_auth_refusals_total` | Counter | `reason` | Proxy auth refusals (`keys_unavailable`, `invalid_token`, `no_subject`, `no_username`, `invalid_username`, `disabled`, `not_allowed`, `username_taken`). |
| `molcajete_gateway_plugin_sessions_active` | Gauge | `plugin`, `protocol` | Currently active external plugin sessions. |
| `molcajete_gateway_plugin_sessions_total` | Counter | `plugin`, `protocol`, `outcome` | Ended external plugin sessions (`closed`, `heartbeat_timeout`, `terminated`). |
| `molcajete_gateway_plugin_session_duration_seconds` | Histogram | `plugin`, `protocol` | External plugin session lifetime. |
| `molcajete_gateway_plugin_session_create_seconds` | Histogram | `plugin`, `protocol`, `outcome` | `POST /internal/sessions` call latency (`ok`, `error`). |
| `molcajete_gateway_plugin_rtt_seconds` | Histogram | `plugin`, `protocol` | Client-reported plugin session RTT from heartbeats. |
| `molcajete_gateway_plugin_ws_active` | Gauge | `plugin` | Currently active proxied plugin WebSocket connections. |
| `molcajete_gateway_plugin_ws_relayed_bytes_total` | Counter | `plugin`, `direction` | Bytes relayed on proxied plugin WebSockets (`to_plugin`, `to_browser`). |
| `molcajete_gateway_plugin_ws_failures_total` | Counter | `plugin` | Failed upstream plugin WebSocket upgrades. |

### Browser client reports

With `--client-reports`, the browser posts batched 1-second samples every 10 s (or 60 samples, and on close) to `POST /api/telemetry/client` (max 120 samples). All 13 metrics are histograms labeled with `connection`, `mode` (`worker` | `main` | `unknown`), `browser` (`chromium` | `firefox` | `safari` | `other`), and `device` (`desktop` | `tablet` | `mobile`):

| Metric | Meaning |
| --- | --- |
| `molcajete_client_frame_lag_seconds` | Time from `sync` arrival to applying and acknowledging the frame (excludes background/hidden page time). |
| `molcajete_client_frame_receive_seconds` | Time from a frame's first visible draw instruction to its `sync`. |
| `molcajete_client_frame_present_seconds` | Time from applying a frame to completing its `requestAnimationFrame` canvas composite. |
| `molcajete_client_image_decode_seconds` | Combined per-image decode time (browser + wasm). |
| `molcajete_client_browser_image_decode_seconds` | Browser decode time (`ImageDecoder` / `createImageBitmap`, including queue wait). |
| `molcajete_client_wasm_image_decode_seconds` | In-wasm decode time (`zimage`, seek/fallback PNG and JPEG). |
| `molcajete_client_video_decode_seconds` | WebCodecs `VideoDecoder` time from chunk submission to `output` callback. |
| `molcajete_client_image_upload_seconds` | 2D canvas staging (when used) + `texSubImage2D` upload + GPU draw per image/video frame. |
| `molcajete_client_images_ops` | Images decoded per second. |
| `molcajete_client_rtt_seconds` | Gateway tunnel ping round-trip time. |
| `molcajete_client_frames_fps` | Applied frames per second. |
| `molcajete_client_queued_ops` | Queued operations awaiting decode/apply. |
| `molcajete_client_receive_rate_bytes` | Tunnel receive throughput (bytes/s). |

## Logs and session correlation

With `--log-format json`, every stdout line is a JSON object with `message`, flattened fields, and `span` fields:
- **Gateway tunnel span**: `tunnel_id`, `connection`, `session`, `peer`, `user`.
- **`molcajeted` connection span**: `id`, `protocol`, `peer`.

Because `client report` includes the gateway's `tunnel_id` and `guacd_id` (matching `molcajeted`'s `span.id` while the session is active or within 2 minutes of close), you can correlate browser, gateway, and daemon records in Loki:

```logql
{namespace="molcajete", container="gateway"} | json | message="client report" | guacd_id="$abcd..."
{namespace="molcajete", container="molcajeted"} | json | message="display summary" | span_id="$abcd..."
```

Useful debug logging for deep RDP frame-by-frame tracing (`pipeline frame decoded`, `pipeline frame content`, `pipeline frames drawn`, `frame sent`, `passthrough frame sent`, `frame acknowledged`):

```sh
RUST_LOG=info,pprof=warn,molcajete_daemon::rdp=debug,molcajete_daemon::display=debug
```

Audit events are emitted simultaneously to stdout with `target="audit"` (`entry`, `action`, `actor`, `actor_id`, `source`, `target_type`, `target_id`, `target_name`, `changes` with `[redacted]` secrets) before database insertion:

```logql
{namespace="molcajete", container="gateway"} | json | target="audit" | action="login.failure"
```

## Finding bottlenecks

### PromQL recipes

```promql
# p95 server frame build time
histogram_quantile(0.95, sum by (le, protocol) (rate(molcajeted_frame_flush_seconds_bucket[5m])))

# CPU cores per flush phase (video / scroll / moves / pixels / refine)
sum by (phase) (rate(molcajeted_flush_phase_seconds_sum[5m]))

# Image throughput (Mpx/s) and bytes/pixel by format
sum by (format) (rate(molcajeted_image_pixels_total[5m])) / 1e6
sum by (format) (rate(molcajeted_image_bytes_total[5m])) / sum by (format) (rate(molcajeted_image_pixels_total[5m]))

# End-to-end ack vs RTT, frame arrival, and browser lag
histogram_quantile(0.95, sum by (le) (rate(molcajeted_client_ack_seconds_bucket[5m])))
histogram_quantile(0.95, sum by (le) (rate(molcajete_client_rtt_seconds_bucket[5m])))
histogram_quantile(0.95, sum by (le) (rate(molcajete_client_frame_receive_seconds_bucket[5m])))
histogram_quantile(0.95, sum by (le) (rate(molcajete_client_frame_lag_seconds_bucket[5m])))

# Share of frames > 40 ms apart (stutter)
1 - sum(rate(molcajeted_frame_interval_seconds_bucket{protocol="rdp", le="0.04"}[1m]))
  / sum(rate(molcajeted_frame_interval_seconds_count{protocol="rdp"}[1m]))
```

### Troubleshooting guide

| Symptom | Likely bottleneck | Next step |
| --- | --- | --- |
| High `frame_flush` p95 | `molcajeted` CPU | Check `flush_phase_seconds` (`scroll`, `moves`, `pixels`, `video`), then inspect the `molcajeted` Pyroscope flamegraph. |
| High `phase="pixels"` with `format="png"` | Lossless PNG fallback | Verify `image/x-molcajete-zstd-v1` in `connection established`, `--image-zstd`, and whether connection recording is enabled without `record-molcajete-formats`. |
| `video_encode_seconds` > frame interval | Slow software video encoder | Check `video encoders` log at startup for hardware encoder availability or compare `codec` labels. |
| High `remote_decode_seconds` | RDP server decode on `molcajeted` | Check `molcajeted_rdp_gfx_frame_decode_seconds` and whether EGFX H.264 passthrough (`molcajeted_egfx_passthrough_sessions`) is active. |
| High `client_ack` with low `client_frame_lag` | Network or reverse proxy | Inspect `client_rtt`, `client_frame_receive`, proxy buffering, and `molcajeted_socket_write_seconds`. |
| High `client_frame_lag` & `queued_ops` | Browser decode / WebGL upload | Split by `browser`, `device`, and `mode` (`worker` vs `main`) and inspect browser DevTools Performance traces. |

## Grafana Alloy and dashboard

- **Scraping (`deploy/observability/molcajete.alloy`)**: discovers pods labeled `app.kubernetes.io/name=molcajete` with port named `telemetry`, sets `service_name` to `molcajete/gateway` or `molcajete/molcajeted`, scrapes `/metrics` and `/debug/pprof/profile` every `15s` (`profile.process_cpu`), and writes to Prometheus and Pyroscope. Add a static target (`host.orb.internal:9101`) when running `molcajeted` natively on macOS.
- **Dashboard (`deploy/observability/grafana-dashboard.json`, *Molcajete Performance*)**: 40 panels across 6 rows (*Overview*, *Server frame pipeline*, *Client and network*, *Gateway*, *CPU profiles*, *Session logs*), filtered by `protocol`, `browser`, and `device`. Expects datasource UIDs `prometheus`, `loki`, and `pyroscope`, plus Loki labels `namespace="molcajete"`, `container="gateway|molcajeted"` and Pyroscope `service_name="molcajete/gateway|molcajeted"`.
