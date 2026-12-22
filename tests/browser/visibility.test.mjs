// What the client tells the server while its page is hidden, and after the
// decoder of a video stream failed, in worker and in main-thread mode
// (GH-326).
//
// A stand-in gateway checks that `page-visible` (molcajete_protocol::
// page_visible) follows document.visibilityState and is sent once per
// change, that a client connecting while hidden says so, and that an EGFX
// passthrough stream which could not be decoded is rejected with the reason
// and can be opened again under the same index.
//
//   SKIP_UI=1 scripts/build-web.sh && (cd tests/browser && npm ci && node visibility.test.mjs)
//
// Set CHROME=/path/to/chrome to choose the browser binary.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { fileURLToPath } from "node:url";
import path from "node:path";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const web = path.join(root, "web/public");

const el = (v) => `${[...String(v)].length}.${v}`;
const ins = (opcode, ...args) => [opcode, ...args].map(el).join(",") + ";";
const fill = (layer, w, h, [r, g, b]) => ins("rect", layer, 0, 0, w, h) + ins("cfill", 14, layer, r, g, b, 255);

const FIRST = ins("size", 0, 64, 48) + fill(0, 64, 48, [255, 0, 0]) + ins("sync", 1);
const HIDDEN = ins("page-visible", 0);
const VISIBLE = ins("page-visible", 1);
const EGFX = "video/x-molcajete-egfx-h264-v1";
/** A record longer than any may be, which the client cannot decode. */
const BROKEN = Buffer.from([0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).toString("base64");

function wsFrame(opcode, payload) {
  if (payload.length < 126) return Buffer.concat([Buffer.from([0x80 | opcode, payload.length]), payload]);
  const header = Buffer.from([0x80 | opcode, 126, 0, 0]);
  header.writeUInt16BE(payload.length, 2);
  return Buffer.concat([header, payload]);
}

/** Calls `onText` for every (masked, unfragmented) text frame of a client. */
function readClientFrames(socket, onText) {
  let buffer = Buffer.alloc(0);
  socket.on("data", (chunk) => {
    buffer = Buffer.concat([buffer, chunk]);
    for (;;) {
      if (buffer.length < 6) return;
      let length = buffer[1] & 0x7f;
      let offset = 2;
      if (length === 126) {
        length = buffer.readUInt16BE(2);
        offset = 4;
      } else if (length === 127) {
        length = Number(buffer.readBigUInt64BE(2));
        offset = 10;
      }
      if (buffer.length < offset + 4 + length) return;
      const mask = buffer.subarray(offset, offset + 4);
      const payload = Buffer.from(buffer.subarray(offset + 4, offset + 4 + length));
      for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i & 3];
      if ((buffer[0] & 0x0f) === 1) onText(payload.toString());
      buffer = buffer.subarray(offset + 4 + length);
    }
  });
}

/** The tunnel of the page being tested. */
let tunnel = null;

const server = createServer(async (request, response) => {
  const url = new URL(request.url, "http://localhost");
  if (url.pathname === "/") {
    const worker = url.searchParams.get("mode") === "worker";
    response.writeHead(200, { "content-type": "text/html" });
    response.end(`<!doctype html><div id="c" style="width:64px;height:48px;position:relative"></div>
<script type="module">
import { MolcajeteSession } from "./molcajete.js";
window.events = [];
window.visibility = new URLSearchParams(location.search).get("start") ?? "visible";
Object.defineProperty(document, "visibilityState", { get: () => window.visibility });
window.show = (state) => {
  window.visibility = state;
  document.dispatchEvent(new Event("visibilitychange"));
};
window.session = await MolcajeteSession.create(document.getElementById("c"), { worker: ${worker} });
window.session.set_event_handler((type, detail) => {
  if (type === "error") window.events.push("error " + detail.message);
});
window.session.set_scale_mode("native");
window.session.connect(window.session.tunnel_url("ws://" + location.host + "/websocket-tunnel", "test"));
window.ready = true;
</script>`);
    return;
  }
  try {
    const file = path.join(web, path.normalize(url.pathname));
    const body = await readFile(file);
    response.writeHead(200, { "content-type": file.endsWith(".wasm") ? "application/wasm" : "text/javascript" });
    response.end(body);
  } catch {
    response.writeHead(404).end();
  }
});

server.on("upgrade", (request, socket) => {
  const accept = createHash("sha1")
    .update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
    .digest("base64");
  socket.write(
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
      `Sec-WebSocket-Accept: ${accept}\r\nSec-WebSocket-Protocol: guacamole\r\n\r\n`,
  );
  socket.on("error", () => {});
  tunnel = { received: "", send: (text) => socket.write(wsFrame(1, Buffer.from(text))) };
  readClientFrames(socket, (text) => (tunnel.received += text));
  tunnel.send(ins("", "00000000-0000-0000-0000-000000000000") + FIRST);
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const origin = `http://localhost:${server.address().port}`;

const browser = await chromium.launch({
  executablePath: process.env.CHROME,
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});

const until = async (what, check) => {
  for (let i = 0; i < 200; i++) {
    if (check()) return;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  assert.fail(`timed out waiting for ${what}; received: ${tunnel?.received}`);
};
const count = (text) => tunnel.received.split(text).length - 1;

for (const mode of ["worker", "main"]) {
  tunnel = null;
  const page = await browser.newPage({ viewport: { width: 200, height: 200 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(`${origin}/?mode=${mode}`);
  await page.waitForFunction(() => window.ready === true);
  await until("the first frame", () => tunnel?.received.includes("4.sync,1.1"));
  assert.equal(count("page-visible"), 0, "a visible page says nothing");

  await page.evaluate(() => window.show("hidden"));
  await until("the hidden page", () => count(HIDDEN) === 1);
  await page.evaluate(() => window.show("hidden"));
  await page.evaluate(() => window.show("visible"));
  await until("the visible page", () => count(VISIBLE) === 1);
  assert.equal(count(HIDDEN), 1, "sent once per change");

  const acks = () => [...tunnel.received.matchAll(/3\.ack,1\.7,\d+\.([^;]*),\d+\.(\d+);/g)].map((m) => [m[1], m[2]]);
  tunnel.send(ins("video", 7, 0, EGFX));
  await until("the stream", () => acks().length === 1);
  assert.equal(acks()[0][1], "0", "the stream is accepted");
  tunnel.send(ins("blob", 7, BROKEN));
  await until("the rejection", () => acks().length === 2);
  assert.equal(acks()[1][1], "783");
  assert.ok(acks()[1][0].length > 0 && acks()[1][0] !== "OK", "the rejection has a reason");
  tunnel.send(ins("video", 7, 0, EGFX));
  await until("the new stream", () => acks().length === 3);
  assert.equal(acks()[2][1], "0", "the same index opens again");
  assert.deepEqual(errors, []);
  await page.close();

  tunnel = null;
  const hidden = await browser.newPage({ viewport: { width: 200, height: 200 } });
  await hidden.goto(`${origin}/?mode=${mode}&start=hidden`);
  await until("the page that connects hidden", () => tunnel && count(HIDDEN) === 1);
  assert.equal(count(VISIBLE), 0);
  await hidden.close();
  console.log(`ok: ${mode}`);
}

await browser.close();
server.close();
