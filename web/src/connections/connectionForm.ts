// The connection form's state and its conversion from/to the API shape.
// Kept free of React so the rules can be tested directly.
import {ATTRIBUTES, type Connection, type PluginProtocol} from '../api';
import {translate, type TranslateFn} from '../i18n';
import {isTerminal} from '../session/terminal';
import {protocolInfo} from './protocols';
import {JUMP_HOST_FIELDS, JUMP_HOST_PARAMETERS} from './jumpHosts';
import {fileTransferFields, fileTransferSwitch} from './fileTransfer';

export type ConnectionTab = 'connection' | 'display' | 'features' | 'advanced';

export type TabBadgeCounts = {display: number; features: number; advanced: number};

export type ExtraParameter = {key: number; name: string; value: string};

export type ConnectionForm = {
  id: string;
  name: string;
  protocol: string;
  guacdHost: string;
  guacdPort: string;
  /** Seconds, '' for the gateway's default. */
  guacdHandshakeTimeout: string;
  /** Folder id, '' for the top level; only used when creating. */
  parentId: string;
  /**
   * Values of the fields the current protocol shows, of the jump host
   * fields, and new values of other stored credentials.
   */
  fields: Record<string, string>;
  /** Every other guacd parameter, edited as free name/value pairs. */
  extras: ExtraParameter[];
  recording: RecordingChoices;
  rdpClient: RdpClientChoices;
  /** Desktop sessions show the bottom key bar by default. */
  desktopKeyBar: boolean;
  /**
   * Credentials the gateway has stored. Their values never reach the form:
   * a value typed into `fields` replaces one, and saving without keeps it.
   */
  storedSecrets: string[];
  /** Stored credentials to remove when saving. */
  clearedSecrets: string[];
};

/** What a credential field shows instead of the stored value. */
export type SecretState = 'none' | 'stored' | 'cleared';

export function secretState(form: ConnectionForm, name: string): SecretState {
  if (!form.storedSecrets.includes(name)) return 'none';
  return form.clearedSecrets.includes(name) ? 'cleared' : 'stored';
}

/** Marks a stored credential for removal, dropping anything typed into it. */
export function clearSecret(form: ConnectionForm, name: string): ConnectionForm {
  const fields = {...form.fields};
  delete fields[name];
  return {
    ...form,
    fields,
    extras: form.extras.filter(e => e.name.trim() !== name),
    clearedSecrets: [...form.clearedSecrets.filter(n => n !== name), name],
  };
}

/** Keeps a stored credential that was marked for removal. */
export function keepSecret(form: ConnectionForm, name: string): ConnectionForm {
  return {...form, clearedSecrets: form.clearedSecrets.filter(n => n !== name)};
}

/** Applies parameters returned by a plugin setup action and un-marks any replaced secrets for removal. */
export function applyPluginParameters(form: ConnectionForm, params: Record<string, string>): ConnectionForm {
  return {
    ...form,
    fields: {...form.fields, ...params},
    clearedSecrets: form.clearedSecrets.filter(name => !(name in params)),
  };
}

/** Stored credentials without a field of their own, such as `sftp-password`. */
export function otherStoredSecrets(form: ConnectionForm, plugins: readonly PluginProtocol[] = []): string[] {
  const proto = protocolInfo(form.protocol, translate, plugins);
  const known = new Set([
    ...proto.fields.map(f => f.name),
    ...fileTransferFields(form.protocol).map(f => f.name),
  ]);
  const ignored = proto.pluginId ? new Set<string>() : JUMP_HOST_PARAMETERS;
  return form.storedSecrets.filter(name => !known.has(name) && !ignored.has(name));
}

/** Whether and how sessions are recorded (connection attributes, not guacd parameters). */
export type RecordingChoices = {
  record: boolean;
  /** Key presses, which include every password typed. */
  keys: boolean;
  mouse: boolean;
  /** molcajeted's zstd images and video, which only molcajete's player can play. */
  molcajeteFormats: boolean;
  /** The user of a session may record it from the session menu. */
  onDemand: boolean;
};

const NO_RECORDING: RecordingChoices = {
  record: false,
  keys: false,
  mouse: true,
  molcajeteFormats: false,
  onDemand: false,
};

function toRecordingChoices(attributes: Record<string, string> = {}): RecordingChoices {
  const flag = (name: string) => attributes[name] === 'true';
  return {
    record: flag(ATTRIBUTES.record),
    keys: flag(ATTRIBUTES.recordKeys),
    mouse: !flag(ATTRIBUTES.recordExcludeMouse),
    molcajeteFormats: flag(ATTRIBUTES.recordMolcajeteFormats),
    onDemand: flag(ATTRIBUTES.recordOnDemand),
  };
}

/** The attributes of the choices; the details are kept while recording is off. */
function toAttributes(r: RecordingChoices): Record<string, string> {
  const flags: [string, boolean][] = [
    [ATTRIBUTES.record, r.record],
    [ATTRIBUTES.recordKeys, r.keys],
    [ATTRIBUTES.recordExcludeMouse, !r.mouse],
    [ATTRIBUTES.recordMolcajeteFormats, r.molcajeteFormats],
    [ATTRIBUTES.recordOnDemand, r.onDemand],
  ];
  return Object.fromEntries(flags.filter(([, on]) => on).map(([name]) => [name, 'true']));
}

/** Which client RDP sessions open with, and whether the session menu switches. */
export type RdpClientChoices = {client: 'molcajete' | 'ironrdp'; canSwitch: boolean};

const MOLCAJETE_CLIENT: RdpClientChoices = {client: 'molcajete', canSwitch: false};

function toRdpClientChoices(attributes: Record<string, string> = {}): RdpClientChoices {
  return {
    client: attributes[ATTRIBUTES.ironrdpDefault] === 'true' ? 'ironrdp' : 'molcajete',
    canSwitch: attributes[ATTRIBUTES.ironrdpSwitch] === 'true',
  };
}

/**
 * Whether IronRDP's client can be chosen: for RDP only, and not for
 * recorded sessions, which the gateway records from molcajete's stream.
 */
function offersIronRdp(form: Pick<ConnectionForm, 'protocol' | 'recording'>) {
  return form.protocol === 'rdp' && !form.recording.record;
}

/** The IronRDP attributes, left out where the client cannot be chosen. */
function rdpClientAttributes(form: ConnectionForm): Record<string, string> {
  if (!offersIronRdp(form)) return {};
  const {client, canSwitch} = form.rdpClient;
  return {
    ...(client === 'ironrdp' ? {[ATTRIBUTES.ironrdpDefault]: 'true'} : {}),
    ...(canSwitch ? {[ATTRIBUTES.ironrdpSwitch]: 'true'} : {}),
  };
}

let nextExtraKey = 1;
export const extraParameter = (name = '', value = ''): ExtraParameter => ({key: nextExtraKey++, name, value});

/** Splits parameters into the protocol's own fields (with jump host and file transfer fields) and free extras. */
function splitParameters(
  protocol: string,
  parameters: Record<string, string>,
  plugins: readonly PluginProtocol[] = [],
) {
  const proto = protocolInfo(protocol, translate, plugins);
  const known = new Set([
    ...proto.fields.map(f => f.name),
    ...(proto.pluginId ? [] : JUMP_HOST_FIELDS.map(f => f.name)),
    ...fileTransferFields(protocol).map(f => f.name),
  ]);
  const fields: Record<string, string> = {};
  const extras: ExtraParameter[] = [];
  for (const [name, value] of Object.entries(parameters)) {
    if (known.has(name)) fields[name] = value;
    else extras.push(extraParameter(name, value));
  }
  return {fields, extras};
}

/** All parameters with a value; protocol fields win over extras of the same name. */
function joinParameters(form: ConnectionForm): Record<string, string> {
  const parameters: Record<string, string> = {};
  for (const {name, value} of form.extras) {
    if (name.trim() && value !== '') parameters[name.trim()] = value;
  }
  for (const [name, value] of Object.entries(form.fields)) {
    if (value !== '') parameters[name] = value;
  }
  return parameters;
}

export function emptyConnectionForm(parentId: string | null = null): ConnectionForm {
  return {
    id: '',
    name: '',
    protocol: 'vnc',
    guacdHost: '',
    guacdPort: '',
    guacdHandshakeTimeout: '',
    parentId: parentId ?? '',
    fields: {},
    extras: [],
    recording: NO_RECORDING,
    rdpClient: MOLCAJETE_CLIENT,
    desktopKeyBar: false,
    storedSecrets: [],
    clearedSecrets: [],
  };
}

export function toConnectionForm(c: Connection, plugins: readonly PluginProtocol[] = []): ConnectionForm {
  return {
    id: c.id,
    name: c.name,
    protocol: c.protocol,
    guacdHost: c.guacdHost ?? '',
    guacdPort: c.guacdPort == null ? '' : String(c.guacdPort),
    guacdHandshakeTimeout: c.guacdHandshakeTimeout == null ? '' : String(c.guacdHandshakeTimeout),
    parentId: c.parentId ?? '',
    ...splitParameters(c.protocol, c.parameters, plugins),
    recording: toRecordingChoices(c.attributes),
    rdpClient: toRdpClientChoices(c.attributes),
    desktopKeyBar: c.attributes?.[ATTRIBUTES.desktopKeyBar] === 'true',
    storedSecrets: c.storedSecrets ?? [],
    clearedSecrets: [],
  };
}

/**
 * Switches protocol without losing anything: values the new protocol has
 * no field for move to the extras, and extras it does have a field for
 * move into that field. A new connection also gets the protocol's
 * defaults for fields that have no value.
 */
export function changeProtocol(
  form: ConnectionForm,
  protocol: string,
  isNew = false,
  plugins: readonly PluginProtocol[] = [],
): ConnectionForm {
  const changed = {...form, protocol, ...splitParameters(protocol, joinParameters(form), plugins)};
  if (isNew) {
    for (const field of protocolInfo(protocol, translate, plugins).fields) {
      if (field.defaultValue !== undefined && !changed.fields[field.name]) {
        changed.fields[field.name] = field.defaultValue;
      }
    }
  }
  return changed;
}

/** A URL-safe id derived from the name, suggested for new connections. */
export function slugify(name: string) {
  return name
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 64);
}

export function isGuacdPortValid(form: ConnectionForm) {
  const port = form.guacdPort.trim();
  return port === '' || /^\d{1,5}$/.test(port);
}

/** Empty, or whole seconds from 1 to an hour (what the gateway accepts). */
export function isHandshakeTimeoutValid(form: ConnectionForm) {
  const seconds = form.guacdHandshakeTimeout.trim();
  return seconds === '' || (/^\d{1,4}$/.test(seconds) && Number(seconds) >= 1 && Number(seconds) <= 3600);
}

/** Empty, or a name molcajeted accepts for `tmux-session` (SSH only). */
export function isTmuxSessionValid(form: ConnectionForm) {
  const name = (form.fields['tmux-session'] ?? '').trim();
  return form.protocol !== 'ssh' || name === '' || /^[A-Za-z0-9_-]{1,64}$/.test(name);
}

/** Number of jump hops listed in `jump-hosts` (newline- or comma-separated). */
export function countJumpHops(raw: string | undefined): number {
  if (!raw) return 0;
  return raw
    .split(/[\n,]/)
    .map(entry => entry.trim())
    .filter(Boolean).length;
}

/** Number of enabled RDP visual effects on the form. */
export function countVisualEffects(form: ConnectionForm, plugins: readonly PluginProtocol[] = []): number {
  return protocolInfo(form.protocol, translate, plugins)
    .fields.filter(field => field.section === 'visual-effects')
    .filter(field => form.fields[field.name] === 'true').length;
}

/** Non-default setting counts shown as badges on secondary tabs. */
export function tabBadgeCounts(
  form: ConnectionForm,
  plugins: readonly PluginProtocol[] = [],
): TabBadgeCounts {
  const proto = protocolInfo(form.protocol, translate, plugins);
  const isPlugin = Boolean(proto.pluginId);
  const ft = fileTransferSwitch(form.protocol);
  const pluginDisplayCount = isPlugin
    ? proto.fields.filter(f => f.section === 'display' && Boolean(form.fields[f.name])).length
    : 0;
  const display =
    countVisualEffects(form, plugins) +
    pluginDisplayCount +
    (form.protocol === 'rdp' && Boolean(form.fields['dpi']) ? 1 : 0) +
    (form.protocol === 'rdp' && Boolean(form.fields['server-layout']) ? 1 : 0) +
    ((form.protocol === 'ssh' || form.protocol === 'telnet') && Boolean(form.fields['font-size']) ? 1 : 0) +
    (!isTerminal(form.protocol) && !isPlugin && form.desktopKeyBar ? 1 : 0) +
    (form.fields['read-only'] === 'true' ? 1 : 0) +
    (form.fields['disable-copy'] === 'true' ? 1 : 0) +
    (form.fields['disable-paste'] === 'true' ? 1 : 0);

  const canRecord = !isPlugin || Boolean(proto.capabilities?.recording);
  const deviceFieldCount = proto.fields.filter(
    f => f.section === 'devices' && form.fields[f.name] === 'true',
  ).length;
  const features =
    (ft && form.fields[ft] === 'true' ? 1 : 0) +
    deviceFieldCount +
    (canRecord && (form.recording.record || form.recording.onDemand) ? 1 : 0) +
    (offersIronRdp(form) && (form.rdpClient.client === 'ironrdp' || form.rdpClient.canSwitch) ? 1 : 0);

  const advanced =
    (!isPlugin && countJumpHops(form.fields['jump-hosts']) > 0 ? 1 : 0) +
    (!isPlugin && form.guacdHost.trim() !== '' ? 1 : 0) +
    (!isPlugin && form.guacdHandshakeTimeout.trim() !== '' ? 1 : 0) +
    otherStoredSecrets(form, plugins).length +
    form.extras.filter(e => e.name.trim() !== '' || e.value !== '').length;

  return {display, features, advanced};
}

export type FormResult = {ok: true; connection: Connection} | {ok: false; reason: string; tab: ConnectionTab};

export function toConnection(
  form: ConnectionForm,
  t: TranslateFn = translate,
  plugins: readonly PluginProtocol[] = [],
): FormResult {
  if (!form.name.trim()) {
    return {ok: false, reason: t('connections.form.validation.missingName'), tab: 'connection'};
  }
  const proto = protocolInfo(form.protocol, t, plugins);
  const isPlugin = Boolean(proto.pluginId);
  if (!isPlugin && !isGuacdPortValid(form)) {
    return {ok: false, reason: t('connections.form.validation.invalidPort'), tab: 'advanced'};
  }
  if (!isPlugin && !isHandshakeTimeoutValid(form)) {
    return {ok: false, reason: t('connections.form.validation.invalidTimeout'), tab: 'advanced'};
  }
  if (!isTmuxSessionValid(form)) {
    return {ok: false, reason: t('connections.form.validation.invalidTmuxSession'), tab: 'connection'};
  }
  const guacdHost = isPlugin ? '' : form.guacdHost.trim();
  const guacdPort = isPlugin ? '' : form.guacdPort.trim();
  const parameters = joinParameters(form);
  // A value typed after clearing replaces the stored one anyway.
  const clearSecrets = form.clearedSecrets.filter(name => !(name in parameters));
  const handshakeTimeout = isPlugin ? '' : form.guacdHandshakeTimeout.trim();
  const canRecord = !isPlugin || Boolean(proto.capabilities?.recording);
  return {
    ok: true,
    connection: {
      id: form.id.trim(),
      name: form.name.trim(),
      protocol: form.protocol,
      guacdHost: guacdHost || null,
      guacdPort: guacdHost && guacdPort ? Number(guacdPort) : null,
      guacdHandshakeTimeout: handshakeTimeout ? Number(handshakeTimeout) : null,
      parameters,
      ...(clearSecrets.length > 0 ? {clearSecrets} : {}),
      ...(form.parentId ? {parentId: form.parentId} : {}),
      attributes: {
        ...(canRecord ? toAttributes(form.recording) : {}),
        ...rdpClientAttributes(form),
        ...(!isTerminal(form.protocol) && !isPlugin && form.desktopKeyBar
          ? {[ATTRIBUTES.desktopKeyBar]: 'true'}
          : {}),
      },
    },
  };
}
