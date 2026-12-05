import {describe, expect, test} from 'bun:test';
import {
  KeyboardCaptureController,
  handleBeforeUnload,
  installBeforeUnloadGuard,
  supportsKeyboardCapture,
  type KeyboardCaptureEnvironment,
} from './keyboardCapture';

function createFakeEnv(overrides: Partial<KeyboardCaptureEnvironment> = {}) {
  let fullscreenElement: Element | null = null;
  const listeners = new Set<() => void>();
  const calls: string[] = [];

  const env: KeyboardCaptureEnvironment = {
    getFullscreenElement: () => fullscreenElement,
    fullscreenEnabled: true,
    requestFullscreen: async () => {
      calls.push('requestFullscreen');
      fullscreenElement = {} as Element;
      for (const listener of listeners) listener();
    },
    exitFullscreen: async () => {
      calls.push('exitFullscreen');
      fullscreenElement = null;
      for (const listener of listeners) listener();
    },
    keyboard: {
      lock: async (keyCodes?: string[]) => {
        calls.push(keyCodes ? `lock:${keyCodes.join(',')}` : 'lock:all');
      },
      unlock: () => {
        calls.push('unlock');
      },
    },
    addFullscreenChangeListener: listener => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    ...overrides,
  };

  return {
    env,
    calls,
    listenerCount: () => listeners.size,
    setFullscreenElement: (el: Element | null) => {
      fullscreenElement = el;
    },
    fireFullscreenChange: () => {
      for (const listener of listeners) listener();
    },
  };
}

describe('supportsKeyboardCapture', () => {
  const readyDoc = {
    fullscreenEnabled: true,
    documentElement: {requestFullscreen: async () => {}} as unknown as HTMLElement,
  };

  test('returns true when fullscreen and navigator.keyboard.lock are available', () => {
    expect(supportsKeyboardCapture({keyboard: {lock: async () => {}, unlock: () => {}}}, readyDoc)).toBe(
      true,
    );
  });

  test('returns false when navigator.keyboard or lock is missing (Safari, Firefox, insecure context)', () => {
    expect(supportsKeyboardCapture({}, readyDoc)).toBe(false);
    expect(supportsKeyboardCapture({keyboard: undefined}, readyDoc)).toBe(false);
    expect(
      supportsKeyboardCapture(
        {keyboard: {unlock: () => {}} as unknown as {lock: () => Promise<void>; unlock: () => void}},
        readyDoc,
      ),
    ).toBe(false);
  });

  test('returns false when fullscreen is disabled or requestFullscreen is missing', () => {
    const nav = {keyboard: {lock: async () => {}, unlock: () => {}}};
    expect(supportsKeyboardCapture(nav, {...readyDoc, fullscreenEnabled: false})).toBe(false);
    expect(supportsKeyboardCapture(nav, {fullscreenEnabled: true, documentElement: {} as HTMLElement})).toBe(
      false,
    );
    expect(supportsKeyboardCapture(nav, undefined)).toBe(false);
    expect(supportsKeyboardCapture(undefined, readyDoc)).toBe(false);
  });
});

describe('KeyboardCaptureController', () => {
  test('enters full screen, locks all keys, and updates active state', async () => {
    const fake = createFakeEnv();
    const states: boolean[] = [];
    const controller = new KeyboardCaptureController(fake.env, active => states.push(active));

    expect(controller.isSupported).toBe(true);
    expect(await controller.enter()).toBe(true);
    expect(controller.isActive).toBe(true);
    expect(states).toEqual([true]);
    expect(fake.calls).toEqual(['requestFullscreen', 'lock:all']);
  });

  test('skips requestFullscreen when already fullscreen and still locks keys', async () => {
    const fake = createFakeEnv();
    fake.setFullscreenElement({} as Element);
    const controller = new KeyboardCaptureController(fake.env);

    expect(await controller.enter()).toBe(true);
    expect(controller.isActive).toBe(true);
    expect(fake.calls).toEqual(['lock:all']);
  });

  test('unlocks and resets state when browser exits full screen', async () => {
    const fake = createFakeEnv();
    const states: boolean[] = [];
    const controller = new KeyboardCaptureController(fake.env, active => states.push(active));

    await controller.enter();
    fake.setFullscreenElement(null);
    fake.fireFullscreenChange();

    expect(controller.isActive).toBe(false);
    expect(states).toEqual([true, false]);
    expect(fake.calls).toEqual(['requestFullscreen', 'lock:all', 'unlock']);
  });

  test('exit unlocks keys and exits full screen', async () => {
    const fake = createFakeEnv();
    const states: boolean[] = [];
    const controller = new KeyboardCaptureController(fake.env, active => states.push(active));

    await controller.enter();
    await controller.exit();

    expect(controller.isActive).toBe(false);
    expect(states).toEqual([true, false]);
    expect(fake.calls).toEqual(['requestFullscreen', 'lock:all', 'unlock', 'exitFullscreen']);
  });

  test('release is a no-op when inactive and releases when active', async () => {
    const fake = createFakeEnv();
    const controller = new KeyboardCaptureController(fake.env);

    controller.release();
    expect(fake.calls).toEqual([]);

    await controller.enter();
    controller.release();
    expect(controller.isActive).toBe(false);
    expect(fake.calls).toEqual(['requestFullscreen', 'lock:all', 'unlock', 'exitFullscreen']);
  });

  test('dispose removes fullscreenchange listener and releases active capture', async () => {
    const fake = createFakeEnv();
    const controller = new KeyboardCaptureController(fake.env);

    expect(fake.listenerCount()).toBe(1);
    await controller.enter();
    controller.dispose();

    expect(fake.listenerCount()).toBe(0);
    expect(controller.isActive).toBe(false);
    expect(fake.calls).toEqual(['requestFullscreen', 'lock:all', 'unlock', 'exitFullscreen']);
  });

  test('leaves state inactive if requestFullscreen rejects without calling lock', async () => {
    const fake = createFakeEnv({
      requestFullscreen: async () => {
        throw new Error('denied');
      },
    });
    const controller = new KeyboardCaptureController(fake.env);

    expect(await controller.enter()).toBe(false);
    expect(controller.isActive).toBe(false);
    expect(fake.calls).toEqual(['unlock']);
  });

  test('unlocks and exits fullscreen if keyboard.lock rejects', async () => {
    const fake = createFakeEnv({
      keyboard: {
        lock: async () => {
          throw new Error('lock failed');
        },
        unlock: () => {
          fake.calls.push('unlock');
        },
      },
    });
    const controller = new KeyboardCaptureController(fake.env);

    expect(await controller.enter()).toBe(false);
    expect(controller.isActive).toBe(false);
    expect(fake.calls).toEqual(['requestFullscreen', 'unlock', 'exitFullscreen']);
  });

  test('aborts entry if fullscreen exits or release is called while lock is pending', async () => {
    let resolveLock!: () => void;
    const fake = createFakeEnv({
      keyboard: {
        lock: () =>
          new Promise<void>(resolve => {
            resolveLock = resolve;
          }),
        unlock: () => {
          fake.calls.push('unlock');
        },
      },
    });
    const controller = new KeyboardCaptureController(fake.env);

    const enterPromise = controller.enter();
    await Promise.resolve();
    controller.release();
    resolveLock();

    expect(await enterPromise).toBe(false);
    expect(controller.isActive).toBe(false);
    expect(fake.calls).toContain('unlock');
  });
});

describe('beforeunload guard', () => {
  test('handleBeforeUnload calls preventDefault and clears returnValue', () => {
    let prevented = false;
    const event = {
      returnValue: 'initial',
      preventDefault: () => {
        prevented = true;
      },
    } as unknown as BeforeUnloadEvent;

    const result = handleBeforeUnload(event);
    expect(prevented).toBe(true);
    expect(event.returnValue).toBe('');
    expect(result).toBe('');
  });

  test('installBeforeUnloadGuard registers and removes the listener', () => {
    const added: Array<[string, EventListenerOrEventListenerObject]> = [];
    const removed: Array<[string, EventListenerOrEventListenerObject]> = [];
    const target = {
      addEventListener: (type: string, listener: EventListenerOrEventListenerObject) => {
        added.push([type, listener]);
      },
      removeEventListener: (type: string, listener: EventListenerOrEventListenerObject) => {
        removed.push([type, listener]);
      },
    } as unknown as Pick<Window, 'addEventListener' | 'removeEventListener'>;

    const cleanup = installBeforeUnloadGuard(target);
    expect(added).toEqual([['beforeunload', handleBeforeUnload]]);

    cleanup();
    expect(removed).toEqual([['beforeunload', handleBeforeUnload]]);
  });
});
