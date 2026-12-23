import {describe, expect, test} from 'bun:test';
import {coveredFrame, nextKeyboardState, type KeyboardBaseline} from './useVisibleFrame';

describe('on-screen keyboard detection', () => {
  test('detects visual viewport shrink (iOS Safari and modern Android Chrome)', () => {
    let state: KeyboardBaseline | null = nextKeyboardState(null, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: false,
    });
    expect(state).toEqual({width: 393, height: 852, open: false});

    state = nextKeyboardState(state, {
      visibleHeight: 516,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: true,
    });
    expect(state).toEqual({width: 393, height: 852, open: true});

    state = nextKeyboardState(state, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: false,
    });
    expect(state).toEqual({width: 393, height: 852, open: false});
  });

  test('detects layout viewport shrink on resizes-content browsers when input is focused', () => {
    let state: KeyboardBaseline | null = nextKeyboardState(null, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: false,
    });

    // Android WebView/PWA shrinks window.innerHeight along with visualViewport.
    state = nextKeyboardState(state, {
      visibleHeight: 516,
      windowWidth: 393,
      windowHeight: 516,
      isTouchDevice: true,
      isInputFocused: true,
    });
    expect(state).toEqual({width: 393, height: 852, open: true});

    // Stays open even if focus blurs briefly while shrunk.
    state = nextKeyboardState(state, {
      visibleHeight: 516,
      windowWidth: 393,
      windowHeight: 516,
      isTouchDevice: true,
      isInputFocused: false,
    });
    expect(state).toEqual({width: 393, height: 852, open: true});

    // Closes once height is restored, even if Android Back kept focus on the sink.
    state = nextKeyboardState(state, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: true,
    });
    expect(state).toEqual({width: 393, height: 852, open: false});
  });

  test('resets baseline on phone orientation change, even with keyboard open', () => {
    let state: KeyboardBaseline | null = nextKeyboardState(null, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: false,
    });

    // Rotate portrait -> landscape while keyboard is closed.
    state = nextKeyboardState(state, {
      visibleHeight: 393,
      windowWidth: 852,
      windowHeight: 393,
      isTouchDevice: true,
      isInputFocused: false,
    });
    expect(state).toEqual({width: 852, height: 393, open: false});

    // Open keyboard in landscape (resizes-visual).
    state = nextKeyboardState(state, {
      visibleHeight: 193,
      windowWidth: 852,
      windowHeight: 393,
      isTouchDevice: true,
      isInputFocused: true,
    });
    expect(state).toEqual({width: 852, height: 393, open: true});

    // Rotate back to portrait while keyboard stays open (resizes-visual), then close it.
    state = nextKeyboardState(state, {
      visibleHeight: 516,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: true,
    });
    expect(state).toEqual({width: 393, height: 852, open: true});

    state = nextKeyboardState(state, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: false,
    });
    expect(state).toEqual({width: 393, height: 852, open: false});
  });

  test('ignores small address bar changes and non-keyboard vertical resizes', () => {
    let state: KeyboardBaseline | null = nextKeyboardState(null, {
      visibleHeight: 852,
      windowWidth: 393,
      windowHeight: 852,
      isTouchDevice: true,
      isInputFocused: true,
    });

    // Address bar hides/shows (< 150 px).
    state = nextKeyboardState(state, {
      visibleHeight: 772,
      windowWidth: 393,
      windowHeight: 772,
      isTouchDevice: true,
      isInputFocused: true,
    });
    expect(state.open).toBe(false);

    // Touch split-screen shrink without input focus updates baseline instead of treating as keyboard.
    state = nextKeyboardState(state, {
      visibleHeight: 420,
      windowWidth: 393,
      windowHeight: 420,
      isTouchDevice: true,
      isInputFocused: false,
    });
    expect(state).toEqual({width: 393, height: 420, open: false});

    // Non-touch desktop vertical resize never triggers keyboard state.
    let desktop: KeyboardBaseline | null = nextKeyboardState(null, {
      visibleHeight: 900,
      windowWidth: 1280,
      windowHeight: 900,
      isTouchDevice: false,
      isInputFocused: true,
    });
    desktop = nextKeyboardState(desktop, {
      visibleHeight: 500,
      windowWidth: 1280,
      windowHeight: 500,
      isTouchDevice: false,
      isInputFocused: true,
    });
    expect(desktop.open).toBe(false);
  });
});

describe('the part of the window in view', () => {
  const landscape = {offsetTop: 0, width: 1366, height: 992, scale: 1};

  test('leaves the size to the layout while nothing is covered', () => {
    expect(coveredFrame({visual: landscape, windowWidth: 1366, windowHeight: 992})).toBeNull();
    // A fraction of a pixel is rounding.
    const fraction = {...landscape, height: 991.6};
    expect(coveredFrame({visual: fraction, windowWidth: 1366, windowHeight: 992})).toBeNull();
  });

  test('is what an on-screen keyboard leaves over', () => {
    const visual = {...landscape, height: 588.4};
    expect(coveredFrame({visual, windowWidth: 1366, windowHeight: 992})).toEqual({top: 0, height: 588});
    // Safari scrolls the visual viewport to the focused input.
    const scrolled = {...visual, offsetTop: 120.3};
    expect(coveredFrame({visual: scrolled, windowWidth: 1366, windowHeight: 992})).toEqual({
      top: 120,
      height: 588,
    });
    // A classic scrollbar takes its part of the width.
    const narrower = {...visual, width: 1351};
    expect(coveredFrame({visual: narrower, windowWidth: 1366, windowHeight: 992})?.height).toBe(588);
  });

  test('ignores a visual viewport from before the window was turned', () => {
    expect(coveredFrame({visual: landscape, windowWidth: 1024, windowHeight: 1334})).toBeNull();
    const portrait = {...landscape, width: 1024, height: 1334};
    expect(coveredFrame({visual: portrait, windowWidth: 1366, windowHeight: 992})).toBeNull();
  });

  test('ignores a pinch-zoomed page', () => {
    const zoomed = {offsetTop: 80, width: 683, height: 496, scale: 2};
    expect(coveredFrame({visual: zoomed, windowWidth: 1366, windowHeight: 992})).toBeNull();
  });
});
