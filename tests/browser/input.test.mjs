// Keyboard and IME handling of the page-side client (web/public/molcajete.js),
// the keys and held modifiers a page sends for an on-screen keyboard, touch
// in terminals, and the mouse wheel, in worker mode and in main-thread mode.
//
// Headless Chromium has no system IME, so the events a Korean IME produces are
// driven over CDP: `keydown` with key "Process" plus composition updates when
// the IME composes, or the bare jamo as `key` when the field takes no IME.
// The test records what reaches the tunnel (main-thread mode) or the worker.
//
//   scripts/build-web.sh && (cd tests/browser && npm install && node input.test.mjs)
//
// Set CHROME=/path/to/chrome to choose the browser binary.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const web = path.join(root, "web/public");

const HANGUL = 0xff31;
const CAPS_LOCK = 0xffe5;
// Bits of the button mask of a `mouse` instruction.
const LEFT = 1;
const MIDDLE = 2;
const RIGHT = 4;
const WHEEL_UP = 8;
const WHEEL_DOWN = 16;
// `WheelEvent.deltaMode`.
const DOM_DELTA_LINE = 1;
const DOM_DELTA_PAGE = 2;
const CTRL = 0xffe3;
const ALT = 0xffe9;
const SHIFT = 0xffe1;
const SUPER = 0xffeb;
const ESCAPE = 0xff1b;
const TAB = 0xff09;
const ALT_GRAPH = 0xfe03;
const tap = (keysym) => [`${keysym} down`, `${keysym} up`];
const typed = (text) => [...text].flatMap((c) => tap(c.codePointAt(0)));
const hangul = (c) => 0x01000000 | c.codePointAt(0);

const browser = await chromium.launch({
  executablePath: process.env.CHROME,
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});

/** Opens a session with a stand-in tunnel and returns helpers to type into it. */
async function open(mode) {
  const page = await browser.newPage({ viewport: { width: 400, height: 300 } });
  page.on("pageerror", (e) => console.error("[pageerror]", e.message));
  await page.addInitScript(() => {
    window.sent = [];
    window.mice = [];
    window.mousePoints = [];
    window.wheels = [];
    window.sizes = [];
    window.zooms = [];
    // Keys and button masks together, in the order they went out.
    window.wire = [];
    const keyIns = /3\.key,\d+\.(\d+),1\.([01]);/g;
    const mouseIns = /5\.mouse,\d+\.(\d+),\d+\.(\d+),\d+\.(\d+);/g;
    const wheelIns = /5\.wheel,\d+\.(-?\d+),\d+\.(-?\d+),\d+\.(-?\d+),\d+\.(-?\d+);/g;
    const sizeIns = /4\.size,\d+\.(\d+),\d+\.(\d+);/g;
    // Main-thread mode: `key` instructions on the tunnel.
    // Worker mode: the worker, to hand it what the server says.
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args);
        window.worker = this;
      }
    };
    window.WebSocket = class {
      static OPEN = 1;
      readyState = 0;
      bufferedAmount = 0;
      constructor() {
        // What the test has the server say arrives here (`receive`).
        window.socket = this;
        setTimeout(() => {
          this.readyState = 1;
          this.onopen?.(new Event("open"));
        }, 0);
      }
      send(data) {
        for (const [, keysym, pressed] of data.matchAll(keyIns)) {
          window.sent.push(`${keysym} ${pressed === "1" ? "down" : "up"}`);
          window.wire.push(`${keysym} ${pressed === "1" ? "down" : "up"}`);
        }
        // The button mask and coordinates of each `mouse` instruction.
        for (const [, x, y, mask] of data.matchAll(mouseIns)) {
          window.mice.push(Number(mask));
          window.mousePoints.push([Number(x), Number(y), Number(mask)]);
          window.wire.push(Number(mask));
        }
        for (const [, x, y, dx, dy] of data.matchAll(wheelIns)) {
          window.wheels.push([Number(x), Number(y), Number(dx), Number(dy)]);
        }
        for (const [, w, h] of data.matchAll(sizeIns)) {
          window.sizes.push([Number(w), Number(h)]);
        }
      }
      close() {}
    };
  });
  await page.route("http://guac.test/**", async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === "/") {
      return route.fulfill({
        contentType: "text/html",
        body: `<!doctype html><div id="c" style="width:200px;height:200px;position:relative"></div>
<script type="module">
import { MolcajeteSession } from "./molcajete.js";
window.session = await MolcajeteSession.create(document.getElementById("c"), { worker: ${mode === "worker"} });
window.ready = true;
</script>`,
      });
    }
    // The worker has no stand-in WebSocket: it reports the keys it would send.
    if (url.pathname === "/molcajete-worker.js") {
      const source = await readFile(path.join(web, url.pathname), "utf8");
      return route.fulfill({
        contentType: "text/javascript",
        body: `self.WebSocket = class {
  static OPEN = 1;
  readyState = 0;
  bufferedAmount = 0;
  constructor() { self.socket = this; setTimeout(() => { this.readyState = 1; this.onopen?.(new Event("open")); }, 0); }
  send(data) {
    for (const [, keysym, pressed] of data.matchAll(/3\\.key,\\d+\\.(\\d+),1\\.([01]);/g))
      self.postMessage({ type: "event", event: "test-key", detail: keysym + (pressed === "1" ? " down" : " up") });
    for (const [, x, y, mask] of data.matchAll(/5\\.mouse,\\d+\\.(\\d+),\\d+\\.(\\d+),\\d+\\.(\\d+);/g))
      self.postMessage({ type: "event", event: "test-mouse", detail: [Number(x), Number(y), Number(mask)] });
    for (const [, x, y, dx, dy] of data.matchAll(/5\\.wheel,\\d+\\.(-?\\d+),\\d+\\.(-?\\d+),\\d+\\.(-?\\d+),\\d+\\.(-?\\d+);/g))
      self.postMessage({ type: "event", event: "test-wheel", detail: [Number(x), Number(y), Number(dx), Number(dy)] });
    for (const [, w, h] of data.matchAll(/4\\.size,\\d+\\.(\\d+),\\d+\\.(\\d+);/g))
      self.postMessage({ type: "event", event: "test-size", detail: [Number(w), Number(h)] });
  }
  close() {}
};
// What the test has the server say; the worker's own handler does not see it.
self.addEventListener("message", (e) => {
  if (e.data.type !== "test-receive") return;
  e.stopImmediatePropagation();
  self.socket.onmessage?.(new MessageEvent("message", { data: e.data.data }));
});
${source}`,
      });
    }
    const file = path.join(web, url.pathname);
    const type = file.endsWith(".wasm") ? "application/wasm" : "text/javascript";
    return route.fulfill({ contentType: type, body: await readFile(file) });
  });
  await page.goto("http://guac.test/");
  await page.waitForFunction(() => window.ready === true);
  await page.evaluate(async () => {
    window.session.set_event_handler((type, detail) => {
      if (type === "test-key") window.sent.push(detail);
      if (type === "modifiers") window.modifiers = detail;
      if (type === "test-mouse") {
        const [x, y, mask] = detail;
        window.mice.push(mask);
        window.mousePoints.push([x, y, mask]);
      }
      if (type === "test-wheel") window.wheels.push(detail);
      if (type === "test-size") window.sizes.push(detail);
      if (type === "test-key" || type === "test-mouse") window.wire.push(type === "test-mouse" ? detail[2] : detail);
      if (type === "zoom") window.zooms.push(detail.delta);
    });
    window.session.connect("ws://guac.test/tunnel");
    await new Promise((r) => setTimeout(r, 300));
    window.session.focus();
  });
  const cdp = await page.context().newCDPSession(page);

  /** Runs `actions` and returns the key events sent meanwhile. */
  const sent = async (actions) => {
    await page.evaluate(() => (window.sent = []));
    await actions();
    await page.waitForTimeout(100);
    return page.evaluate(() => window.sent);
  };
  const key = (type, key, code, modifiers = 0) =>
    cdp.send("Input.dispatchKeyEvent", { type, key, code, modifiers, windowsVirtualKeyCode: 229 });
  /** A key press an active IME takes: the composition becomes `composing`. */
  const compose = async (code, composing, commit) => {
    await key("rawKeyDown", "Process", code);
    if (commit) await cdp.send("Input.insertText", { text: commit });
    await cdp.send("Input.imeSetComposition", { text: composing, selectionStart: 1, selectionEnd: 1 });
    await key("keyUp", "Process", code);
  };
  /** A full press of a key that no IME takes. */
  const press = async (keyValue, code, modifiers = 0) => {
    await key("rawKeyDown", keyValue, code, modifiers);
    await key("keyUp", keyValue, code, modifiers);
  };
  /** Has the server send `instructions` (each a list of elements). */
  const receive = async (...instructions) => {
    const data = instructions.map((ins) => `${ins.map((e) => `${[...String(e)].length}.${e}`).join(",")};`).join("");
    await page.evaluate((data) => {
      if (window.worker) window.worker.postMessage({ type: "test-receive", data });
      else window.socket.onmessage?.(new MessageEvent("message", { data }));
    }, data);
    await page.waitForTimeout(100);
  };
  return { page, cdp, sent, key, compose, press, receive };
}

for (const mode of ["worker", "main"]) {
  const { page, cdp, sent, key, compose, press, receive } = await open(mode);
  const remote = (enabled) => page.evaluate((e) => window.session.set_remote_composition(e), enabled);

  // Local composition (the default): nothing until a syllable is finished.
  assert.deepEqual(await sent(() => compose("KeyG", "ㅎ")), [], `${mode}: ㅎ is composed locally`);
  assert.deepEqual(await sent(() => compose("KeyK", "하")), []);
  assert.deepEqual(await sent(() => compose("KeyS", "한")), []);
  assert.deepEqual(await sent(() => compose("KeyR", "ㄱ", "한")), tap(hangul("한")), `${mode}: 한 once finished`);
  assert.deepEqual(await sent(() => cdp.send("Input.insertText", { text: "ㄱ" })), tap(hangul("ㄱ")));
  assert.deepEqual(await sent(() => press("a", "KeyA")), typed("a"));

  // Ctrl follows the flags of the key events (CDP's modifier 2 is Ctrl). A
  // stray `keyup` while Ctrl is held, as iPadOS Safari sends now and then:
  // the next key still reports Ctrl, so Ctrl goes down again before it.
  assert.deepEqual(
    await sent(async () => {
      await key("rawKeyDown", "Control", "ControlLeft", 2);
      await press("d", "KeyD", 2);
      await key("keyUp", "Control", "ControlLeft");
      await press("d", "KeyD", 2);
      await key("keyUp", "Control", "ControlLeft");
    }),
    [`${CTRL} down`, ...typed("d"), `${CTRL} up`, `${CTRL} down`, ...typed("d"), `${CTRL} up`],
    `${mode}: Ctrl is pressed again for a key that reports it`,
  );
  // A lost `keyup`: the next key no longer reports Ctrl, so Ctrl goes up first.
  assert.deepEqual(
    await sent(async () => {
      await key("rawKeyDown", "Control", "ControlLeft", 2);
      await press("a", "KeyA");
    }),
    [`${CTRL} down`, `${CTRL} up`, ...typed("a")],
    `${mode}: Ctrl is let go for a key that does not report it`,
  );

  // A page can be hidden while the input sink keeps its focus, and its keys
  // held then are let go as on blur. Headless Chromium stays visible, so the
  // page reports `hidden` itself.
  const hide = (hidden) =>
    page.evaluate((h) => {
      if (h) {
        Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
        Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
      } else {
        delete document.visibilityState;
        delete document.hidden;
      }
      document.dispatchEvent(new Event("visibilitychange"));
    }, hidden);
  assert.deepEqual(
    await sent(async () => {
      await key("rawKeyDown", "Shift", "ShiftLeft", 8);
      await hide(true);
    }),
    ["65505 down", "65505 up"],
    `${mode}: a held key is let go when the page is hidden`,
  );
  assert.equal(
    await page.evaluate(() => document.activeElement.className),
    "guac-input-sink",
    `${mode}: the input sink kept its focus`,
  );
  await hide(false);
  // Shift's own `keyup`, once the page is shown again.
  await sent(() => key("keyUp", "Shift", "ShiftLeft"));
  assert.deepEqual(await sent(() => press("a", "KeyA")), typed("a"), `${mode}: nothing is held after the page is shown`);

  // AltGr on Windows: ControlLeft goes down first, then AltRight as
  // "AltGraph". That Ctrl is let go as AltGr goes down, so what AltGr types
  // goes out without it, and nothing stays down. Over CDP the keys report
  // Ctrl and Alt (1 Alt, 2 Ctrl), as there is no AltGraph flag.
  assert.deepEqual(
    await sent(async () => {
      await key("rawKeyDown", "Control", "ControlLeft", 2);
      await key("rawKeyDown", "AltGraph", "AltRight", 3);
      await press("@", "KeyQ", 3);
      await key("keyUp", "Control", "ControlLeft", 1);
      await key("keyUp", "AltGraph", "AltRight");
    }),
    [`${CTRL} down`, `${CTRL} up`, `${ALT_GRAPH} down`, ...typed("@"), `${ALT_GRAPH} up`],
    `${mode}: AltGr on Windows types "@" without Ctrl`,
  );
  // As Chrome on Windows reports a held AltGr: AltGraph without Ctrl and
  // Alt, ControlLeft repeated, and AltRight released first.
  const dispatch = (type, key, code, init = {}) =>
    page.evaluate(
      ([type, key, code, init]) =>
        document
          .querySelector("textarea")
          .dispatchEvent(new KeyboardEvent(type, { key, code, bubbles: true, cancelable: true, ...init })),
      [type, key, code, init],
    );
  const altGr = { modifierAltGraph: true };
  assert.deepEqual(
    await sent(async () => {
      await dispatch("keydown", "Control", "ControlLeft", { location: 1, ctrlKey: true });
      await dispatch("keydown", "AltGraph", "AltRight", { location: 2, ...altGr });
      await dispatch("keydown", "Control", "ControlLeft", { location: 1, repeat: true, ...altGr });
      await dispatch("keydown", "AltGraph", "AltRight", { location: 2, repeat: true, ...altGr });
      for (const [c, code] of [["~", "BracketRight"], ["€", "KeyE"]]) {
        await dispatch("keydown", c, code, altGr);
        await dispatch("keyup", c, code, altGr);
      }
      await dispatch("keyup", "AltGraph", "AltRight", { location: 2, ctrlKey: true });
      await dispatch("keyup", "Control", "ControlLeft", { location: 1 });
    }),
    [
      `${CTRL} down`,
      `${CTRL} up`,
      `${ALT_GRAPH} down`,
      `${ALT_GRAPH} down`,
      ...typed("~"),
      ...tap(0x010020ac), // €
      `${ALT_GRAPH} up`,
    ],
    `${mode}: a held AltGr on Windows types without Ctrl`,
  );

  // Remote composition: every key goes out as it is pressed.
  await remote(true);
  assert.equal(await page.evaluate(() => document.querySelector("textarea").readOnly), true);
  // Whether the browser reports the jamo (no IME on the field) ...
  assert.deepEqual(await sent(() => press("ㅎ", "KeyG")), typed("g"), `${mode}: ㅎ is sent as the G key`);
  assert.deepEqual(await sent(() => press("ㅏ", "KeyK")), typed("k"));
  assert.deepEqual(await sent(() => press("ㄴ", "KeyS")), typed("s"));
  // ... or an IME took the key anyway.
  assert.deepEqual(
    await sent(async () => {
      await key("rawKeyDown", "Process", "KeyR");
      await key("keyUp", "Process", "KeyR");
    }),
    typed("r"),
    `${mode}: a key taken by the IME is sent by position`,
  );
  // Shift picks the double consonants on the remote side.
  assert.deepEqual(
    await sent(async () => {
      await key("rawKeyDown", "Shift", "ShiftLeft", 8);
      await press("ㅃ", "KeyQ", 8);
      await key("keyUp", "Shift", "ShiftLeft");
    }),
    ["65505 down", ...typed("Q"), "65505 up"],
  );
  assert.deepEqual(await sent(() => press("a", "KeyA")), typed("a"));
  assert.deepEqual(await sent(() => press("HangulMode", "Lang1")), tap(HANGUL));
  // Caps Lock is the Hangul/English key on a Mac only.
  const isMac = await page.evaluate(() => /mac/i.test(navigator.userAgentData?.platform ?? navigator.platform));
  assert.deepEqual(await sent(() => press("CapsLock", "CapsLock")), tap(isMac ? HANGUL : CAPS_LOCK));

  // Back to local composition.
  await remote(false);
  assert.equal(await page.evaluate(() => document.querySelector("textarea").readOnly), false);
  assert.deepEqual(await sent(() => compose("KeyG", "ㅎ")), []);
  assert.deepEqual(await sent(() => cdp.send("Input.insertText", { text: "ㅎ" })), tap(hangul("ㅎ")));

  // Modifiers held from the page (the terminal key bar on a phone): for the
  // next key, whether it is typed or comes from a button, or until turned off.
  const hold = (name, how) => page.evaluate(([n, h]) => window.session.hold_modifier(n, h), [name, how]);
  const pressKey = (keysym) => page.evaluate((k) => window.session.press_key(k), keysym);
  const held = () => page.evaluate(() => window.modifiers);
  assert.deepEqual(await sent(() => hold("ctrl", "once")), [`${CTRL} down`], `${mode}: Ctrl is held`);
  assert.deepEqual(await held(), { ctrl: "once", alt: "off", shift: "off", meta: "off" });
  assert.deepEqual(
    await sent(() => press("c", "KeyC")),
    ["99 down", `${CTRL} up`, "99 up"],
    `${mode}: Ctrl is let go after the key it was held for`,
  );
  assert.deepEqual(await held(), { ctrl: "off", alt: "off", shift: "off", meta: "off" });
  // Text from an on-screen keyboard: the modifier goes with its first character.
  assert.deepEqual(
    await sent(async () => {
      await hold("ctrl", "once");
      await cdp.send("Input.insertText", { text: "ab" });
    }),
    [`${CTRL} down`, ...typed("a"), `${CTRL} up`, ...typed("b")],
    `${mode}: Ctrl applies to the first character of typed text`,
  );
  // A key of the bar takes the held modifier with it as well.
  assert.deepEqual(
    await sent(async () => {
      await hold("ctrl", "once");
      await pressKey(TAB);
    }),
    [`${CTRL} down`, ...tap(TAB), `${CTRL} up`],
  );
  // A locked modifier stays down until it is turned off.
  assert.deepEqual(await sent(() => hold("alt", "once")), [`${ALT} down`]);
  assert.deepEqual(await sent(() => hold("alt", "locked")), [], `${mode}: locking sends nothing more`);
  assert.deepEqual(await sent(() => pressKey(TAB)), tap(TAB));
  assert.deepEqual(await sent(() => press("b", "KeyB")), typed("b"));
  assert.deepEqual(await held(), { ctrl: "off", alt: "locked", shift: "off", meta: "off" });
  assert.deepEqual(await sent(() => hold("alt", "off")), [`${ALT} up`]);
  assert.deepEqual(await held(), { ctrl: "off", alt: "off", shift: "off", meta: "off" });
  // Meta (Cmd/Super) and Shift held for browser-reserved shortcuts such as Cmd+T or Cmd+Shift+T.
  assert.deepEqual(await sent(() => hold("meta", "once")), [`${SUPER} down`], `${mode}: Meta is held`);
  assert.deepEqual(await held(), { ctrl: "off", alt: "off", shift: "off", meta: "once" });
  assert.deepEqual(
    await sent(() => press("t", "KeyT")),
    ["116 down", `${SUPER} up`, "116 up"],
    `${mode}: Meta is let go after the key it was held for`,
  );
  assert.deepEqual(await held(), { ctrl: "off", alt: "off", shift: "off", meta: "off" });
  assert.deepEqual(
    await sent(async () => {
      await hold("meta", "once");
      await hold("shift", "once");
      await press("t", "KeyT");
    }),
    [`${SUPER} down`, `${SHIFT} down`, "116 down", `${SHIFT} up`, `${SUPER} up`, "116 up"],
    `${mode}: held Meta and Shift release together after one key`,
  );
  assert.deepEqual(await held(), { ctrl: "off", alt: "off", shift: "off", meta: "off" });
  assert.deepEqual(await sent(() => hold("hyper", "once")), [], `${mode}: unknown modifiers are ignored`);

  // Touch in terminals: a drag scrolls, a finger that rests first selects, a
  // tap clicks and takes the keyboard, two fingers change the text size.
  const terminal = (enabled) => page.evaluate((e) => window.session.set_terminal_shortcuts(e), enabled);
  const touch = (type, ...points) =>
    cdp.send("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  /** Runs `actions` and returns the button masks sent meanwhile. */
  const mice = async (actions) => {
    await page.evaluate(() => (window.mice = []));
    await actions();
    await page.waitForTimeout(100);
    return page.evaluate(() => window.mice);
  };
  const drag = async () => {
    await touch("touchStart", [100, 150]);
    for (const y of [120, 90, 60, 30]) await touch("touchMove", [100, y]);
    await touch("touchEnd");
  };
  // A display for the fingers to land on: the canvas has no size without one.
  await page.evaluate(() => window.session.call("debug_feed", "4.size,1.0,3.200,3.200;4.sync,1.1;"));
  await page.waitForFunction(() => document.querySelector("canvas").getBoundingClientRect().height === 200);
  await terminal(true);
  assert.deepEqual(
    await mice(drag),
    // The pointer goes to where the drag began, then the wheel turns there.
    [0, WHEEL_DOWN, 0, WHEEL_DOWN, 0],
    `${mode}: a drag of 120 px turns the wheel twice and holds no button`,
  );
  assert.deepEqual(
    await mice(async () => {
      await touch("touchStart", [100, 100]);
      await page.waitForTimeout(650);
      await touch("touchMove", [140, 100]);
      await touch("touchEnd");
    }),
    [LEFT, LEFT, 0],
    `${mode}: a finger that rests holds the button until it is lifted`,
  );
  await page.evaluate(() => document.activeElement.blur());
  assert.deepEqual(
    await mice(async () => {
      await touch("touchStart", [100, 100]);
      await touch("touchEnd");
    }),
    [LEFT, 0],
    `${mode}: a tap clicks`,
  );
  assert.equal(await page.evaluate(() => document.activeElement.tagName), "TEXTAREA", `${mode}: a tap takes the keyboard`);
  assert.deepEqual(
    await mice(async () => {
      await touch("touchStart", [100, 100]);
      await touch("touchStart", [100, 100], [100, 140]);
      // Each step is a change of the fingers' distance by 15%.
      await touch("touchMove", [100, 100], [100, 150]);
      await touch("touchMove", [100, 100], [100, 140]);
      await touch("touchEnd");
    }),
    [],
    `${mode}: two fingers press nothing`,
  );
  assert.deepEqual(await page.evaluate(() => window.zooms), [1, -1], `${mode}: a pinch out and in`);
  // Anywhere else a finger stays the mouse it was: the button is down while it drags.
  await terminal(false);
  assert.deepEqual(
    await mice(drag),
    [LEFT, LEFT, LEFT, LEFT, LEFT, 0],
    `${mode}: outside terminals a drag is a drag`,
  );

  // Desktop trackpad mode: relative moves, virtual cursor taps, multi-finger
  // clicks and scroll, hold-drag, and switching back to direct touch.
  const mousePoints = async (actions) => {
    await page.evaluate(() => (window.mousePoints = []));
    await actions();
    await page.waitForTimeout(100);
    return page.evaluate(() => window.mousePoints);
  };
  const cursorVisible = () =>
    page.evaluate(() => {
      const el = document.querySelector(".guac-trackpad-cursor");
      return el !== null && getComputedStyle(el).display !== "none";
    });
  await page.evaluate(() => window.session.set_touch_mode("trackpad"));

  const moved = await mousePoints(async () => {
    await touch("touchStart", [20, 20]);
    await touch("touchMove", [35, 25]);
    await touch("touchMove", [60, 40]);
    await touch("touchEnd");
  });
  assert.equal(moved.length >= 2, true, `${mode}: trackpad drag moves the pointer`);
  assert.deepEqual(moved[0], [100, 100, 0], `${mode}: first touch starts virtual cursor at center`);
  assert.ok(moved.every(([, , mask]) => mask === 0), `${mode}: trackpad drag holds no button`);
  const lastCursor = moved.at(-1).slice(0, 2);
  assert.ok(lastCursor[0] > 100 && lastCursor[1] > 100, `${mode}: virtual cursor moved down-right`);
  assert.equal(await cursorVisible(), true, `${mode}: virtual cursor shows after touch`);

  await page.evaluate(() => document.activeElement.blur());
  assert.deepEqual(
    await mousePoints(async () => {
      await touch("touchStart", [10, 10]);
      await touch("touchEnd");
    }),
    [[...lastCursor, LEFT], [...lastCursor, 0]],
    `${mode}: trackpad tap left-clicks at the virtual cursor`,
  );
  assert.notEqual(
    await page.evaluate(() => document.activeElement.tagName),
    "TEXTAREA",
    `${mode}: trackpad tap does not focus the keyboard sink`,
  );

  assert.deepEqual(
    await mousePoints(async () => {
      await touch("touchStart", [10, 10]);
      await touch("touchStart", [10, 10], [50, 10]);
      await touch("touchEnd");
    }),
    [[...lastCursor, RIGHT], [...lastCursor, 0]],
    `${mode}: two-finger tap right-clicks`,
  );

  assert.deepEqual(
    await mousePoints(async () => {
      await touch("touchStart", [10, 10]);
      await touch("touchStart", [10, 10], [50, 10]);
      await touch("touchStart", [10, 10], [50, 10], [90, 10]);
      await touch("touchEnd");
    }),
    [[...lastCursor, MIDDLE], [...lastCursor, 0]],
    `${mode}: three-finger tap middle-clicks`,
  );

  const scrolled = await mice(async () => {
    await touch("touchStart", [100, 150]);
    await touch("touchStart", [100, 150], [140, 150]);
    for (const y of [120, 90, 60, 30]) await touch("touchMove", [100, y], [140, y]);
    await touch("touchEnd");
  });
  assert.ok(scrolled.includes(WHEEL_DOWN) && !scrolled.includes(LEFT), `${mode}: two-finger drag scrolls`);

  const heldDrag = await mousePoints(async () => {
    await touch("touchStart", [50, 50]);
    await page.waitForTimeout(650);
    await touch("touchMove", [80, 50]);
    await touch("touchEnd");
  });
  assert.equal(heldDrag[0][2], LEFT, `${mode}: hold starts a left-button drag`);
  assert.equal(heldDrag.at(-1)[2], 0, `${mode}: lifting ends the drag`);
  assert.ok(heldDrag.some(([x, , mask]) => mask === LEFT && x > lastCursor[0]), `${mode}: hold-drag moves cursor`);

  await page.mouse.move(40, 40);
  await page.waitForTimeout(50);
  assert.equal(await cursorVisible(), false, `${mode}: physical mouse hides the virtual cursor`);

  await terminal(true);
  assert.deepEqual(
    await mice(drag),
    [0, WHEEL_DOWN, 0, WHEEL_DOWN, 0],
    `${mode}: terminals keep terminal touch gestures when trackpad mode is selected`,
  );
  await terminal(false);

  await page.evaluate(() => window.session.set_touch_mode("direct"));
  assert.deepEqual(
    await mice(drag),
    [LEFT, LEFT, LEFT, LEFT, LEFT, 0],
    `${mode}: switching back to direct mode restores direct touch`,
  );
  assert.equal(await cursorVisible(), false, `${mode}: virtual cursor stays hidden in direct mode`);

  // Pausing auto-resize (e.g. while a mobile keyboard is open) avoids
  // sending remote `size` changes when the container shrinks and resumes
  // without sending a redundant `size` if the container returned to the
  // existing display size.
  const sizes = async (actions) => {
    // A silent server would have the client give up the connection, and
    // then no `size` goes out for that reason.
    await receive(["nop"]);
    await page.evaluate(() => (window.sizes = []));
    await actions();
    await page.waitForTimeout(1200);
    return page.evaluate(() => window.sizes);
  };
  const resizeContainer = (w, h) =>
    page.evaluate(
      ([w, h]) => {
        const c = document.getElementById("c");
        c.style.width = `${w}px`;
        c.style.height = `${h}px`;
      },
      [w, h],
    );
  assert.deepEqual(
    await sizes(async () => {
      await page.evaluate(() => window.session.set_auto_resize(false));
      await resizeContainer(200, 100);
    }),
    [],
    `${mode}: paused auto-resize sends no size when container shrinks`,
  );
  assert.deepEqual(
    await sizes(async () => {
      await resizeContainer(200, 200);
      await page.evaluate(() => window.session.set_auto_resize(true));
    }),
    [],
    `${mode}: resuming auto-resize at the same display size sends no redundant size`,
  );
  assert.deepEqual(
    await sizes(async () => {
      await page.evaluate(() => window.session.set_auto_resize(false));
      await resizeContainer(160, 120);
      await page.waitForTimeout(50);
      await page.evaluate(() => window.session.set_auto_resize(true));
    }),
    [[160, 120]],
    `${mode}: resuming auto-resize at a different size sends the new size`,
  );
  await resizeContainer(200, 200);
  await page.evaluate(() => window.session.call("debug_feed", "4.size,1.0,3.200,3.200;4.sync,1.1;"));
  await page.waitForFunction(() => document.querySelector("canvas").getBoundingClientRect().height === 200);

  // The display keeps its size until the server has answered. A window that
  // is back at that size by then asks for it again, or the remote desktop
  // would keep the size in between.
  const untilSent = (w, h) =>
    page.waitForFunction(([w, h]) => window.sizes.some((s) => s[0] === w && s[1] === h), [w, h]);
  await untilSent(200, 200);
  await receive(["nop"]);
  await page.evaluate(() => (window.sizes = []));
  await resizeContainer(150, 200);
  await untilSent(150, 200);
  assert.deepEqual(
    await sizes(() => resizeContainer(200, 200)),
    [[200, 200]],
    `${mode}: a window back at the display's size takes its last request back`,
  );
  await receive(["size", 0, 150, 200], ["sync", 2, 1], ["size", 0, 200, 200], ["sync", 3, 1]);
  assert.deepEqual(await sizes(() => {}), [], `${mode}: and sends nothing more once the server has followed`);

  // A hidden page does not resize the remote desktop: iPadOS lays a page
  // that goes to the background out in both orientations for its app
  // switcher. Once visible, the page sends the size it has then.
  const setVisibility = (state) =>
    page.evaluate((state) => {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
      document.dispatchEvent(new Event("visibilitychange"));
    }, state);
  assert.deepEqual(
    await sizes(async () => {
      await setVisibility("hidden");
      await resizeContainer(120, 160);
    }),
    [],
    `${mode}: a hidden page sends no size`,
  );
  assert.deepEqual(
    await sizes(async () => {
      await resizeContainer(200, 200);
      await page.waitForTimeout(50);
      await setVisibility("visible");
    }),
    [],
    `${mode}: a page visible again at the display's size sends no size`,
  );
  assert.deepEqual(
    await sizes(async () => {
      await setVisibility("hidden");
      await resizeContainer(120, 160);
      await page.waitForTimeout(50);
      // The size changes together with the visibility.
      await resizeContainer(160, 120);
      await setVisibility("visible");
    }),
    [[160, 120]],
    `${mode}: a page visible again at another size sends that size once`,
  );
  await resizeContainer(200, 200);
  await page.waitForTimeout(1200);
  // The layout for the app switcher can come just before the page is hidden.
  // Waiting for a `size` first starts the test right after a timer tick.
  await receive(["nop"]);
  await page.evaluate(() => (window.sizes = []));
  await resizeContainer(180, 180);
  await page.waitForFunction(() => window.sizes.length === 1);
  await resizeContainer(200, 200);
  await page.waitForTimeout(50);
  assert.deepEqual(
    await sizes(async () => {
      await resizeContainer(120, 160);
      await page.waitForTimeout(50);
      await setVisibility("hidden");
    }),
    [],
    `${mode}: a size queued when the page is hidden is not sent`,
  );
  // Resizing paused by the page stays paused when it is visible again.
  assert.deepEqual(
    await sizes(async () => {
      await page.evaluate(() => window.session.set_auto_resize(false));
      await setVisibility("visible");
    }),
    [],
    `${mode}: a page visible again sends no size while auto-resize is paused`,
  );
  await resizeContainer(200, 200);
  await page.evaluate(() => window.session.set_auto_resize(true));
  await page.waitForTimeout(100);

  // A page hidden while it reconnects catches up as well.
  assert.deepEqual(
    await sizes(async () => {
      await setVisibility("hidden");
      await page.evaluate(() => {
        window.session.disconnect();
        window.session.connect("ws://guac.test/tunnel");
      });
      await page.waitForTimeout(100);
      await resizeContainer(120, 160);
    }),
    [],
    `${mode}: a page that reconnected while hidden sends no size`,
  );
  await receive(["size", 0, 200, 200], ["sync", 1, 1]);
  assert.deepEqual(
    await sizes(() => setVisibility("visible")),
    [[120, 160]],
    `${mode}: it sends its size once visible`,
  );
  await resizeContainer(200, 200);
  await page.waitForTimeout(100);
  await page.evaluate(() => (window.sizes = []));

  // A click ends a composition the local IME has not finished: its text is
  // typed once, before the button goes down, and a key held meanwhile stays
  // down.
  /** Runs `actions` and returns the keys and button masks sent meanwhile, in order. */
  const wire = async (actions) => {
    await page.evaluate(() => (window.wire = []));
    await actions();
    await page.waitForTimeout(100);
    return page.evaluate(() => window.wire);
  };
  const click = async () => {
    await page.mouse.down();
    await page.mouse.up();
  };
  await page.evaluate(() => window.session.focus());
  await page.mouse.move(100, 100);
  // Locked reserved shortcuts (Cmd+W/T/N/Q, Ctrl+W, Escape) reach the remote
  // host in desktop mode, and terminal copy/paste still intercepts its own
  // shortcut without forwarding 'c'/'v' as plain shortcuts.
  for (const [letter, code] of [
    ["w", "KeyW"],
    ["t", "KeyT"],
    ["n", "KeyN"],
    ["q", "KeyQ"],
  ]) {
    assert.deepEqual(
      await sent(async () => {
        await dispatch("keydown", "Meta", "MetaLeft", { location: 1, metaKey: true });
        await dispatch("keydown", letter, code, { metaKey: true });
        await dispatch("keyup", letter, code, { metaKey: true });
        await dispatch("keyup", "Meta", "MetaLeft", { location: 1 });
      }),
      [`${SUPER} down`, ...typed(letter), `${SUPER} up`],
      `${mode}: Meta+${letter.toUpperCase()} reaches the remote session`,
    );
  }
  assert.deepEqual(
    await sent(async () => {
      await dispatch("keydown", "Control", "ControlLeft", { location: 1, ctrlKey: true });
      await dispatch("keydown", "w", "KeyW", { ctrlKey: true });
      await dispatch("keyup", "w", "KeyW", { ctrlKey: true });
      await dispatch("keyup", "Control", "ControlLeft", { location: 1 });
    }),
    [`${CTRL} down`, ...typed("w"), `${CTRL} up`],
    `${mode}: Ctrl+W reaches the remote session`,
  );
  assert.deepEqual(
    await sent(async () => {
      await dispatch("keydown", "Escape", "Escape");
      await dispatch("keyup", "Escape", "Escape");
    }),
    tap(ESCAPE),
    `${mode}: Escape reaches the remote session`,
  );

  // Terminal mode: Meta+W / Ctrl+W still reaches the remote terminal while
  // terminal copy and paste shortcuts stay handled locally.
  await terminal(true);
  assert.deepEqual(
    await sent(async () => {
      await dispatch("keydown", "Meta", "MetaLeft", { location: 1, metaKey: true });
      await dispatch("keydown", "w", "KeyW", { metaKey: true });
      await dispatch("keyup", "w", "KeyW", { metaKey: true });
      await dispatch("keyup", "Meta", "MetaLeft", { location: 1 });
    }),
    [`${SUPER} down`, ...typed("w"), `${SUPER} up`],
    `${mode}: Meta+W reaches the remote terminal`,
  );
  assert.deepEqual(
    await sent(async () => {
      await dispatch("keydown", "Control", "ControlLeft", { location: 1, ctrlKey: true });
      await dispatch("keydown", "w", "KeyW", { ctrlKey: true });
      await dispatch("keyup", "w", "KeyW", { ctrlKey: true });
      await dispatch("keyup", "Control", "ControlLeft", { location: 1 });
    }),
    [`${CTRL} down`, ...typed("w"), `${CTRL} up`],
    `${mode}: Ctrl+W reaches the remote terminal`,
  );
  await page.evaluate(() => window.session.call("debug_feed", "9.clipboard,1.0,10.text/plain;4.blob,1.0,4.aGVs;3.end,1.0;"));
  const termMod = isMac ? { metaKey: true } : { ctrlKey: true, shiftKey: true };
  const termModDown = async () => {
    if (isMac) {
      await dispatch("keydown", "Meta", "MetaLeft", { location: 1, metaKey: true });
    } else {
      await dispatch("keydown", "Control", "ControlLeft", { location: 1, ctrlKey: true });
      await dispatch("keydown", "Shift", "ShiftLeft", { location: 1, ctrlKey: true, shiftKey: true });
    }
  };
  const termModUp = async () => {
    if (isMac) {
      await dispatch("keyup", "Meta", "MetaLeft", { location: 1 });
    } else {
      await dispatch("keyup", "Shift", "ShiftLeft", { location: 1, ctrlKey: true });
      await dispatch("keyup", "Control", "ControlLeft", { location: 1 });
    }
  };
  const copySent = await sent(async () => {
    await termModDown();
    await dispatch("keydown", "c", "KeyC", termMod);
    await dispatch("keyup", "c", "KeyC", termMod);
    await termModUp();
  });
  assert.equal(copySent.includes("99 down"), false, `${mode}: terminal copy shortcut does not send 'c' down`);
  const pasteSent = await sent(async () => {
    await termModDown();
    await dispatch("keydown", "v", "KeyV", termMod);
    await page.evaluate(() => {
      const dt = new DataTransfer();
      dt.setData("text/plain", "hi");
      document
        .querySelector("textarea")
        .dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    });
    await dispatch("keyup", "v", "KeyV", termMod);
    await termModUp();
  });
  assert.equal(pasteSent.includes("118 down"), false, `${mode}: terminal paste shortcut does not send 'v' down`);
  assert.ok(
    pasteSent.includes("86 down") && pasteSent.includes("86 up"),
    `${mode}: terminal paste sends Ctrl+Shift+V via paste_text`,
  );
  await terminal(false);

  assert.deepEqual(await sent(() => key("rawKeyDown", "Shift", "ShiftLeft", 8)), ["65505 down"]);
  await compose("KeyR", "ㄱ");
  await compose("KeyK", "가");
  assert.deepEqual(await wire(click), [...tap(hangul("가")), LEFT, 0], `${mode}: a click types the syllable first`);
  assert.deepEqual(await sent(() => key("keyUp", "Shift", "ShiftLeft")), ["65505 up"]);
  // The next key starts a new composition, and 가 is not typed again.
  assert.deepEqual(await sent(() => compose("KeyS", "ㄴ")), []);
  assert.deepEqual(await sent(() => cdp.send("Input.insertText", { text: "ㄴ" })), tap(hangul("ㄴ")));
  // A click with no composition types nothing.
  assert.deepEqual(await wire(click), [LEFT, 0]);
  // Likewise a tap in a terminal.
  await terminal(true);
  await compose("KeyR", "ㄱ");
  await compose("KeyK", "가");
  assert.deepEqual(
    await wire(async () => {
      await touch("touchStart", [100, 100]);
      await touch("touchEnd");
    }),
    [...tap(hangul("가")), LEFT, 0],
    `${mode}: a tap in a terminal types the syllable first`,
  );
  await terminal(false);

  // The mouse wheel: one click of a scroll button per notch, whether the
  // browser reports it in pixels (Chromium's own input, over CDP), in lines
  // (Firefox) or in pages (Windows set to scroll a screen at a time), which
  // only a page can make in Chromium; smooth movement adds up.
  const wheel = (deltaY) =>
    cdp.send("Input.dispatchMouseEvent", { type: "mouseWheel", x: 100, y: 100, deltaX: 0, deltaY });
  const wheelIn = (deltaMode, deltaY) =>
    page.evaluate(([deltaMode, deltaY]) => {
      const init = { deltaY, deltaMode, bubbles: true, cancelable: true };
      document.querySelector("canvas").dispatchEvent(new WheelEvent("wheel", init));
    }, [deltaMode, deltaY]);
  const clicks = (button, n) => Array.from({ length: n }, () => [button, 0]).flat();
  assert.deepEqual(
    await mice(async () => {
      for (const deltaY of [100, 100, 120, 120]) await wheel(deltaY);
    }),
    clicks(WHEEL_DOWN, 4),
    `${mode}: a notch of 100 or 120 px clicks once, after another notch too`,
  );
  assert.deepEqual(await mice(() => wheel(-300)), clicks(WHEEL_UP, 3), `${mode}: three notches at once click three times`);
  assert.deepEqual(
    await mice(async () => {
      await wheelIn(DOM_DELTA_LINE, 1);
      await wheelIn(DOM_DELTA_LINE, 3);
      await wheelIn(DOM_DELTA_PAGE, -1);
    }),
    [...clicks(WHEEL_DOWN, 2), ...clicks(WHEEL_UP, 1)],
    `${mode}: a notch of one line, three lines or a page clicks once`,
  );
  assert.deepEqual(
    await mice(async () => {
      for (let i = 0; i < 4; i++) await wheel(15);
    }),
    clicks(WHEEL_DOWN, 1),
    `${mode}: four moves of 15 px add up to one click`,
  );

  // Once the server announces `wheel,1;`, horizontal and smooth deltas go out
  // directly as `wheel,<x>,<y>,<dx>,<dy>;` instead of discrete `mouse` clicks.
  const wheels = async (actions) => {
    await page.evaluate(() => {
      window.wheels = [];
      window.mice = [];
    });
    await actions();
    await page.waitForTimeout(100);
    return page.evaluate(() => ({ wheels: window.wheels, mice: window.mice }));
  };
  const wheelXY = (deltaX, deltaY, deltaMode = 0) =>
    page.evaluate(
      ([deltaX, deltaY, deltaMode]) => {
        const init = { deltaX, deltaY, deltaMode, bubbles: true, cancelable: true };
        document.querySelector("canvas").dispatchEvent(new WheelEvent("wheel", init));
      },
      [deltaX, deltaY, deltaMode],
    );
  await receive(["wheel", 1]);
  {
    const h = await wheels(() => wheelXY(15, 0));
    assert.deepEqual(h.mice, [], `${mode}: horizontal wheel emits no mouse scroll clicks`);
    assert.equal(h.wheels.length, 1, `${mode}: horizontal wheel emits one wheel instruction`);
    assert.deepEqual(h.wheels[0].slice(2), [33, 0], `${mode}: horizontal 15 px -> dx 33, dy 0`);

    const v = await wheels(() => wheelXY(0, 4));
    assert.equal(v.wheels.length, 1, `${mode}: smooth vertical delta emits immediately`);
    assert.deepEqual(v.wheels[0].slice(2), [0, 9], `${mode}: smooth vertical 4 px -> dy 9`);

    const diag = await wheels(() => wheelXY(-15, 15));
    assert.equal(diag.wheels.length, 1, `${mode}: diagonal wheel emits a single instruction`);
    assert.ok(diag.wheels[0][2] < 0 && diag.wheels[0][3] > 0, `${mode}: diagonal wheel preserves both signs`);

    const notches = await wheels(async () => {
      await wheelXY(100, -120);
    });
    assert.deepEqual(notches.wheels[0].slice(2), [120, -120], `${mode}: discrete notches map to ±120`);

    const modes = await wheels(async () => {
      await wheelXY(0, 1, DOM_DELTA_LINE);
      await wheelXY(0, 3, DOM_DELTA_LINE);
      await wheelXY(-1, 0, DOM_DELTA_PAGE);
    });
    assert.deepEqual(
      modes.wheels.map((w) => w.slice(2)),
      [
        [0, 40],
        [0, 120],
        [-120, 0],
      ],
      `${mode}: line and page modes scale to WHEEL_DELTA units`,
    );

    // Desktop trackpad mode forwards horizontal two-finger drag deltas as `wheel`.
    await page.evaluate(() => window.session.set_touch_mode("trackpad"));
    const trackpadH = await wheels(async () => {
      await touch("touchStart", [150, 100]);
      await touch("touchStart", [150, 100], [150, 140]);
      for (const x of [120, 90, 60]) await touch("touchMove", [x, 100], [x, 140]);
      await touch("touchEnd");
    });
    assert.ok(
      trackpadH.wheels.some(([, , dx]) => dx > 0),
      `${mode}: two-finger horizontal trackpad drag emits wheel dx > 0`,
    );
    await page.evaluate(() => window.session.set_touch_mode("direct"));
  }

  // A terminal says where its text cursor is, and what the local IME is
  // composing shows there until the composition ends: a cell of 8×16 at
  // (80, 160) of a display of 400×400 shown at half its size.
  const box = (selector) =>
    page.evaluate((selector) => {
      const element = document.querySelector(selector);
      const container = document.getElementById("c").getBoundingClientRect();
      const rect = element.getBoundingClientRect();
      const style = getComputedStyle(element);
      return {
        shown: style.display !== "none",
        text: element.textContent,
        left: rect.left - container.left,
        top: rect.top - container.top,
        height: rect.height,
        color: style.color,
        background: style.backgroundColor,
      };
    }, selector);
  const preedit = () => box(".guac-preedit");
  const sink = async () => {
    const { left, top, height } = await box(".guac-input-sink");
    return { left, top, height };
  };
  await page.evaluate(() => window.session.focus());
  assert.deepEqual(await sent(() => compose("KeyG", "ㅎ")), []);
  assert.equal((await preedit()).shown, false, `${mode}: no composition shows without a text cursor`);
  assert.deepEqual(await sent(() => cdp.send("Input.insertText", { text: "ㅎ" })), tap(hangul("ㅎ")));

  await receive(
    ["size", 0, 400, 400],
    ["text-cursor", 1, 80, 160, 8, 16, "e5e5e5", "102030"],
    ["sync", 1, 1],
  );
  assert.deepEqual(await sink(), { left: 40, top: 80, height: 8 }, `${mode}: the input sink is at the text cursor`);
  assert.equal((await preedit()).shown, false);
  assert.deepEqual(await sent(() => compose("KeyG", "ㅎ")), [], `${mode}: ㅎ is still composed locally`);
  assert.deepEqual(
    await preedit(),
    { shown: true, text: "ㅎ", left: 40, top: 80, height: 8, color: "rgb(229, 229, 229)", background: "rgb(16, 32, 48)" },
    `${mode}: ㅎ shows at the text cursor`,
  );
  assert.deepEqual(await sent(() => compose("KeyK", "하")), []);
  assert.equal((await preedit()).text, "하", `${mode}: the composition shown follows the IME`);
  assert.deepEqual(
    await sent(() => cdp.send("Input.insertText", { text: "하" })),
    tap(hangul("하")),
    `${mode}: 하 is typed once`,
  );
  assert.deepEqual(
    { shown: (await preedit()).shown, text: (await preedit()).text },
    { shown: false, text: "" },
    `${mode}: nothing shows once the composition ended`,
  );

  // The cursor moved with the text typed; the next composition shows there.
  await receive(["text-cursor", 1, 96, 160, 8, 16, "e5e5e5", "102030"], ["sync", 2, 1]);
  await compose("KeyR", "ㄱ");
  assert.deepEqual(
    { text: (await preedit()).text, left: (await preedit()).left },
    { text: "ㄱ", left: 48 },
    `${mode}: the composition shows where the cursor moved`,
  );
  // A click ends the composition, and what showed goes with it.
  await page.mouse.move(100, 100);
  await page.mouse.down();
  await page.mouse.up();
  await page.waitForTimeout(100);
  assert.equal((await preedit()).shown, false, `${mode}: a click ends what shows`);

  // The history scrolled the cursor out of view: nothing shows, and the
  // sink is back in its corner.
  await compose("KeyS", "ㄴ");
  assert.equal((await preedit()).shown, true);
  await receive(["text-cursor", 0, 96, 0, 8, 16, "e5e5e5", "102030"], ["sync", 3, 1]);
  assert.equal((await preedit()).shown, false, `${mode}: nothing shows for a cursor out of view`);
  assert.deepEqual(await sink(), { left: 0, top: 0, height: 1 });
  assert.deepEqual(await sent(() => cdp.send("Input.insertText", { text: "ㄴ" })), tap(hangul("ㄴ")));

  // Remote composition takes the keys themselves; nothing is composed here.
  await receive(["text-cursor", 1, 96, 160, 8, 16, "e5e5e5", "102030"], ["sync", 4, 1]);
  await compose("KeyR", "ㄱ");
  assert.equal((await preedit()).shown, true);
  await remote(true);
  assert.equal((await preedit()).shown, false, `${mode}: remote composition shows nothing`);
  await remote(false);

  // iPadOS WebKit edit menu suppression: Writing Tools disabled, selection
  // disabled, and `contextmenu` prevented on canvas, input sink, and container.
  const editMenuChecks = await page.evaluate(() => {
    const canvas = document.querySelector(".guac-display");
    const inputSink = document.querySelector(".guac-input-sink");
    const container = canvas.parentElement;
    const cancelMenu = (el) =>
      !el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    return {
      canvasWritingSuggestions: canvas.getAttribute("writingsuggestions"),
      sinkWritingSuggestions: inputSink.getAttribute("writingsuggestions"),
      canvasUserSelect: canvas.style.userSelect,
      sinkUserSelect: inputSink.style.userSelect,
      canvasPrevented: cancelMenu(canvas),
      sinkPrevented: cancelMenu(inputSink),
      containerPrevented: cancelMenu(container),
    };
  });
  assert.deepEqual(
    editMenuChecks,
    {
      canvasWritingSuggestions: "false",
      sinkWritingSuggestions: "false",
      canvasUserSelect: "none",
      sinkUserSelect: "none",
      canvasPrevented: true,
      sinkPrevented: true,
      containerPrevented: true,
    },
    `${mode}: suppresses iPadOS edit menu attributes, selection, and contextmenu`,
  );

  console.log(`ok - ${mode} mode`);
  await page.close();
}
await browser.close();
