import {useEffect, useRef, useState, useSyncExternalStore} from 'react';
import {isKeyboardOpen} from './keyBar';

/** The part of the window that an on-screen keyboard leaves in view, in CSS pixels. */
export type VisibleFrame = {top: number; height: number};

export type KeyboardBaseline = {width: number; height: number; open: boolean};

export type ViewportSample = {
  /** Visual viewport height (or layout height when visualViewport is unavailable). */
  visibleHeight: number;
  /** Layout viewport width (`window.innerWidth`). */
  windowWidth: number;
  /** Layout viewport height (`window.innerHeight`). */
  windowHeight: number;
  /** Whether this device uses a coarse (touch) pointer. */
  isTouchDevice: boolean;
  /** Whether a text input/textarea currently holds focus. */
  isInputFocused: boolean;
};

function defaultInputFocused(): boolean {
  const active = document.activeElement;
  return (
    active instanceof HTMLTextAreaElement ||
    active instanceof HTMLInputElement ||
    (active instanceof HTMLElement && active.isContentEditable)
  );
}

/**
 * Computes whether an on-screen keyboard is open across both `resizes-visual`
 * browsers (iOS Safari, modern Android Chrome) and `resizes-content` browsers
 * (Android WebViews / PWAs where `window.innerHeight` shrinks with the keyboard).
 */
export function nextKeyboardState(prev: KeyboardBaseline | null, sample: ViewportSample): KeyboardBaseline {
  const visualShrink = isKeyboardOpen(sample.visibleHeight, sample.windowHeight);
  if (prev === null || Math.abs(sample.windowWidth - prev.width) > 1) {
    return {width: sample.windowWidth, height: sample.windowHeight, open: visualShrink};
  }
  let baselineHeight = Math.max(prev.height, sample.windowHeight);
  const layoutShrank = sample.isTouchDevice && isKeyboardOpen(sample.windowHeight, baselineHeight);
  if (visualShrink) {
    return {width: sample.windowWidth, height: baselineHeight, open: true};
  }
  if (layoutShrank && (prev.open || sample.isInputFocused)) {
    return {width: sample.windowWidth, height: baselineHeight, open: true};
  }
  if (layoutShrank && !prev.open && !sample.isInputFocused) {
    // Vertical resize without input focus (e.g. split-screen): adopt the new height.
    baselineHeight = sample.windowHeight;
  }
  return {width: sample.windowWidth, height: baselineHeight, open: false};
}

/**
 * Tracks whether an on-screen keyboard is currently open on touch devices,
 * handling both visual-viewport and layout-viewport shrinking browsers.
 */
export function useKeyboardOpen(
  isEnabled: boolean,
  isTouchDevice: boolean,
  isInputFocused: () => boolean = defaultInputFocused,
): boolean {
  const baselineRef = useRef<KeyboardBaseline | null>(null);
  const focusCheckRef = useRef(isInputFocused);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    focusCheckRef.current = isInputFocused;
  }, [isInputFocused]);

  useEffect(() => {
    if (!isEnabled) {
      baselineRef.current = null;
      return;
    }
    const update = () => {
      const vp = window.visualViewport;
      const windowWidth = window.innerWidth;
      const windowHeight = window.innerHeight;
      const visibleHeight = vp && Math.abs(vp.scale - 1) <= 0.01 ? Math.floor(vp.height) : windowHeight;
      const next = nextKeyboardState(baselineRef.current, {
        visibleHeight,
        windowWidth,
        windowHeight,
        isTouchDevice,
        isInputFocused: focusCheckRef.current(),
      });
      baselineRef.current = next;
      setOpen(next.open);
    };
    update();
    const vp = window.visualViewport;
    window.addEventListener('resize', update);
    vp?.addEventListener('resize', update);
    vp?.addEventListener('scroll', update);
    document.addEventListener('focusin', update);
    document.addEventListener('focusout', update);
    return () => {
      window.removeEventListener('resize', update);
      vp?.removeEventListener('resize', update);
      vp?.removeEventListener('scroll', update);
      document.removeEventListener('focusin', update);
      document.removeEventListener('focusout', update);
    };
  }, [isEnabled, isTouchDevice]);

  return isEnabled && open;
}

/** How far the two viewports' widths may be apart in one layout, for a scrollbar. */
const WIDTH_TOLERANCE = 32;

export type ViewportGeometry = {
  /** `window.visualViewport`. */
  visual: {offsetTop: number; width: number; height: number; scale: number};
  windowWidth: number;
  windowHeight: number;
};

/**
 * The part of the window that is in view, or `null` when the layout of the
 * page is right as it is. A height taken from here stays until the next event
 * of the viewport, while the width follows every layout. So it is taken only
 * while something covers a part of the window: a page laid out in the other
 * orientation before the event would have the width of one and the height of
 * the other.
 */
export function coveredFrame({visual, windowWidth, windowHeight}: ViewportGeometry): VisibleFrame | null {
  // A pinch-zoomed page shows a magnified part of itself, not what a
  // keyboard left over.
  if (Math.abs(visual.scale - 1) > 0.01) return null;
  // Still from before the window was turned.
  if (Math.abs(visual.width - windowWidth) > WIDTH_TOLERANCE) return null;
  const top = Math.round(visual.offsetTop);
  if (top === 0 && Math.abs(visual.height - windowHeight) < 1) return null;
  return {top, height: Math.floor(visual.height)};
}

function subscribe(notify: () => void) {
  const viewport = window.visualViewport;
  if (!viewport) return () => {};
  viewport.addEventListener('resize', notify);
  viewport.addEventListener('scroll', notify);
  // The window may get its size after the visual viewport.
  window.addEventListener('resize', notify);
  return () => {
    viewport.removeEventListener('resize', notify);
    viewport.removeEventListener('scroll', notify);
    window.removeEventListener('resize', notify);
  };
}

/** The frame as one value, so that an unchanged frame is an unchanged snapshot. */
function snapshot(): string {
  const visual = window.visualViewport;
  if (!visual) return '';
  const frame = coveredFrame({visual, windowWidth: window.innerWidth, windowHeight: window.innerHeight});
  return frame ? `${frame.top}:${frame.height}` : '';
}

/**
 * Follows `window.visualViewport` while `isEnabled`. Browsers on phones keep
 * the layout viewport when the on-screen keyboard opens and shrink only the
 * visual one, so a page laid out in the window ends up under the keyboard.
 * `null` when there is nothing to follow.
 */
export function useVisibleFrame(isEnabled: boolean): VisibleFrame | null {
  const frame = useSyncExternalStore(subscribe, snapshot);
  if (!isEnabled || frame === '') return null;
  const [top, height] = frame.split(':').map(Number);
  return {top, height};
}
