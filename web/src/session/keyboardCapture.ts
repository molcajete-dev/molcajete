export type KeyboardLockApi = {
  lock: (keyCodes?: string[]) => Promise<void>;
  unlock: () => void;
};

export type KeyboardCaptureEnvironment = {
  getFullscreenElement: () => Element | null;
  fullscreenEnabled: boolean;
  requestFullscreen?: () => Promise<void>;
  exitFullscreen?: () => Promise<void>;
  keyboard?: KeyboardLockApi;
  addFullscreenChangeListener: (listener: () => void) => () => void;
};

type NavigatorWithKeyboard = Navigator & {keyboard?: KeyboardLockApi};

/**
 * Returns whether this browser supports entering full screen and locking
 * reserved keyboard shortcuts via the Keyboard Lock API.
 */
export function supportsKeyboardCapture(
  nav: Partial<NavigatorWithKeyboard> | undefined = typeof navigator !== 'undefined'
    ? (navigator as NavigatorWithKeyboard)
    : undefined,
  doc: Partial<Document> | undefined = typeof document !== 'undefined' ? document : undefined,
): boolean {
  if (!nav || !doc) return false;
  if (doc.fullscreenEnabled === false) return false;
  if (doc.documentElement && typeof doc.documentElement.requestFullscreen !== 'function') {
    return false;
  }
  if (!('keyboard' in nav)) return false;
  const keyboard = nav.keyboard as Partial<KeyboardLockApi> | undefined;
  return typeof keyboard?.lock === 'function';
}

/**
 * Targets `document.documentElement` for full screen so session menus,
 * drawers, dialogs, and toast notifications remain visible above the display.
 */
export function browserKeyboardCaptureEnv(): KeyboardCaptureEnvironment {
  const nav = typeof navigator !== 'undefined' ? (navigator as NavigatorWithKeyboard) : undefined;
  const doc = typeof document !== 'undefined' ? document : undefined;
  const root = doc?.documentElement;
  return {
    getFullscreenElement: () => doc?.fullscreenElement ?? null,
    fullscreenEnabled: doc?.fullscreenEnabled !== false,
    requestFullscreen:
      root && typeof root.requestFullscreen === 'function' ? () => root.requestFullscreen() : undefined,
    exitFullscreen: doc && typeof doc.exitFullscreen === 'function' ? () => doc.exitFullscreen() : undefined,
    keyboard: nav?.keyboard,
    addFullscreenChangeListener: listener => {
      if (!doc) return () => {};
      doc.addEventListener('fullscreenchange', listener);
      return () => doc.removeEventListener('fullscreenchange', listener);
    },
  };
}

/**
 * Coordinates entering JavaScript-initiated full screen, locking reserved
 * browser shortcuts, and releasing the lock on exit or disconnect.
 */
export class KeyboardCaptureController {
  private readonly env: KeyboardCaptureEnvironment;
  private readonly onChange?: (active: boolean) => void;
  private readonly removeListener: () => void;
  private active = false;
  private locked = false;
  private entering = false;
  private disposed = false;
  private epoch = 0;

  constructor(env: KeyboardCaptureEnvironment, onChange?: (active: boolean) => void) {
    this.env = env;
    this.onChange = onChange;
    this.removeListener = env.addFullscreenChangeListener(this.handleFullscreenChange);
  }

  get isSupported(): boolean {
    return Boolean(
      this.env.fullscreenEnabled &&
      this.env.requestFullscreen &&
      typeof this.env.keyboard?.lock === 'function',
    );
  }

  get isActive(): boolean {
    return this.active;
  }

  private setActive(next: boolean): void {
    if (this.active === next) return;
    this.active = next;
    this.onChange?.(next);
  }

  private safeUnlock(): void {
    try {
      this.env.keyboard?.unlock();
    } catch {
      // Ignore unlock errors when the document is no longer fullscreen or active.
    }
  }

  private handleFullscreenChange = (): void => {
    if (this.env.getFullscreenElement() !== null) return;
    this.epoch += 1;
    const needsUnlock = this.active || this.locked || this.entering;
    this.entering = false;
    if (needsUnlock) this.safeUnlock();
    this.locked = false;
    this.setActive(false);
  };

  /**
   * Enters full screen (preserving the caller's user gesture) and locks all
   * keyboard shortcuts so browser-reserved combinations reach the session.
   */
  async enter(): Promise<boolean> {
    if (!this.isSupported || this.disposed) return false;
    const myEpoch = ++this.epoch;
    this.entering = true;
    let enteredFullscreen = false;
    try {
      if (this.env.getFullscreenElement() === null) {
        if (!this.env.requestFullscreen) return false;
        const fsPromise = this.env.requestFullscreen();
        enteredFullscreen = true;
        await fsPromise;
      }
      if (this.disposed || myEpoch !== this.epoch || this.env.getFullscreenElement() === null) {
        this.safeUnlock();
        if (enteredFullscreen && this.env.getFullscreenElement() !== null) {
          this.env.exitFullscreen?.().catch(() => {});
        }
        return false;
      }
      await this.env.keyboard!.lock();
      if (this.disposed || myEpoch !== this.epoch || this.env.getFullscreenElement() === null) {
        this.safeUnlock();
        if (enteredFullscreen && this.env.getFullscreenElement() !== null) {
          this.env.exitFullscreen?.().catch(() => {});
        }
        return false;
      }
      this.locked = true;
      this.setActive(true);
      return true;
    } catch {
      this.entering = false;
      this.locked = false;
      this.setActive(false);
      this.safeUnlock();
      if (enteredFullscreen && this.env.getFullscreenElement() !== null) {
        this.env.exitFullscreen?.().catch(() => {});
      }
      return false;
    } finally {
      if (myEpoch === this.epoch) {
        this.entering = false;
      }
    }
  }

  /** Unlocks captured keys and leaves full screen. */
  async exit(): Promise<void> {
    this.epoch += 1;
    this.entering = false;
    this.safeUnlock();
    this.locked = false;
    this.setActive(false);
    if (this.env.getFullscreenElement() !== null) {
      await this.env.exitFullscreen?.().catch(() => {});
    }
  }

  /** Releases an active lock or pending entry without waiting for full screen to exit. */
  release(): void {
    if (!this.active && !this.locked && !this.entering) return;
    this.epoch += 1;
    this.entering = false;
    this.safeUnlock();
    this.locked = false;
    this.setActive(false);
    if (this.env.getFullscreenElement() !== null) {
      void this.env.exitFullscreen?.().catch(() => {});
    }
  }

  /** Stops listening for full-screen changes and releases any active keyboard capture. */
  dispose(): void {
    this.disposed = true;
    this.removeListener();
    this.release();
  }
}

/** Prompts before closing or reloading a tab while a remote session is connected. */
export function handleBeforeUnload(event: BeforeUnloadEvent): string {
  event.preventDefault();
  event.returnValue = '';
  return '';
}

/** Attaches a `beforeunload` confirmation listener and returns a cleanup callback. */
export function installBeforeUnloadGuard(
  target: Pick<Window, 'addEventListener' | 'removeEventListener'> | undefined = typeof window !== 'undefined'
    ? window
    : undefined,
): () => void {
  if (!target) return () => {};
  target.addEventListener('beforeunload', handleBeforeUnload);
  return () => target.removeEventListener('beforeunload', handleBeforeUnload);
}
