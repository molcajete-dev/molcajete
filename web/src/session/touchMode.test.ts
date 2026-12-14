import {afterEach, describe, expect, test} from 'bun:test';
import {DEFAULT_TOUCH_MODE, readTouchMode, writeTouchMode} from './touchMode';

const originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');

function mockStorage() {
  const store = new Map<string, string>();
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => void store.set(key, value),
    },
  });
  return store;
}

afterEach(() => {
  if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage);
  else delete (globalThis as {localStorage?: unknown}).localStorage;
});

describe('touch mode preference', () => {
  test('defaults to trackpad when unset or invalid', () => {
    const store = mockStorage();
    expect(DEFAULT_TOUCH_MODE).toBe('trackpad');
    expect(readTouchMode()).toBe('trackpad');

    store.set('molcajete.touchMode', JSON.stringify('invalid'));
    expect(readTouchMode()).toBe('trackpad');

    store.set('molcajete.touchMode', 'not-json');
    expect(readTouchMode()).toBe('trackpad');
  });

  test('persists direct and trackpad choices', () => {
    mockStorage();
    writeTouchMode('direct');
    expect(readTouchMode()).toBe('direct');

    writeTouchMode('trackpad');
    expect(readTouchMode()).toBe('trackpad');
  });
});
