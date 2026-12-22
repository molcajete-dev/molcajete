# Deployment

How to build, run, secure, upgrade, and mix versions of `molcajete-gateway` and `molcajeted`. Every CLI flag, environment variable, and TOML setting is listed in [Configuration Reference](configuration.md); user and authentication setup is in [Authentication](authentication.md) and [Administration](administration.md); metrics and logging are in [Observability](observability.md).

## Topology and ports

```text
browser
  -> reverse proxy (HTTPS)               e.g. deploy/nginx.conf
  -> molcajete-gateway:8080              web UI, /api, /websocket-tunnel, /healthz
  -> molcajeted:4822 or guacd:4822       Guacamole protocol (unauthenticated TCP)
  -> remote targets                      VNC, RDP, SSH (molcajeted); also Telnet/K8s (guacd)
```

| Container / binary | Image / target | Ports | Notes |
| --- | --- | --- | --- |
| `molcajete-gateway` | `ghcr.io/molcajete-dev/molcajete-gateway` (`gateway`) | `8080` HTTP/WS, `9100` telemetry | Embeds the built UI (`--features embed-web`, overridable with `MOLCAJETE_STATIC_DIR`), manages DB & recordings. |
| `molcajeted` | `ghcr.io/molcajete-dev/molcajeted` (`daemon`) | `4822` Guacamole TCP, `9100` telemetry (`9101` in Compose/K8s) | Includes `ffmpeg` (`libsvtav1`, `libx265`, `libx264`). |

> [!CAUTION]
> The Guacamole protocol on port `4822` has **no authentication**. Bind `molcajeted` to loopback (`127.0.0.1`) or keep it on a private pod/bridge network reachable only by the gateway. Keep telemetry ports (`9100`/`9101`) behind the cluster or loopback so reverse proxies never expose `/metrics` or `/debug/pprof/*`.

## Container images (GHCR) and building from source

Prebuilt multi-architecture images (`linux/amd64`, `linux/arm64`) are published to GitHub Container Registry on every `v*` release tag:

```sh
docker pull ghcr.io/molcajete-dev/molcajete-gateway:latest
docker pull ghcr.io/molcajete-dev/molcajeted:latest
```

Verify an image's SLSA build provenance with the GitHub CLI:

```sh
gh attestation verify oci://ghcr.io/molcajete-dev/molcajete-gateway:latest --owner molcajete-dev
gh attestation verify oci://ghcr.io/molcajete-dev/molcajeted:latest --owner molcajete-dev
```

To build the images locally from source instead:

```sh
docker build --target gateway -t molcajete-gateway:local .
docker build --target daemon  -t molcajeted:local .
```

Anyone who distributes an image built this way also has to provide the source of its GPL packages, `ffmpeg` among them. `scripts/image-sources.py` collects the Debian source packages of an image; see [Development](development.md#licenses).

Image build details (`Dockerfile`):
- Build toolchain defaults: `RUST_VERSION=1.94`, `DEBIAN_SUITE=trixie`, `BUN_VERSION=1.4.0`, `WASM_BINDGEN_VERSION=0.2.130`, `CARGO_ABOUT_VERSION=0.9.3`.
- Default Cargo profile: `CARGO_PROFILE=release`. Pass `--build-arg CARGO_PROFILE=profiling` to keep line tables for `pprof` CPU flamegraph symbolization.
- `gateway` compiles with `--features embed-web`, works from `/etc/molcajete`, and starts with built-in defaults if `gateway.toml` is not mounted.
- Both images run on `debian:trixie-slim` as uid `10001` (`molcajete`) under `tini` as PID 1, default `MOLCAJETE_LOG_FORMAT=json`, and stop cleanly on `SIGTERM`.
- Building `molcajeted` requires a C compiler (`ring`, `libzstd-sys`). Compiling with `--features openh264` bundles OpenH264 (requires a C++ compiler) for built-in H.264 video fallback and non-macOS server-side EGFX H.264 decoding; the stock Docker images omit `openh264` and rely on `ffmpeg` for video encoding and browser-side WebCodecs (`video/x-molcajete-egfx-h264-v1`) for EGFX H.264 passthrough.

## Running

### Docker Compose (single host)

`deploy/compose.yml` starts `gateway` and `molcajeted` using the prebuilt GHCR images with SQLite on a named volume (`gateway-data:/var/lib/molcajete`), `MOLCAJETE_GUACD_HOST=molcajeted`, JSON logs, telemetry, and browser client reports enabled—with no configuration file required:

```sh
docker compose -f deploy/compose.yml up -d
docker compose -f deploy/compose.yml logs gateway | grep password   # initial generated admin password
open http://127.0.0.1:8080
curl -s http://127.0.0.1:9100/metrics | head      # gateway metrics
curl -s http://127.0.0.1:9101/metrics | head      # molcajeted metrics
```

To customize `gateway.toml`, copy `deploy/gateway.toml` to `deploy/gateway.local.toml` and uncomment the volume mount in `deploy/compose.yml`. To build images from local source instead of pulling GHCR, add `deploy/compose.build.yml`:

```sh
docker compose -f deploy/compose.yml -f deploy/compose.build.yml up -d --build
```

All ports bind to `127.0.0.1` only. Place a TLS reverse proxy in front before exposing to a network.

### Kubernetes

`deploy/k8s/` provides a Kustomize template running `gateway` and `molcajeted` (`ghcr.io/molcajete-dev/...:latest`) as two containers in one pod (`127.0.0.1:4822`):

1. Create a configuration file from `deploy/gateway.toml` with `[guacd] host = "127.0.0.1"`.
2. Store it in a Secret named `molcajete-config` (key `gateway.toml`), for example via Sealed Secrets, and reference it in `deploy/k8s/kustomization.yaml`:
   ```sh
   kubectl create secret generic molcajete-config -n molcajete \
     --from-file=gateway.toml=./gateway.toml --dry-run=client -o yaml \
     | kubeseal -o yaml > sealed-secret.yaml
   ```
3. Pin image tags in `deploy/k8s/kustomization.yaml` (or `deploy/k8s/deployment.yaml`) and customize `deploy/k8s/ingress.yaml` (defaults to `ingressClassName: tailscale`).
4. **Configure persistent storage and secrets (required)**:
   > [!WARNING]
   > `deploy/k8s/deployment.yaml` sets `readOnlyRootFilesystem: true` on `gateway` and mounts only `/etc/molcajete` (read-only) and `/tmp` (`emptyDir`). Without either mounting a writable PersistentVolume at `/var/lib/molcajete` (`MOLCAJETE_DATA_DIR`) **or** configuring an external PostgreSQL/MySQL `[database]` and explicit `[secrets]` / `MOLCAJETE_SECRET_KEY`, the gateway cannot create `molcajete.db`, `secret.key`, or recordings and will fail or lose state.
   - If using external PostgreSQL/MySQL, pass `MOLCAJETE_DATABASE_URL` and `MOLCAJETE_SECRET_KEY` via Secrets, and mount a PersistentVolume for `[recordings] directory` if recordings are enabled.
   - If running multiple gateway replicas, use PostgreSQL or MySQL, set `[auth.throttle] store = "database"`, share `[recordings] directory` via `ReadWriteMany` storage, and configure sticky sessions for live session sharing/ending (active sessions and share links live in each replica's memory).

Template behavior notes:
- `strategy: Recreate` ensures old and new gateway versions never share the database simultaneously during upgrades.
- `/tmp` uses a disk-backed `emptyDir` (`256Mi`) for `ffmpeg` scratch files and `pprof` samples.
- `gateway` probes `GET /healthz` on port `8080`; `molcajeted` binds `127.0.0.1` and probes `GET /healthz` on telemetry port `9101`.
- Gateway memory limit (`512Mi`) accounts for ~150 MiB needed when symbolizing CPU profiles (when running a `profiling` build); `molcajeted` CPU limit (`4`) bounds image/video encoding.
- With `[oidc]` or `[header_auth.jwt]`, pods require outbound HTTPS access to the provider's discovery/JWKS endpoints.

### Native release binaries and Linux (`systemd`)

Prebuilt release archives (`molcajete-v<version>-<target>.tar.gz` / `.zip`, with `molcajete-gateway` built using `--features embed-web` and `molcajeted`) are published on [GitHub Releases](https://github.com/molcajete-dev/molcajete/releases) alongside `SHA256SUMS.txt` and SLSA build provenance (`gh attestation verify <archive> --owner molcajete-dev`):

| Platform | Target | Package manager |
| --- | --- | --- |
| Linux x64 | `x86_64-unknown-linux-gnu` | Homebrew on Linux (`molcajete-dev/tap/molcajete`) or `.tar.gz` + `deploy/systemd/` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` | Homebrew on Linux (`molcajete-dev/tap/molcajete`) or `.tar.gz` + `deploy/systemd/` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `brew install molcajete-dev/tap/molcajete` |
| Windows x64 | `x86_64-pc-windows-msvc` | `scoop install molcajete` (`molcajete-dev/scoop-bucket`) or `.zip` |

For bare-metal Linux installations using `systemd`, see `deploy/systemd/molcajeted.service` and `deploy/systemd/molcajete-gateway.service` (also included in `systemd/` inside the Unix `.tar.gz` archive).

### Packaged service configuration and reload

Every packaged install keeps configuration in a user-owned location that survives upgrades and is read by the package's service wrapper.

#### Homebrew (`molcajete-dev/tap/molcajete` and `molcajete-gateway`)

| What | Details |
| --- | --- |
| Configuration directory | `$(brew --prefix)/etc/molcajete/` (`molcajeted.toml`, `gateway.toml`), seeded on first install if absent and never overwritten on `brew upgrade` |
| Full examples | `$(brew --prefix)/opt/molcajete/share/molcajete/{molcajeted,gateway}.example.toml` |
| Data directory | `$(brew --prefix)/var/lib/molcajete/` |
| Start / enable services | `brew services start molcajete` (daemon) and `brew install molcajete-dev/tap/molcajete-gateway && brew services start molcajete-gateway` (gateway) |
| Live reload (no restart) | `pkill -HUP -x molcajeted` / `pkill -HUP -x molcajete-gateway` |
| Full restart | `brew services restart molcajete` / `brew services restart molcajete-gateway` |

#### Linux `systemd` (release `.tar.gz`)

| What | Details |
| --- | --- |
| Configuration files | `/etc/molcajete/molcajeted.toml` and `/etc/molcajete/gateway.toml` (working directory `/etc/molcajete`), plus optional `EnvironmentFile`s `/etc/molcajete/molcajeted.env` and `/etc/molcajete/gateway.env` |
| Data directory | `/var/lib/molcajete/` (`StateDirectory=molcajete`, `ReadWritePaths=/var/lib/molcajete`) |
| Unit customization | Use drop-ins (`sudo systemctl edit molcajeted` / `sudo systemctl edit molcajete-gateway`) for service limits, extra `ReadWritePaths=`, or `MOLCAJETE_DATA_DIR` overrides |
| Live reload (no restart) | `sudo systemctl reload molcajeted` / `sudo systemctl reload molcajete-gateway` (calls `kill -HUP $MAINPID`) |
| Full restart | `sudo systemctl restart molcajeted` / `sudo systemctl restart molcajete-gateway` |

#### Windows (`scoop` and release `.zip`)

| What | Details |
| --- | --- |
| Configuration files | Scoop: `$(scoop prefix molcajete)\config\{molcajeted,gateway}.toml` (kept across updates via `persist`). Release `.zip`: next to `run-{molcajeted,gateway}.ps1` or `%ProgramData%\molcajete\{molcajeted,gateway}.toml`. [Windows services](#windows-services) read only their own copy, `%ProgramData%\molcajete\<service>\{molcajeted,gateway}.toml` |
| Data directory | Scoop: `$(scoop prefix molcajete)\data\`. Release `.zip`: `[server] data_dir` in `gateway.toml`. Windows service: `%ProgramData%\molcajete\<service>\data\` unless `data_dir` says otherwise |
| Wrapper scripts | `run-molcajeted.ps1` and `run-gateway.ps1` discover the config file automatically and only override keys passed as explicit script parameters |
| Live reload / restart | Press `Ctrl+Break` in an interactive console to reload runtime settings in place; as a Windows service, run `molcajeted service reload` / `molcajete-gateway service reload` |

#### Live reload scope (`SIGHUP` / `Ctrl+Break`)

| Binary | Applied in place without dropping sessions | Require restart (logged as warnings if changed) |
| --- | --- | --- |
| `molcajeted` | `video`, `ffmpeg`, `image_zstd`, `encode_threads`, `resume_timeout`, `resume_timeout_ssh`, `resume_max_detached`, `profiling` (when `telemetry_listen` is already set) | `bind_host`, `bind_port`, `log_format`, `telemetry_listen`, `profiling` (when `telemetry_listen` was unset) |
| `molcajete-gateway` | `[guacd]`, `[sharing]`, `[recordings]`, `[audit]`, `[history]`, `[api_tokens]`, `[telemetry] client_reports`, `[telemetry] profiling` (when `telemetry_listen` is already set), `[server]` (`binary_tunnel`, `trusted_proxies`, `public_url`), `[auth]` (`session_ttl_hours`, `mfa`, `webauthn`), `[oidc]`, `[ldap]`, `[header_auth]` | `[server]` (`listen`, `static_dir`, `data_dir`), `[database]`, `[secrets]`, `[auth.throttle]`, `[telemetry]` (`log_format`, `telemetry_listen`, and `profiling` when `telemetry_listen` was unset) |

### `molcajeted` natively on macOS (VideoToolbox)

Linux containers on macOS cannot access Apple's media engine. Running `molcajeted` natively on macOS enables hardware **VideoToolbox** encoding (H.265 and H.264) and server-side VideoToolbox H.264 decoding for EGFX while keeping the gateway in a container, cluster, or running natively:

```text
gateway (pod or local) -> host.orb.internal:4822 (or 127.0.0.1:4822) -> molcajeted (launchd agent on Mac)
```

**Recommended (Homebrew):**

```sh
brew install molcajete-dev/tap/molcajete
brew services start molcajete
grep '"video encoders"' "$(brew --prefix)/var/log/molcajeted.log" | tail -1
```

Edit `$(brew --prefix)/etc/molcajete/molcajeted.toml` to change settings such as `bind_host` (for example to listen on a Tailnet address) or `telemetry_listen`, then run `pkill -HUP -x molcajeted` for hot-reloadable settings or `brew services restart molcajete` after changing `bind_host`/`bind_port`. To run the gateway as a Homebrew service too, install `molcajete-dev/tap/molcajete-gateway` and edit `$(brew --prefix)/etc/molcajete/gateway.toml`.

**From source (with `launchd` plist):**

1. Build and install the binary and Homebrew `ffmpeg` (for software AV1 / fallback):
   ```sh
   cargo build --profile profiling -p molcajete-daemon
   install -m 755 target/profiling/molcajeted ~/.local/bin/molcajeted
   brew install ffmpeg
   ```
2. Copy `molcajeted.example.toml` to `~/.config/molcajete/molcajeted.toml` (with `video = ["h265", "h264", "av1"]`), copy `deploy/macos/io.molcajete.molcajeted.plist` to `~/Library/LaunchAgents/`, replace `/Users/USER`, and bootstrap it:
   ```sh
   mkdir -p ~/.config/molcajete ~/Library/Logs/molcajete
   launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/io.molcajete.molcajeted.plist
   grep '"video encoders"' ~/Library/Logs/molcajete/molcajeted.log | tail -1
   ```
   Reload runtime settings with `launchctl kill SIGHUP gui/$(id -u)/io.molcajete.molcajeted`, or restart after upgrading the binary with `launchctl kickstart -k gui/$(id -u)/io.molcajete.molcajeted`.
3. Point the gateway at `host.orb.internal:4822` (if `gateway` runs in a container) or `127.0.0.1:4822` (if `gateway` runs natively on macOS).

macOS notes:
- The Homebrew formula's default `molcajeted.toml` sets `video = ["h265", "h264", "av1"]` so VideoToolbox hardware H.265/H.264 is chosen ahead of software AV1, and both the Homebrew service and `launchd` plist add Homebrew's `bin` directory to `PATH` so `ffmpeg` is found without overriding `ffmpeg` in `molcajeted.toml`.
- `molcajeted` binds to `127.0.0.1` by default (OrbStack forwards `host.orb.internal` to Mac loopback, including telemetry port `9101`).
- Remote targets are resolved from the Mac (use LAN/Tailnet addresses rather than cluster DNS; `host.orb.internal:5900` reaches macOS Screen Sharing).
- `launchd` does not rotate `StandardOutPath`; truncate or configure `/etc/newsyslog.d/` periodically.

### Natively on Windows (NVENC, QSV, AMF)

Running `molcajeted` natively on Windows gives `ffmpeg` access to GPU hardware encoders (NVENC, QSV, AMF) unavailable inside WSL or containers.

1. Install via Scoop or extract the release `.zip`:
   ```powershell
   scoop bucket add molcajete https://github.com/molcajete-dev/scoop-bucket
   scoop install molcajete
   scoop install ffmpeg
   ```
   Scoop seeds `molcajeted.toml` (defaulting to `video = ["h265", "h264", "av1"]`) and `gateway.toml` under its persisted `config\` directory.
   Or extract `molcajete-v<version>-x86_64-pc-windows-msvc.zip` from [GitHub Releases](https://github.com/molcajete-dev/molcajete/releases) (includes `run-molcajeted.ps1`, `run-gateway.ps1`, and example configs).
   To build from source instead:
   ```sh
   cargo build --release -p molcajete-gateway --features embed-web
   cargo build --release -p molcajete-daemon
   # or cross-compile from Linux:
   rustup target add x86_64-pc-windows-gnu
   cargo build --release --target x86_64-pc-windows-gnu -p molcajete-gateway -p molcajete-daemon
   ```
2. Edit `molcajeted.toml` / `gateway.toml` (under Scoop's persisted `config\` directory, next to the scripts, or under `%ProgramData%\molcajete\`) and start via `run-molcajeted.ps1` / `run-gateway.ps1`, or ensure a hardware-enabled `ffmpeg` is in `PATH`.
3. To run at boot, install the binaries as [Windows services](#windows-services). In a console, both exit cleanly on `Ctrl+C` and reload runtime settings on `Ctrl+Break`.

#### Windows services

Both binaries install themselves as services, without a wrapper such as NSSM or WinSW. Run these from an elevated terminal:

```powershell
molcajeted service install --config .\molcajeted.toml
molcajete-gateway service install --config .\gateway.toml
```

| Command | What it does |
| --- | --- |
| `service install` | Installs or updates the service from this executable, then starts it |
| `service start`, `stop`, `status` | Controls the service. A stop takes at most about 10 s, also with open connections |
| `service reload` | Applies the [live-reloadable settings](#live-reload-scope-sighup--ctrlbreak) without ending sessions |
| `service uninstall` | Removes the service and its executables; keeps configuration, data and logs |

| What | Where |
| --- | --- |
| Executables | `%ProgramFiles%\molcajete\<service>\`, copied by `install` |
| Configuration | `%ProgramData%\molcajete\<service>\molcajeted.toml` or `gateway.toml` |
| Working directory | `%ProgramData%\molcajete\<service>\data\`; relative paths in the configuration, and the gateway's default `data_dir`, are below it |
| Logs | `%ProgramData%\molcajete\<service>\logs\`, one file a day, 14 kept. The gateway's initial admin password is here |

- **Account**: each service runs as its own virtual account, `NT SERVICE\<service>`, not as `LocalSystem`. It can write only its data and logs. Grant it access to any other path in the configuration, such as `drive-path`: `icacls D:\drives /grant "NT SERVICE\molcajeted:(OI)(CI)M"`. It cannot read a user's profile.
- **ffmpeg**: `molcajeted service install` copies the configured `ffmpeg`, or the one in `PATH`, next to the service, so that no user-writable program runs as the service. `--ffmpeg <path>` uses an existing one in place; repeat it on every update.
- **Updates**: `scoop update` does not change the installed service. Run `service install` again from the new version; it keeps the configuration and dependencies, and copies ffmpeg again.
- **Configuration**: `--config` copies the file and keeps the previous one as `.bak`. Without it, the configuration already in place stays in use. Later changes belong in the service's copy, edited as an administrator; changes to the original have no effect.
- **Scoop's `gateway.toml`**: it sets `data_dir` to a directory in your profile, which the service cannot access. Install from a copy without that line, so that the data goes to the service's own directory.
- **Start order**: `--depends-on Tailscale` starts the service after Tailscale, for a Tailscale bind address. After a failed start, Windows tries again after 5, 30 and then every 60 seconds.
- **Several instances**: `service --name <name> install` installs another one under its own name and directories.
- **From NSSM or WinSW**: remove the old service first, then install with its configuration. For the gateway, stop it and copy its data directory, including `secret.key`, to the new one before starting to use it.
- **Firewall**: `install` adds no rule; allow the port yourself if other hosts connect.

Windows differences:
- **Drive folders** (`drive-path`) must reside on a local drive letter (`C:\ProgramData\molcajete\drives\<connection>`); UNC network shares (`\\server\share`) are rejected, symlinks/junctions are blocked, and `create-drive-path` inherits parent ACLs (restrict the parent directory ACL to the service user).
- **`secret.key`** (`<data_dir>\secret.key`) is created without restricted ACLs; lock it down after first start (`icacls secret.key /inheritance:r /grant:r "%USERNAME%:F"`).
- **`--profiling` is unavailable** (`SIGPROF` is Unix-only; passing `--profiling` fails startup). Metrics and logs work normally.
- **Smart App Control / WDAC** may block unsigned executables.

### `molcajeted` shared drive storage

For RDP connections with `enable-drive`, place `drive-path` on a persistent directory per connection (e.g. `/var/lib/molcajete/drives/<connection>`). Mount it as a volume in container deployments (and use `ReadWriteMany` across multiple `molcajeted` replicas). Files remain until deleted manually or by users.

## Reverse proxy

`deploy/nginx.conf` and `deploy/nginx.upstream.inc` show an edge nginx reverse proxy in front of a Tailscale ingress. Any reverse proxy in front of `molcajete-gateway` must satisfy:

- **WebSocket upgrades**: pass `Upgrade` and `Connection` headers on `/websocket-tunnel`, disable buffering (`proxy_buffering off`), and use a long idle timeout (e.g. `3600s`).
- **Subprotocol header**: pass `Sec-WebSocket-Protocol` in both directions (`molcajete-binary-v1, guacamole`). Dropping it on the request forces text mode; dropping it on the response breaks the browser WebSocket handshake.
- **Disable WebSocket compression**: do not negotiate `permessage-deflate` on `/websocket-tunnel` (payloads are already compressed).
- **Host, Origin, and Authorization**: forward `Host` (or `X-Forwarded-Host`) and `Authorization` unchanged. The gateway rejects state-changing cookie requests and cookie-authenticated tunnels whose `Origin` does not match the host.
- **HTTPS**: pass `X-Forwarded-Proto: https` so session cookies receive the `Secure` attribute.
- **Client IP forwarding**: list the TCP peer proxy (or ingress pod CIDR) in `[server] trusted_proxies`. Set `X-Real-IP` and overwrite (do not append) `X-Forwarded-For` at the edge proxy to `$remote_addr`. Without `trusted_proxies`, all users share one per-address sign-in throttle bucket.

## Secrets and key rotation

Connection credentials (passwords, private keys, passphrases, tokens) and user TOTP secrets are encrypted in the database with AES-256-GCM (`enc:v1:<key-id>:...`):

- **Key format**: 32 random bytes encoded in base64 (`openssl rand -base64 32`).
- **Precedence**: `MOLCAJETE_SECRET_KEY` → `[secrets] key_file` → `[secrets] key` → auto-generated `<data_dir>/secret.key` (`0600` on Unix).
- **Backup rule**: back up the key alongside the database, stored separately. If the database already contains `enc:v1:` secrets and the configured key is missing or mismatched, the gateway refuses to start with the required `key=<id>`.

### Rotating the secret key

1. Generate a new key and configure it as the primary key while keeping the old key in `previous_key_files` / `previous_keys`:
   ```toml
   [secrets]
   key_file = "/run/secrets/molcajete-secret-key-2"
   previous_key_files = ["/run/secrets/molcajete-secret-key"]
   ```
2. Restart all gateway replicas so new writes use the new key while old values still decrypt.
3. Re-encrypt all existing connection credentials and TOTP secrets in one transaction:
   ```sh
   molcajete-gateway --config gateway.toml rotate-key
   ```
4. Remove `previous_key_files` / `previous_keys`, restart, and back up the new key. (Note: rotating the key invalidates stateless resume keys for currently held `molcajeted` sessions until they expire.)

## Upgrading and migrations

The gateway ships `web/dist` and applies pending SQL migrations automatically at startup (for SQLite, PostgreSQL, and MySQL/MariaDB) and before running subcommands. **There are no down migrations—always back up the database (and secret key) before upgrading.**

| Migration | Changes |
| --- | --- |
| `20261125000000_init` | `molcajete_user`, `molcajete_connection`, `molcajete_connection_parameter`, `molcajete_connection_permission`, `molcajete_session`. |
| `20261126000000_groups_roles_folders` | Replaces `molcajete_user.is_admin` with `role`; adds `molcajete_group`, `molcajete_group_member`, `molcajete_connection_group` (folders), `parent_id` on connections, and group/folder permission tables. **Older binaries cannot run after this migration.** |
| `20261126000100_recordings` | `molcajete_connection_attribute` and `molcajete_recording`. |
| `20261126000200_oidc` | `molcajete_user_identity`, `molcajete_oidc_login`, `molcajete_session.id_token`. |
| `20261127000000_audit_log` | `molcajete_audit_log`. |
| `20261127000200_connection_history` | `molcajete_connection_history`. |
| `20261127000300_api_tokens` | `molcajete_api_token` and `molcajete_session_ticket`. |
| `20261127000400_connection_handshake_timeout` | Adds `molcajete_connection.guacd_handshake_timeout`. |
| `20261128000000_on_demand_recordings` | Adds `session_id` and `started_by` to `molcajete_recording`. |
| `20261202000000_totp` | Adds TOTP columns on `molcajete_user`, `mfa_required` on `molcajete_group`, `molcajete_recovery_code`, and `molcajete_mfa_login`. |
| `20261203000000_webauthn` | Adds `molcajete_webauthn_credential` and `molcajete_webauthn_ceremony`. |
| `20261203000100_signin_throttle` | Adds `molcajete_signin_failure`, `molcajete_signin_known`, and `molcajete_signin_lockout`. |

Upgrade notes:
- **Plaintext credential sealing**: on every startup, `seal_plaintext_secrets` encrypts any plaintext connection credentials in one transaction. Rolling back to a gateway before credential encryption requires restoring the pre-upgrade database backup.
- **Strict config parsing**: older gateway versions reject newer config sections (`[oidc]`, `[ldap]`, `[header_auth]`, `[recordings]`, `[audit]`, `[secrets]`, `[history]`, `[api_tokens]`, `[sharing]`, `[auth.throttle]`, `[auth.mfa]`, `[auth.webauthn]`). Roll back `gateway.toml` together with the binary if downgrading.

## Mixed versions and stock Guacamole

`molcajete-client`, `molcajete-gateway`, and `molcajeted` negotiate every extension per session and fall back cleanly when paired with older versions or stock Apache Guacamole (`guacd` / `guacamole-common-js`):

| Feature | Requirements | Fallback with older or stock peers |
| --- | --- | --- |
| **Binary tunnel** (`molcajete-binary-v1`) | Client + gateway (WS subprotocol); gateway + `molcajeted` (`molcajete-binary` arg) | Client+gateway new with `guacd`: gateway transcodes base64 → binary (`framing="transcoded"`). Older gateway or stock client: `text` protocol. |
| **zstd images** (`image/x-molcajete-zstd-v1`) | Client + `molcajeted` (any gateway relays) | Falls back to PNG (`?png` or `--image-zstd false` disables). |
| **Video mode** (`video/av1`, `h265`, `h264`) | Client + `molcajeted` (any gateway relays) | Falls back to PNG/JPEG images (`--video none` disables). |
| **EGFX H.264 passthrough** (`video/x-molcajete-egfx-h264-v1`) | Client (`VideoDecoder` + `VideoFrame.copyTo`) + `molcajeted` (gateway strips when recording) | Falls back to server-side EGFX decode + images/video mode (or bitmap updates). |
| **Apply-time pacing** (`apply-us`) | Client + `molcajeted` (any gateway relays) | Stock/older clients omit reply; `molcajeted` paces by smoothed `sync` RTT. |
| **Session resume** (`molcajete-resume`) | Browser (`localStorage`/Web Locks) + gateway (`[secrets]`) + `molcajeted` | Stock `guacd`, one-time tickets, and IronRDP end sessions on disconnect. |
| **RDP resize/DPI & display control** | Client + gateway (`param.dpi`, `param.resize-method`) + `molcajeted` | Stock `guacd`: changes take effect on next connect; menu controls remain enabled. |
| **Desktop & terminal key bars** | Web UI + `molcajete-client` (`shift`/`meta` held modifiers); gateway (`desktop-key-bar` attribute) | Older gateway rejects saving `desktop-key-bar`; per-session toggle still works. |
| **SSH jump hosts** | `molcajeted` (`jump-hosts` / `jump-host-*` params) | Stock `guacd` ignores parameters and connects directly (usually failing). |
| **File transfer extensions** (`get-error`, `size=`, `max-file-size`) | `molcajeted` + `molcajete-client` | Stock `guacd`: transfers work without sizes, allowed-direction flags, `get-error`, or `max-file-size`. |
| **Session sharing & shadowing** | Gateway + web UI + join-capable daemon (`select,$id`) | Works with both `molcajeted` and stock `guacd 1.6` (gateway disconnects viewers when owner leaves `guacd`). |
| **IronRDP web client** | Web UI + gateway + `molcajeted` (`select,rdp-relay`) | Fails with `RDP relay handshake failed` against stock `guacd` or older `molcajeted`. |
