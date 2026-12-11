# External Protocol Plugins

molcajete supports out-of-process external protocol plugins (`apiVersion: 1`) so additional remote desktop or streaming protocols — including implementations with incompatible source licenses such as GPL-3.0 (for example `molcajete-sunshine`) — can integrate into a single `molcajete-gateway` and Web UI without linking or bundling their code into `molcajete`.

## Architecture and Isolation

```text
Browser (molcajete React UI)
  ├── /api/*                    ──▶ molcajete-gateway (auth, RBAC, DB secrets, audit, history)
  ├── <iframe sandbox src="/plugins/<id>/<session-token>/...">   (opaque origin)
  │     └── HTTP & WebSocket    ──▶ molcajete-gateway proxy (session token in the path, blocks /internal)
  │                                   └──▶ External Plugin Process (manifest, sessions, actions, client)
  └── (optional direct media)   ◀─ UDP/WebRTC ─▶ External Plugin Process ──▶ Remote Host
```

- **Out-of-process boundary**: `molcajete-gateway` communicates with each plugin solely over HTTP and WebSocket. Plugins ship their own binaries, container images, and frontend client bundles.
- **Unified management**: Plugin protocols appear alongside VNC, RDP, SSH, Telnet, and Kubernetes in the connection tree and form, inherit folder/group RBAC, AES-256-GCM secret encryption, audit logging, active session monitoring, admin disconnect, connection history, and one-time ticket links (`#/ticket/<ticket>`).
- **Graceful degradation**: If a configured plugin is unreachable on startup, the gateway logs a warning, continues serving built-in protocols, and retries manifest discovery lazily (`5 s` cooldown while offline; `60 s` cache while online). Manifests are fetched in the background: an online plugin keeps serving its cached manifest while it is refreshed, and a request waits at most `1 s` for a plugin that is offline.
- **Offline plugins**: The gateway remembers the manifest it fetched last. While the plugin is offline its protocols leave `GET /api/protocols` and sessions answer `503`, but its connections keep their `pluginId` and can still be edited, with credentials encrypted as before. A plugin that has not answered since the gateway started has no known manifest, so changes to its connections are refused with `503` until it does.

### Trust model

The plugin's server is trusted with what the gateway sends it: decrypted connection parameters, and the duty to honor restrictions and to end sessions when told.

The plugin's browser client is not trusted with the gateway. It runs in an `<iframe sandbox>` without `allow-same-origin`, so its origin is opaque: it cannot read the gateway's cookies or storage, cannot reach the page that embeds it, cannot navigate the top-level window, and a request it sends to `/api/*` carries no session cookie. The only thing it holds is its own URL, `/plugins/{id}/{session-token}/…`, which reaches the plugin's server and nothing else, and stops working when the session ends. See [Client Sandbox](#client-sandbox) for what this asks of a client.

## Gateway Configuration

Configure plugins in `gateway.toml` (`[[plugins]]`) or via CLI/environment variables (`--plugin` / `MOLCAJETE_PLUGINS`).

```toml
[[plugins]]
id = "sunshine"
url = "http://molcajete-sunshine:4830"
shared_secret_file = "/etc/molcajete/sunshine.key"
timeout_secs = 10
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | string | required | Unique plugin ID (`1–64` lowercase ASCII letters, digits, `-`, or `_`, starting with a letter or digit). |
| `url` | URL | required | Base `http://` or `https://` URL of the plugin server. |
| `shared_secret` | string | required (or the file) | Bearer token sent as `Authorization: Bearer <secret>` on internal requests. Mutually exclusive with `shared_secret_file`. |
| `shared_secret_file` | path | required (or the secret) | File containing the trimmed shared secret. Mutually exclusive with `shared_secret`. |
| `timeout_secs` | u64 | `10` | Timeout in seconds for manifest, action, and session creation requests (`>= 1`). |

Environment / CLI override (`--plugin <ID=URL>` or `MOLCAJETE_PLUGINS=id1=url1,id2=url2`) updates an existing plugin URL with the same `id` or appends a new plugin entry.

Every plugin needs a shared secret, and the gateway does not start without one: it is all that keeps whoever can reach the plugin's server from `/internal/*`, which takes decrypted credentials and starts sessions. A plugin without `shared_secret` or `shared_secret_file` in the file takes its secret from the environment, which is how a plugin named with `--plugin` alone gets one: `MOLCAJETE_PLUGIN_<ID>_SHARED_SECRET_FILE` (a path), else `MOLCAJETE_PLUGIN_<ID>_SHARED_SECRET`, where `<ID>` is the plugin id in upper case with `-` written as `_` (`MOLCAJETE_PLUGIN_SUNSHINE_SHARED_SECRET_FILE`). The plugin must be started with the same secret and must refuse to start without one.

## Plugin Manifest (`GET /manifest.json`)

The gateway fetches `GET <plugin.url>/manifest.json` with `Authorization: Bearer <shared_secret>`.

```json
{
  "apiVersion": 1,
  "id": "sunshine",
  "name": "Sunshine",
  "version": "0.2.0",
  "protocols": [
    {
      "id": "sunshine",
      "label": "Sunshine",
      "labels": { "en": "Sunshine", "ko": "Sunshine" },
      "fields": [
        { "name": "hostname", "label": "Hostname", "labels": { "ko": "호스트 이름" }, "kind": "text", "isRequired": true },
        { "name": "port", "label": "Port", "kind": "number", "placeholder": "47989" },
        { "name": "client-key", "label": "Client key", "kind": "password", "isSecret": true },
        { "name": "fps", "label": "FPS", "kind": "select", "section": "display", "defaultValue": "60",
          "options": [{ "value": "60", "label": "60 fps" }, { "value": "120", "label": "120 fps" }] }
      ],
      "secretParameters": ["client-key", "server-cert"],
      "capabilities": { "recording": false, "sharing": false, "tickets": true },
      "setupActions": [
        { "id": "pair", "label": "Pair with host", "labels": { "ko": "호스트와 페어링" } }
      ],
      "client": {
        "entryPath": "/client/index.html",
        "iframeAllow": ["fullscreen", "pointer-lock", "gamepad", "autoplay", "clipboard-read", "clipboard-write"]
      }
    }
  ]
}
```

### Validation & Secret Handling

- `apiVersion` must be `1` and `id` must match the configured plugin `id`.
- Protocol IDs (`protocol.id`) must be valid IDs and cannot collide with built-in protocols (`vnc`, `rdp`, `ssh`, `telnet`, `kubernetes`); such a protocol is ignored. When two plugins declare the same protocol ID, the plugin configured first keeps it and the gateway logs a warning.
- Supported field `kind` values: `"text"`, `"password"`, `"number"`, `"multiline"`, `"switch"`, `"select"`.
- Supported field `section` values: omitted (Connection tab), `"security"`, `"display"`, `"visual-effects"`, `"input"`.
- Parameters listed in `secretParameters` or declared with `isSecret: true` / `kind: "password"` are encrypted at rest with AES-256-GCM in the gateway database, omitted from `GET /api/connections/{id}`, and redacted in `molcajete_audit_log`.
- `client.entryPath` must start with `/`, contain no `.` or `..` segments, and never start with `/internal`. Control characters, `\`, and segments that percent-decode to any of these (`%2e%2e`, `%69nternal`, `a%2Fb`) are refused as well.
- `client.iframeAllow` is filtered to the allowlist: `fullscreen`, `pointer-lock`, `gamepad`, `autoplay`, `clipboard-read`, `clipboard-write`, `microphone`, `camera`, `hid`, `usb`.

## Gateway ↔ Plugin Internal API

All internal endpoints are called directly by `molcajete-gateway` (never exposed via `/plugins/{id}/*`) with `Authorization: Bearer <shared_secret>`. A plugin must reject a request without it.

### 1. Create Session (`POST /internal/sessions`)

Request body:

```json
{
  "sessionId": "0194...",
  "user": { "id": "...", "username": "alice" },
  "connection": {
    "id": "gaming-pc",
    "name": "Gaming PC",
    "protocol": "sunshine",
    "parameters": { "hostname": "192.168.1.50", "client-key": "<decrypted>" }
  },
  "restrictions": {
    "readOnly": false,
    "disableCopy": false,
    "disablePaste": false
  }
}
```

Response (`200 OK`):

```json
{
  "token": "opaque-short-lived-session-token",
  "clientPath": "/client/index.html?session=opaque-short-lived-session-token"
}
```

`clientPath` is optional; if omitted, the gateway opens `<entryPath>?session=<token>`. `clientPath` must pass the same path-safety checks as `entryPath`. The browser loads it as `/plugins/{id}/{session-token}{clientPath}`, where `{session-token}` is the gateway's own token for the session, not the plugin's `token`.

### 2. End Session (`DELETE /internal/sessions/{sessionId}`)

Called with a `5 s` timeout, and up to twice more (after `1 s` and `4 s`) when the plugin does not answer with a success status or `404`, when:
- the browser closes the session (`DELETE /api/plugin-sessions/{id}`),
- the browser stops sending heartbeats (`45 s` timeout; gateway expects `POST /api/plugin-sessions/{id}/heartbeat` every `15 s`), or
- an administrator terminates the session (`DELETE /api/sessions/{id}`) or revokes user access.

The session is over for the gateway before the plugin answers: it is removed from the active sessions, recorded in the history, and the WebSockets the gateway relays for it are closed (see Reverse Proxy Security). A plugin that carries media outside the gateway (UDP, WebRTC) must stop it on this request; if all attempts fail the gateway logs a warning.

Heartbeats accept an optional JSON body (`{ "rttMs": 12.5, "bytesToBrowser": 4096, "bytesToHost": 512 }`) to update the active session's live latency and cumulative traffic counters shown to administrators.

### 3. Setup Action (`POST /internal/actions/{actionId}`)

Triggered by connection managers or administrators from the connection form (`POST /api/plugins/{pluginId}/actions/{actionId}`). If `connectionId` was provided, the gateway injects decrypted stored secrets for that connection before forwarding.

Request body:

```json
{
  "protocol": "sunshine",
  "parameters": { "hostname": "192.168.1.50" },
  "input": null,
  "continuation": null
}
```

Response (`200 OK`):

```json
{
  "status": "pending",
  "message": "Enter this PIN in the Sunshine web UI.",
  "code": "4821",
  "continuation": "opaque-state",
  "pollIntervalMs": 1500
}
```

`status` values:
- `"pending"`: UI shows a modal dialog with `message` and `code` (if present) and polls again with `continuation` every `pollIntervalMs` ms.
- `"completed"`: UI merges optional `setParameters` into form fields (which are encrypted on save if marked secret) and optional `fieldOptions` into select fields.
- `"failed"`: UI displays `message` as an error banner.

## Reverse Proxy Security (`/plugins/{plugin_id}/{session_token}/*`)

`molcajete-gateway` proxies HTTP and WebSocket traffic for the plugin's browser client under `/plugins/{plugin_id}/{session_token}/*`. The part after the token is the path on the plugin's server, so a client that resolves its URLs relative to its own (`./main.js`, `../ws`) stays under the token without knowing it.

- **Authentication**: The session token in the path is the whole credential. It is the `sessionToken` of an active plugin session on that plugin; any other request gets `401`, signed in to the gateway or not, and so does every request once the session has ended. Cookies and the `Origin` header play no part: the client's requests are cross-origin and carry neither.
- **Path isolation**: Requests containing `.` or `..` segments or targeting `/internal*` on the plugin are rejected with `403 Forbidden`, as are paths with control characters, `\`, or segments that still percent-decode to one of these after the gateway decoded the path once. The gateway forwards the decoded segments, each percent-encoded again, so a `?`, `#` or `%` inside a segment reaches the plugin as part of that segment.
- **Credential isolation**: `Cookie`, `Authorization`, `Host`, `Referer`, and `X-Molcajete-Plugin-Session` headers are stripped before reaching the plugin; `Set-Cookie` headers from the plugin are stripped before reaching the browser; redirects are not followed automatically.
- **Response headers the gateway sets**: `Access-Control-Allow-Origin: *` and `Access-Control-Expose-Headers: *` (any `Access-Control-*` header of the plugin is dropped), `Content-Security-Policy: sandbox …` with the same tokens as the `<iframe>` (added to any policy of the plugin's, so a client document opened outside the frame is confined as well), `Referrer-Policy: no-referrer`, and `Cross-Origin-Resource-Policy: cross-origin`. The gateway answers CORS preflights (`OPTIONS` with `Access-Control-Request-Method`) itself, allowing the method and headers asked for; they do not reach the plugin.
- **WebSockets**: `Sec-WebSocket-Protocol` negotiation is forwarded cleanly, and text/binary/ping/pong/close frames are relayed bidirectionally. When the session ends, the gateway closes its WebSockets (code `1000`, reason `Session ended.`).
- **Logs**: The gateway's request log shows these URLs with the token replaced and without the query string.

## Client Sandbox

The `<iframe>` carries `sandbox="allow-scripts allow-pointer-lock allow-downloads allow-orientation-lock"` (returned to the Web UI as `iframeSandbox`) together with the `allow` list from the manifest. For the client this means:

- `document.cookie`, `localStorage`, `sessionStorage` and IndexedDB throw; keep state in memory or on the plugin's server.
- `location.href` and `location.origin` still name the gateway's URL, so relative URLs and `new URL('../ws', location.href)` work as before. `self.origin` is `"null"`.
- `fetch`, module scripts, fonts and audio worklet modules load cross-origin; the gateway supplies the CORS headers. Requests are sent without credentials.
- `new Worker('worker.js')` throws, since a worker's script must share the document's origin. Start it from a `data:` URL that imports the script instead: `new Worker('data:text/javascript,' + encodeURIComponent('importScripts(' + JSON.stringify(new URL('worker.js', location.href).href) + ');'))`. Do not use a blob URL for this: Chrome does not treat a blob made by an opaque origin as a secure context, so the worker starts but lacks the APIs limited to one, such as WebCodecs (`VideoDecoder`, `AudioDecoder`).
- A worker is a context of its own. Have it check for the APIs it needs and report to the page when one is missing; the page having `VideoDecoder` does not mean its worker has it.
- A link's `download` attribute is ignored for these URLs; answer downloads with `Content-Disposition: attachment`.
- No popups, modal dialogs (`alert`, `confirm`), form submission or top-level navigation.

## Browser `iframe` ↔ Host `postMessage` Bridge

The Web UI and the client talk through `window.postMessage`. The client sends to `window.parent` with the gateway's origin as the target (`location.origin`) and accepts messages whose `event.origin` is that origin. The Web UI recognizes the client by the frame's window, since the origin of a sandboxed frame reads `"null"`, and sends to it with the target `"*"`.

### Inbound (iframe → host)

| `type` | Additional fields | Meaning |
| --- | --- | --- |
| `molcajete:plugin:ready` | | Client loaded and ready to receive host context (`molcajete:host:init`). |
| `molcajete:plugin:status` | `kind`: `"connecting" \| "connected" \| "disconnected" \| "failed"`, optional `title`, `detail` | Controls the host `StatusOverlay`. |
| `molcajete:plugin:stats` | optional `rttMs`, `bytesToBrowser`, `bytesToHost` | Updates live session RTT and cumulative byte counters sent on subsequent heartbeats. |
| `molcajete:plugin:open-menu` | | Opens the molcajete session menu drawer (useful when the iframe captures keyboard shortcuts). |
| `molcajete:plugin:leave` | | Requests clean session disconnect and return to the connections list. |

Simple clients that do not emit `molcajete:plugin:ready` or `molcajete:plugin:status` are automatically revealed `2 s` after the iframe `load` event fires.

### Outbound (host → iframe)

| `type` | Additional fields | Meaning |
| --- | --- | --- |
| `molcajete:host:init` | `theme`, `locale` (`"en"` \| `"ko"`), `connectionName` | Sent in response to `molcajete:plugin:ready`. |
| `molcajete:host:disconnect` | | Sent immediately before tearing down the session. |
