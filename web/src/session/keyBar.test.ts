import {describe, expect, test} from 'bun:test';
import {
  FUNCTION_KEYS,
  KEYSYM,
  SYMBOLS,
  isKeyboardOpen,
  nextHold,
  showsDesktopKeyBar,
  showsFunctionKeys,
  showsKeyBar,
} from './keyBar';

describe('session key bar', () => {
  test('a tap holds a modifier for one key, the next locks it, the third lets go', () => {
    expect(nextHold('off')).toBe('once');
    expect(nextHold('once')).toBe('locked');
    expect(nextHold('locked')).toBe('off');
  });

  test('shows on touch devices unless the user chose otherwise', () => {
    expect(showsKeyBar(null, true)).toBe(true);
    expect(showsKeyBar(null, false)).toBe(false);
    // A tablet with a keyboard, a laptop with a touch screen.
    expect(showsKeyBar(false, true)).toBe(false);
    expect(showsKeyBar(true, false)).toBe(true);
  });

  test('shows desktop key bar from connection default unless overridden for the session', () => {
    expect(showsDesktopKeyBar(null, false)).toBe(false);
    expect(showsDesktopKeyBar(null, true)).toBe(true);
    expect(showsDesktopKeyBar(true, false)).toBe(true);
    expect(showsDesktopKeyBar(false, true)).toBe(false);
  });

  test('takes the keyboard as open when it covers more than an address bar would', () => {
    // A 393×852 phone upright: Safari's address bar, then the keyboard.
    expect(isKeyboardOpen(852, 852)).toBe(false);
    expect(isKeyboardOpen(852 - 80, 852)).toBe(false);
    expect(isKeyboardOpen(852 - 336, 852)).toBe(true);
    // On its side, with the keyboard taking most of the height.
    expect(isKeyboardOpen(393 - 200, 393)).toBe(true);
  });

  test('offers F1 to F12 with their keysyms', () => {
    expect(FUNCTION_KEYS).toHaveLength(12);
    expect(FUNCTION_KEYS[0]).toEqual({label: 'F1', keysym: 0xffbe});
    expect(FUNCTION_KEYS[11]).toEqual({label: 'F12', keysym: 0xffc9});
  });

  test('takes the row that fills most of the bar as the one in view', () => {
    expect(showsFunctionKeys(0, 36)).toBe(false);
    expect(showsFunctionKeys(18, 36)).toBe(false);
    expect(showsFunctionKeys(19, 36)).toBe(true);
    expect(showsFunctionKeys(36, 36)).toBe(true);
    // Not laid out yet.
    expect(showsFunctionKeys(0, 0)).toBe(false);
  });

  test('sends the keysyms terminals and desktops expect', () => {
    expect(KEYSYM.tab).toBe(0xff09);
    expect(KEYSYM.escape).toBe(0xff1b);
    expect(KEYSYM.delete).toBe(0xffff);
    expect([KEYSYM.left, KEYSYM.up, KEYSYM.right, KEYSYM.down]).toEqual([0xff51, 0xff52, 0xff53, 0xff54]);
    // Latin-1 characters are their own keysyms.
    expect(SYMBOLS.map(s => s.codePointAt(0))).toEqual([0x7c, 0x2f, 0x2d, 0x7e]);
  });
});
