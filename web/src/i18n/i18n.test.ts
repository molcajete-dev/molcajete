import {afterEach, describe, expect, test} from 'bun:test';
import {
  LOCALE_STORAGE_KEY,
  createTranslator,
  detectLocale,
  formatMessage,
  getLocale,
  resetLocaleForTests,
  resolveInitialLocale,
  setLocale,
  subscribeLocale,
  translate,
  type MessageKey,
} from './index';
import {en} from './locales/en';
import {ko} from './locales/ko';
import {loginErrorMessage} from '../auth/loginError';
import {browserErrorMessage} from '../auth/webauthn';
import {recoveryCodesText} from '../auth/mfa';
import {passwordRule} from '../auth/password';
import {getRoles} from '../access/roles';
import {outcome} from '../activity/format';
import {changeRows} from '../audit/format';
import {fileTransferFields} from '../connections/fileTransfer';
import {getJumpHostFields, requiredLabel} from '../connections/jumpHosts';
import {getProtocols} from '../connections/protocols';
import {automaticScaleLabel} from '../session/displayScale';
import {transferStatus} from '../session/files';
import {describeIronRdpError} from '../session/ironrdp';
import {reduce, type SessionState} from '../session/useSessionEvents';
import {getLifetimes} from '../tokens/format';
import {describeLockout, remaining, unlockedUserText} from '../users/lockouts';

function extractPlaceholders(template: string): string[] {
  const matches = template.match(/\{[a-zA-Z0-9_]+\}/g) ?? [];
  return [...new Set(matches)].sort();
}

const originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
const originalNavigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
const originalDocument = Object.getOwnPropertyDescriptor(globalThis, 'document');

function restoreGlobals() {
  if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage);
  else delete (globalThis as {localStorage?: unknown}).localStorage;

  if (originalNavigator) Object.defineProperty(globalThis, 'navigator', originalNavigator);
  else delete (globalThis as {navigator?: unknown}).navigator;

  if (originalDocument) Object.defineProperty(globalThis, 'document', originalDocument);
  else delete (globalThis as {document?: unknown}).document;
}

afterEach(() => {
  restoreGlobals();
  resetLocaleForTests('en');
});

describe('i18n catalogs', () => {
  test('en and ko define the exact same keys and non-empty values', () => {
    const enKeys = Object.keys(en).sort();
    const koKeys = Object.keys(ko).sort();
    expect(koKeys).toEqual(enKeys);

    for (const key of enKeys as MessageKey[]) {
      expect(en[key].trim().length).toBeGreaterThan(0);
      expect(ko[key].trim().length).toBeGreaterThan(0);
    }
  });

  test('en and ko preserve identical placeholder tokens for every key', () => {
    for (const key of Object.keys(en) as MessageKey[]) {
      expect(extractPlaceholders(ko[key])).toEqual(extractPlaceholders(en[key]));
    }
  });
});

describe('i18n runtime', () => {
  test('detectLocale matches supported language prefixes and falls back to en', () => {
    expect(detectLocale(['ko-KR', 'en-US'])).toBe('ko');
    expect(detectLocale(['ko'])).toBe('ko');
    expect(detectLocale(['EN-gb', 'ko-KR'])).toBe('en');
    expect(detectLocale(['ja-JP', 'fr-FR'])).toBe('en');
    expect(detectLocale([])).toBe('en');
  });

  test('resolveInitialLocale prefers valid stored preference and falls back to browser language', () => {
    const store = new Map<string, string>();
    Object.defineProperty(globalThis, 'localStorage', {
      configurable: true,
      value: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => void store.set(key, value),
      },
    });
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {languages: ['ko-KR', 'en-US'], language: 'ko-KR'},
    });

    expect(resolveInitialLocale()).toBe('ko');

    store.set(LOCALE_STORAGE_KEY, 'en');
    expect(resolveInitialLocale()).toBe('en');

    store.set(LOCALE_STORAGE_KEY, 'invalid-locale');
    expect(resolveInitialLocale()).toBe('ko');
  });

  test('formatMessage interpolates strings, numbers, and zero, leaving unknown tokens intact', () => {
    expect(formatMessage('Hello {name}', {name: 'molcajete'})).toBe('Hello molcajete');
    expect(formatMessage('{count} left ({unknown})', {count: 0})).toBe('0 left ({unknown})');
  });

  test('setLocale persists preference, updates document lang, and notifies subscribers', () => {
    const store = new Map<string, string>();
    const doc = {documentElement: {lang: 'en'}};
    Object.defineProperty(globalThis, 'localStorage', {
      configurable: true,
      value: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => void store.set(key, value),
      },
    });
    Object.defineProperty(globalThis, 'document', {configurable: true, value: doc});

    let calls = 0;
    const unsubscribe = subscribeLocale(() => {
      calls += 1;
    });

    setLocale('ko');
    expect(getLocale()).toBe('ko');
    expect(store.get(LOCALE_STORAGE_KEY)).toBe('ko');
    expect(doc.documentElement.lang).toBe('ko');
    expect(calls).toBe(1);
    expect(translate('nav.connections')).toBe('연결');

    setLocale('ko');
    expect(calls).toBe(1);

    unsubscribe();
    setLocale('en');
    expect(calls).toBe(1);
    expect(doc.documentElement.lang).toBe('en');
  });
});

describe('Korean helper translations', () => {
  const koT = createTranslator('ko');

  test('auth helpers localize into Korean', () => {
    expect(loginErrorMessage('cancelled', koT)).toBe(ko['auth.loginError.cancelled']);
    expect(browserErrorMessage({name: 'SecurityError'}, koT)).toBe(ko['auth.webauthn.security']);
    expect(passwordRule(koT)).toContain('8');
    expect(recoveryCodesText(['aaaa-bbbb'], 'ana', koT)).toContain('ana');
  });

  test('access, connections, and token helpers localize into Korean', () => {
    expect(getRoles(koT).map(r => r.label)).toEqual(['사용자', '연결 관리자', '관리자']);
    const rdp = getProtocols(koT).find(p => p.value === 'rdp');
    expect(rdp?.fields.find(f => f.name === 'dpi')?.placeholder).toBe(ko['session.scale.automatic']);
    expect(fileTransferFields('ssh', koT)[0]?.label).toBe(ko['connections.fileTransfer.enableSftp']);
    expect(getJumpHostFields(koT)[0]?.label).toBe(ko['connections.jumpHosts.hosts']);
    expect(requiredLabel('jump-host-2-password', koT)).toBe('점프 호스트 2 비밀번호');
    expect(getLifetimes(koT).map(l => l.label)).toEqual(['7일', '30일', '90일', '1년']);
  });

  test('activity, audit, and user lockout helpers localize into Korean', () => {
    expect(outcome({endStatus: 0, endReason: null}, koT).label).toBe('종료됨');
    expect(outcome({endStatus: 0x0203, endReason: null}, koT).label).toBe('원격 데스크톱 오류 (515)');
    expect(changeRows({groups: {added: ['ops'], removed: ['qa']}}, koT)).toEqual([
      {field: 'groups', before: '제거됨: qa', after: '추가됨: ops'},
    ]);
    expect(remaining(10_000, 0, koT)).toBe('1분 미만 동안');
    expect(describeLockout({kind: 'username', key: 'alice', until: 10_000}, 0, koT)).toBe(
      '사용자 이름, 1분 미만 동안 잠김',
    );
    expect(unlockedUserText('alice', koT)).toContain('alice');
  });

  test('session helpers localize into Korean', () => {
    expect(automaticScaleLabel(koT)).toBe(ko['session.scale.automatic']);
    expect(
      transferStatus(
        {
          id: '1',
          name: 'a.txt',
          path: '/a.txt',
          direction: 'upload',
          bytes: 1024,
          total: 2048,
          state: 'active',
        },
        koT,
      ),
    ).toBe('업로드 중 · 1.0 KB / 2.0 KB');
    expect(describeIronRdpError({kind: () => 1, backtrace: () => 'denied'}, koT).title).toBe(
      ko['session.ironrdp.refusedSignInTitle'],
    );

    const initial: SessionState = {
      status: {kind: 'connecting'},
      required: null,
      clipboard: '',
      isUnstable: false,
      stats: null,
      canChangeDisplay: true,
      link: null,
      videoMode: null,
      isAudioBlocked: false,
      audioInput: {available: false, capturing: false, rate: null, channels: null},
      camera: {available: false, streaming: null},
      modifiers: {ctrl: 'off', alt: 'off', shift: 'off', meta: 'off'},
    };
    const next = reduce(
      initial,
      {type: 'error', detail: {message: 'tunnel closed', name: 'E', code: 0x020b}},
      koT,
    );
    expect(next.status).toEqual({
      kind: 'failed',
      title: ko['session.events.endedByAdminTitle'],
      detail: ko['session.events.endedByAdminDetail'],
    });
  });
});
