// Touch for IronRDP's web client, which reads only the mouse and the
// wheel. Without this, a finger on the remote screen of an iPad or a phone
// scrolls the page instead (and pulls it down to reload).
//
// Two modes are supported:
// - trackpad (default on mobile): relative cursor movement with velocity
//   acceleration, tap to left-click, two-finger tap to right-click,
//   three-finger tap to middle-click, hold to drag, two-finger drag to scroll.
// - direct:
//   - one finger dragged: wheel movement of the same distance (scrolls)
//   - one finger tapped: a left click where it was
//   - one finger resting for HOLD_MS: the left button goes down there, and
//     the finger drags with it until it is lifted (selecting, moving windows)
//   - two fingers tapped: a right click where the first one was
import type {TouchMode} from './touchMode';

/** Finger travel, in CSS pixels, after which a touch is a drag and not a tap. */
export const SLOP = 8;
/** A finger that rests this long presses the left button. */
export const HOLD_MS = 500;
/** A two-finger touch lifted within this long, without moving, is a right click. */
export const TWO_FINGER_TAP_MS = 400;
/** Maximum duration for a single-finger tap in trackpad mode. */
export const TRACKPAD_TAP_MS = 300;
/** Maximum duration for a multi-finger tap in trackpad mode. */
export const TRACKPAD_MULTI_TAP_MS = 350;

const MIN_ACCEL_SPEED = 0.15;
const MAX_ACCEL_SPEED = 1.2;
const MAX_ACCEL_GAIN = 2.2;

const FALLBACK_CURSOR_SVG =
  'data:image/svg+xml,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 22 22">' +
      '<path d="M2 1.5L2 18.5L6.5 14L10 20.5L12.6 19.2L9.1 12.8L15.5 12.8Z" ' +
      'fill="#ffffff" stroke="#111827" stroke-width="1.5" stroke-linejoin="round"/>' +
      '</svg>',
  );

export type Point = {x: number; y: number};

export type TouchAction =
  | {kind: 'move'; at: Point}
  | {kind: 'button'; button: 0 | 1 | 2; isDown: boolean}
  | {kind: 'wheel'; dx: number; dy: number}
  | {kind: 'haptic'};

type DirectState =
  | {kind: 'idle'}
  /** One finger down, not yet a tap, a drag or a hold. */
  | {kind: 'pending'; id: number; start: Point; startedAt: number}
  | {kind: 'scrolling'; ids: Set<number>; last: Map<number, Point>}
  | {kind: 'pressing'; id: number}
  | {
      kind: 'twoFingers';
      ids: Set<number>;
      first: Point;
      last: Map<number, Point>;
      startedAt: number;
      hasMoved: boolean;
    }
  /** Fingers still down after a gesture ended; ignored until all are lifted. */
  | {kind: 'over'; ids: Set<number>};

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
const distance = (a: Point, b: Point) => Math.hypot(a.x - b.x, a.y - b.y);
const click = (at: Point, button: 0 | 1 | 2): TouchAction[] => [
  {kind: 'move', at},
  {kind: 'button', button, isDown: true},
  {kind: 'button', button, isDown: false},
];

function pointerGain(dist: number, dt: number): number {
  if (!dt || dt <= 0 || dt > 100) return 1;
  const speed = dist / Math.max(dt, 4);
  if (speed <= MIN_ACCEL_SPEED) return 1;
  if (speed >= MAX_ACCEL_SPEED) return MAX_ACCEL_GAIN;
  return 1 + ((speed - MIN_ACCEL_SPEED) / (MAX_ACCEL_SPEED - MIN_ACCEL_SPEED)) * (MAX_ACCEL_GAIN - 1);
}

/** Turns touches into direct mouse actions. Times are in milliseconds, points in client pixels. */
export class TouchGestures {
  #state: DirectState = {kind: 'idle'};

  down(id: number, at: Point, now: number): TouchAction[] {
    const s = this.#state;
    switch (s.kind) {
      case 'idle':
        this.#state = {kind: 'pending', id, start: at, startedAt: now};
        return [];
      case 'pending':
        this.#state = {
          kind: 'twoFingers',
          ids: new Set([s.id, id]),
          first: s.start,
          last: new Map([
            [s.id, s.start],
            [id, at],
          ]),
          startedAt: s.startedAt,
          hasMoved: false,
        };
        return [];
      case 'scrolling':
        s.ids.add(id);
        s.last.set(id, at);
        return [];
      case 'pressing':
        this.#state = {kind: 'over', ids: new Set([s.id, id])};
        return [{kind: 'button', button: 0, isDown: false}];
      case 'twoFingers':
      case 'over':
        this.#state = {kind: 'over', ids: new Set([...s.ids, id])};
        return [];
    }
  }

  move(id: number, at: Point): TouchAction[] {
    const s = this.#state;
    switch (s.kind) {
      case 'pending': {
        if (id !== s.id || distance(at, s.start) <= SLOP) return [];
        this.#state = {kind: 'scrolling', ids: new Set([id]), last: new Map([[id, at]])};
        return [this.#wheel(s.start, at)];
      }
      case 'scrolling':
      case 'twoFingers': {
        const last = s.last.get(id);
        if (!last) return [];
        s.last.set(id, at);
        if (s.kind === 'twoFingers') {
          if (!s.hasMoved && distance(at, last) <= SLOP / 2 && distance(at, s.first) <= SLOP) return [];
          s.hasMoved = true;
        }
        // Several fingers scroll by their average movement.
        return [this.#wheel(last, at, s.last.size)];
      }
      case 'pressing':
        return id === s.id ? [{kind: 'move', at}] : [];
      default:
        return [];
    }
  }

  up(id: number, now: number): TouchAction[] {
    const s = this.#state;
    switch (s.kind) {
      case 'pending':
        this.#state = {kind: 'idle'};
        return id === s.id ? click(s.start, 0) : [];
      case 'pressing':
        this.#state = {kind: 'idle'};
        return [{kind: 'button', button: 0, isDown: false}];
      case 'twoFingers': {
        const isTap = !s.hasMoved && now - s.startedAt <= TWO_FINGER_TAP_MS;
        s.ids.delete(id);
        this.#state = {kind: 'over', ids: s.ids};
        if (s.ids.size === 0) this.#state = {kind: 'idle'};
        return isTap ? click(s.first, 2) : [];
      }
      case 'scrolling':
      case 'over':
        s.ids.delete(id);
        if (s.kind === 'scrolling') s.last.delete(id);
        if (s.ids.size === 0) this.#state = {kind: 'idle'};
        return [];
      default:
        return [];
    }
  }

  /** Called HOLD_MS after a touch started: a finger still resting presses the button. */
  hold(now: number): TouchAction[] {
    const s = this.#state;
    if (s.kind !== 'pending' || now - s.startedAt < HOLD_MS) return [];
    this.#state = {kind: 'pressing', id: s.id};
    return [
      {kind: 'move', at: s.start},
      {kind: 'button', button: 0, isDown: true},
    ];
  }

  /** All fingers gone (the touch was cancelled): a held button is let go. */
  cancel(): TouchAction[] {
    const wasPressing = this.#state.kind === 'pressing';
    this.#state = {kind: 'idle'};
    return wasPressing ? [{kind: 'button', button: 0, isDown: false}] : [];
  }

  /** Content follows the finger: moving it up scrolls down. */
  #wheel(from: Point, to: Point, fingers = 1): TouchAction {
    return {kind: 'wheel', dx: (from.x - to.x) / fingers, dy: (from.y - to.y) / fingers};
  }
}

type TrackpadTouch = {start: Point; last: Point; lastTime: number};
type TrackpadState =
  | {kind: 'idle'}
  | {kind: 'pending'; id: number; start: Point; startedAt: number}
  | {kind: 'moving'; id: number}
  | {kind: 'dragging'; id: number}
  | {kind: 'multi'; maxFingers: number; startedAt: number; hasMoved: boolean}
  | {kind: 'scrolling'}
  | {kind: 'over'};

/**
 * Turns touches into trackpad-style relative pointer moves, clicks, drags, and
 * two-finger wheel scrolls. Virtual cursor coordinates are relative to the
 * canvas in CSS pixels.
 */
export class TrackpadTouchGestures {
  #x = 0;
  #y = 0;
  #width = 0;
  #height = 0;
  #placed = false;
  #touches = new Map<number, TrackpadTouch>();
  #state: TrackpadState = {kind: 'idle'};

  get cursor(): Point {
    return {x: this.#x, y: this.#y};
  }

  get isDragging(): boolean {
    return this.#state.kind === 'dragging';
  }

  get isPending(): boolean {
    return this.#state.kind === 'pending';
  }

  setBounds(width: number, height: number): void {
    const nextW = Math.max(0, width);
    const nextH = Math.max(0, height);
    if (this.#placed && this.#width > 0 && this.#height > 0 && nextW > 0 && nextH > 0) {
      this.#x = (this.#x * nextW) / this.#width;
      this.#y = (this.#y * nextH) / this.#height;
    }
    this.#width = nextW;
    this.#height = nextH;
    if (this.#placed) {
      this.#x = clamp(this.#x, 0, nextW);
      this.#y = clamp(this.#y, 0, nextH);
    }
  }

  syncPointer(at: Point): void {
    this.#x = clamp(at.x, 0, this.#width);
    this.#y = clamp(at.y, 0, this.#height);
    this.#placed = true;
  }

  down(id: number, at: Point, now: number): TouchAction[] {
    const actions: TouchAction[] = [];
    if (!this.#placed) {
      this.#x = this.#width / 2;
      this.#y = this.#height / 2;
      this.#placed = true;
      actions.push({kind: 'move', at: this.cursor});
    }
    this.#touches.set(id, {start: at, last: at, lastTime: now});
    const s = this.#state;
    switch (s.kind) {
      case 'idle':
        this.#state = {kind: 'pending', id, start: at, startedAt: now};
        break;
      case 'pending':
        this.#state = {kind: 'multi', maxFingers: 2, startedAt: s.startedAt, hasMoved: false};
        break;
      case 'moving':
        this.#state = {kind: 'scrolling'};
        break;
      case 'dragging':
        this.#state = {kind: 'over'};
        actions.push({kind: 'button', button: 0, isDown: false});
        break;
      case 'multi': {
        const maxFingers = Math.max(s.maxFingers, this.#touches.size);
        this.#state = maxFingers > 3 ? {kind: 'over'} : {...s, maxFingers};
        break;
      }
      case 'scrolling':
      case 'over':
        break;
    }
    return actions;
  }

  move(id: number, at: Point, now = 0): TouchAction[] {
    const touch = this.#touches.get(id);
    if (!touch) return [];
    const prev = touch.last;
    const dt = now - touch.lastTime;
    touch.last = at;
    touch.lastTime = now;

    const s = this.#state;
    switch (s.kind) {
      case 'pending': {
        if (id !== s.id || distance(at, s.start) <= SLOP) return [];
        this.#state = {kind: 'moving', id};
        const dx = at.x - s.start.x;
        const dy = at.y - s.start.y;
        const g = pointerGain(Math.hypot(dx, dy), now - s.startedAt);
        this.#x = clamp(this.#x + dx * g, 0, this.#width);
        this.#y = clamp(this.#y + dy * g, 0, this.#height);
        return [{kind: 'move', at: this.cursor}];
      }
      case 'moving':
      case 'dragging': {
        if (id !== s.id) return [];
        const dx = at.x - prev.x;
        const dy = at.y - prev.y;
        const g = pointerGain(Math.hypot(dx, dy), dt);
        this.#x = clamp(this.#x + dx * g, 0, this.#width);
        this.#y = clamp(this.#y + dy * g, 0, this.#height);
        return [{kind: 'move', at: this.cursor}];
      }
      case 'multi': {
        if (!s.hasMoved && distance(at, touch.start) <= SLOP) return [];
        this.#state = {kind: 'scrolling'};
        const n = this.#touches.size || 1;
        return [{kind: 'wheel', dx: (prev.x - at.x) / n, dy: (prev.y - at.y) / n}];
      }
      case 'scrolling': {
        const n = this.#touches.size || 1;
        return [{kind: 'wheel', dx: (prev.x - at.x) / n, dy: (prev.y - at.y) / n}];
      }
      default:
        return [];
    }
  }

  hold(now: number): TouchAction[] {
    const s = this.#state;
    if (s.kind !== 'pending' || now - s.startedAt < HOLD_MS) return [];
    this.#state = {kind: 'dragging', id: s.id};
    return [{kind: 'haptic'}, {kind: 'move', at: this.cursor}, {kind: 'button', button: 0, isDown: true}];
  }

  up(id: number, now: number): TouchAction[] {
    if (!this.#touches.has(id)) return [];
    this.#touches.delete(id);
    const s = this.#state;
    const nextState = (): TrackpadState => (this.#touches.size > 0 ? {kind: 'over'} : {kind: 'idle'});
    switch (s.kind) {
      case 'pending':
        this.#state = nextState();
        return id === s.id && now - s.startedAt <= TRACKPAD_TAP_MS ? click(this.cursor, 0) : [];
      case 'dragging':
        this.#state = nextState();
        return [{kind: 'button', button: 0, isDown: false}];
      case 'moving':
        this.#state = nextState();
        return [];
      case 'multi': {
        const isTap = !s.hasMoved && now - s.startedAt <= TRACKPAD_MULTI_TAP_MS;
        const button = s.maxFingers === 2 ? 2 : s.maxFingers === 3 ? 1 : null;
        this.#state = nextState();
        return isTap && button !== null ? click(this.cursor, button) : [];
      }
      case 'scrolling':
      case 'over':
        this.#state = nextState();
        return [];
      default:
        return [];
    }
  }

  cancel(): TouchAction[] {
    this.#touches.clear();
    const wasDragging = this.#state.kind === 'dragging';
    this.#state = {kind: 'idle'};
    return wasDragging ? [{kind: 'button', button: 0, isDown: false}] : [];
  }

  reset(): TouchAction[] {
    const actions = this.cancel();
    this.#placed = false;
    return actions;
  }
}

function createCursorOverlay(host: HTMLElement) {
  const root = document.createElement('div');
  root.className = 'guac-trackpad-cursor';
  root.setAttribute('aria-hidden', 'true');
  Object.assign(root.style, {
    position: 'absolute',
    left: '0',
    top: '0',
    display: 'none',
    pointerEvents: 'none',
    userSelect: 'none',
    zIndex: '10',
    willChange: 'transform',
  });

  const ring = document.createElement('div');
  ring.className = 'guac-trackpad-drag-ring';
  Object.assign(ring.style, {
    position: 'absolute',
    left: '0',
    top: '0',
    width: '28px',
    height: '28px',
    marginLeft: '-14px',
    marginTop: '-14px',
    borderRadius: '50%',
    border: '2px solid rgba(59, 130, 246, 0.9)',
    background: 'rgba(59, 130, 246, 0.18)',
    boxSizing: 'border-box',
    display: 'none',
  });

  const img = document.createElement('img');
  img.alt = '';
  img.src = FALLBACK_CURSOR_SVG;
  Object.assign(img.style, {
    display: 'block',
    width: '22px',
    height: '22px',
    marginLeft: '-1px',
    marginTop: '-1px',
    maxWidth: 'none',
    pointerEvents: 'none',
    filter: 'drop-shadow(0 1px 2px rgba(0, 0, 0, 0.45))',
  });

  root.append(ring, img);
  host.append(root);

  return {
    update(offsetX: number, offsetY: number, at: Point, visible: boolean, dragging: boolean) {
      root.style.display = visible ? 'block' : 'none';
      root.style.transform = `translate3d(${offsetX + at.x}px, ${offsetY + at.y}px, 0)`;
      ring.style.display = dragging ? 'block' : 'none';
    },
    hide() {
      root.style.display = 'none';
      ring.style.display = 'none';
    },
    destroy() {
      root.remove();
    },
  };
}

export type IronRdpTouchHandle = {
  setMode: (mode: TouchMode) => void;
  dispose: () => void;
};

/**
 * Handles touches on IronRDP's component. Its screen is a canvas in an open
 * shadow root, which listens for mouse and wheel events, so the gestures go
 * to it as such. Returns a handle to switch touch modes and remove handlers.
 */
export function installIronRdpTouch(
  component: HTMLElement,
  options: {initialMode?: TouchMode; cursorHost?: HTMLElement} = {},
): IronRdpTouchHandle {
  const direct = new TouchGestures();
  const trackpad = new TrackpadTouchGestures();
  let mode: TouchMode = options.initialMode ?? 'direct';
  let holdTimer: ReturnType<typeof setTimeout> | undefined;
  let lastAt: Point = {x: 0, y: 0};
  let dispatching = false;
  let cursorVisible = false;
  const host = options.cursorHost ?? component.parentElement ?? component;
  const overlay = createCursorOverlay(host);
  const target = () => component.shadowRoot?.querySelector('canvas') ?? null;

  const updateTrackpadBounds = () => {
    const canvas = target();
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    trackpad.setBounds(rect.width, rect.height);
    return rect;
  };

  const syncOverlay = (visible: boolean) => {
    cursorVisible = visible;
    if (!visible) {
      overlay.hide();
      return;
    }
    const rect = updateTrackpadBounds();
    if (!rect) return;
    const hostRect = host.getBoundingClientRect();
    overlay.update(
      rect.left - hostRect.left,
      rect.top - hostRect.top,
      trackpad.cursor,
      true,
      trackpad.isDragging,
    );
  };

  const apply = (actions: TouchAction[], relativeToCanvas: boolean) => {
    const canvas = target();
    if (!canvas) return;
    const rect = relativeToCanvas ? canvas.getBoundingClientRect() : null;
    dispatching = true;
    try {
      for (const action of actions) {
        if (action.kind === 'haptic') {
          navigator.vibrate?.(10);
          continue;
        }
        if (action.kind === 'move') {
          lastAt = rect ? {x: rect.left + action.at.x, y: rect.top + action.at.y} : action.at;
        }
        const init = {
          bubbles: true,
          composed: true,
          cancelable: true,
          clientX: lastAt.x,
          clientY: lastAt.y,
        };
        if (action.kind === 'move') {
          canvas.dispatchEvent(new MouseEvent('mousemove', init));
        } else if (action.kind === 'button') {
          const buttons = action.isDown ? (action.button === 0 ? 1 : action.button === 1 ? 4 : 2) : 0;
          canvas.dispatchEvent(
            new MouseEvent(action.isDown ? 'mousedown' : 'mouseup', {
              ...init,
              button: action.button,
              buttons,
            }),
          );
        } else {
          canvas.dispatchEvent(
            new WheelEvent('wheel', {
              ...init,
              deltaX: action.dx,
              deltaY: action.dy,
              deltaMode: WheelEvent.DOM_DELTA_PIXEL,
            }),
          );
        }
      }
    } finally {
      dispatching = false;
    }
  };

  const point = (touch: Touch): Point => ({x: touch.clientX, y: touch.clientY});
  const onStart = (event: TouchEvent) => {
    // No page scrolling or zooming, and no mouse events of the browser's own.
    event.preventDefault();
    if (mode === 'direct') {
      target()?.focus({preventScroll: true});
      for (const touch of event.changedTouches)
        apply(direct.down(touch.identifier, point(touch), event.timeStamp), false);
      clearTimeout(holdTimer);
      holdTimer = setTimeout(() => apply(direct.hold(performance.now()), false), HOLD_MS);
      return;
    }
    updateTrackpadBounds();
    for (const touch of event.changedTouches)
      apply(trackpad.down(touch.identifier, point(touch), event.timeStamp), true);
    syncOverlay(true);
    clearTimeout(holdTimer);
    holdTimer = undefined;
    if (trackpad.isPending) {
      holdTimer = setTimeout(() => {
        holdTimer = undefined;
        apply(trackpad.hold(performance.now()), true);
        if (cursorVisible) syncOverlay(true);
      }, HOLD_MS);
    }
  };
  const onMove = (event: TouchEvent) => {
    event.preventDefault();
    if (mode === 'direct') {
      for (const touch of event.changedTouches) apply(direct.move(touch.identifier, point(touch)), false);
      return;
    }
    updateTrackpadBounds();
    for (const touch of event.changedTouches)
      apply(trackpad.move(touch.identifier, point(touch), event.timeStamp), true);
    if (!trackpad.isPending) {
      clearTimeout(holdTimer);
      holdTimer = undefined;
    }
    syncOverlay(true);
  };
  const onEnd = (event: TouchEvent) => {
    event.preventDefault();
    if (mode === 'direct') {
      for (const touch of event.changedTouches) apply(direct.up(touch.identifier, event.timeStamp), false);
      return;
    }
    for (const touch of event.changedTouches) apply(trackpad.up(touch.identifier, event.timeStamp), true);
    if (!trackpad.isPending) {
      clearTimeout(holdTimer);
      holdTimer = undefined;
    }
    syncOverlay(true);
  };
  const onCancel = () => {
    clearTimeout(holdTimer);
    holdTimer = undefined;
    if (mode === 'direct') {
      apply(direct.cancel(), false);
    } else {
      apply(trackpad.cancel(), true);
      if (cursorVisible) syncOverlay(true);
    }
  };
  const onMouseMove = (event: MouseEvent) => {
    if (dispatching) return;
    const rect = updateTrackpadBounds();
    if (rect) trackpad.syncPointer({x: event.clientX - rect.left, y: event.clientY - rect.top});
    if (cursorVisible) syncOverlay(false);
  };

  const optionsPassiveFalse = {passive: false};
  component.addEventListener('touchstart', onStart, optionsPassiveFalse);
  component.addEventListener('touchmove', onMove, optionsPassiveFalse);
  component.addEventListener('touchend', onEnd, optionsPassiveFalse);
  component.addEventListener('touchcancel', onCancel);
  component.addEventListener('mousemove', onMouseMove);

  return {
    setMode(nextMode: TouchMode) {
      if (nextMode === mode) return;
      clearTimeout(holdTimer);
      holdTimer = undefined;
      if (mode === 'direct') apply(direct.cancel(), false);
      else apply(trackpad.cancel(), true);
      mode = nextMode;
      if (mode === 'direct') syncOverlay(false);
    },
    dispose() {
      clearTimeout(holdTimer);
      overlay.destroy();
      component.removeEventListener('touchstart', onStart);
      component.removeEventListener('touchmove', onMove);
      component.removeEventListener('touchend', onEnd);
      component.removeEventListener('touchcancel', onCancel);
      component.removeEventListener('mousemove', onMouseMove);
    },
  };
}

/**
 * Keeps the page from scrolling, bouncing or being pulled down to reload
 * while an IronRDP session is open, wherever a finger starts: on the
 * remote screen, at its edges or on an overlay. Only dialogs (the session
 * menu) still scroll. Taps are not affected. Returns a function that
 * undoes it.
 */
export function blockPageScroll(doc: Document = document): () => void {
  const roots = [doc.documentElement, doc.body];
  const before = roots.map(el => el.style.overscrollBehavior);
  for (const el of roots) el.style.overscrollBehavior = 'none';
  const onMove = (event: TouchEvent) => {
    const inDialog = event.composedPath().some(node => node instanceof HTMLDialogElement);
    if (!inDialog && event.cancelable) event.preventDefault();
  };
  doc.addEventListener('touchmove', onMove, {passive: false, capture: true});
  return () => {
    doc.removeEventListener('touchmove', onMove, {capture: true});
    roots.forEach((el, i) => (el.style.overscrollBehavior = before[i]));
  };
}
