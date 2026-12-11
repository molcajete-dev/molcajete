import {describe, expect, test} from 'bun:test';
import {
  applyPluginParameters,
  changeProtocol,
  clearSecret,
  countJumpHops,
  countVisualEffects,
  keepSecret,
  otherStoredSecrets,
  secretState,
  emptyConnectionForm,
  extraParameter,
  slugify,
  tabBadgeCounts,
  toConnection,
  toConnectionForm,
} from './connectionForm';
import {requiredLabel} from './jumpHosts';
import {getProtocols, selectOptionsWith} from './protocols';
import type {PluginProtocol} from '../api';

const rdp = {
  id: 'office',
  name: 'Office',
  protocol: 'rdp',
  guacdHost: null,
  guacdPort: null,
  guacdHandshakeTimeout: null,
  parameters: {hostname: '10.0.0.20', security: 'nla', 'color-depth': '16'},
  attributes: {},
};

describe('connection form', () => {
  test('takes a tmux session name for SSH and refuses one tmux would not', () => {
    const ssh = {...rdp, protocol: 'ssh', parameters: {hostname: '10.0.0.30', 'tmux-session': 'team-1'}};
    const form = toConnectionForm(ssh);
    expect(form.fields['tmux-session']).toBe('team-1');
    expect(form.extras).toEqual([]);
    expect(toConnection(form)).toEqual({ok: true, connection: ssh});
    for (const bad of ['my session', 'a.b', 'a:b', "a'b", 'x'.repeat(65)]) {
      const result = toConnection({...form, fields: {...form.fields, 'tmux-session': bad}});
      expect(result).toMatchObject({ok: false, tab: 'connection'});
    }
  });

  test('splits protocol fields from other parameters', () => {
    const form = toConnectionForm(rdp);
    expect(form.fields).toEqual({hostname: '10.0.0.20', security: 'nla'});
    expect(form.extras.map(e => [e.name, e.value])).toEqual([['color-depth', '16']]);
  });

  test('keeps every value when the protocol changes and back', () => {
    const ssh = changeProtocol(toConnectionForm(rdp), 'ssh');
    expect(ssh.fields).toEqual({hostname: '10.0.0.20'});
    expect(ssh.extras.map(e => e.name).sort()).toEqual(['color-depth', 'security']);
    const back = changeProtocol(ssh, 'rdp');
    expect(back.fields).toEqual({hostname: '10.0.0.20', security: 'nla'});
  });

  test('round-trips to the API shape and drops empty values', () => {
    const form = toConnectionForm(rdp);
    form.extras.push(extraParameter('', 'ignored'), extraParameter('enable-audio', ''));
    form.fields.username = '';
    const result = toConnection(form);
    expect(result).toEqual({ok: true, connection: rdp});
  });

  test('new RDP connections resize the desktop to the window', () => {
    const form = changeProtocol({...emptyConnectionForm(), name: 'New'}, 'rdp', true);
    expect(form.fields).toEqual({'resize-method': 'display-update'});
    // Existing connections keep what they have.
    expect(changeProtocol(toConnectionForm({...rdp, protocol: 'vnc'}), 'rdp').fields).toEqual({
      hostname: '10.0.0.20',
      security: 'nla',
    });
    // A switch turned off is not stored, so guacd's default (none) applies.
    form.fields['resize-method'] = '';
    expect(toConnection(form)).toMatchObject({ok: true, connection: {parameters: {}}});
  });

  test('round-trips the display fields', () => {
    const display = {...rdp, parameters: {...rdp.parameters, 'resize-method': 'display-update', dpi: '144'}};
    const form = toConnectionForm(display);
    expect(form.fields).toMatchObject({'resize-method': 'display-update', dpi: '144'});
    expect(form.extras.map(e => e.name)).toEqual(['color-depth']);
    expect(toConnection(form)).toEqual({ok: true, connection: display});
    // Automatic is no `dpi` at all.
    form.fields.dpi = '';
    expect(toConnection(form)).toMatchObject({ok: true, connection: {parameters: {hostname: '10.0.0.20'}}});
    const result = toConnection(form);
    expect(result.ok && 'dpi' in result.connection.parameters).toBe(false);
  });

  test('shows the RDP visual effects on switches that store true or nothing', () => {
    // Set under Advanced before the form had switches for them.
    const effects = {
      ...rdp,
      parameters: {...rdp.parameters, 'enable-wallpaper': 'true', 'enable-theming': 'true'},
    };
    const form = toConnectionForm(effects);
    expect(form.fields).toMatchObject({'enable-wallpaper': 'true', 'enable-theming': 'true'});
    expect(form.extras.map(e => e.name)).toEqual(['color-depth']);
    expect(toConnection(form)).toEqual({ok: true, connection: effects});
    // On stores true; off stores nothing, leaving the effect off.
    form.fields['enable-menu-animations'] = 'true';
    form.fields['enable-wallpaper'] = '';
    const result = toConnection(form);
    expect(result.ok && result.connection.parameters).toEqual({
      ...rdp.parameters,
      'enable-theming': 'true',
      'enable-menu-animations': 'true',
    });
    // New connections get none of them.
    const fresh = changeProtocol({...emptyConnectionForm(), name: 'New'}, 'rdp', true);
    expect(Object.keys(fresh.fields).filter(name => name.startsWith('enable-'))).toEqual([]);
  });

  test('uses the guacd port only with a host', () => {
    const form = {...toConnectionForm(rdp), guacdPort: '4823'};
    expect(toConnection(form)).toMatchObject({ok: true, connection: {guacdHost: null, guacdPort: null}});
    expect(toConnection({...form, guacdHost: ' 127.0.0.1 '})).toMatchObject({
      ok: true,
      connection: {guacdHost: '127.0.0.1', guacdPort: 4823},
    });
    expect(toConnection({...form, guacdPort: 'x'})).toMatchObject({ok: false});
    expect(toConnection({...form, name: ' '})).toMatchObject({ok: false});
  });

  test('round-trips the handshake timeout, with or without a guacd host', () => {
    const slow = {...rdp, guacdHandshakeTimeout: 60};
    const form = toConnectionForm(slow);
    expect(form.guacdHandshakeTimeout).toBe('60');
    expect(toConnection(form)).toEqual({ok: true, connection: slow});
    expect(toConnection({...form, guacdHandshakeTimeout: ' '})).toMatchObject({
      ok: true,
      connection: {guacdHandshakeTimeout: null},
    });
    for (const bad of ['0', '3601', '1.5', 'x']) {
      expect(toConnection({...form, guacdHandshakeTimeout: bad})).toMatchObject({ok: false});
    }
  });

  test('round-trips the clipboard and input switches on every protocol', () => {
    for (const protocol of ['vnc', 'rdp', 'ssh', 'telnet', 'kubernetes']) {
      const restricted = {
        ...rdp,
        protocol,
        parameters: {
          hostname: '10.0.0.20',
          'read-only': 'true',
          'disable-copy': 'true',
          'disable-paste': 'true',
        },
      };
      const form = toConnectionForm(restricted);
      expect(form.fields).toMatchObject({
        'read-only': 'true',
        'disable-copy': 'true',
        'disable-paste': 'true',
      });
      expect(form.extras).toEqual([]);
      expect(toConnection(form)).toEqual({ok: true, connection: restricted});
      // A switch turned off is left out, so guacd's default (allowed) applies.
      form.fields['disable-copy'] = '';
      const result = toConnection(form);
      expect(result.ok && 'disable-copy' in result.connection.parameters).toBe(false);
    }
  });

  test('keeps recording choices as attributes, not parameters', () => {
    const recorded = {...rdp, attributes: {'record-sessions': 'true', 'record-exclude-mouse': 'true'}};
    const form = toConnectionForm(recorded);
    expect(form.recording).toEqual({
      record: true,
      keys: false,
      mouse: false,
      molcajeteFormats: false,
      onDemand: false,
    });
    expect(form.extras.map(e => e.name)).toEqual(['color-depth']);
    expect(toConnection(form)).toEqual({ok: true, connection: recorded});
    const keys = toConnection({...form, recording: {...form.recording, keys: true, mouse: true}});
    expect(keys).toMatchObject({
      ok: true,
      connection: {
        attributes: {'record-sessions': 'true', 'record-keys': 'true'},
        parameters: rdp.parameters,
      },
    });
    expect(emptyConnectionForm().recording).toEqual({
      record: false,
      keys: false,
      mouse: true,
      molcajeteFormats: false,
      onDemand: false,
    });
    // Recording from the session menu is an attribute of its own.
    const onDemand = toConnection({...form, recording: {...form.recording, record: false, onDemand: true}});
    expect(onDemand).toMatchObject({
      ok: true,
      connection: {attributes: {'record-on-demand': 'true', 'record-exclude-mouse': 'true'}},
    });
  });

  test('keeps the RDP client choice as attributes, for unrecorded RDP connections only', () => {
    const ironrdp = {...rdp, attributes: {'ironrdp-default': 'true', 'ironrdp-switch': 'true'}};
    const form = toConnectionForm(ironrdp);
    expect(form.rdpClient).toEqual({client: 'ironrdp', canSwitch: true});
    expect(toConnection(form)).toEqual({ok: true, connection: ironrdp});
    expect(emptyConnectionForm().rdpClient).toEqual({client: 'molcajete', canSwitch: false});
    // Recorded sessions use molcajete's client, which the gateway records.
    const recorded = toConnection({...form, recording: {...form.recording, record: true}});
    expect(recorded).toMatchObject({ok: true, connection: {attributes: {'record-sessions': 'true'}}});
    // Other protocols have no choice to keep.
    const vnc = toConnection(changeProtocol(form, 'vnc'));
    expect(vnc).toMatchObject({ok: true, connection: {attributes: {}}});
  });

  test('keeps the desktop key bar default as an attribute on desktop protocols only', () => {
    expect(emptyConnectionForm().desktopKeyBar).toBe(false);
    for (const protocol of ['vnc', 'rdp']) {
      const withBar = {...rdp, protocol, attributes: {'desktop-key-bar': 'true'}};
      const form = toConnectionForm(withBar);
      expect(form.desktopKeyBar).toBe(true);
      expect(toConnection(form)).toEqual({ok: true, connection: withBar});
    }
    const ssh = toConnection(
      changeProtocol(toConnectionForm({...rdp, attributes: {'desktop-key-bar': 'true'}}), 'ssh'),
    );
    expect(ssh).toMatchObject({ok: true, connection: {attributes: {}}});
  });

  test('stored credentials are kept unless replaced or cleared', () => {
    const stored = {...rdp, storedSecrets: ['password', 'sftp-password']};
    const form = toConnectionForm(stored);
    expect(secretState(form, 'password')).toBe('stored');
    expect(secretState(form, 'username')).toBe('none');
    expect(otherStoredSecrets(form)).toEqual(['sftp-password']);
    // Saved untouched: nothing about them is sent, so the gateway keeps them.
    expect(toConnection(form)).toEqual({ok: true, connection: rdp});

    // A typed value replaces one; clearing removes one.
    const replaced = {...form, fields: {...form.fields, password: 'new'}};
    expect(toConnection(replaced)).toMatchObject({ok: true, connection: {parameters: {password: 'new'}}});
    const cleared = clearSecret(replaced, 'sftp-password');
    expect(secretState(cleared, 'sftp-password')).toBe('cleared');
    expect(toConnection(cleared)).toMatchObject({ok: true, connection: {clearSecrets: ['sftp-password']}});
    expect(toConnection(keepSecret(cleared, 'sftp-password'))).not.toMatchObject({
      connection: {clearSecrets: expect.anything()},
    });

    // Clearing drops what was typed; typing again after clearing replaces.
    const clearedPassword = clearSecret(replaced, 'password');
    expect(clearedPassword.fields.password).toBeUndefined();
    expect(toConnection(clearedPassword)).toMatchObject({ok: true, connection: {clearSecrets: ['password']}});
    const retyped = {...clearedPassword, fields: {...clearedPassword.fields, password: 'again'}};
    const result = toConnection(retyped);
    expect(result).toMatchObject({ok: true, connection: {parameters: {password: 'again'}}});
    expect(result.ok && result.connection.clearSecrets).toBeFalsy();
  });

  test('suggests URL-safe ids', () => {
    expect(slugify('  My Desktop (VNC) ')).toBe('my-desktop-vnc');
  });

  test('a new connection goes into the chosen folder', () => {
    const form = {...emptyConnectionForm('databases'), name: 'Postgres', id: 'pg'};
    expect(toConnection(form)).toMatchObject({ok: true, connection: {parentId: 'databases'}});
    expect(toConnection({...form, parentId: ''})).not.toMatchObject({
      connection: {parentId: expect.anything()},
    });
  });
});

describe('jump hosts', () => {
  const ssh = {
    ...rdp,
    protocol: 'ssh',
    parameters: {
      hostname: 'db',
      'jump-hosts': 'admin@bastion',
      'jump-host-password': 'pw',
      'jump-host-2-password': 'other',
    },
  };

  test('shared jump host values are fields for every protocol; per-hop ones are extras', () => {
    const form = toConnectionForm(ssh);
    expect(form.fields).toEqual({hostname: 'db', 'jump-hosts': 'admin@bastion', 'jump-host-password': 'pw'});
    expect(form.extras.map(e => e.name)).toEqual(['jump-host-2-password']);
    const vnc = changeProtocol(form, 'vnc');
    expect(vnc.fields['jump-hosts']).toBe('admin@bastion');
    expect(toConnection(vnc)).toMatchObject({ok: true, connection: {parameters: ssh.parameters}});
  });

  test('file transfer parameters are fields of the protocols that have them, extras elsewhere', () => {
    const sftp = {
      ...ssh,
      parameters: {hostname: 'db', 'enable-sftp': 'true', 'sftp-disable-upload': 'true'},
    };
    const form = toConnectionForm(sftp);
    expect(form.fields['enable-sftp']).toBe('true');
    expect(form.extras).toEqual([]);
    const vnc = changeProtocol(form, 'vnc');
    expect(vnc.extras.map(e => e.name).sort()).toEqual(['enable-sftp', 'sftp-disable-upload']);
    expect(toConnection(vnc)).toMatchObject({ok: true, connection: {parameters: sftp.parameters}});
  });

  test('prompts get readable labels', () => {
    expect(requiredLabel('jump-host-password')).toBe('Jump host password');
    expect(requiredLabel('jump-host-2-password')).toBe('Jump host 2 password');
    expect(requiredLabel('password')).toBe('password');
  });
});

describe('tabs and badges', () => {
  test('validation failures point to the tab holding the invalid field', () => {
    const form = toConnectionForm(rdp);
    expect(toConnection({...form, name: ' '})).toMatchObject({ok: false, tab: 'connection'});
    expect(toConnection({...form, guacdPort: 'abc'})).toMatchObject({ok: false, tab: 'advanced'});
    expect(toConnection({...form, guacdHandshakeTimeout: '0'})).toMatchObject({
      ok: false,
      tab: 'advanced',
    });
  });

  test('counts jump hops across newlines and commas', () => {
    expect(countJumpHops(undefined)).toBe(0);
    expect(countJumpHops('  ')).toBe(0);
    expect(countJumpHops('admin@b1:22')).toBe(1);
    expect(countJumpHops('admin@b1:22\nops@b2, dev@b3 , ')).toBe(3);
  });

  test('counts enabled visual effects for RDP only', () => {
    const freshRdp = changeProtocol({...emptyConnectionForm(), name: 'Office'}, 'rdp', true);
    expect(countVisualEffects(freshRdp)).toBe(0);
    expect(
      countVisualEffects({
        ...freshRdp,
        fields: {...freshRdp.fields, 'enable-wallpaper': 'true', 'enable-theming': 'true'},
      }),
    ).toBe(2);
    expect(
      countVisualEffects({
        ...emptyConnectionForm(),
        protocol: 'ssh',
        fields: {'enable-wallpaper': 'true'},
      }),
    ).toBe(0);
  });

  test('computes non-default tab badge counts', () => {
    const freshRdp = changeProtocol({...emptyConnectionForm(), name: 'Office'}, 'rdp', true);
    expect(tabBadgeCounts(freshRdp)).toEqual({display: 0, features: 0, advanced: 0});

    const configured = {
      ...freshRdp,
      desktopKeyBar: true,
      guacdHost: '10.0.0.5',
      guacdHandshakeTimeout: '30',
      storedSecrets: ['password', 'sftp-password'],
      extras: [extraParameter('color-depth', '24')],
      rdpClient: {client: 'ironrdp' as const, canSwitch: true},
      fields: {
        ...freshRdp.fields,
        dpi: '144',
        'server-layout': 'ko-kr-qwerty',
        'enable-wallpaper': 'true',
        'read-only': 'true',
        'enable-drive': 'true',
        'enable-camera': 'true',
        'jump-hosts': 'jump@bastion',
      },
    };
    expect(tabBadgeCounts(configured)).toEqual({
      display: 5, // wallpaper + dpi + server-layout + desktopKeyBar + read-only
      features: 3, // enable-drive + enable-camera + ironrdp
      advanced: 5, // jump-hosts + guacdHost + timeout + sftp-password + color-depth
    });

    // Turning on recording disables IronRDP, so it no longer counts toward features.
    const recorded = {
      ...configured,
      recording: {...configured.recording, record: true},
    };
    expect(tabBadgeCounts(recorded).features).toBe(3); // enable-drive + enable-camera + recording
  });

  test('merges plugin protocols, resolves localized fields, and strips guacd/recording for plugins', () => {
    const sunshinePlugin: PluginProtocol[] = [
      {
        pluginId: 'sunshine',
        pluginName: 'Sunshine Plugin',
        status: 'online',
        id: 'sunshine',
        label: 'Sunshine',
        labels: {en: 'Sunshine', ko: '선샤인'},
        fields: [
          {
            name: 'hostname',
            label: 'Host',
            labels: {en: 'Host', ko: '호스트'},
            kind: 'text',
            isRequired: true,
          },
          {name: 'fps', label: 'FPS', kind: 'number', defaultValue: '60', section: 'display'},
          {name: 'client-key', label: 'Client Key', kind: 'password', isSecret: true},
        ],
        secretParameters: ['client-key', 'server-cert'],
        capabilities: {recording: false, sharing: false, tickets: true},
        setupActions: [{id: 'pair', label: 'Pair'}],
        client: {entryPath: '/client/index.html', iframeAllow: ['fullscreen', 'gamepad']},
      },
    ];

    const koProtocols = getProtocols(undefined, sunshinePlugin, 'ko');
    const koSunshine = koProtocols.find(p => p.value === 'sunshine')!;
    expect(koSunshine.label).toBe('선샤인');
    expect(koSunshine.fields[0].label).toBe('호스트');
    expect(koSunshine.fields.some(f => f.name === 'read-only')).toBe(true);

    const fresh = changeProtocol(
      {...emptyConnectionForm(), name: 'Gaming'},
      'sunshine',
      true,
      sunshinePlugin,
    );
    expect(fresh.fields.fps).toBe('60');

    const loaded = toConnectionForm(
      {
        id: 'gaming',
        name: 'Gaming',
        protocol: 'sunshine',
        guacdHost: 'stale-guacd',
        guacdPort: 4822,
        parameters: {hostname: '10.0.0.9', fps: '120', custom: 'x'},
        storedSecrets: ['client-key', 'server-cert'],
        attributes: {'record-sessions': 'true', 'desktop-key-bar': 'true'},
      },
      sunshinePlugin,
    );
    expect(loaded.fields).toEqual({hostname: '10.0.0.9', fps: '120'});
    expect(loaded.extras.map(e => e.name)).toEqual(['custom']);
    expect(otherStoredSecrets(loaded, sunshinePlugin)).toEqual(['server-cert']);

    const out = toConnection(loaded, undefined, sunshinePlugin);
    expect(out.ok).toBe(true);
    if (out.ok) {
      expect(out.connection.guacdHost).toBeNull();
      expect(out.connection.guacdPort).toBeNull();
      expect(out.connection.attributes).toEqual({});
    }
  });

  test('applies plugin setup parameters while un-clearing replaced secrets', () => {
    const base = {
      ...emptyConnectionForm(),
      storedSecrets: ['client-key', 'server-cert'],
      clearedSecrets: ['client-key', 'server-cert'],
    };
    const next = applyPluginParameters(base, {'client-key': 'new-key', hostname: '10.0.0.5'});
    expect(next.fields).toEqual({'client-key': 'new-key', hostname: '10.0.0.5'});
    expect(next.clearedSecrets).toEqual(['server-cert']);
  });

  test('preserves saved unknown select values before dynamic options are loaded', () => {
    expect(selectOptionsWith([], '881448767')).toEqual([{value: '881448767', label: '881448767'}]);
    expect(selectOptionsWith([{value: '881448767', label: 'Desktop'}], '881448767')).toEqual([
      {value: '881448767', label: 'Desktop'},
    ]);
    expect(selectOptionsWith([{value: '60', label: '60 fps'}], '')).toEqual([{value: '60', label: '60 fps'}]);
  });
});
