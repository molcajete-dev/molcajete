import {describe, expect, test} from 'bun:test';
import {
  HOLD_MS,
  TRACKPAD_MULTI_TAP_MS,
  TRACKPAD_TAP_MS,
  TouchGestures,
  TrackpadTouchGestures,
  TWO_FINGER_TAP_MS,
  type TouchAction,
} from './ironrdpTouch';

const at = (x: number, y: number) => ({x, y});
const leftClick = (x: number, y: number): TouchAction[] => [
  {kind: 'move', at: at(x, y)},
  {kind: 'button', button: 0, isDown: true},
  {kind: 'button', button: 0, isDown: false},
];

describe('touch on IronRDP sessions', () => {
  test('a tap clicks where the finger was', () => {
    const g = new TouchGestures();
    expect(g.down(1, at(100, 200), 0)).toEqual([]);
    expect(g.move(1, at(103, 202))).toEqual([]);
    expect(g.up(1, 120)).toEqual(leftClick(100, 200));
  });

  test('a drag scrolls by the distance moved, content following the finger', () => {
    const g = new TouchGestures();
    g.down(1, at(100, 300), 0);
    expect(g.move(1, at(100, 280))).toEqual([{kind: 'wheel', dx: 0, dy: 20}]);
    expect(g.move(1, at(100, 250))).toEqual([{kind: 'wheel', dx: 0, dy: 30}]);
    expect(g.move(1, at(100, 270))).toEqual([{kind: 'wheel', dx: 0, dy: -20}]);
    // No click at the end of a scroll, and no hold either.
    expect(g.hold(HOLD_MS)).toEqual([]);
    expect(g.up(1, 900)).toEqual([]);
  });

  test('a resting finger presses the left button and drags with it', () => {
    const g = new TouchGestures();
    g.down(1, at(50, 60), 0);
    expect(g.hold(HOLD_MS - 1)).toEqual([]);
    expect(g.hold(HOLD_MS)).toEqual([
      {kind: 'move', at: at(50, 60)},
      {kind: 'button', button: 0, isDown: true},
    ]);
    expect(g.move(1, at(150, 160))).toEqual([{kind: 'move', at: at(150, 160)}]);
    expect(g.up(1, 2000)).toEqual([{kind: 'button', button: 0, isDown: false}]);
  });

  test('a two-finger tap right-clicks where the first finger was', () => {
    const g = new TouchGestures();
    g.down(1, at(10, 20), 0);
    g.down(2, at(60, 20), 30);
    expect(g.up(2, 150)).toEqual([
      {kind: 'move', at: at(10, 20)},
      {kind: 'button', button: 2, isDown: true},
      {kind: 'button', button: 2, isDown: false},
    ]);
    expect(g.up(1, 160)).toEqual([]);
    // The next touch starts afresh.
    g.down(3, at(5, 5), 1000);
    expect(g.up(3, 1050)).toEqual(leftClick(5, 5));
  });

  test('two fingers that move or stay too long do not right-click', () => {
    const moved = new TouchGestures();
    moved.down(1, at(10, 100), 0);
    moved.down(2, at(60, 100), 10);
    expect(moved.move(1, at(10, 80))).toEqual([{kind: 'wheel', dx: 0, dy: 10}]);
    expect(moved.up(1, 100)).toEqual([]);
    expect(moved.up(2, 110)).toEqual([]);

    const slow = new TouchGestures();
    slow.down(1, at(10, 100), 0);
    slow.down(2, at(60, 100), 10);
    expect(slow.up(1, TWO_FINGER_TAP_MS + 1)).toEqual([]);
  });

  test('a cancelled touch lets go of a held button', () => {
    const g = new TouchGestures();
    g.down(1, at(1, 1), 0);
    g.hold(HOLD_MS);
    expect(g.cancel()).toEqual([{kind: 'button', button: 0, isDown: false}]);
    expect(g.cancel()).toEqual([]);
  });
});

describe('trackpad touch on IronRDP sessions', () => {
  test('starts at center, moves relatively with bounds clamping, and clicks at cursor', () => {
    const t = new TrackpadTouchGestures();
    t.setBounds(400, 300);

    expect(t.down(1, at(50, 50), 0)).toEqual([{kind: 'move', at: at(200, 150)}]);
    expect(t.move(1, at(70, 80), 200)).toEqual([{kind: 'move', at: at(220, 180)}]);
    expect(t.up(1, 250)).toEqual([]);

    // Tapping anywhere clicks at the virtual cursor (220, 180), not at the tap (10, 10).
    expect(t.down(2, at(10, 10), 400)).toEqual([]);
    expect(t.up(2, 480)).toEqual(leftClick(220, 180));

    // Clamps inside bounds and ignores taps slower than TRACKPAD_TAP_MS.
    expect(t.down(3, at(100, 100), 1000)).toEqual([]);
    expect(t.up(3, 1000 + TRACKPAD_TAP_MS + 1)).toEqual([]);

    expect(t.down(4, at(10, 10), 2000)).toEqual([]);
    expect(t.move(4, at(500, 500), 2200)).toEqual([{kind: 'move', at: at(400, 300)}]);
    expect(t.up(4, 2300)).toEqual([]);
  });

  test('accelerates fast swipes and preserves proportional position on resize', () => {
    const t = new TrackpadTouchGestures();
    t.setBounds(1000, 800);
    t.syncPointer(at(200, 100));

    t.down(1, at(100, 100), 0);
    // 50 px in 20 ms -> 2.5 px/ms -> max gain 2.2 => delta 110 px.
    expect(t.move(1, at(150, 100), 20)).toEqual([{kind: 'move', at: at(310, 100)}]);
    t.up(1, 40);

    t.setBounds(500, 400);
    expect(t.cursor).toEqual(at(155, 50));
  });

  test('two-finger and three-finger taps click right and middle buttons', () => {
    const t = new TrackpadTouchGestures();
    t.setBounds(400, 300);

    t.down(1, at(10, 10), 0);
    t.down(2, at(60, 10), 10);
    expect(t.up(2, 120)).toEqual([
      {kind: 'move', at: at(200, 150)},
      {kind: 'button', button: 2, isDown: true},
      {kind: 'button', button: 2, isDown: false},
    ]);
    expect(t.up(1, 130)).toEqual([]);

    t.down(3, at(10, 10), 500);
    t.down(4, at(40, 10), 510);
    t.down(5, at(70, 10), 520);
    expect(t.up(5, 620)).toEqual([
      {kind: 'move', at: at(200, 150)},
      {kind: 'button', button: 1, isDown: true},
      {kind: 'button', button: 1, isDown: false},
    ]);
    expect(t.up(4, 630)).toEqual([]);
    expect(t.up(3, 640)).toEqual([]);

    // Too slow does not click.
    t.down(6, at(10, 10), 1000);
    t.down(7, at(40, 10), 1010);
    expect(t.up(7, 1000 + TRACKPAD_MULTI_TAP_MS + 1)).toEqual([]);
  });

  test('two-finger drag scrolls and hold-drag holds left button until lifted or cancelled', () => {
    const t = new TrackpadTouchGestures();
    t.setBounds(400, 300);

    t.down(1, at(100, 200), 0);
    t.down(2, at(140, 200), 10);
    expect(t.move(1, at(100, 170), 50)).toEqual([{kind: 'wheel', dx: 0, dy: 15}]);
    expect(t.move(2, at(140, 170), 55)).toEqual([{kind: 'wheel', dx: 0, dy: 15}]);
    expect(t.up(1, 100)).toEqual([]);
    expect(t.up(2, 110)).toEqual([]);

    t.down(3, at(50, 50), 1000);
    expect(t.hold(1000 + HOLD_MS)).toEqual([
      {kind: 'haptic'},
      {kind: 'move', at: at(200, 150)},
      {kind: 'button', button: 0, isDown: true},
    ]);
    expect(t.isDragging).toBe(true);
    expect(t.move(3, at(90, 80), 1700)).toEqual([{kind: 'move', at: at(240, 180)}]);
    expect(t.up(3, 1800)).toEqual([{kind: 'button', button: 0, isDown: false}]);
    expect(t.isDragging).toBe(false);

    t.down(4, at(50, 50), 2000);
    t.hold(2000 + HOLD_MS);
    expect(t.cancel()).toEqual([{kind: 'button', button: 0, isDown: false}]);
  });
});
