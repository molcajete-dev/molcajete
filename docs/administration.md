# Administration

Day-to-day management of roles, groups, folders, connections, file transfers, IronRDP, session recordings, active sessions, sharing, and the audit log. Sign-in methods, throttling, MFA, passkeys, SSO, LDAP, and proxy authentication are documented in [Authentication](authentication.md); configuration keys live in [Configuration Reference](configuration.md).

## Roles

Every user and every user group has one of three roles. A user's **effective role** is the highest of their own role and all of their groups' roles:

| Role | API value | Capabilities |
| --- | --- | --- |
| **User** | `user` | Open connections granted directly, through groups, or through folders. Manage own API tokens, MFA, and on-demand recordings they started. |
| **Connection manager** | `connection_manager` | All user capabilities, plus open **all** connections; create, edit, move, and delete connections and folders; manage connection/folder access grants. Cannot manage users, groups, roles, or admin recordings. |
| **Administrator** | `admin` | Everything, including users, groups, roles, lockouts, active sessions, connection history, all recordings, and the audit log. |

Connection managers can inspect connection parameters except [stored credentials](#stored-credentials), which are write-only for everyone, administrators included.

## User groups

Administrators manage groups under *Groups*. A group holds a name, a role, a *Require two-step sign-in* switch, members, and grants on connections and folders.

- Members inherit the group's grants and its role when higher than their own.
- Removing a user from a group (or deleting the group) revokes the grants and role inherited from that group and immediately terminates any open sessions the user can no longer access.
- With [OIDC or LDAP](authentication.md#single-sign-on-openid-connect) `sync_groups = true`, group memberships are synchronized on sign-in.

## Folders and grants

Connections live in a hierarchical tree of folders.

- Granting a folder to a user or group grants every connection inside it and its subfolders.
- Moving a connection or folder (*Move to…*) updates effective permissions immediately and ends live sessions for users who lost access.
- Deleting a folder moves its child connections and subfolders up one level and removes grants attached to the deleted folder.
- Non-manager users see only folders that lead to at least one connection they are permitted to open.

Grants can be edited either from a user/group drawer (*Folders*, *Connections*) or from a connection/folder's *Access…* dialog (*Users*, *Groups*).

## Connections

Connection managers and administrators configure connections under *Connections*:

- **Id**: `1–64` characters (`[A-Za-z0-9._-]`), used in `#/connect/<id>`, recording names, and metrics; immutable after creation.
- **Name** and **Folder**: display name and folder placement.
- **Protocol**: `vnc`, `rdp`, `ssh`, `telnet`, or `kubernetes` (`molcajeted` serves `vnc`, `rdp`, `ssh`; `telnet` and `kubernetes` require stock `guacd`).
- **Parameters**: protocol settings sent to the daemon in `connect` (host, port, credentials, RDP security/layout/resize/DPI, SSH private key/tmux session/font size, Kubernetes namespace/pod/container, plus arbitrary Guacamole key/value pairs under *Network & advanced*). Empty values are omitted.
- **Open in tmux session** (`tmux-session`, SSH with `molcajeted`): the terminal opens in the tmux session of this name (letters, digits, `-` and `_`), creating it on the first connect and attaching to it afterwards, so what runs there survives closing the tab and the [resume timeout](#sessions-that-outlive-their-tunnel-resume). tmux must be installed on the remote host; without it the terminal says so and continues in the login shell. See [tmux sessions](getting-started.md#tmux-sessions-and-claude-code-agent-teams).
- **RDP visual effects**: toggles for `enable-wallpaper`, `enable-theming`, `enable-font-smoothing`, `enable-full-window-drag`, `enable-desktop-composition`, and `enable-menu-animations`. Each enabled switch stores `"true"` (unselected stores nothing; server Group Policy can still override).
- **Clipboard and input**:
  - *Read-only* (`read-only`): blocks keyboard, pointer, touch, and client clipboard input (implies `disable-paste`).
  - *Block copying from the remote side* (`disable-copy`) and *Block pasting into the remote side* (`disable-paste`): enforced by the daemon and reflected in the session menu.
  - **RDP clipboard line endings** (`normalize-clipboard`, under *Network & advanced*): `molcajeted` defaults to `windows` (CRLF toward Windows, LF toward the browser); `unix` keeps LF both ways; `preserve` (stock `guacd`'s default) passes text verbatim.
  - **Desktop key bar** (`desktop-key-bar`): for VNC/RDP, shows the bottom modifier and navigation bar (`Cmd`, `Ctrl`, `Alt`, `Shift`, `Esc`, `Tab`, arrows, `Home`, `End`, `PgUp`, `PgDn`, `Del`, and `F1` to `F12` on a second row) by default when enabled.
- **Daemon override** (*Network & advanced → Daemon override* and *Handshake timeout*): routes an individual connection to a specific `molcajeted` or stock `guacd` host/port with a custom handshake wait (`1–3600` s) instead of the gateway defaults.

Deleting a connection removes it from the list immediately; already-open tunnels continue until closed, and existing recordings are preserved.

Connections listed under `[[connections]]` in `gateway.toml` are imported once at startup if their `id` does not yet exist; see [Configuration Reference](configuration.md#users-and-connections).

## Stored credentials

Parameters matching [secret naming rules](configuration.md#secret-parameters-and-overrides) (`password`, `passphrase`, `private-key`, `client-key`, `client-secret`, `secret`, `token`, and variants such as `sftp-password`, `gateway-password`, `jump-host-2-private-key`; excluding `*-regex`) receive special protection:

- **Write-only**: never returned by the API or shown in the web UI (displayed as *Saved — type to replace*). Leave untouched to keep, type to replace, or click the trash icon to clear.
- **Encrypted at rest**: sealed in the database with AES-256-GCM using the gateway's [secret key](deployment.md#secrets-and-key-rotation) and bound to the connection ID and parameter name as associated data.
- **Prompt on connect**: leaving `username` or `password` blank prompts the user interactively via Guacamole's `required` dialog when opening VNC/RDP (or in-terminal for SSH/Telnet) without persisting credentials.

## SSH jump hosts

Any protocol (`vnc`, `rdp`, `ssh`) served by `molcajeted` can connect through 1 to 4 SSH bastions (`AllowTcpForwarding yes` required on the bastions; stock `guacd` ignores these parameters and connects directly):

- **`jump-hosts`**: comma- or newline-separated hops (`user@host`, `user@host:port`, or `[ipv6]:port`; default port `22`), up to 4.
- **Shared credentials**: `jump-host-username`, `jump-host-password`, `jump-host-private-key`, `jump-host-passphrase`, and `jump-host-host-key` (known_hosts line, public key, or `SHA256:...` fingerprint; blank accepts any key).
- **Per-hop overrides**: set `jump-host-<n>-password`, `jump-host-<n>-private-key`, `jump-host-<n>-passphrase`, or `jump-host-<n>-host-key` (`n` = `1..4`) under *Network & advanced* when a specific hop differs.

Missing hop usernames or passwords are requested interactively at connect time, and errors identify the failing hop (e.g. `jump host 1 (admin@bastion:22) ...`).

## File transfer

Configured in the *File transfer* section for SSH and RDP:

- **SSH (SFTP)**: *Transfer files over SFTP* (`enable-sftp`) opens an SFTP subsystem channel on the terminal's SSH session. *Root folder* (`sftp-root-directory`, default `/`) sets the initial browse directory; Linux file permissions govern actual access.
- **RDP (shared drive)**: *Share a drive* (`enable-drive`) redirects a directory on the **daemon host** (*Folder on the molcajeted host*, `drive-path`) as `\\tsclient\<drive-name>` on Windows (default `molcajete`) or `~/thinclient_drives` on xrdp (requires FUSE on the xrdp server). *Create the folder if it is missing* (`create-drive-path`) creates the final directory component (`0700` on Unix). Give each connection its own directory and keep in mind that Windows Explorer requires pressing **F5** to show files uploaded from the browser.
- **Restrictions and limits**:
  - *Block downloads* / *Block uploads* (`sftp-disable-download`/`upload` for SSH; `disable-download`/`upload` for RDP—browser-side only).
  - *Largest file (MiB)* (`max-file-size`): enforced by `molcajeted` in both directions; oversized uploads are aborted and partial files removed.
- **Security & isolation**: files never enter [session recordings](#session-recordings), joined/shadowing users do not receive the file transfer panel, and `molcajeted` rejects `..` traversal, symlinks, and Windows reparse points/reserved device names.

## IronRDP's web client

An RDP connection served by `molcajeted` can use [IronRDP](https://github.com/Devolutions/IronRDP)'s browser WebAssembly client instead of `molcajete-client`. IronRDP runs the RDP stack directly in the browser while `molcajeted` acts as an authenticating RDCleanPath proxy (`rdp-relay`), reducing input-to-screen latency.

- **Connection settings**:
  - **Open sessions with** (`ironrdp-default`): *molcajete* (default) or *IronRDP*.
  - **Allow switching in the session menu** (`ironrdp-switch`): adds *Reconnect with IronRDP* / *Reconnect with molcajete* in the session menu (reconnects the session; the remote Windows desktop preserves open apps).
- **Credential isolation**: stored server passwords never leave `molcajeted`. The gateway mints a single-use random credential (`POST /api/connections/{id}/ironrdp`) that `molcajeted` accepts from the browser and swaps for the real stored credentials during CredSSP/NLA and Client Info PDU setup.
- **Graphics and input**: runs IronRDP's **graphics pipeline (EGFX v8: progressive RemoteFX and ClearCodec)** at 32 bpp with HiDPI display scaling (`desktopScaleFactor`) and dynamic Display Control resizing, plus a touch adapter supporting **Trackpad** mode (default: relative pointer movement, tap to left-click, two-finger tap to right-click, three-finger tap to middle-click, 500 ms hold to drag, two-finger drag to scroll) and **Direct touch** mode (drag to scroll, tap to click, 500 ms hold to drag, two-finger tap to right-click), switchable in the session menu.
- **Limitations of an IronRDP session**:
  - **No recording**: incompatible with `record-sessions` (the connection form blocks both together) and has no on-demand recording menu item.
  - **No sharing, shadowing, file panel, performance stats, key bar, or session resume**.
  - **No one-time ticket links** (`#/ticket/<ticket>` always uses `molcajete-client`).
  - **No Standard RDP Security (`security=rdp`)** and **no NLA without a stored password** (there is no interactive prompt when NLA requires credentials upfront).
  - **No H.264 in IronRDP's web build**: uses RemoteFX/ClearCodec instead of AVC420/AVC444.

## Session recordings

When `[recordings] enabled = true` (default), the gateway records sessions directly to `<directory>/YYYYMMDD-HHMMSS_<connection>_<id>.guac` (UTC start time) regardless of whether `molcajeted` or stock `guacd` serves the backend.

- **Automatic recording** (*Record sessions*, `record-sessions`): records every session of the connection from start to finish. Fails closed: if the recording file cannot be created, the session is refused (`512`).
- **On-demand recording** (*Allow recording from the session menu*, `record-on-demand`): lets the session owner start and stop recording spans from the session menu (`Ctrl+Alt+Shift`). The gateway joins the live daemon session over a read-only `select,<guacd_id>` connection so mid-session recordings start with a complete screen snapshot. Users can view, play, and download on-demand recordings they started under *Recordings*; automatic recordings remain admin-only, and only admins can delete recordings.
- **Content flags**:
  - *Record the mouse* (on unless `record-exclude-mouse = "true"`).
  - *Record key presses* (`record-keys = "true"`): records every keystroke, including typed passwords. Disabled by default; marked *Includes key presses* in the UI.
  - *Keep molcajete's image and video formats* (`record-molcajete-formats = "true"`): preserves `zimage` and video streams for smaller files and faster seeking, playable only in molcajete's player. When off (default), molcajete disables `zimage`/video on the recorded stream so standard `guacenc` (`guacamole-server --enable-guacenc`) and Guacamole's stock player work:
    ```sh
    guacenc -s 1280x800 -f 20261125-093012_office-pc_<id>.guac
    ```
  - **MS-RDPEGFX H.264 passthrough** (`video/x-molcajete-egfx-h264-v1`) is always stripped when recording so recordings stay compatible with `RecordingPlayer` and `guacenc`.
- **Playback and retention**: the built-in browser player supports 1×/2×/4×/8× playback speeds and timeline seeking (audio is not recorded/played). Retention runs at startup and every 10 minutes per `[recordings] max_age_days` and `max_total_size` (active recordings are never deleted).

## Active sessions, resume, and connection history

### Active sessions and policy enforcement

*Active sessions* refreshes every 3 seconds and shows every open tunnel on that gateway replica: user, source IP, connection, protocol, start time, duration, traffic counters, latest browser RTT (when `--client-reports` is enabled), active recording badge, and a **Watch** button for administrators.

- **Manual termination**: *End* terminates one session (`SESSION_CLOSED`, *Ended by an administrator*); *End all* terminates all sessions except the caller's own.
- **Automatic termination**: after any change to users, groups, grants, folders, or OIDC/LDAP/header role syncs, the gateway re-evaluates all open sessions and immediately terminates any whose owner lost access (`CLIENT_FORBIDDEN`, *Access removed*).

### Sessions that outlive their tunnel (resume)

With `molcajeted`, accidental disconnects (page reload, closed tab, brief network outage, or gateway restart) keep the remote session alive in `molcajeted` memory for `--resume-timeout` (120 s RDP/VNC) / `--resume-timeout-ssh` (300 s SSH), or per-connection `resume-timeout`:

- While detached, `molcajeted` frees its screen mirror (`malloc_trim` on glibc) and instructs RDP (`SuppressOutputPdu`) and VNC to stop sending frame updates.
- Memory footprint while detached: roughly 100–130 MB (1080p) or 260–330 MB (4K) for RDP, and 40 MB (1080p) or 100–120 MB (4K) for VNC; capped at `--resume-max-detached` (16).
- Opening the same connection in the same browser within the grace period reattaches (`session.resume` in audit log), provided parameters and stored credentials did not change. Signing out clears browser resume IDs.
- Not resumable: stock `guacd`, one-time ticket sessions, IronRDP sessions, and sessions across a `molcajeted` restart.

### Connection history

Every closed owner session (excluding failed handshakes and joined viewer sessions) is written to `molcajete_connection_history` and retained for `[history] retention_days` (365 days default). Administrators can filter by user, connection, and start date, and click **Export CSV** (up to 100,000 rows, columns: `started_at`, `ended_at`, `duration_seconds`, `user`, `user_id`, `connection`, `connection_id`, `protocol`, `peer_address`, `outcome`, `status`, `ended_by`, `bytes_to_browser`, `bytes_to_guacd`, `recording_id`, `recording_ids`).

## Sharing and watching sessions

When `[sharing] links = true` (default), a session owner can create share links (`#/join/<token>`) from the session menu (*Can watch* or *Can watch and control*, expiring up to `[sharing] max_link_minutes`, default 1440 min).

- Any authenticated user can open a valid share link without holding a connection grant.
- Viewers see the owner's display scaled to their window (no audio, no remote clipboard, no file transfer). Watch-only input is dropped by the daemon; interactive viewers share mouse, keyboard, and outbound clipboard.
- When `[sharing] shadowing = true` (default), administrators can click **Watch** in *Active sessions* to open a read-only view (`#/watch/<id>`). The owner sees a persistent notice naming any watching administrator and toast notices when viewers join or leave.
- Share links live in the gateway replica's memory alongside the active session: multi-replica deployments require sticky sessions or a single replica for sharing.

## Audit log

`molcajete_audit_log` records all sign-ins, sign-outs, session lifecycle actions, and administrative changes (retained for `[audit] retention_days`, 365 days default).

- Every entry records UTC timestamp (UUIDv7 ordered), actor, source IP (or `configuration file`, `first start`, `command line`, or `API token "<name>"`), action, target, and field-level JSON diffs.
- Secrets (`password`, `passphrase`, `private-key`, `client-key`, `client-secret`, `secret`, `token`, and variants) are always replaced with `[redacted]`.
- Every entry is also emitted as a structured log line with `target="audit"` for SIEM ingestion.
- Administrators can filter by actor, action/prefix, target, and date range, and export up to 100,000 rows to CSV (with formula-injection `'` quoting).

### Audit actions (`GET /api/audit/actions`)

| Category | Actions |
| --- | --- |
| **Sign-in & passwords** | `login.success`, `login.failure`, `login.throttled`, `login.unlock`, `logout`, `user.password` |
| **MFA & passkeys** | `mfa.enable`, `mfa.disable`, `mfa.reset`, `mfa.recovery_codes`, `mfa.recovery_use`, `mfa.passkey.add`, `mfa.passkey.remove` |
| **OIDC** | `oidc.login.success`, `oidc.login.failure`, `oidc.user.create`, `oidc.user.link`, `oidc.user.rename`, `oidc.user.groups`, `oidc.user.role` |
| **LDAP** | `ldap.user.create`, `ldap.user.link`, `ldap.user.rename`, `ldap.user.groups`, `ldap.user.role` |
| **Header auth** | `header.user.create`, `header.user.link`, `header.user.rename`, `header.user.groups`, `header.user.role` |
| **Users & groups** | `user.create`, `user.update`, `user.delete`, `group.create`, `group.update`, `group.delete` |
| **Connections & folders** | `connection.create`, `connection.update`, `connection.delete`, `connection.move`, `connection.access`, `folder.create`, `folder.rename`, `folder.move`, `folder.delete`, `folder.access` |
| **Recordings & secrets** | `recording.start`, `recording.stop`, `recording.download`, `recording.delete`, `secrets.encrypt`, `secrets.rotate` |
| **Sessions & sharing** | `session.end`, `session.share`, `session.unshare`, `session.join`, `session.shadow`, `session.resume` |
| **API tokens & tickets** | `token.create`, `token.revoke`, `token.use`, `ticket.create`, `ticket.use` |
