// Synthetic Direct v5/776, packaged Rust/Wasm and actual Chromium WebGL2.
// Observe native upload calls; do not mock the compositor or renderer.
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

const host = '127.0.0.1', path = '/fixture-direct-light-upload';
const columns = [[0, 0], [-1, 0], [0, -1], [-1, -1]];
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function varint(value) {
  value >>>= 0;
  const bytes = [];
  do { bytes.push((value & 127) | (value >= 128 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}
function floorColumn(x, z) {
  const head = Buffer.alloc(10);
  head[0] = 0x2d;
  head.writeInt32BE(x, 1);
  head.writeInt32BE(z, 5);
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(256);
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  const section = Buffer.concat([counts, Buffer.from([4, 2, 0, 9]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([head, varint(section.length), section, Buffer.alloc(7)]);
}
function light(x, z, byte) {
  // Standalone Light Update coordinates are signed VarInts; light mask
  // bit 1 selects y=0 in this one-section fixture (bit 0 is padding).
  const head = Buffer.concat([Buffer.from([0x30]), varint(x), varint(z)]);
  if (byte === undefined) return Buffer.concat([head, Buffer.alloc(6)]);
  const flags = Buffer.alloc(12);
  flags[0] = 1;
  flags.writeBigUInt64BE(2n, 1);
  return Buffer.concat([head, flags, Buffer.from([1, 0x80, 0x10]), Buffer.alloc(2048, byte), Buffer.from([0])]);
}

const errors = [];
const server = createServer(async ({ url }, reply) => {
  if (url === '/') return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:690px;height:435px"></canvas>');
  if (!files.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
server.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  let walking = false;
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes), column: () => floorColumn(...columns[0]),
    validateMovement({ x, y, z, onGround, collided }) {
      return walking && Math.abs(x - 8.5) < 0.002 && Math.abs(y - 1) < 0.002 &&
        z >= 10.6 && z < 12 && onGround && !collided;
    },
  });
  session = { peer, socket, walk() { walking = true; } };
  let messages = 0;
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(++messages < 90, 'excess fixture wire');
      peer.receive(bytes, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected light fixture traffic'); }
  });
  socket.on('error', error => errors.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); } catch (error) { errors.push(error.message); }
  });
});
async function until(check, label) {
  const end = performance.now() + 4000;
  do {
    assert.deepEqual(errors.slice(), [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}
function pixelEvidence(before, after) {
  const { width, height } = before;
  assert.deepEqual([after.width, after.height], [width, height]);
  let darkGrass = 0, brightGrass = 0, stableSky = 0, changes = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    const [r, g, b] = [before.data[i], before.data[i + 1], before.data[i + 2]];
    const deltaG = g - after.data[i + 1];
    const same = [0, 1, 2, 3].every(c => before.data[i + c] === after.data[i + c]);
    if (!same) ++changes;
    if (g > 65 && g > r * 1.20 && g > b * 1.2) {
      ++brightGrass;
      if (deltaG > 35 && after.data[i + 1] > 28 && after.data[i + 1] > 1.20 * after.data[i]) ++darkGrass;
    }
    if (same && b > 95 && b > r * 1.30 && b > g * 1.1) ++stableSky;
  }
  return { darkGrass, brightGrass, stableSky, changes };
}

await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, host, resolve); });
const origin = `http://${host}:${server.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext({ viewport: { width: 810, height: 550 } });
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
  await page.addInitScript(() => {
    const proto = WebGL2RenderingContext.prototype;
    const upload = globalThis.lightFixtureUpload = { data: 0, sub: 0, bytes: 0 };
    for (const [name, kind, sourceIndex] of [['bufferData', 'data', 1], ['bufferSubData', 'sub', 2]]) {
      const actual = proto[name];
      proto[name] = function (...args) {
        const result = Reflect.apply(actual, this, args);
        if (this.canvas.id === 'game' && args[0] === this.ARRAY_BUFFER) {
          const source = args[sourceIndex];
          // The packaged methods use the overload without explicit element
          // offsets; handle its byte size, and distinguish both native calls.
          if (args.length !== 3 || !ArrayBuffer.isView(source)) throw new Error('unexpected native ARRAY_BUFFER overload');
          upload[kind]++;
          upload.bytes += source.byteLength;
        }
        return result;
      };
    }
  });
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.lightDone = wasm.probe_eagler_local_interactive(endpoint, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint, username: directInteractiveUsername });
  const canvas = page.locator('#game');
  const image = async () => PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
  const stats = () => canvas.evaluate(({ dataset }) => ({
    revision: Number(dataset.terrainRevision),
    frame: Number(dataset.frame),
    camera: dataset.camera,
    builds: Number(dataset.terrainMeshBuilds),
    primitive: Number(dataset.terrainColumnBuilds),
    serial: Number(dataset.terrainRemeshSerial),
    remeshed: dataset.terrainRemeshedColumns,
    residentMode: dataset.terrainMeshCache,
    vertices: Number(dataset.vertices),
    upload: { ...lightFixtureUpload },
  }));
  const work = ({ builds, primitive, serial, remeshed, residentMode, vertices, upload, camera }) =>
    ({ builds, primitive, serial, remeshed, residentMode, vertices, upload, camera });
  async function fence() {
    const replies = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === replies, 'exact signed Play heartbeat reply missing');
  }
  async function settle() {
    assert.ok(await page.evaluate(() => new Promise(resolve => {
      let frame;
      const timeout = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => { clearTimeout(timeout); resolve(true); });
      });
    })));
  }
  async function receive(packet) {
    const before = await stats();
    session.peer.sendPlay(packet);
    await fence();
    await until(async () => {
      const next = await stats();
      return next.revision === before.revision + 1 && next.frame > before.frame;
    }, 'valid new light/column packet must reach the existing receipt revision and a real draw');
    await settle();
  }
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network',
  'strict initial floor not drawn');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  for (const cell of columns.slice(1)) await receive(floorColumn(...cell));
  session.peer.sendTeleport({ position: [8.5, 1, 12], yaw: 180, pitch: 11 });
  await until(async () => session.peer.teleportAcks === 1 &&
    (await stats()).camera?.startsWith('8.500,2.620,12.000;'), 'exact fixed comparison camera not initialized');
  for (const cell of columns) await receive(light(...cell, 0xff));
  const baseline = await stats();
  assert.equal(baseline.residentMode, 'cached');
  assert.ok(baseline.primitive >= 4 && baseline.vertices > 11000 && baseline.upload.data >= 5 &&
    baseline.upload.bytes > 500000, 'four genuinely large resident columns must have used native WebGL2 uploads');
  const bright = await image();
  const brightEvidence = pixelEvidence(bright, bright);
  assert.ok(brightEvidence.brightGrass > 8000 && brightEvidence.stableSky > 8000, 'baseline real grass and sky');
  const repeats = [
    light(0, 0, 0xff), light(-1, 0, 0xff), light(0, -1, 0xff),
    light(-1, -1, 0xff), light(0, 0), light(0, 0, 0xff),
  ];
  for (const [i, packet] of repeats.entries()) {
    await receive(packet);
    const after = await stats();
    assert.equal(after.revision, baseline.revision + i + 1, 'duplicate must still count as authoritative receipt');
    assert.equal(pixelEvidence(bright, await image()).changes, 0, 'identical light may not change actual pixels');
    assert.deepEqual(work(after), work(baseline), 'duplicate light must not remesh or upload any ARRAY_BUFFER byte');
  }

  await receive(light(0, 0, 0x44));
  const changed = await stats();
  assert.equal(changed.revision, baseline.revision + repeats.length + 1);
  assert.equal(changed.camera, baseline.camera);
  assert.equal(changed.vertices, baseline.vertices, 'lighting changes color but not mesh geometry');
  assert.equal(changed.residentMode, 'cached');
  assert.equal(changed.serial, baseline.serial + 1);
  assert.equal(changed.builds, baseline.builds + 1);
  assert.equal(changed.primitive, baseline.primitive + 1);
  assert.equal(changed.remeshed, '0,0');
  assert.deepEqual(changed.upload, {
    data: baseline.upload.data + 1, sub: baseline.upload.sub,
    bytes: baseline.upload.bytes + baseline.vertices * 9 * Float32Array.BYTES_PER_ELEMENT,
  }, 'changed baked light must perform one exact native full upload');
  let evidence;
  await until(async () => {
    evidence = pixelEvidence(bright, await image());
    return evidence.darkGrass > 5000 && evidence.stableSky > 8000;
  }, 'valid changed light should darken real grass while leaving the sky stable');
  assert.ok(evidence.darkGrass < evidence.brightGrass, 'some untouched columns must retain bright floor');

  session.walk();
  await canvas.focus();
  await page.keyboard.down('w');
  try { await until(() => session.peer.movement.length > 0, 'trusted ordinary post-proof movement missing'); }
  finally { await page.keyboard.up('w'); }
  await fence();
  session.socket.close(1000, 'light upload fixture complete');
  await until(() => session.peer.closed?.code === 1000, 'fixture did not close normally');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => lightDone),
      delay(4000, null, { signal: abort.signal }).then(() => assert.fail('light upload fixture did not retire')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(errors, []);
  console.log('Chromium Direct: six duplicate light receipts changed no pixels, remeshes, or WebGL2 upload bytes; one real change darkened the floor and uploaded one mesh.',
    { duplicates: repeats.length, bytes: changed.upload.bytes - baseline.upload.bytes, darkPixels: evidence.darkGrass });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
