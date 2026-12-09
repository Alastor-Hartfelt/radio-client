// Chromium + the packaged Wasm against a single synthetic no-auth Direct v5/776
// peer. Only dry straight raw stair geometry: original flat colors, no assets.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';

const host = '127.0.0.1', path = '/fixture-passive-oak-stair';
const south = 3928, east = 3978;
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const near = (a, b, e = 0.002) => Math.abs(a - b) < e;

function varint(value) {
  const output = [];
  do { output.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(output);
}
function packedPosition([x, y, z]) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return bytes;
}
function column() {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  const cells = [
    [5, 7, 3], [7, 7, 2], // South top at (5,2,7); air before backing (7,2,7).
    [10, 8, 4], [10, 6, 2], // East bottom at (10,2,8); air before backing (10,2,6).
  ];
  for (const [x, z, slot] of cells) {
    const offset = (2 * 16 + z) * 8;
    packed.writeBigUInt64BE(packed.readBigUInt64BE(offset) | (BigInt(slot) << BigInt(x * 4)), offset);
  }
  const count = Buffer.alloc(4);
  count.writeUInt16BE(256 + cells.length);
  const section = Buffer.concat([
    count, Buffer.from([4, 5]), ...[0, 9, 1, south, east].map(varint), packed, Buffer.alloc(2),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}

const artifacts = [];
const errors = [];
const site = createServer(async ({ url }, reply) => {
  if (url === '/') return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:680px;height:440px"></canvas>');
  if (!files.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
site.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  const wire = [];
  const receipts = [];
  const state = { ray: undefined, walk: undefined };
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes), column,
    validateMovement({ x, y, z, onGround }) {
      const walk = state.walk;
      return onGround && walk && near(x, walk.x) && near(y, walk.y) && z <= 10.61 &&
        z >= (walk.open ? 8.08 : 9.299);
    },
    onPlayMessage(bytes) {
      const expected = state.ray;
      assert.ok(expected, 'actions on a passive stair are forbidden');
      if (bytes[0] === 0x42) {
        assert.equal(expected.hit, false, 'only one raw action to the witness block');
        assert.equal(bytes.length, 26);
        assert.deepEqual(bytes.subarray(0, 11),
          Buffer.concat([Buffer.from([0x42, 0]), packedPosition(expected.position), Buffer.from([expected.face])]),
          'only the independently predicted backing stone can be used');
        for (const [i, value] of expected.cursor.entries()) {
          assert.ok(near(bytes.readFloatBE(11 + i * 4), value, 0.009), 'independent exact exposed witness cursor');
        }
        assert.deepEqual(bytes.subarray(23), Buffer.from([0, 0, receipts.length + 1]));
        expected.hit = true;
      } else {
        assert.ok(expected.hit, 'single Swing only after the positive stone use');
        assert.deepEqual(bytes, Buffer.from([0x3f, 0]));
        receipts.push(expected.name);
        state.ray = undefined;
        peer.sendPlay(Buffer.from([4, receipts.length]));
      }
      return true;
    },
  });
  session = { peer, wire, receipts, state, socket };
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(wire.length < 132, 'unexpected excess fixture traffic');
      wire.push(Buffer.from(bytes));
      peer.receive(bytes, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected passive stair fixture traffic'); }
  });
  socket.on('error', error => errors.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); } catch (error) { errors.push(error.message); }
  });
});
async function until(check, label) {
  const end = performance.now() + 4200;
  do {
    assert.deepEqual(errors.slice(), [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext({ viewport: { width: 850, height: 590 } });
  const sockets = [];
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === endpoint) route.connectToServer();
    else { errors.push('unexpected route'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) return route.continue();
    errors.push('unexpected resource');
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.stairDone = wasm.probe_eagler_local_interactive(endpoint, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint, username: directInteractiveUsername });
  const canvas = page.locator('#game');
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network',
  'dry straight stairs must compile as strict authoritative terrain');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());

  async function aim({ position, yaw, pitch }) {
    const count = session.peer.teleportAcks + 1;
    session.peer.sendTeleport({ position, yaw, pitch });
    await until(async () => {
      const [location, rotation] = (await canvas.getAttribute('data-camera'))?.split(';') ?? [];
      const coords = location?.split(',').map(Number);
      const angles = rotation?.split(',').map(Number);
      return session.peer.teleportAcks === count && coords?.every((value, i) =>
        near(value, position[i] + (i === 1 ? 1.62 : 0))) &&
        near(angles?.[1], -pitch * Math.PI / 180);
    }, 'exact pose and round-trip aim were not observed');
  }
  async function fence(allowMotion = false) {
    const count = session.peer.keepAliveReplies + 1;
    const start = session.wire.length;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'signed heartbeat reply missing');
    if (!allowMotion) assert.deepEqual(session.wire.slice(start).map(bytes => bytes[0]), [0x1c]);
  }
  async function frames() {
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  }
  async function materials() {
    const { data, width, height } = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
    let wood = 0, stone = 0;
    for (let y = (height >> 1) - 5; y <= (height >> 1) + 5; ++y) {
      for (let x = (width >> 1) - 5; x <= (width >> 1) + 5; ++x) {
        const i = (y * width + x) * 4;
        const [r, g, b] = [data[i], data[i + 1], data[i + 2]];
        if (r > 65 && r > 1.22 * g && g > 1.27 * b) ++wood;
        if (r > 55 && near(r, g, 17) && near(g, b, 22)) ++stone;
      }
    }
    return { wood, stone };
  }
  const downTo = Math.atan((2.62 - 2.43) / 1.6) * 180 / Math.PI;
  const southRay = (z, low) => ({ position: [3.4, low ? 1 : 1.13, z], yaw: -90, pitch: low ? downTo : 0 });
  const eastRay = (x, low) => ({ position: [x, low ? 1 : 1.13, 10.6], yaw: 180, pitch: low ? downTo : 0 });
  const revision = await canvas.getAttribute('data-terrain-revision');
  async function sight(name, pose, backing) {
    await aim(pose);
    const material = backing ? 'stone' : 'wood';
    let pixels;
    await until(async () => {
      pixels = await materials();
      return pixels[material] >= 100;
    }, name + ' must show actual ' + material + ' around the reticle');
    artifacts.push([name, pixels]);
    if (backing) {
      const count = session.receipts.length + 1;
      session.state.ray = { ...backing, name, hit: false };
      await canvas.click({ button: 'right' });
      await until(() => session.receipts.length === count, name + ' did not reveal the exact backing ray hit');
    } else {
      await canvas.click({ button: 'right' });
      await canvas.click({ button: 'left' });
    }
    await frames();
    await fence();
    assert.equal(await canvas.getAttribute('data-terrain-revision'), revision, 'no scene mutation in any stair ray case');
  }

  const lowBackingHeight = 2.62 - (2.62 - 2.43) * 3.6 / 1.6 - 2;
  await sight('south-top occupied upper north', southRay(7.25, false));
  await sight('south-top occupied lower south', southRay(7.75, true));
  await sight('south-top open lower north', southRay(7.25, true),
    { position: [7, 2, 7], face: 4, cursor: [0, lowBackingHeight, 0.25] });
  await sight('east-bottom occupied lower west', eastRay(10.2, true));
  await sight('east-bottom occupied upper east', eastRay(10.75, false));
  await sight('east-bottom open upper west', eastRay(10.2, false),
    { position: [10, 2, 6], face: 3, cursor: [0.2, 0.75, 1] });
  assert.deepEqual(session.receipts, ['south-top open lower north', 'east-bottom open upper west']);

  async function walk(x, y, open, caption) {
    await aim({ position: [x, y, 10.6], yaw: 180, pitch: 0 });
    session.state.walk = { x, y, open };
    const start = session.peer.movement.length;
    const teleports = session.peer.teleportAcks;
    await canvas.focus();
    await page.keyboard.down('w');
    try {
      await until(() => session.peer.movement.slice(start).some(({ z, collided }) =>
        open ? z < 8.69 && !collided : z < 9.50 && z >= 9.299 && collided), caption);
    } finally { await page.keyboard.up('w'); }
    await frames();
    await fence(true);
    assert.equal(session.peer.teleportAcks, teleports, 'only trusted horizontal movement supplied body clearance');
  }
  await walk(10.15, 2.0, false, 'full lower bottom-stair base stops the ordinary body');
  await walk(10.78, 2.5, false, 'east upper box blocks a body aligned to the high side');
  await walk(10.15, 2.5, true, 'on the low west tread the body clears the absent upper west box');
  assert.equal(await canvas.getAttribute('data-terrain-revision'), revision);

  session.socket.close(1000, 'passive straight oak stair fixture complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => stairDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('passive stair fixture did not settle')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  await until(() => session.peer.closed?.code === 1000, 'normal loopback close not observed');
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(errors, []);
  console.log('Chromium Direct passive dry straight oak stair: distinct top/east-bottom recess pixels, exact backing witness rays and selective horizontal body clearance.',
    artifacts);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
