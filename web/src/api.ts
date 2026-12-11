// Thin client for the gateway's JSON API (crates/gateway/src/api.rs).
import type {Ceremony} from './auth/passkey';
import type {AssertionJson, CreationOptionsJson, RegistrationJson, RequestOptionsJson} from './auth/webauthn';
import {translate} from './i18n';

/** Fixed roles, from least to most: see `Role` in crates/gateway/src/db/users.rs. */
export type Role = 'user' | 'connection_manager' | 'admin';

export type User = {
  id: string;
  username: string;
  /** The user's own role. */
  role: Role;
  /** The highest of the user's own role and their groups' roles. */
  effectiveRole: Role;
  /** `effectiveRole === 'admin'`. */
  isAdmin: boolean;
  disabled: boolean;
  /** The user signs in with a code from an authenticator app after the password. */
  totpEnabled: boolean;
  /** How many passkeys and security keys the user has, at every address. */
  passkeyCount: number;
  createdAt: number;
  lastLoginAt: number | null;
};

/** The signed-in user. */
export type Me = User & {
  /** False for users created through single sign-on or without a password: there is none to change. */
  hasPassword: boolean;
  /** Signs in with a password, here or in the directory: two-step sign-in applies. */
  passwordSignIn: boolean;
};

/** What a user or group is granted directly. */
export type Grants = {
  /** Connection ids. */
  connections: string[];
  /** Folder ids; each covers everything below it. */
  folders: string[];
};

export type UserDetail = User &
  Grants & {
    groups: string[];
    /** The user has a password here; without one they sign in through single sign-on or the directory. */
    hasPassword: boolean;
  };

export type Group = {
  id: string;
  name: string;
  role: Role;
  /** Members must use two-step sign-in. */
  mfaRequired: boolean;
  memberCount: number;
  createdAt: number;
};

export type GroupDetail = Group & Grants & {members: string[]};

export type GroupInput = Partial<Grants> & {
  name?: string;
  role?: Role;
  mfaRequired?: boolean;
  members?: string[];
};

export type Folder = {
  id: string;
  name: string;
  /** null at the top level. */
  parentId: string | null;
};

/** Who is granted a connection or a folder directly. */
export type Access = {users: string[]; groups: string[]};

export type ConnectionSummary = {
  id: string;
  name: string;
  protocol: string;
  hostname: string | null;
  port: string | null;
  guacdHost: string | null;
  guacdPort: number | null;
  /** The folder it is in; null at the top level. */
  parentId: string | null;
  /** The `dpi` and `resize-method` parameters, for the session menu. */
  dpi: string | null;
  resizeMethod: string | null;
  /** The `font-size` parameter of a terminal; older gateways leave it out. */
  fontSize?: string | null;
  /** The `read-only`, `disable-copy` and `disable-paste` parameters; older gateways leave them out. */
  readOnly?: boolean;
  disableCopy?: boolean;
  disablePaste?: boolean;
  /** Opt-in RDP microphone and camera redirection switches; older gateways leave them out. */
  enableAudioInput?: boolean;
  enableCamera?: boolean;
  /** Sessions open with IronRDP's client; older gateways leave it out. */
  ironrdpDefault?: boolean;
  /** The session menu switches between molcajete's client and IronRDP's. */
  ironrdpSwitch?: boolean;
  /** Desktop sessions show the bottom key bar by default; older gateways leave it out. */
  desktopKeyBar?: boolean;
  /** External protocol plugin ID when `protocol` comes from a plugin. */
  pluginId?: string;
};

export type PluginFieldOption = {
  value: string;
  label: string;
  labels?: Record<string, string>;
};

export type PluginField = {
  name: string;
  label: string;
  labels?: Record<string, string>;
  kind: 'text' | 'password' | 'number' | 'multiline' | 'switch' | 'select';
  description?: string;
  descriptions?: Record<string, string>;
  placeholder?: string;
  isRequired?: boolean;
  isSecret?: boolean;
  options?: PluginFieldOption[];
  onValue?: string;
  defaultValue?: string;
  section?: 'security' | 'display' | 'visual-effects' | 'input';
};

export type PluginSetupAction = {
  id: string;
  label: string;
  labels?: Record<string, string>;
  description?: string;
  descriptions?: Record<string, string>;
};

export type PluginCapabilities = {
  recording: boolean;
  sharing: boolean;
  tickets: boolean;
};

export type PluginClientConfig = {
  entryPath: string;
  iframeAllow: string[];
};

export type PluginProtocol = {
  pluginId: string;
  pluginName: string;
  status: string;
  id: string;
  label: string;
  labels?: Record<string, string>;
  fields: PluginField[];
  secretParameters?: string[];
  capabilities: PluginCapabilities;
  setupActions?: PluginSetupAction[];
  client: PluginClientConfig;
};

export type PluginActionResult = {
  status: 'completed' | 'pending' | 'failed';
  message?: string;
  code?: string;
  continuation?: string;
  pollIntervalMs?: number;
  setParameters?: Record<string, string>;
  fieldOptions?: Record<string, PluginFieldOption[]>;
};

export type PluginSession = {
  sessionId: string;
  pluginId: string;
  /** Holds the session token in its path; the plugin's client resolves its own URLs against it. */
  iframeUrl: string;
  iframeAllow: string[];
  /** `sandbox` tokens of the client's frame. Never `allow-same-origin`: the client gets an opaque origin. */
  iframeSandbox: string[];
  sessionToken: string;
  heartbeatIntervalMs: number;
};

/** A one-time credential for IronRDP's client (`POST /api/connections/{id}/ironrdp`). */
export type IronRdpGrant = {token: string; username: string; password: string};

export type Connection = {
  id: string;
  name: string;
  protocol: string;
  guacdHost: string | null;
  guacdPort: number | null;
  /** Seconds to wait for the guacd handshake; null uses the gateway's `[guacd] handshake_timeout`. */
  guacdHandshakeTimeout?: number | null;
  /**
   * guacd parameters. Stored credentials (see `isSensitive`) never come
   * back: they are named in `storedSecrets` instead, and saving without
   * one keeps the stored value.
   */
  parameters: Record<string, string>;
  /** Credentials that have a stored value; read only. */
  storedSecrets?: string[];
  /** Stored credentials to remove when saving. */
  clearSecrets?: string[];
  /** Where a new connection goes; editing does not move it. */
  parentId?: string | null;
  /** molcajete's own settings, never sent to guacd (see `ATTRIBUTES`). */
  attributes?: Record<string, string>;
  /** Owning external plugin ID when `protocol` comes from a plugin; read only. */
  pluginId?: string;
};

export type PluginSessionStats = {
  rttMs?: number;
  bytesToBrowser?: number;
  bytesToHost?: number;
};

/** Connection attributes the gateway knows; flags are "true" or absent. */
export const ATTRIBUTES = {
  record: 'record-sessions',
  recordKeys: 'record-keys',
  recordExcludeMouse: 'record-exclude-mouse',
  recordMolcajeteFormats: 'record-molcajete-formats',
  recordOnDemand: 'record-on-demand',
  ironrdpDefault: 'ironrdp-default',
  ironrdpSwitch: 'ironrdp-switch',
  desktopKeyBar: 'desktop-key-bar',
} as const;

/** A recorded session (`/api/recordings`). */
export type Recording = {
  id: string;
  connectionId: string;
  connectionName: string;
  protocol: string;
  userId: string;
  username: string;
  fileName: string;
  /** The recording holds the key presses of the session. */
  includeKeys: boolean;
  startedAt: number;
  /** Null while the session is still being recorded. */
  endedAt: number | null;
  sizeBytes: number;
  /** The session (tunnel id); null for recordings older than this field. */
  sessionId: string | null;
  /** Who started it from the session menu; null for *Record sessions*. */
  startedBy: string | null;
};

/** One entry of the audit log (`/api/audit`). */
export type AuditEntry = {
  id: string;
  occurredAt: number;
  /** Null for someone not signed in, or the gateway itself. */
  actorId: string | null;
  /** The actor's username at the time, or the name a failed sign-in gave. */
  actorName: string | null;
  sourceAddress: string | null;
  /** Such as `user.update`; `GET /api/audit/actions` lists them. */
  action: string;
  targetType: string | null;
  targetId: string | null;
  targetName: string | null;
  /** `{field: {from, to}}`, `{field: {added, removed}}` or a detail value; secrets redacted. */
  changes: Record<string, unknown> | null;
};

/** An API token as listed (`/api/tokens`); the token itself is only shown when it is created. */
export type ApiToken = {
  id: string;
  name: string;
  /** The first characters of the token, to recognise it. */
  prefix: string;
  userId: string;
  username: string;
  /** Addresses and CIDR ranges it may be used from; empty for any. */
  allowedIps: string[];
  createdAt: number;
  expiresAt: number;
  lastUsedAt: number | null;
  lastUsedFrom: string | null;
};

export type ApiTokenInput = {name: string; expiresAt: number; allowedIps: string[]};

/** A new token: the only time `token` is shown. */
export type CreatedApiToken = ApiToken & {token: string};

/** What a one-time session link opens (`GET /api/tickets/{ticket}`). */
export type TicketInfo = {
  connectionId: string;
  name: string;
  protocol: string;
  dpi: string | null;
  resizeMethod: string | null;
  fontSize?: string | null;
  readOnly: boolean;
  disableCopy: boolean;
  disablePaste: boolean;
  enableAudioInput?: boolean;
  enableCamera?: boolean;
  desktopKeyBar?: boolean;
  pluginId?: string;
  expiresAt: number;
};

/** What `GET /api/audit` narrows to; empty fields do not filter. */
export type AuditFilter = {
  actor?: string;
  /** An action, or a prefix of whole parts such as `user`. */
  action?: string;
  target?: string;
  /** Unix milliseconds, inclusive. */
  from?: number;
  /** Unix milliseconds, exclusive. */
  to?: number;
};

export type AuditPage = {entries: AuditEntry[]; hasMore: boolean};

/** The query string of `/api/audit` for `filter`, plus `extra` (paging, format). */
export function auditQuery(filter: AuditFilter, extra: Record<string, string | number> = {}): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries({...filter, ...extra})) {
    if (value !== undefined && value !== '') params.set(key, String(value));
  }
  return params.toString();
}

/** Where every entry matching `filter` downloads as CSV. */
export function auditCsvUrl(filter: AuditFilter): string {
  return new URL(`api/audit?${auditQuery(filter, {format: 'csv'})}`, document.baseURI).href;
}

/** Optional features of the gateway (`/api/settings`). */
export type GatewaySettings = {clientReports: boolean; recordings: boolean};

export type UserInput = Partial<Grants> & {
  username?: string;
  password?: string;
  /** Remove the password, so that the user signs in through single sign-on or the directory. */
  removePassword?: boolean;
  role?: Role;
  disabled?: boolean;
  groups?: string[];
};

/** How people can sign in (`GET /api/auth/providers`). */
export type AuthProviders = {
  passwordLogin: boolean;
  /** Single sign-on through an OpenID Connect provider, when configured. */
  oidc: {displayName: string} | null;
  /** Users without a password here sign in with their directory password. */
  ldap: boolean;
  /** Passkeys work at this address: signing in with one alone, without a password. */
  passkeys: boolean;
};

/** The ways a sign-in can go on after the password. */
export type MfaMethods = {
  /** The user has a passkey for this address. */
  passkey: boolean;
  /** The user has an authenticator app. */
  totp: boolean;
  recoveryCode: boolean;
  /** A passkey can be set up at this address, for `enroll`. */
  passkeySetup: boolean;
};

/**
 * What a correct password leads to when the account uses two-step sign-in:
 * a passkey or a code (`verify`), or set it up first (`enroll`). No session
 * is open yet; the gateway keeps the sign-in pending for five minutes.
 */
export type MfaStep = {mfa: 'verify' | 'enroll'; methods: MfaMethods};

/** `POST /api/auth/login`: the signed-in user, or the step that comes next. */
export type LoginResult = Me | MfaStep;

/** A new authenticator app secret, also as an `otpauth://` URI and its QR code (an SVG document). */
export type TotpSetup = {secret: string; uri: string; qrSvg: string};

/** The signed-in user's two-step sign-in (`GET /api/auth/totp`). */
export type TotpStatus = {
  /** The authenticator app is on. */
  enabled: boolean;
  required: boolean;
  recoveryCodesLeft: number;
  /** Passkeys and security keys, at every address. */
  passkeyCount: number;
  /** Passkeys can be added at this address. */
  passkeysHere: boolean;
};

/** A passkey or security key (`/api/auth/passkeys`). */
export type Passkey = {
  /** The credential id, base64url. */
  id: string;
  userId: string;
  /** The host it was added at; it works only there. */
  rpId: string;
  name: string;
  createdAt: number;
  lastUsedAt: number | null;
};

/** A passkey added in the settings; `recoveryCodes` only when it is the first second step. */
export type AddedPasskey = {passkey: Passkey; recoveryCodes: string[]};

/** One-time codes for when the authenticator app is not at hand; shown once. */
export type RecoveryCodes = {recoveryCodes: string[]};

/** A username or an address locked out after too many failed sign-ins. */
export type Lockout = {
  kind: 'address' | 'username';
  /** The username, or the client address. */
  key: string;
  /** When the lockout ends, in Unix milliseconds. */
  until: number;
};

/** The lockouts in force (`/api/throttle`, administrators). */
export type Lockouts = {
  /**
   * The gateway's servers share failed sign-ins. When false, only the
   * lockouts of the server that answered are listed.
   */
  shared: boolean;
  lockouts: Lockout[];
};

/** Whose failed sign-ins to forget. */
export type UnlockTarget = {username: string} | {address: string} | {all: true};

/** Where single sign-on starts; a page navigation, not a fetch. */
export const OIDC_LOGIN_URL = 'api/auth/oidc/login';

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

let onUnauthorized: () => void = () => {};

/** Called whenever the session turns out to be gone (HTTP 401). */
export function setUnauthorizedHandler(handler: () => void) {
  onUnauthorized = handler;
}

/** Calls `api/<path>`; failures throw an {@link ApiError}. */
export async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await fetch(`api/${path}`, {
    method,
    credentials: 'same-origin',
    headers: body === undefined ? undefined : {'Content-Type': 'application/json'},
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) {
    let message = translate('api.requestFailed', {status: response.status});
    try {
      const data = await response.json();
      if (typeof data?.error === 'string') message = data.error;
    } catch {
      // Not JSON: keep the generic message.
    }
    // A wrong password, code or passkey while signing in is not a lost session.
    if (response.status === 401 && !path.startsWith('auth/login') && !path.startsWith('auth/passkey/'))
      onUnauthorized();
    throw new ApiError(response.status, message);
  }
  if (response.status === 204) return undefined as T;
  return (await response.json()) as T;
}

const id = (value: string) => encodeURIComponent(value);

async function pluginSessionRequest(
  method: 'POST' | 'DELETE',
  path: string,
  token?: string,
  keepalive = false,
  body?: unknown,
): Promise<void> {
  const headers: Record<string, string> = {};
  if (token) headers['X-Molcajete-Plugin-Session'] = token;
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  const response = await fetch(`api/${path}`, {
    method,
    credentials: 'same-origin',
    keepalive,
    headers: Object.keys(headers).length > 0 ? headers : undefined,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) {
    throw new ApiError(response.status, translate('api.requestFailed', {status: response.status}));
  }
}

// The configuration does not change while the page is open.
let providers: Promise<AuthProviders> | null = null;
function authProviders(): Promise<AuthProviders> {
  providers ??= request<AuthProviders>('GET', 'auth/providers').catch(err => {
    providers = null;
    throw err;
  });
  return providers;
}

export const api = {
  me: () => request<Me>('GET', 'auth/me'),
  login: (username: string, password: string) =>
    request<LoginResult>('POST', 'auth/login', {username, password}),
  /** The code after the password: from the authenticator app, or a recovery code. */
  loginCode: (code: string) => request<Me>('POST', 'auth/login/totp', {code}),
  /** Sets up two-step sign-in while signing in, when the account must use it. */
  loginTotpSetup: () => request<TotpSetup>('POST', 'auth/login/totp/setup', {}),
  loginTotpConfirm: (code: string) => request<Me & RecoveryCodes>('POST', 'auth/login/totp/confirm', {code}),
  /** A passkey after the password. */
  loginPasskeyStart: () => request<Ceremony<RequestOptionsJson>>('POST', 'auth/login/passkey/start', {}),
  loginPasskeyFinish: (ceremonyId: string, credential: AssertionJson) =>
    request<Me>('POST', 'auth/login/passkey/finish', {ceremonyId, credential}),
  /** Adds a passkey while signing in, when the account must use two-step sign-in. */
  loginPasskeyRegisterStart: () =>
    request<Ceremony<CreationOptionsJson>>('POST', 'auth/login/passkey/register/start', {}),
  loginPasskeyRegisterFinish: (ceremonyId: string, name: string, credential: RegistrationJson) =>
    request<Me & RecoveryCodes>('POST', 'auth/login/passkey/register/finish', {ceremonyId, name, credential}),
  /** Signs in with a passkey alone, without a username or password. */
  passkeyStart: () => request<Ceremony<RequestOptionsJson>>('POST', 'auth/passkey/start', {}),
  passkeyFinish: (ceremonyId: string, credential: AssertionJson) =>
    request<Me>('POST', 'auth/passkey/finish', {ceremonyId, credential}),
  /** `logoutUrl`: where to sign out at the identity provider too. */
  logout: () => request<{logoutUrl?: string} | undefined>('POST', 'auth/logout'),
  providers: authProviders,
  changePassword: (currentPassword: string, newPassword: string) =>
    request<void>('PUT', 'auth/password', {currentPassword, newPassword}),
  totpStatus: () => request<TotpStatus>('GET', 'auth/totp'),
  totpSetup: () => request<TotpSetup>('POST', 'auth/totp/setup', {}),
  totpConfirm: (code: string) => request<RecoveryCodes>('POST', 'auth/totp/confirm', {code}),
  totpDisable: (code: string) => request<void>('POST', 'auth/totp/disable', {code}),
  newRecoveryCodes: (code: string) => request<RecoveryCodes>('POST', 'auth/totp/recovery-codes', {code}),
  passkeys: () => request<Passkey[]>('GET', 'auth/passkeys'),
  passkeyRegisterStart: () =>
    request<Ceremony<CreationOptionsJson>>('POST', 'auth/passkeys/register/start', {}),
  passkeyRegisterFinish: (ceremonyId: string, name: string, credential: RegistrationJson) =>
    request<AddedPasskey>('POST', 'auth/passkeys/register/finish', {ceremonyId, name, credential}),
  /** `code` (a recovery code or one from the app) when it is the last second step. */
  removePasskey: (passkeyId: string, code?: string) =>
    request<void>('POST', `auth/passkeys/${id(passkeyId)}/remove`, code === undefined ? {} : {code}),

  connections: () => request<ConnectionSummary[]>('GET', 'connections'),
  connection: (connectionId: string) => request<Connection>('GET', `connections/${id(connectionId)}`),
  createConnection: (c: Connection) => request<Connection>('POST', 'connections', c),
  updateConnection: (c: Connection) => request<Connection>('PUT', `connections/${id(c.id)}`, c),
  deleteConnection: (connectionId: string) => request<void>('DELETE', `connections/${id(connectionId)}`),
  moveConnection: (connectionId: string, parentId: string | null) =>
    request<void>('PUT', `connections/${id(connectionId)}/parent`, {parentId}),
  ironrdpGrant: (connectionId: string) =>
    request<IronRdpGrant>('POST', `connections/${id(connectionId)}/ironrdp`),
  protocols: () => request<PluginProtocol[]>('GET', 'protocols'),
  createPluginSession: (connectionId: string) =>
    request<PluginSession>('POST', `connections/${id(connectionId)}/plugin-session`, {}),
  createTicketPluginSession: (ticket: string) =>
    request<PluginSession>('POST', `tickets/${id(ticket)}/plugin-session`, {}),
  heartbeatPluginSession: (sessionId: string, token?: string, stats?: PluginSessionStats) =>
    pluginSessionRequest('POST', `plugin-sessions/${id(sessionId)}/heartbeat`, token, false, stats),
  endPluginSession: (sessionId: string, token?: string, keepalive = false) =>
    pluginSessionRequest('DELETE', `plugin-sessions/${id(sessionId)}`, token, keepalive),
  runPluginAction: (
    pluginId: string,
    actionId: string,
    body: {
      connectionId?: string;
      protocol: string;
      parameters: Record<string, string>;
      input?: unknown;
      continuation?: string;
    },
  ) => request<PluginActionResult>('POST', `plugins/${id(pluginId)}/actions/${id(actionId)}`, body),
  connectionAccess: (connectionId: string) =>
    request<Access>('GET', `connections/${id(connectionId)}/access`),
  setConnectionAccess: (connectionId: string, access: Access) =>
    request<Access>('PUT', `connections/${id(connectionId)}/access`, access),

  folders: () => request<Folder[]>('GET', 'folders'),
  createFolder: (name: string, parentId: string | null) =>
    request<Folder>('POST', 'folders', {name, parentId}),
  renameFolder: (folderId: string, name: string) => request<Folder>('PUT', `folders/${id(folderId)}`, {name}),
  moveFolder: (folderId: string, parentId: string | null) =>
    request<Folder>('PUT', `folders/${id(folderId)}/parent`, {parentId}),
  deleteFolder: (folderId: string) => request<void>('DELETE', `folders/${id(folderId)}`),
  folderAccess: (folderId: string) => request<Access>('GET', `folders/${id(folderId)}/access`),
  setFolderAccess: (folderId: string, access: Access) =>
    request<Access>('PUT', `folders/${id(folderId)}/access`, access),

  users: () => request<User[]>('GET', 'users'),
  user: (userId: string) => request<UserDetail>('GET', `users/${id(userId)}`),
  createUser: (input: UserInput) => request<UserDetail>('POST', 'users', input),
  updateUser: (userId: string, input: UserInput) => request<UserDetail>('PUT', `users/${id(userId)}`, input),
  deleteUser: (userId: string) => request<void>('DELETE', `users/${id(userId)}`),
  /** Turns a user's two-step sign-in off and removes their passkeys, e.g. after they lost their phone. */
  resetUserTotp: (userId: string) => request<void>('DELETE', `users/${id(userId)}/totp`),
  userPasskeys: (userId: string) => request<Passkey[]>('GET', `users/${id(userId)}/passkeys`),
  removeUserPasskey: (userId: string, passkeyId: string) =>
    request<void>('DELETE', `users/${id(userId)}/passkeys/${id(passkeyId)}`),

  lockouts: () => request<Lockouts>('GET', 'throttle'),
  /** Forgets failed sign-ins, which ends the lockouts they caused; `failures` is how many were forgotten. */
  unlock: (target: UnlockTarget) => request<{failures: number}>('POST', 'throttle/clear', target),

  groups: () => request<Group[]>('GET', 'groups'),
  group: (groupId: string) => request<GroupDetail>('GET', `groups/${id(groupId)}`),
  createGroup: (input: GroupInput) => request<GroupDetail>('POST', 'groups', input),
  updateGroup: (groupId: string, input: GroupInput) =>
    request<GroupDetail>('PUT', `groups/${id(groupId)}`, input),
  deleteGroup: (groupId: string) => request<void>('DELETE', `groups/${id(groupId)}`),

  recordings: () => request<Recording[]>('GET', 'recordings'),
  recording: (recordingId: string) => request<Recording>('GET', `recordings/${id(recordingId)}`),
  deleteRecording: (recordingId: string) => request<void>('DELETE', `recordings/${id(recordingId)}`),

  auditLog: (filter: AuditFilter, limit: number, offset: number) =>
    request<AuditPage>('GET', `audit?${auditQuery(filter, {limit, offset})}`),
  auditActions: () => request<string[]>('GET', 'audit/actions'),

  /** `all`: every user's tokens (administrators). */
  apiTokens: (scope: 'mine' | 'all') =>
    request<ApiToken[]>('GET', scope === 'all' ? 'tokens?scope=all' : 'tokens'),
  createApiToken: (input: ApiTokenInput) => request<CreatedApiToken>('POST', 'tokens', input),
  revokeApiToken: (tokenId: string) => request<void>('DELETE', `tokens/${id(tokenId)}`),
  ticket: (ticket: string) => request<TicketInfo>('GET', `tickets/${id(ticket)}`),

  settings: () => request<GatewaySettings>('GET', 'settings'),
};

/** Where the file of a recording is served; `download` asks the browser to save it. */
export function recordingFileUrl(recordingId: string, download = false): string {
  const path = `api/recordings/${id(recordingId)}/file${download ? '?download=true' : ''}`;
  return new URL(path, document.baseURI).href;
}

/** Connection managers and administrators manage connections and folders. */
export function canManageConnections(user: User) {
  return user.effectiveRole !== 'user';
}

export function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
