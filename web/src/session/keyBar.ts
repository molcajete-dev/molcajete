// The session key bar: keys an on-screen keyboard lacks or a browser intercepts.
import type {Hold} from './client';

/** X11 keysyms of the keys the bar sends. A printable character is its code point. */
export const KEYSYM = {
  escape: 0xff1b,
  tab: 0xff09,
  left: 0xff51,
  up: 0xff52,
  right: 0xff53,
  down: 0xff54,
  home: 0xff50,
  end: 0xff57,
  pageUp: 0xff55,
  pageDown: 0xff56,
  delete: 0xffff,
} as const;

/** Shell characters that sit two layers deep on an on-screen keyboard. */
export const SYMBOLS = ['|', '/', '-', '~'] as const;

/** F1 to F12, which tablet keyboards such as the Magic Keyboard for iPad lack. */
export const FUNCTION_KEYS = Array.from({length: 12}, (_, i) => ({label: `F${i + 1}`, keysym: 0xffbe + i}));

/** What a tap on a modifier key does: hold it for one key, then lock it, then let go. */
export function nextHold(hold: Hold): Hold {
  if (hold === 'off') return 'once';
  return hold === 'once' ? 'locked' : 'off';
}

/** Whether the function keys, the lower of the bar's two rows, are the row in view. */
export const showsFunctionKeys = (scrollTop: number, rowHeight: number) => scrollTop > rowHeight / 2;

/**
 * Whether the terminal key bar shows: what the user chose in this browser,
 * else on a device whose main pointer is a finger.
 */
export const showsKeyBar = (choice: boolean | null, isCoarsePointer: boolean) => choice ?? isCoarsePointer;

/**
 * Whether the desktop key bar shows: the session menu's one-off choice when
 * set, else the connection's default.
 */
export const showsDesktopKeyBar = (choice: boolean | null, connectionDefault: boolean) =>
  choice ?? connectionDefault;

/**
 * How much shorter than the window the visible part may be before an
 * on-screen keyboard is taken to cover the rest. An address bar that
 * collapses or a find bar accounts for less; the shortest phone keyboards,
 * on a phone on its side, for more.
 */
const KEYBOARD_MIN_HEIGHT = 150;

/** Whether an on-screen keyboard covers the window: `visibleHeight` from `window.visualViewport`. */
export const isKeyboardOpen = (visibleHeight: number, windowHeight: number) =>
  windowHeight - visibleHeight > KEYBOARD_MIN_HEIGHT;
