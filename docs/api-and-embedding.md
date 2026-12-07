# API & Embedding

molcajete exposes a JSON API under `/api`, a Guacamole WebSocket tunnel at `/websocket-tunnel`, one-time session links (`#/ticket/<ticket>`) for `<iframe>` embedding, and standalone JavaScript/WebAssembly modules (`MolcajeteSession`, `RecordingPlayer`) for custom web frontends.

## Authentication mechanisms

1. **Session cookie (`molcajete_session`)**: obtained from `POST /api/auth/login` (plus MFA completion if enabled), OIDC, or passkey sign-in. State-changing requests (`POST`, `PUT`, `DELETE`, non-GET) and WebSocket upgrades using cookies must originate from the gateway's own host (`Origin` / `Referer` check).
2. **API tokens (`Authorization: Bearer mlc_…`)**: intended for scripts and backend integrations.
   - Replaces session cookies (any cookie sent alongside a Bearer token is ignored) and bypasses same-origin checks.
   - Enforces optional IP/CIDR allowlists (`allowedIps`, max 64 entries) evaluated against the client IP (respecting `[server] trusted_proxies`).
   - Acts with the token owner's live role and connection grants.
   - **Restricted operations (`403`)**: tokens cannot create new API tokens, change passwords (`PUT /api/auth/password`), change TOTP/passkey settings, reset user MFA/passkeys, or modify/delete the token owner's own user record (`PUT`/`DELETE /api/users/{owner}`).
3. **Authenticating reverse proxy (`[header_auth]`)**: authenticates requests via trusted proxy headers or signed JWTs (takes precedence over cookies, overridden by API tokens).

## API tokens

Create tokens in the web UI under *API tokens* in the account menu or via `POST /api/tokens` (human session required):

- Format: `mlc_` + 64 hex characters, displayed once on creation and stored as SHA-256.
- Maximum lifetime: `[api_tokens] max_lifetime_days` (default 365 days).
- Revoking a token (`DELETE /api/tokens/{id}`) immediately cancels any unused one-time session tickets created by that token.

```sh
TOKEN="mlc_..."
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"id": "office-pc", "name": "Office PC", "protocol": "rdp", "parameters": {"hostname": "10.0.0.7"}}' \
  https://molcajete.example.com/api/connections

curl -X PUT -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"users": ["<user-id>"], "groups": []}' \
  https://molcajete.example.com/api/connections/office-pc/access
```

## One-time session links and iframe embedding

To embed a remote desktop or terminal inside another web application without giving end users molcajete accounts:

1. Create a dedicated service user granted only the connections it needs, and generate an API token for it.
2. From your application's **backend**, request a one-time ticket for each session:

   ```sh
   curl -H "Authorization: Bearer $MOLCAJETE_TOKEN" -H 'Content-Type: application/json' \
     -d '{"parameters": {"dpi": "120", "resize-method": "display-update"}}' \
     https://molcajete.example.com/api/connections/office-pc/tickets
   # {"url":"https://molcajete.example.com/#/ticket/3f9c...","ticket":"3f9c...","expiresAt":1795700000000}
   ```

3. Hand the `url` to the browser within `[api_tokens] ticket_ttl_seconds` (default 60 s) inside an `<iframe>`:

   ```html
   <iframe src="https://molcajete.example.com/#/ticket/3f9c..."
           allow="clipboard-read; clipboard-write; fullscreen"
           width="1280" height="800"></iframe>
   ```

Behavior notes:
- **Single-use**: opening `/websocket-tunnel?ticket=<ticket>` atomically consumes the ticket in the database across all replicas. Reloading the iframe or reconnecting fails.
- **Allowed parameters**: the optional `parameters` body accepts only browser-overridable display keys (`dpi`, `resize-method`, `font-size`); credentials cannot be injected here.
- **`url` base**: uses `[server] public_url` if set, otherwise the request's `X-Forwarded-Proto`/`Host`.
- **Audit & recording**: runs as the token owner and creates normal `ticket.create`, `ticket.use`, connection history, and recording entries. Ticketed sessions cannot use session resume, share links, or IronRDP's web client.

## Standalone JavaScript client embedding

To embed the WebAssembly client directly in your own page instead of an `<iframe>`, serve `molcajete.js`, `molcajete-worker.js`, `molcajete-player.js`, `molcajete-files.js`, and `pkg/` from `web/dist` on your **same origin** (browsers restrict module Web Workers to the page's origin):

```js
import { MolcajeteSession } from "./molcajete.js";

const session = await MolcajeteSession.create(document.getElementById("display"), {
  worker: true,      // default: true when OffscreenCanvas is available
  binary: true,      // default: true (offers molcajete-binary-v1)
  zstd: true,        // default: true (advertises image/x-molcajete-zstd-v1)
  audioContext: ctx, // optional AudioContext created inside a user click
});

session.set_event_handler((type, detail) => {
  if (type === "filesystem") {
    // detail: { object, name, canDownload, canUpload }
  } else if (type === "transfer") {
    // detail: { id, direction, name, path, state, bytes, total, error? }
  }
});

// `ticket` selects the connection on the gateway; the second argument is ignored.
const url = session.tunnel_url("wss://molcajete.example.com/websocket-tunnel", "office-pc");
session.connect(`${url}&ticket=${encodeURIComponent(ticket)}`);

// File transfer API
const entries = await session.list(filesystem.object, "/");
session.upload(file, { object: filesystem.object, path: "/home/me/report.pdf" });
await session.download(filesystem.object, "/home/me/data.csv"); // call from a user click for save picker
```

- **Tunnel auth**: tunnels opened with `ticket=` require no cookie and allow cross-origin connections; cookie-authenticated tunnels require same-origin.
- **Selected methods on `MolcajeteSession`**: `connect(url)`, `disconnect()`, `focus()`, `set_scale_mode("fit" | "native")`, `set_auto_resize(bool)`, `set_remote_composition(bool)`, `set_terminal_shortcuts(bool)`, `send_clipboard(text)`, `send_argv(name, value)`, `send_ctrl_alt_del()`, `press_key(keysym)`, `hold_modifier(name, "off" | "once" | "locked")`, `paste_text(text)`, `release_keys()`, `list(object, path)`, `upload(file, opts)`, `download(object, path, opts)`, `cancel_transfer(id)`, `playback(cmd, ...args)`, `free()`.
- **Events**: `state`, `error`, `interrupted`, `name`, `clipboard`, `resize`, `required`, `unstable`, `stats`, `msg`, `focus`, `modifiers`, `context-lost`, `display-control`, `video-mode`, `link`, `selection`, `audio`, `copy`, `zoom`, `filesystem`, `filesystem-removed`, `transfer`, `playback`.
- **`RecordingPlayer` (`molcajete-player.js`)**: used with `MolcajeteSession.create(container, { playback: true })`, exposing `load(url)`, `play()`, `pause()`, `speed(x)` (`0.25–64`), `seek(ms)`, `redraw()`, and `close()`.

## JSON API reference

All API endpoints live under `/api`, return `Cache-Control: no-store`, and accept/return JSON unless noted. Unknown `/api/*` paths return JSON `404`.

### Settings and browser telemetry

| Route | Methods | Auth | Notes |
| --- | --- | --- | --- |
| `/api/settings` | `GET` | Public | Returns `{ clientReports, recordings }`. |
| `/api/telemetry/client` | `POST` | Session cookie or `header_auth` (64 KiB body limit) | Posts `{ session, connection, mode, touch, samples }` (1–120 samples). Returns `204` (`404` when `--client-reports` is off). |

### Authentication, MFA, passkeys, and OIDC

| Route | Methods | Auth | Notes |
| --- | --- | --- | --- |
| `/api/auth/providers` | `GET` | Public | Returns `{ passwordLogin, ldap, passkeys, oidc: { displayName } \| null }`. |
| `/api/auth/login` | `POST` | Public | `{ username, password }`. Sets `molcajete_session` and returns user (`Me`), or sets `molcajete_mfa` and returns `{ mfa: "verify" \| "enroll", methods }`. Returns `403` if `password_login = false`, `429`/`503` if throttled/busy. |
| `/api/auth/login/totp` | `POST` | `molcajete_mfa` | `{ code }` (TOTP or recovery code). Returns `Me` + session cookie (`410 Gone` if expired/exhausted). |
| `/api/auth/login/totp/setup` | `POST` | `molcajete_mfa` | `{}` → `{ secret, uri, qrSvg }`. |
| `/api/auth/login/totp/confirm` | `POST` | `molcajete_mfa` | `{ code }` → `{ ...Me, recoveryCodes }` + session cookie. |
| `/api/auth/login/passkey/start` | `POST` | `molcajete_mfa` | `{}` → `{ ceremonyId, options }`. |
| `/api/auth/login/passkey/finish` | `POST` | `molcajete_mfa` | `{ ceremonyId, credential }` → `Me` + session cookie. |
| `/api/auth/login/passkey/register/start` | `POST` | `molcajete_mfa` | `{}` → `{ ceremonyId, options }` (enrollment during sign-in). |
| `/api/auth/login/passkey/register/finish` | `POST` | `molcajete_mfa` | `{ ceremonyId, name?, credential }` → `{ ...Me, recoveryCodes }` + session cookie. |
| `/api/auth/passkey/start` | `POST` | Public | Passwordless sign-in: `{}` → `{ ceremonyId, options }` (`403` if `!password_login`). |
| `/api/auth/passkey/finish` | `POST` | Public | `{ ceremonyId, credential }` → `Me` + session cookie (local-password users only). |
| `/api/auth/logout` | `POST` | Public / Session | Clears `molcajete_session`. Returns `{ logoutUrl }` (OIDC or `header_auth`) or `204`. |
| `/api/auth/me` | `GET` | Signed-in user | Returns `{ ...User, hasPassword, passwordSignIn }`. |
| `/api/auth/password` | `PUT` | Signed-in user (not token) | `{ currentPassword, newPassword }` (`409` if no local password). Returns `204`. |
| `/api/auth/totp` | `GET` | Signed-in user | `{ enabled, required, recoveryCodesLeft, passkeyCount, passkeysHere }`. |
| `/api/auth/totp/setup` | `POST` | Signed-in user (not token) | `{}` → `{ secret, uri, qrSvg }`. |
| `/api/auth/totp/confirm` | `POST` | Signed-in user (not token) | `{ code }` → `{ recoveryCodes }` (empty if passkeys already exist). |
| `/api/auth/totp/disable` | `POST` | Signed-in user (not token) | `{ code }` → `204` (`409` if MFA required and no passkeys). |
| `/api/auth/totp/recovery-codes` | `POST` | Signed-in user (not token) | `{ code }` → `{ recoveryCodes }`. |
| `/api/auth/passkeys` | `GET` | Signed-in user | Lists caller's passkeys (`id`, `userId`, `rpId`, `name`, `createdAt`, `lastUsedAt`). |
| `/api/auth/passkeys/register/start` | `POST` | Signed-in user (not token) | `{}` → `{ ceremonyId, options }` (`409` for OIDC/`header_auth`). |
| `/api/auth/passkeys/register/finish` | `POST` | Signed-in user (not token) | `{ ceremonyId, name?, credential }` → `{ passkey, recoveryCodes }`. |
| `/api/auth/passkeys/{id}/remove` | `POST` | Signed-in user (not token) | `{ code? }` (recovery code required if removing last second factor; `409` if MFA required). Returns `204`. |
| `/api/auth/oidc/login` | `GET` | Public | Redirects (`303`) to OIDC authorization endpoint (`404` if disabled). |
| `/api/auth/oidc/callback` | `GET` | `molcajete_oidc_state` | Query: `code?`, `state?`, `error?`. Issues session cookie and redirects to app root (or `?login_error=`). |

### Connections, folders, grants, tickets, and IronRDP

| Route | Methods | Auth | Notes |
| --- | --- | --- | --- |
| `/api/connections` | `GET` | Signed-in user | Reachable connection summaries (all for connection managers+). |
| `/api/connections` | `POST` | Connection manager | Creates connection (`201`). Secrets omitted from response and listed in `storedSecrets`. |
| `/api/connections/{id}` | `GET`, `PUT`, `DELETE` | Connection manager | `PUT` preserves omitted credentials unless listed in `clearSecrets`. `DELETE` enforces live session policy. |
| `/api/connections/{id}/parent` | `PUT` | Connection manager | `{ parentId: string \| null }`. Enforces live session policy. |
| `/api/connections/{id}/access` | `GET`, `PUT` | Connection manager | `{ users: string[], groups: string[] }`. `PUT` enforces live session policy. |
| `/api/connections/{id}/tickets` | `POST` | User with access | `{ parameters?: { dpi?, "resize-method"?, "font-size"? } }` → `201` `{ url, ticket, expiresAt }`. |
| `/api/connections/{id}/ironrdp` | `POST` | User with access | Issues single-use IronRDP credential `{ token, username, password }` (60 s TTL). |
| `/api/connections/{id}/plugin-session` | `POST` | User with access | Starts an external plugin session and returns `{ sessionId, pluginId, iframeUrl, iframeAllow, iframeSandbox, sessionToken, heartbeatIntervalMs }` plus scoped `molcajete_plugin_access` cookie. |
| `/api/tickets/{ticket}` | `GET` | Public | Non-destructively inspects ticket metadata (`connectionId`, `name`, `protocol`, flags, `pluginId?`, `expiresAt`). |
| `/api/tickets/{ticket}/plugin-session` | `POST` | Public (same-origin) | Redeems a one-time ticket for a plugin connection and returns the same payload as `/api/connections/{id}/plugin-session`. |
| `/api/plugin-sessions/{id}/heartbeat` | `POST` | Owner / Admin / `X-Molcajete-Plugin-Session` | Refreshes the plugin session heartbeat (`204`, or `404` once ended). |
| `/api/plugin-sessions/{id}` | `DELETE` | Owner / Admin / `X-Molcajete-Plugin-Session` | Closes the active plugin session (`204`). |
| `/api/protocols` | `GET` | Signed-in user | Lists protocols advertised by online external plugins (see [External Protocol Plugins](plugins.md)). |
| `/api/plugins/{pluginId}/actions/{actionId}` | `POST` | Connection manager | Runs a declared plugin setup action (`{ connectionId?, protocol, parameters, input?, continuation? }`). |
| `/api/folders` | `GET` | Signed-in user | Ancestor folders of visible connections (all for connection managers+). |
| `/api/folders` | `POST` | Connection manager | `{ name, parentId? }` → `201` `Folder`. |
| `/api/folders/{id}` | `PUT`, `DELETE` | Connection manager | `PUT` `{ name }` renames; `DELETE` promotes children and enforces live session policy. |
| `/api/folders/{id}/parent` | `PUT` | Connection manager | `{ parentId }` moves folder and enforces live session policy. |
| `/api/folders/{id}/access` | `GET`, `PUT` | Connection manager | `{ users, groups }`. `PUT` enforces live session policy. |

### Users, groups, API tokens, and throttling

| Route | Methods | Auth | Notes |
| --- | --- | --- | --- |
| `/api/users` | `GET` | Connection manager | Lists users (`id`, `username`, `role`, `isAdmin`, `disabled`, etc.). |
| `/api/users` | `POST` | Administrator | Creates user (`201` `UserDetail`). Accepts `role` or legacy `isAdmin` (`role` wins). |
| `/api/users/{id}` | `GET`, `PUT`, `DELETE` | Administrator | `PUT`/`DELETE` blocked on token owner's own user and on self-demotion/self-disable. Enforces live session policy. |
| `/api/users/{id}/totp` | `DELETE` | Administrator (not token) | Resets TOTP, recovery codes, **and all passkeys** for `{id}`. |
| `/api/users/{id}/passkeys` | `GET` | Administrator | Lists passkeys for `{id}`. |
| `/api/users/{id}/passkeys/{passkey}` | `DELETE` | Administrator (not token) | Deletes one passkey (calls full MFA reset if it was the last second factor). |
| `/api/groups` | `GET` | Connection manager | Lists groups (`id`, `name`, `role`, `mfaRequired`, `memberCount`, `createdAt`). |
| `/api/groups` | `POST` | Administrator | Creates group (`201` `GroupDetail`). |
| `/api/groups/{id}` | `GET`, `PUT`, `DELETE` | Administrator | `PUT`/`DELETE` enforce live session policy. |
| `/api/tokens` | `GET` | Signed-in user | Caller's tokens (`?scope=all` for admins). |
| `/api/tokens` | `POST` | Signed-in user (not token) | `{ name, expiresAt, allowedIps? }` → `201` `{ token, ...ApiToken }`. |
| `/api/tokens/{id}` | `DELETE` | Owner or Administrator | Revokes token (`204`) and deletes unused tickets created by it. |
| `/api/throttle` | `GET` | Administrator | `{ shared: bool, lockouts: [{ kind, key, until }] }`. |
| `/api/throttle/clear` | `POST` | Administrator | `{ username? \| address? \| all: true }` → `{ failures }`. |

### Sessions, sharing, recordings, history, and audit

| Route | Methods | Auth | Notes |
| --- | --- | --- | --- |
| `/api/sessions` | `GET`, `DELETE` | Administrator | `GET` lists open tunnels on this replica. `DELETE` ends all but caller's (or `?user=<id\|name>`). |
| `/api/sessions/{id}` | `DELETE` | Administrator | Terminates live session `{id}` (and joined viewers). |
| `/api/my-sessions/{page}` | `GET` | Signed-in owner | Returns participants, links, sharing flags, and on-demand recording state for the session opened with `page=`. |
| `/api/my-sessions/{page}/links` | `POST` | Signed-in owner | `{ readOnly?: bool, expiresInMinutes?: u64 }` → `201` `{ ...LinkView, token }`. |
| `/api/my-sessions/{page}/links/{id}` | `DELETE` | Signed-in owner | Revokes share link and disconnects viewers using it. |
| `/api/my-sessions/{page}/recording` | `POST`, `DELETE` | Signed-in owner | Starts (`201 { recordingId, startedAt }`) or stops (`204`) on-demand recording (`403` disallowed, `409` conflict). |
| `/api/join/{token}` | `GET` | Signed-in user | Inspects share link `{ connectionName, protocol, owner, readOnly, expiresAt, recording }`. |
| `/api/recordings` | `GET` | Signed-in user | All recordings for admins; only `started_by == user.id` for non-admins. |
| `/api/recordings/{id}` | `GET` | Admin or `started_by` | Recording metadata. |
| `/api/recordings/{id}` | `DELETE` | Administrator | Deletes completed recording (`409` while still recording). |
| `/api/recordings/{id}/file` | `GET` | Admin or `started_by` | Streams `.guac` file (supports HTTP Range; `?download=true` adds `Content-Disposition: attachment` and audits `recording.download`). |
| `/api/history` | `GET` | Administrator | Filters: `user`, `connection`, `from`, `to` (Unix ms), `limit` (100, max 1000), `offset`, `format=json\|csv` (CSV max 100,000). |
| `/api/audit` | `GET` | Administrator | Filters: `actor`, `action` (exact or prefix like `user` / `oidc.user`), `targetType`, `target`, `from`, `to`, `limit`, `offset`, `format=json\|csv`. |
| `/api/audit/actions` | `GET` | Administrator | Returns all 63 action names. |

## WebSocket tunnel contract (`/websocket-tunnel`)

Compatible with stock `guacamole-common-js` (`GUAC_*` parameters) and `molcajete-client`:

- **Subprotocols**: offers `molcajete-binary-v1` (when `[server] binary_tunnel = true`) and `guacamole`. Maximum incoming WebSocket message size is `1 MiB`.
- **Target selection** (mutually exclusive):
  - `connection=<id>` (or `id=` / `GUAC_ID=`) — opens a new or resumed session.
  - `ticket=<ticket>` — redeems a one-time session link (no cookie required; cross-origin permitted).
  - `join=<token>` — joins a live session via share link.
  - `shadow=<tunnel_id>` — admin shadowing of a live session.
  - `ironrdp=<token>` — binary RDCleanPath/RDP tunnel for IronRDP's web client.
- **Display & client parameters**: `width`/`GUAC_WIDTH` (`1–16384`), `height`/`GUAC_HEIGHT` (`1–16384`), `dpi`/`GUAC_DPI` (`24–1200`), `audio`/`GUAC_AUDIO`, `video`/`GUAC_VIDEO`, `image`/`GUAC_IMAGE`, `timezone`/`GUAC_TIMEZONE`, `session` (client correlation id, max 64 chars), `page` (tab key for `/api/my-sessions/{page}`, max 64 chars), `resume` (client resume id, `8–64` `[A-Za-z0-9_-]`), and `param.dpi`, `param.resize-method`, `param.font-size`.
