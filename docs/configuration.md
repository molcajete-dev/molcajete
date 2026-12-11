# Configuration Reference

Authoritative reference for `molcajete-gateway` and `molcajeted` CLI flags, subcommands, environment variables, TOML sections, connection attributes, and protocol parameters.

## Gateway CLI and environment

`molcajete-gateway` optionally reads a TOML configuration file (`--config`). When `--config` / `MOLCAJETE_CONFIG` is omitted and `gateway.toml` does not exist in the working directory, it starts with built-in defaults; when a path is passed explicitly and missing, startup fails. **Every TOML struct uses `#[serde(deny_unknown_fields)]`**: unknown sections or misspelled keys fail startup immediately.

| Flag | Environment variable | Default | Meaning |
| --- | --- | --- | --- |
| `-c`, `--config PATH` | `MOLCAJETE_CONFIG` | `gateway.toml` (if present) | Path to the TOML configuration file. |
| `--listen ADDR` | `MOLCAJETE_LISTEN` | | Overrides `[server] listen`. |
| `--static-dir DIR` | `MOLCAJETE_STATIC_DIR` | | Overrides `[server] static_dir` (and takes precedence over the `embed-web` bundle). |
| `--data-dir DIR` | `MOLCAJETE_DATA_DIR` | | Overrides `[server] data_dir`. |
| `--guacd-host HOST` | `MOLCAJETE_GUACD_HOST` | | Overrides `[guacd] host`. |
| `--guacd-port PORT` | `MOLCAJETE_GUACD_PORT` | | Overrides `[guacd] port`. |
| `--database-url URL` | `MOLCAJETE_DATABASE_URL` | | Overrides `[database] url` when non-empty. |
| `--plugin ID=URL` | `MOLCAJETE_PLUGINS` | | External protocol plugins (`id=url`, comma-separated or repeated); merges with `[[plugins]]`. Each needs a shared secret: from `[[plugins]]`, or from `MOLCAJETE_PLUGIN_<ID>_SHARED_SECRET_FILE` / `MOLCAJETE_PLUGIN_<ID>_SHARED_SECRET`. |
| `--client-reports[=true\|false]` | `MOLCAJETE_CLIENT_REPORTS` | `false` | Overrides `[telemetry] client_reports`: accept browser performance reports at `POST /api/telemetry/client` and expose `clientReports: true` in `/api/settings`. |
| `--log-format text\|json` | `MOLCAJETE_LOG_FORMAT` | `text` | Overrides `[telemetry] log_format`: log output format (see [Observability](observability.md)). |
| `--telemetry-listen ADDR` | `MOLCAJETE_TELEMETRY_LISTEN` | | Overrides `[telemetry] telemetry_listen`: separate HTTP listener serving `/metrics`, `/healthz`, and `/debug/pprof/*`. |
| `--profiling[=true\|false]` | `MOLCAJETE_PROFILING` | `false` | Overrides `[telemetry] profiling`: enable CPU profiling endpoints on the telemetry listener (Unix + `profiling` feature; no-op with warning without `--telemetry-listen`). |
| | `MOLCAJETE_SECRET_KEY` | | Base64-encoded 32-byte key for encrypting stored credentials and TOTP secrets; overrides `[secrets]`. |
| | `MOLCAJETE_OIDC_CLIENT_SECRET` | | Overrides `[oidc] client_secret_file` and `client_secret`. |
| | `MOLCAJETE_LDAP_BIND_PASSWORD` | | Overrides `[ldap] bind_password_file` and `bind_password`. |
| | `RUST_LOG` | `info,tower_http=warn,pprof=warn` | `tracing_subscriber` filter expression. |

In the container image (`Dockerfile`), `WORKDIR` is `/etc/molcajete` (so mounting `gateway.toml` there loads it automatically, and omitting it uses built-in defaults), the web UI is embedded (`--features embed-web`), and `MOLCAJETE_LISTEN=0.0.0.0:8080`, `MOLCAJETE_DATA_DIR=/var/lib/molcajete`, and `MOLCAJETE_LOG_FORMAT=json` are pre-set.

### Gateway subcommands

All four subcommands open the database directly using the same configuration, `--database-url`, or `--data-dir`, apply pending migrations, and run without a running gateway process:

| Subcommand | Purpose |
| --- | --- |
| `set-password <USERNAME>` | Reads a password (>= 8 characters) from stdin, creates the user if absent or updates their password, and ensures the account is an enabled `admin`. Audits `user.create` / `user.update` with source `command line`. |
| `reset-mfa <USERNAME>` | Clears TOTP secrets, failure counters/lockout, recovery codes, all WebAuthn passkeys, and pending MFA logins for `<USERNAME>`. Audits `mfa.reset`. |
| `clear-throttle (--username <NAME> \| --address <IP> \| --all)` | Clears failed sign-in counters and lockouts in `[auth.throttle] store = "database"` (fails if `store = "memory"`). IPv6 addresses are normalized to `/64`. Audits `login.unlock`. |
| `rotate-key` | Re-encrypts every stored connection credential and user TOTP secret not already sealed with the current key, in one transaction. Audits `secrets.rotate`. |

## Gateway TOML sections

### `[server]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `listen` | socket addr | `127.0.0.1:8080` | HTTP/WebSocket listen address (`/`, `/api`, `/websocket-tunnel`, `/healthz`). |
| `static_dir` | path | `web/dist` (or embedded) | Directory containing built UI and wasm assets; warns at startup if `index.html` is absent. When built with `--features embed-web` and omitted, serves the bundled UI instead. |
| `data_dir` | path | `.` | Base directory for default SQLite DB (`molcajete.db`), default recordings directory, and generated `secret.key`. Created if missing. |
| `binary_tunnel` | bool | `true` | Advertise `molcajete-binary-v1` WebSocket subprotocol. `false` restricts all tunnels to text protocol. |
| `trusted_proxies` | list of IP/CIDR | `[]` | Reverse proxies trusted to supply `X-Real-IP` and `X-Forwarded-For` when the TCP peer matches. |
| `public_url` | string | none | Browser-visible base URL (e.g. `https://molcajete.example.com`) used for one-time ticket URLs and default `[auth.webauthn] origins`. |

### `[guacd]`

Default daemon for connections without a per-connection `guacd` override.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `host` | string | `127.0.0.1` | Hostname or IP of `molcajeted` or stock `guacd`. |
| `port` | u16 | `4822` | Guacamole protocol TCP port. |
| `handshake_timeout` | u64 (s) | `15` | Seconds to wait for the daemon handshake and initial target connection. |

### `[[plugins]]`

External out-of-process HTTP/WebSocket protocol plugins (see [External Protocol Plugins](plugins.md)).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | string | required | Unique plugin identifier (`1–64` lowercase ASCII letters, digits, `-`, or `_`). |
| `url` | URL | required | Plugin base `http://` or `https://` URL. |
| `shared_secret` | string | required (or the file) | Bearer token for internal plugin API calls. Mutually exclusive with `shared_secret_file`. |
| `shared_secret_file` | path | required (or the secret) | File holding the trimmed shared secret. Mutually exclusive with `shared_secret`. |
| `timeout_secs` | u64 | `10` | Timeout in seconds for manifest, action, and session requests (`>= 1`). |

The gateway does not start with a plugin that has no shared secret. A plugin without one in the file takes it from `MOLCAJETE_PLUGIN_<ID>_SHARED_SECRET_FILE` (a path) or `MOLCAJETE_PLUGIN_<ID>_SHARED_SECRET`, with the id in upper case and `-` as `_`.

### `[database]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `url` | string | none | `postgres://` (`postgresql://`), `mysql://` (`mariadb://`), or `sqlite:`. Defaults to SQLite at `<data_dir>/molcajete.db`. |
| `max_connections` | u32 | `10` | SQLx connection pool size (clamped `>= 1`). |

### `[auth]`, `[auth.throttle]`, `[auth.mfa]`, `[auth.webauthn]`

**`[auth]`**

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `session_ttl_hours` | u64 | `12` | Lifetime of the `molcajete_session` cookie (clamped `>= 1`). |

**`[auth.throttle]`** (setting a failure count to `0` disables that limit)

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `address_failures` | u32 | `10` | Failures from one client IP (IPv6 counted by `/64`) within `address_window_secs` before returning `429`. |
| `address_window_secs` | u64 | `300` | Sliding window for per-address failures. |
| `username_failures` | u32 | `20` | Failures for one username across any addresses within `username_window_secs` before returning `429`. |
| `username_window_secs` | u64 | `900` | Sliding window for per-username failures. |
| `known_address_days` | u64 | `30` | Days a successfully authenticated address remains exempt from the per-username limit. |
| `max_concurrent_verifications` | usize | `0` | Max concurrent Argon2id checks (`0` = available CPU cores, fallback `4`). |
| `verification_wait_secs` | u64 | `10` | Max seconds a login waits for an Argon2id slot before returning `503`. |
| `store` | `"memory"` \| `"database"` | `"memory"` | Where counters, lockouts, and known addresses live. Use `"database"` when running multiple gateway replicas. |

**`[auth.mfa]`**

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `required` | bool | `false` | Require two-step sign-in (TOTP or passkey) for all password-authenticated users. |
| `issuer` | string | `"molcajete"` | Issuer name shown in authenticator apps and used as the WebAuthn Relying Party name (`rp_name`). |

**`[auth.webauthn]`**

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `origins` | list of URLs | `[server] public_url` | Allowed `https://host[:port]` origins (`http://localhost[:port]` permitted for local dev). Setting `origins = []` disables passkeys; omitting both `origins` and `public_url` also disables passkeys. |

### `[secrets]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `key_file` | path | none | File containing 32 random bytes encoded as base64. Mutually exclusive with `key`. Warns if world/group-readable on Unix. |
| `key` | string | none | Inline base64-encoded 32-byte key. Mutually exclusive with `key_file`. |
| `previous_key_files` | list of paths | `[]` | Retired key files accepted for decryption during key rotation. |
| `previous_keys` | list of strings | `[]` | Retired inline base64 keys accepted for decryption during key rotation. |

Precedence: `MOLCAJETE_SECRET_KEY` > `[secrets] key_file` > `[secrets] key` > `<data_dir>/secret.key` (auto-generated with mode `0600` on first start unless the database already contains encrypted values).

### `[oidc]`

Presence of `[oidc]` enables OpenID Connect (Authorization Code + PKCE `S256`).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `issuer` | URL | required | Provider issuer URL; must match ID token `iss` exactly (including trailing slash). Discovers `<issuer>/.well-known/openid-configuration`. |
| `client_id` | string | required | OIDC client identifier. |
| `client_secret` | string | none | Client secret for confidential clients. Mutually exclusive with `client_secret_file`. |
| `client_secret_file` | path | none | File containing client secret (trimmed). `MOLCAJETE_OIDC_CLIENT_SECRET` overrides both. Omit all three for a public PKCE-only client. |
| `redirect_url` | URL | required | Browser-visible callback URL ending in `/api/auth/oidc/callback` (warns if path differs). |
| `scopes` | list | `["profile", "email"]` | Scopes requested in addition to `openid`. |
| `username_claim` | string | `"preferred_username"` | Claim (supports dotted paths) used as molcajete username. Must be non-empty. |
| `groups_claim` | string | `"groups"` | Claim (supports dotted paths, e.g. `realm_access.roles`) listing provider group names. |
| `display_name` | string | `"single sign-on"` | Label shown on the login button (*Sign in with &lt;display_name&gt;*). |
| `admin_groups` | list | `[]` | Provider groups granting the `admin` role. |
| `connection_manager_groups` | list | `[]` | Provider groups granting the `connection_manager` role (if not in `admin_groups`). |
| `sync_role` | bool | `true` | When `true` and role group lists are set, resets user's own role on every sign-in (can lower roles); `false` only raises roles. |
| `sync_groups` | bool | `false` | Synchronize molcajete group memberships to match `groups_claim` on every sign-in. |
| `create_groups` | bool | `false` | With `sync_groups = true`, automatically create missing molcajete groups (with `user` role and no grants). |
| `group_prefix` | string | none | With `sync_groups = true`, sync only provider groups starting with this prefix (full group name is kept). |
| `auto_create_users` | bool | `true` | Create local user accounts on first sign-in; `false` requires pre-created accounts. |
| `password_login` | bool | `true` | `false` hides the password form and rejects `POST /api/auth/login` and passwordless passkey sign-in. |
| `post_logout_redirect_url` | URL | none | Redirect target registered with the provider for RP-initiated logout. |

### `[ldap]`

Presence of `[ldap]` enables LDAP / Active Directory authentication for users without a local password.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `urls` | list of URLs | required (non-empty) | `ldaps://` or `ldap://` URLs tried in order. Plain `ldap://` requires `start_tls = true` or `allow_insecure = true`. |
| `start_tls` | bool | `false` | Upgrade `ldap://` connections with StartTLS. |
| `ca_file` | path | none | PEM file of extra trusted CA certificates (must contain at least one certificate). |
| `allow_insecure` | bool | `false` | Permit unencrypted `ldap://` binds (logs a warning). |
| `timeout_secs` | u64 | `10` | Connect and request timeout (`1..=300`). |
| `bind_dn` | string | none | Search account DN/UPN (requires non-empty password). Required when using `user_base_dn` without `user_dn_template`. |
| `bind_password` | string | none | Search account password. Mutually exclusive with `bind_password_file`. |
| `bind_password_file` | path | none | File containing search account password. `MOLCAJETE_LDAP_BIND_PASSWORD` overrides both. |
| `user_base_dn` | string | none | Base DN for user search. |
| `user_filter` | string | `"(uid={username})"` | Search filter containing `{username}`. |
| `user_dn_template` | string | none | Direct bind DN template containing `{username}` (used when `bind_dn` is unset). |
| `username_attribute` | string | `"uid"` | Attribute providing the molcajete username (`sAMAccountName` for AD). Must be non-empty. |
| `id_attribute` | string | `"entryUUID"` | Stable immutable identifier (`objectGUID` for AD, formatted as standard GUID string). Must be non-empty. |
| `group_base_dn` | string | none | Base DN for group search; omit to skip group lookup. |
| `group_filter` | string | `"(member={dn})"` | Filter using `{dn}` and/or `{username}`. |
| `group_name_attribute` | string | `"cn"` | Attribute providing group names. |
| `auto_create_users`, `admin_groups`, `connection_manager_groups`, `sync_role`, `sync_groups`, `create_groups`, `group_prefix` | | same as `[oidc]` | Applied to directory groups on each sign-in. |

### `[header_auth]` and `[header_auth.jwt]`

Trusts an authenticating reverse proxy via HTTP headers or a signed JWT.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `trusted_proxies` | list of IP/CIDR | `[]` | TCP peers allowed to assert identity headers. Required unless `[header_auth.jwt]` is configured. |
| `user_header` | HTTP header name | `"Remote-User"` | Header naming the authenticated user in plain header mode. |
| `groups_header` | HTTP header name | none | Header listing user groups. |
| `groups_separator` | non-empty string | `","` | Separator splitting `groups_header` (or a string `groups_claim` in JWT mode). |
| `logout_url` | string | none | Redirect URL returned by `POST /api/auth/logout` (logs warning at startup if omitted). |
| `sync_interval_secs` | u64 | `300` | Interval between repeated group/role syncs when username and groups are unchanged. |
| `auto_create_users`, `admin_groups`, `connection_manager_groups`, `sync_role`, `sync_groups`, `create_groups`, `group_prefix` | | same as `[oidc]` | Applied on first request and periodic/changed syncs. |

**`[header_auth.jwt]`**

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `header` | HTTP header name | `"Cf-Access-Jwt-Assertion"` | Header carrying the signed JWT (e.g. `X-Pomerium-Jwt-Assertion`). |
| `jwks_url` | HTTP(S) URL | required | Public JWK Set endpoint (cached 1h; refreshed on unknown `kid` at most once per 60s). |
| `issuer` | string | required | Expected `iss` claim. |
| `audience` | string | required | Expected `aud` claim value. |
| `username_claim` | string | `"email"` | Claim (supports dotted paths) providing the username. |
| `groups_claim` | string | none | Claim (supports dotted paths, list or separated string) providing groups. |

### `[recordings]`, `[audit]`, `[history]`, `[api_tokens]`, `[sharing]`

**`[recordings]`**

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Global switch for automatic and on-demand recordings. |
| `directory` | path | `<data_dir>/recordings` | Directory storing `.guac` recording files. |
| `max_age_days` | u64 | `0` | Delete completed recordings older than this (`0` keeps forever). |
| `max_total_size` | integer or size string | `0` | Total size cap (e.g. `500 MB`, `"200 GiB"`, units `B`, `K`/`KB`/`KiB`, `M`/`MB`/`MiB`, `G`/`GB`/`GiB`, `T`/`TB`/`TiB`). Oldest deleted first; `0` = unlimited. |

**`[audit]` & `[history]`**

| Section / Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `[audit] retention_days` | u64 | `365` | Days to retain `molcajete_audit_log` rows (`0` keeps forever). |
| `[history] retention_days` | u64 | `365` | Days to retain `molcajete_connection_history` rows (`0` keeps forever). |

**`[api_tokens]` & `[sharing]`**

| Section / Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `[api_tokens] max_lifetime_days` | u64 | `365` | Maximum token lifetime in days (clamped `>= 1`). |
| `[api_tokens] ticket_ttl_seconds` | u64 | `60` | Lifetime of one-time session links in seconds (clamped `>= 1`). |
| `[sharing] links` | bool | `true` | Allow session owners to create share links (`#/join/<token>`). |
| `[sharing] shadowing` | bool | `true` | Allow administrators to watch live sessions (*Watch* / `#/watch/<id>`). |
| `[sharing] max_link_minutes` | u64 | `1440` | Maximum duration (in minutes) selectable for share links. |

**`[telemetry]`**

CLI flags and `MOLCAJETE_*` environment variables take precedence over `[telemetry]` keys (`flag > environment > file > default`).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `log_format` | `"text"` \| `"json"` | `"text"` | Log output format (requires restart). |
| `telemetry_listen` | socket addr | none | Separate telemetry HTTP listener address (requires restart). |
| `profiling` | bool | `false` | Enable `/debug/pprof/*` on the telemetry listener (Unix + `profiling`, requires restart). |
| `client_reports` | bool | `false` | Accept browser performance reports at `POST /api/telemetry/client` (hot-reloadable). |

### `[[users]]` and `[[connections]]`

- **`[[users]]`**: `username` (required), `password` (required). Imported once at startup as `admin` if the username does not yet exist. If the database has zero users and no `[[users]]` are defined, an `admin` user is created with a random password logged at startup.
- **`[[connections]]`**: imported once at startup if `id` does not yet exist (duplicate `id`s in the config file fail validation):
  - `id` (required), `name` (defaults to `id`), `protocol` (required: `vnc`, `rdp`, `ssh`, `telnet`, `kubernetes`)
  - `guacd`: optional table `{ host = "…", port = …, handshake_timeout = … }` (`host` defaults to `127.0.0.1` when `port` is set, `port` defaults to `4822` when `host` is set, `handshake_timeout` must be `1..=3600` seconds)
  - `parameters`: map of protocol string parameters (secrets encrypted on import)
  - `attributes`: map of molcajete connection attributes (below)

## Connection attributes

Stored in `molcajete_connection_attribute` and never forwarded to `guacd`/`molcajeted`. Boolean attributes are enabled by `"true"`:

| Attribute | Meaning |
| --- | --- |
| `record-sessions` | Record every session of this connection from start to finish. Cannot be combined with IronRDP attributes. |
| `record-on-demand` | Allow session owners to start/stop recording from the session menu. |
| `record-keys` | Include keyboard events (`key` instructions) in recordings. |
| `record-exclude-mouse` | Omit `mouse` cursor/click events from recordings. |
| `record-molcajete-formats` | Keep `zimage` and video streams in recordings (smaller and faster to seek, playable only in molcajete). |
| `ironrdp-default` | Open RDP sessions using IronRDP's web client by default (RDP only; disallowed with `record-sessions`). |
| `ironrdp-switch` | Allow switching between molcajete's client and IronRDP in the session menu (RDP only; disallowed with `record-sessions`). |
| `desktop-key-bar` | Show the desktop modifier/navigation key bar by default for VNC/RDP sessions. |

## `molcajeted` configuration, CLI, and environment

`molcajeted` optionally reads a TOML file (`--config` / `MOLCAJETED_CONFIG`, or `molcajeted.toml` in the working directory when present; see `molcajeted.example.toml`). Precedence for every setting is **`flag > environment > file > default`**, and unknown keys fail parsing. Sending `SIGHUP` (or `Ctrl+Break` on Windows) reloads `video`, `ffmpeg`, `image_zstd`, `encode_threads`, `resume_timeout`, `resume_timeout_ssh`, and `resume_max_detached` for subsequent sessions without dropping active sessions; changes to `bind_host`, `bind_port`, `log_format`, `telemetry_listen`, or `profiling` log a warning until restart.

| Flag | Environment variable | TOML key | Default | Meaning |
| --- | --- | --- | --- | --- |
| `-c`, `--config PATH` | `MOLCAJETED_CONFIG` | | `molcajeted.toml` (if present) | Path to the TOML configuration file. |
| `-b`, `--bind-host ADDR` | `MOLCAJETED_BIND_HOST` | `bind_host` | `127.0.0.1` | Listen IP address (`0.0.0.0` in daemon container image). |
| `-l`, `--bind-port PORT` | `MOLCAJETED_BIND_PORT` | `bind_port` | `4822` | Guacamole protocol TCP port. |
| `--video LIST` | `MOLCAJETED_VIDEO` | `video` | `av1,h265,h264` | Codec preference order (`av1`, `h265`/`hevc`, `h264`/`avc`, or `none`); TOML accepts a list or comma-separated string. |
| `--ffmpeg PATH` | `MOLCAJETED_FFMPEG` | `ffmpeg` | `ffmpeg` in `PATH` | Path to `ffmpeg` executable for video encoding. |
| `--image-zstd true\|false` | `MOLCAJETED_IMAGE_ZSTD` | `image_zstd` | `true` | Enable `image/x-molcajete-zstd-v1` lossless images when supported by the client. |
| `--encode-threads N` | `MOLCAJETED_ENCODE_THREADS` | `encode_threads` | `0` | Shared rayon thread pool size for image encoding and RemoteFX Progressive tile decoding (`0` = half of CPU cores clamped `1..=8`; `1` = inline on session/gfx threads). |
| `--resume-timeout SECS` | `MOLCAJETED_RESUME_TIMEOUT` | `resume_timeout` | `120` | Grace period holding detached RDP/VNC sessions (`0` disables). Overridden per connection by `resume-timeout`. |
| `--resume-timeout-ssh SECS` | `MOLCAJETED_RESUME_TIMEOUT_SSH` | `resume_timeout_ssh` | `300` | Grace period holding detached SSH sessions (`0` disables). |
| `--resume-max-detached N` | `MOLCAJETED_RESUME_MAX_DETACHED` | `resume_max_detached` | `16` | Max detached sessions held concurrently in memory. |
| `--log-format text\|json` | `MOLCAJETE_LOG_FORMAT` | `log_format` | `text` | Log output format (`json` in container image). |
| `--telemetry-listen ADDR` | `MOLCAJETE_TELEMETRY_LISTEN` | `telemetry_listen` | | Telemetry HTTP listener (`/metrics`, `/healthz`, `/debug/pprof/*`). |
| `--profiling[=true\|false]` | `MOLCAJETE_PROFILING` | `profiling` | `false` | Enable CPU profiling on telemetry listener (Unix + `profiling` feature). |
| | `RUST_LOG` | | `info,pprof=warn` | Log filter. |

## Daemon protocol parameters

`molcajeted` advertises `VERSION_1_5_0` and the following parameters in `args`:

| Protocol | Parameters advertised |
| --- | --- |
| **VNC** | `hostname`, `port`, `read-only`, `encodings`, `username`, `password`, `swap-red-blue`, `color-depth`, `cursor`, `autoretry`, `clipboard-encoding`, `disable-copy`, `disable-paste`, `disable-display-resize`, `force-lossless`, plus common trailing parameters below |
| **SSH** | `hostname`, `port`, `host-key`, `username`, `password`, `private-key`, `passphrase`, `command`, `font-name`, `font-size`, `font-path`, `color-scheme`, `scrollback`, `backspace`, `terminal-type`, `locale`, `timezone`, `read-only`, `disable-copy`, `disable-paste`, `server-alive-interval`, `tmux-session`, `enable-sftp`, `sftp-root-directory`, `sftp-disable-download`, `sftp-disable-upload`, `max-file-size`, plus common trailing parameters below |
| **RDP** | `hostname`, `port`, `domain`, `username`, `password`, `width`, `height`, `dpi`, `color-depth`, `security`, `ignore-cert`, `disable-auth`, `client-name`, `initial-program`, `server-layout`, `read-only`, `disable-copy`, `disable-paste`, `normalize-clipboard`, `resize-method`, `enable-wallpaper`, `enable-theming`, `enable-font-smoothing`, `enable-full-window-drag`, `enable-desktop-composition`, `enable-menu-animations`, `force-lossless`, `disable-audio`, `enable-audio-input`, `enable-camera`, `disable-gfx`, `enable-drive`, `drive-name`, `drive-path`, `create-drive-path`, `disable-download`, `disable-upload`, `max-file-size`, plus common trailing parameters below |
| **`rdp-relay`** | All 29 RDP core parameters (no drive parameters), jump host parameters, `relay-username`, `relay-password`, `molcajete-binary` |
| **Common trailing (`vnc`, `ssh`, `rdp`)** | `jump-hosts`, `jump-host-username`, `jump-host-password`, `jump-host-private-key`, `jump-host-passphrase`, `jump-host-host-key`, `jump-host-{1,2,3,4}-{password,private-key,passphrase,host-key}`, `resume-timeout`, `molcajete-resume`, `molcajete-binary` |

Notes on defaults and molcajete extensions:
- `normalize-clipboard` in `molcajeted` defaults to `windows` (CRLF on RDP server, LF in browser), whereas stock `guacd` defaults to `preserve`. Set `unix` or `preserve` to override.
- `max-file-size` is in MiB and enforced only by `molcajeted` (both SFTP and RDP drive).
- `tmux-session` (SSH, `molcajeted` only) opens the terminal in the tmux session of that name instead of the login shell: `tmux new-session -A -s <name>`, run from the user's login shell so that tmux is found on the `PATH` of an interactive login. The name may contain up to 64 of `[A-Za-z0-9_-]`; any other value ends the connection with a client error. tmux 3.2 or later is also told that the terminal has true colour, a clipboard, synchronized updates and a title (`-T RGB,clipboard,sync,title`); an older tmux is started without that. On a host without tmux the terminal prints a notice and continues in a login shell. `command`, when set, is run instead and `tmux-session` is ignored (logged as a warning).
- `resume-timeout` (seconds, up to 24 h) overrides `--resume-timeout` / `--resume-timeout-ssh` per connection (`0` disables resuming).
- `enable-audio-input` and `enable-camera` (RDP, `molcajeted`; `enable-camera` also in IronRDP's web client) opt in to microphone (`MS-RDPEAI`) and virtual camera (`MS-RDPECAM`) redirection. Both default to off and remain disabled under `read-only`.

## Secret parameters and overrides

- **Secret parameter matching (`sensitive::is_secret`)**: parameter names are lowercased with `_` normalized to `-`. Any name ending with `-regex` (such as `password-regex`) is **not** a secret. Any parameter exactly matching `password`, `passphrase`, `private-key`, `client-key`, `client-secret`, `secret`, or `token`, or containing `password`, `passphrase`, `private-key`, or `secret`, is encrypted at rest with AES-256-GCM, write-only in the UI and API, and redacted in audit logs.
- **Browser tunnel parameter overrides (`param.*`)**: clients may override only `dpi` (`24..=1200` or `""`), `resize-method` (`"display-update"` or `""`), and `font-size` (`4.0..=72.0` or `""`) via `param.<name>` on `/websocket-tunnel` or `parameters` on `POST /api/connections/{id}/tickets`.
