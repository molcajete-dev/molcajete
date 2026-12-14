// Trackpad-style touch input and virtual cursor overlay for desktop sessions.
//
// Translates relative touch gestures on a touch screen into pointer moves,
// clicks, drag-and-drop and two-finger wheel scrolling without popping up the
// on-screen keyboard on every tap.

/** Finger travel (CSS px) before a pending touch becomes a move or scroll. */
export const TRACKPAD_SLOP = 10;
/** Maximum duration (ms) for a single-finger tap to count as a left click. */
export const TRACKPAD_TAP_MS = 300;
/** Resting time (ms) before a single finger starts a left-button drag. */
export const TRACKPAD_HOLD_MS = 500;
/** Maximum duration (ms) for a 2- or 3-finger tap to click. */
export const TRACKPAD_MULTI_TAP_MS = 350;

/** DOM `PointerEvent.buttons` bitmasks. */
export const LEFT_BUTTON = 1;
export const RIGHT_BUTTON = 2;
export const MIDDLE_BUTTON = 4;

const MIN_ACCEL_SPEED = 0.15;
const MAX_ACCEL_SPEED = 1.2;
const MAX_ACCEL_GAIN = 2.2;
const MIN_CURSOR_CSS_PX = 22;
const MAX_CURSOR_CSS_PX = 48;

const FALLBACK_CURSOR_SVG =
  "data:image/svg+xml," +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 22 22">' +
      '<path d="M2 1.5L2 18.5L6.5 14L10 20.5L12.6 19.2L9.1 12.8L15.5 12.8Z" ' +
      'fill="#ffffff" stroke="#111827" stroke-width="1.5" stroke-linejoin="round"/>' +
      "</svg>",
  );

const clamp = (value, min, max) => Math.min(max, Math.max(min, value));

/**
 * Velocity-based pointer acceleration: slow movements stay 1:1 for small
 * targets while faster swipes cross a desktop in one stroke. Returns 1 for
 * missing or stale timestamps.
 */
export function pointerGain(dist, dt) {
  if (!dt || dt <= 0 || dt > 100) return 1;
  const speed = dist / Math.max(dt, 4);
  if (speed <= MIN_ACCEL_SPEED) return 1;
  if (speed >= MAX_ACCEL_SPEED) return MAX_ACCEL_GAIN;
  return 1 + ((speed - MIN_ACCEL_SPEED) / (MAX_ACCEL_SPEED - MIN_ACCEL_SPEED)) * (MAX_ACCEL_GAIN - 1);
}

/**
 * Pure state machine converting touch pointer events into virtual cursor moves,
 * clicks, drags, and wheel scrolls. Points are in client CSS pixels; cursor
 * coordinates are relative to the remote canvas in CSS pixels.
 */
export class Trackpad {
  #x = 0;
  #y = 0;
  #width = 0;
  #height = 0;
  #placed = false;
  #touches = new Map();
  #state = { kind: "idle" };

  get cursor() {
    return { x: this.#x, y: this.#y };
  }

  get isDragging() {
    return this.#state.kind === "dragging";
  }

  get isPending() {
    return this.#state.kind === "pending";
  }

  get hasActiveTouches() {
    return this.#touches.size > 0;
  }

  /** Updates the canvas bounds in CSS pixels, scaling the cursor proportionally. */
  setBounds(width, height) {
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

  /** Aligns the virtual cursor with a physical mouse or pen position. */
  syncPointer(x, y) {
    this.#x = clamp(x, 0, this.#width);
    this.#y = clamp(y, 0, this.#height);
    this.#placed = true;
  }

  down(id, at, now) {
    const actions = [];
    if (!this.#placed) {
      this.#x = this.#width / 2;
      this.#y = this.#height / 2;
      this.#placed = true;
      actions.push({ kind: "move", x: this.#x, y: this.#y, buttons: 0 });
    }
    this.#touches.set(id, { start: at, last: at, lastTime: now });
    const s = this.#state;
    switch (s.kind) {
      case "idle":
        this.#state = { kind: "pending", id, start: at, startedAt: now };
        break;
      case "pending":
        this.#state = { kind: "multi", maxFingers: 2, startedAt: s.startedAt, hasMoved: false };
        break;
      case "moving":
        this.#state = { kind: "scrolling" };
        break;
      case "dragging":
        this.#state = { kind: "over" };
        actions.push({ kind: "move", x: this.#x, y: this.#y, buttons: 0 });
        break;
      case "multi":
        s.maxFingers = Math.max(s.maxFingers, this.#touches.size);
        if (s.maxFingers > 3) this.#state = { kind: "over" };
        break;
      case "scrolling":
      case "over":
        break;
    }
    return actions;
  }

  move(id, at, now) {
    const touch = this.#touches.get(id);
    if (!touch) return [];
    const prev = touch.last;
    const dt = now - touch.lastTime;
    touch.last = at;
    touch.lastTime = now;

    const s = this.#state;
    switch (s.kind) {
      case "pending": {
        if (id !== s.id) return [];
        if (Math.hypot(at.x - s.start.x, at.y - s.start.y) <= TRACKPAD_SLOP) return [];
        this.#state = { kind: "moving", id };
        const dx = at.x - s.start.x;
        const dy = at.y - s.start.y;
        const g = pointerGain(Math.hypot(dx, dy), now - s.startedAt);
        this.#x = clamp(this.#x + dx * g, 0, this.#width);
        this.#y = clamp(this.#y + dy * g, 0, this.#height);
        return [{ kind: "move", x: this.#x, y: this.#y, buttons: 0 }];
      }
      case "moving":
      case "dragging": {
        if (id !== s.id) return [];
        const dx = at.x - prev.x;
        const dy = at.y - prev.y;
        const g = pointerGain(Math.hypot(dx, dy), dt);
        this.#x = clamp(this.#x + dx * g, 0, this.#width);
        this.#y = clamp(this.#y + dy * g, 0, this.#height);
        return [{ kind: "move", x: this.#x, y: this.#y, buttons: s.kind === "dragging" ? LEFT_BUTTON : 0 }];
      }
      case "multi": {
        if (!s.hasMoved && Math.hypot(at.x - touch.start.x, at.y - touch.start.y) <= TRACKPAD_SLOP) return [];
        s.hasMoved = true;
        this.#state = { kind: "scrolling" };
        const n = this.#touches.size || 1;
        return [{ kind: "wheel", x: this.#x, y: this.#y, dx: (prev.x - at.x) / n, dy: (prev.y - at.y) / n }];
      }
      case "scrolling": {
        const n = this.#touches.size || 1;
        return [{ kind: "wheel", x: this.#x, y: this.#y, dx: (prev.x - at.x) / n, dy: (prev.y - at.y) / n }];
      }
      default:
        return [];
    }
  }

  hold(now) {
    const s = this.#state;
    if (s.kind !== "pending" || now - s.startedAt < TRACKPAD_HOLD_MS) return [];
    this.#state = { kind: "dragging", id: s.id };
    return [{ kind: "haptic" }, { kind: "move", x: this.#x, y: this.#y, buttons: LEFT_BUTTON }];
  }

  up(id, now) {
    if (!this.#touches.has(id)) return [];
    this.#touches.delete(id);
    const s = this.#state;
    const nextState = () => (this.#touches.size > 0 ? { kind: "over" } : { kind: "idle" });
    switch (s.kind) {
      case "pending":
        this.#state = nextState();
        if (id === s.id && now - s.startedAt <= TRACKPAD_TAP_MS) {
          return [{ kind: "click", x: this.#x, y: this.#y, button: LEFT_BUTTON }];
        }
        return [];
      case "dragging":
        this.#state = nextState();
        return [{ kind: "move", x: this.#x, y: this.#y, buttons: 0 }];
      case "moving":
        this.#state = nextState();
        return [];
      case "multi": {
        const isTap = !s.hasMoved && now - s.startedAt <= TRACKPAD_MULTI_TAP_MS;
        const button = s.maxFingers === 2 ? RIGHT_BUTTON : s.maxFingers === 3 ? MIDDLE_BUTTON : 0;
        this.#state = nextState();
        return isTap && button ? [{ kind: "click", x: this.#x, y: this.#y, button }] : [];
      }
      case "scrolling":
      case "over":
        this.#state = nextState();
        return [];
      default:
        return [];
    }
  }

  cancel() {
    this.#touches.clear();
    const wasDragging = this.#state.kind === "dragging";
    this.#state = { kind: "idle" };
    return wasDragging ? [{ kind: "move", x: this.#x, y: this.#y, buttons: 0 }] : [];
  }

  reset() {
    const actions = this.cancel();
    this.#placed = false;
    return actions;
  }
}

/**
 * Visible virtual pointer overlay drawn above the display canvas on touch
 * devices (browsers suppress CSS cursors on touch screens).
 */
export class TrackpadCursor {
  #root;
  #ring;
  #img;
  #remote = null;
  #scale = 1;

  constructor(container) {
    const root = document.createElement("div");
    root.className = "guac-trackpad-cursor";
    root.setAttribute("aria-hidden", "true");
    Object.assign(root.style, {
      position: "absolute",
      left: "0",
      top: "0",
      display: "none",
      pointerEvents: "none",
      userSelect: "none",
      zIndex: "10",
      willChange: "transform",
    });

    const ring = document.createElement("div");
    ring.className = "guac-trackpad-drag-ring";
    Object.assign(ring.style, {
      position: "absolute",
      left: "0",
      top: "0",
      width: "28px",
      height: "28px",
      marginLeft: "-14px",
      marginTop: "-14px",
      borderRadius: "50%",
      border: "2px solid rgba(59, 130, 246, 0.9)",
      background: "rgba(59, 130, 246, 0.18)",
      boxSizing: "border-box",
      display: "none",
    });

    const img = document.createElement("img");
    img.alt = "";
    Object.assign(img.style, {
      display: "block",
      maxWidth: "none",
      pointerEvents: "none",
      filter: "drop-shadow(0 1px 2px rgba(0, 0, 0, 0.45))",
    });

    root.append(ring, img);
    container.append(root);
    this.#root = root;
    this.#ring = ring;
    this.#img = img;
    this.#applyImage(1);
  }

  setRemoteCursor(cursor, scale) {
    this.#scale = Number.isFinite(scale) && scale > 0 ? scale : 1;
    const { width, height, rgba, hotspotX = 0, hotspotY = 0 } = cursor ?? {};
    if (!width || !height || !rgba) {
      this.#remote = null;
      this.#applyImage(this.#scale);
      return;
    }

    let minX = width;
    let minY = height;
    let maxX = -1;
    let maxY = -1;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        if (rgba[(y * width + x) * 4 + 3] > 0) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }
    if (maxX < minX || maxY < minY) {
      this.#remote = null;
      this.#applyImage(this.#scale);
      return;
    }

    const opaqueMax = Math.max(maxX - minX + 1, maxY - minY + 1);
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    canvas.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(rgba), width, height), 0, 0);
    this.#remote = {
      dataUrl: canvas.toDataURL(),
      width,
      height,
      hotspotX,
      hotspotY,
      opaqueMax,
    };
    this.#applyImage(this.#scale);
  }

  setScale(scale) {
    this.#scale = Number.isFinite(scale) && scale > 0 ? scale : 1;
    this.#applyImage(this.#scale);
  }

  #applyImage(scale) {
    if (!this.#remote) {
      this.#img.src = FALLBACK_CURSOR_SVG;
      this.#img.style.width = `${MIN_CURSOR_CSS_PX}px`;
      this.#img.style.height = `${MIN_CURSOR_CSS_PX}px`;
      this.#img.style.marginLeft = "-1px";
      this.#img.style.marginTop = "-1px";
      return;
    }
    const { dataUrl, width, height, hotspotX, hotspotY, opaqueMax } = this.#remote;
    const naturalOpaque = opaqueMax * scale;
    const boost =
      naturalOpaque > 0 && naturalOpaque < MIN_CURSOR_CSS_PX
        ? Math.min(MIN_CURSOR_CSS_PX / naturalOpaque, MAX_CURSOR_CSS_PX / Math.max(width * scale, height * scale, 1))
        : 1;
    this.#img.src = dataUrl;
    this.#img.style.width = `${width * scale * boost}px`;
    this.#img.style.height = `${height * scale * boost}px`;
    this.#img.style.marginLeft = `${-hotspotX * scale * boost}px`;
    this.#img.style.marginTop = `${-hotspotY * scale * boost}px`;
  }

  update(offsetX, offsetY, x, y, { visible, dragging }) {
    this.#root.style.display = visible ? "block" : "none";
    this.#root.style.transform = `translate3d(${offsetX + x}px, ${offsetY + y}px, 0)`;
    this.#ring.style.display = dragging ? "block" : "none";
  }

  hide() {
    this.#root.style.display = "none";
    this.#ring.style.display = "none";
  }

  destroy() {
    this.#root.remove();
  }
}
