// Packaged Wasm -> real local Wisp relay -> independent, bounded synthetic
// Java TCP. This test never runs or contacts a Minecraft server.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer as createHttp } from 'node:http';
import { createServer as createTcp } from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import { deflateSync, inflateSync } from 'node:zlib';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { createLoginPeer, expectedTrace, loginUsername } from './login-relay-peer.mjs';
import { startLocalWispRelay } from './local-wisp-relay.mjs';
import { fixtureChunk, fixtureOverworldDimension, terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

const host = '127.0.0.1';
const compression = '/compression-mixed', threshold = 8, cap = 8192;
const relative = process.argv.includes('--relative');
const terrainOnly = process.argv.includes('--terrain-only');
assert.ok(!(relative && terrainOnly));
const configTrace = expectedTrace(compression);
const fileType = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function vint(value) {
  const out = [];
  do { out.push((value & 127) | (value >= 128 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(out);
}
function integer(bytes) {
  let value = 0;
  for (let i = 0; i < 3 && i < bytes.length; ++i) {
    value += (bytes[i] & 127) * 2 ** (7 * i);
    if (!(bytes[i] & 128)) return [value, i + 1];
  }
  assert.ok(bytes.length < 3, 'fixture VarInt size cap');
  return null;
}
function frame(body) {
  assert.ok(body.length && body.length <= cap);
  const encoded = body.length < threshold ? Buffer.concat([Buffer.from([0]), body])
    : Buffer.concat([vint(body.length), deflateSync(body)]);
  return Buffer.concat([vint(encoded.length), encoded]);
}
function decoded(payload) {
  const [size, width] = integer(payload) ?? [];
  assert.ok(width && size <= cap);
  const body = payload.subarray(width);
  if (size === 0) {
    assert.ok(body.length > 0 && body.length < threshold);
    return body;
  }
  assert.ok(size >= threshold);
  const data = inflateSync(body, { maxOutputLength: size, info: true });
  assert.equal(data.buffer.length, size);
  assert.equal(data.engine.bytesWritten, body.length);
  return data.buffer;
}
const dimension = Buffer.concat([Buffer.from([19]), Buffer.from('minecraft:overworld')]);
const login = Buffer.concat([
  Buffer.from([0x31, 0, 0, 0, 23, 0, 1]), dimension,
  Buffer.from([20, 8, 6, 0, 1, 0, 0]), dimension,
  Buffer.from([0, 0, 0, 0, 0, 0, 0, 42, 1, 0xff, 0, 1, 0, 0, 63, 0, 0]),
]);
const expectedEcho = Buffer.alloc(34);
expectedEcho[0] = 0x1f;
const position = Buffer.alloc(63);
position.set([0x48, 0xac, 2]);
terrainSpawn.forEach((v, i) => {
  position.writeDoubleBE(v, 3 + i * 8);
  expectedEcho.writeDoubleBE(v, 1 + i * 8);
});
position.writeFloatBE(terrainYaw, 51);
expectedEcho.writeFloatBE(terrainYaw, 25);
if (relative) position.writeUInt32BE(1, 59); // Relative X without a previous authoritative anchor.
const chunkAck = Buffer.from([0x0b, 0x40, 0x80, 0, 0]);
const teleportAck = Buffer.from([0, 0xac, 2]);
const keepAlive = Buffer.alloc(9);
keepAlive[0] = 0x2c;
keepAlive.writeBigInt64BE(-0x4312ab1098765432n, 1);
const ping = Buffer.from([0x3d, 0xff, 0x80, 0x12, 0x34]);
const pong = Buffer.from([0x2d, ...ping.subarray(1)]);

const app = createHttp(async ({ url }, reply) => {
  if (url === '/') return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:620px;height:400px"></canvas>');
  if (!fileType.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': fileType.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const errors = [];
const seen = [];
const movements = [];
let socket, loginPeer, connections = 0, stage = 'configuration', sentPings = false, tcpClosed = false;
const tcp = createTcp(client => {
  if (++connections !== 1 || client.remoteAddress !== host) { client.destroy(); return; }
  socket = client;
  socket.setNoDelay(true);
  socket.on('error', error => errors.push(error.message));
  socket.on('close', () => { tcpClosed = true; });
  const emit = bytes => socket.write(bytes);
  loginPeer = createLoginPeer(compression, 25565, emit, 'radio-fixture.invalid',
    false, true, false, undefined, fixtureOverworldDimension);
  let pending = Buffer.alloc(0), read = 0;
  socket.on('data', part => {
    try {
      read += part.length;
      assert.ok(read <= 16384 && part.length + pending.length <= cap);
      if (stage === 'configuration') {
        loginPeer.receive(part, true);
        if (loginPeer.trace.length === configTrace.length) {
          assert.deepEqual(loginPeer.trace, configTrace);
          stage = 'prepose';
          // The ordered startup shape is Login -> Batch Start -> Column ->
          // Batch Finished. No Position has been written or queued yet.
          const batch = Buffer.concat([frame(login), frame(Buffer.from([0x0c])),
            frame(fixtureChunk(fixtureOverworldDimension)), frame(Buffer.from([0x0b, 1]))]);
          emit(batch.subarray(0, 13));
          emit(batch.subarray(13));
        }
        return;
      }
      pending = Buffer.concat([pending, part]);
      while (pending.length) {
        const header = integer(pending);
        if (!header) return;
        const [length, width] = header;
        assert.ok(length && length <= cap);
        if (pending.length < width + length) return;
        const body = decoded(pending.subarray(width, width + length));
        pending = pending.subarray(width + length);
        if (stage === 'prepose') {
          assert.deepEqual(body, chunkAck, 'only exact batch acknowledgment is allowed before the position');
          assert.deepEqual(seen, [], 'duplicate or unsolicited prepose reply');
          seen.push('batch-ack');
        } else if (stage === 'pose') {
          assert.equal(relative, false, 'relative pose without a prior anchor cannot produce any reply');
          assert.deepEqual(body, seen.length === 1 ? teleportAck : expectedEcho);
          seen.push(seen.length === 1 ? 'teleport-ack' : 'spawn-echo');
          if (seen.length === 3) {
            stage = 'spawned';
            if (!terrainOnly) {
              sentPings = true;
              emit(Buffer.concat([frame(keepAlive), frame(ping)]));
            }
          }
        } else if (stage === 'spawned') {
          assert.ok(sentPings);
          assert.deepEqual(body, seen.length === 3 ? Buffer.from([0x1c, ...keepAlive.subarray(1)]) : pong);
          seen.push(seen.length === 3 ? 'keepalive' : 'pong');
          if (seen.length === 5) stage = 'active';
        } else {
          assert.equal(stage, 'active');
          assert.equal(body[0], 0x1f);
          assert.equal(body.length, 34);
          const [x, y, z] = [1, 9, 17].map(offset => body.readDoubleBE(offset));
          assert.ok(Math.abs(x - 8) < 0.002 && Math.abs(y - 1) < 0.002 && z > 10.3 && z < 12);
          assert.equal(body[33], 1, 'trusted normal grounded motion only');
          movements.push(z);
        }
      }
    } catch (error) { errors.push(error.message); socket.destroy(); }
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
function colored(buf) {
  const { data } = PNG.sync.read(buf);
  let grass = 0, sky = 0;
  for (let i = 0; i < data.length; i += 4) {
    const [r, g, b] = [data[i], data[i + 1], data[i + 2]];
    if (g > 65 && g > r * 1.2 && g > b * 1.2) ++grass;
    if (b > 95 && b > r * 1.3 && b > g * 1.1) ++sky;
  }
  return grass > 2500 && sky > 2500;
}

let browser, relay;
try {
  app.listen(0, host);
  tcp.listen(0, host);
  await Promise.all([once(app, 'listening'), once(tcp, 'listening')]);
  const origin = `http://${host}:${app.address().port}`;
  relay = await startLocalWispRelay({ backendPort: tcp.address().port, originPort: app.address().port,
    idleMs: 10000, maxSessionMs: 15000 });
  browser = await chromium.launch({ args: [
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
  ] });
  const context = await browser.newContext({ viewport: { width: 740, height: 520 } });
  const sockets = [], frames = [];
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === relay.url) route.connectToServer();
    else { errors.push('unexpected WebSocket URL'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || fileType.has(url.pathname))) return route.continue();
    errors.push('unexpected resource');
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', ws => {
    ws.on('framesent', ({ payload }) => {
      if (Buffer.isBuffer(payload) && frames.length < 100) frames.push(payload);
    });
  });
  await page.addInitScript(() => {
    const native = window.requestAnimationFrame.bind(window);
    globalThis.preposeWitness = { requests: 0, gameContext: 0,
      wait: () => new Promise(resolve => native(() => native(resolve))) };
    window.requestAnimationFrame = callback => {
      ++preposeWitness.requests;
      return native(callback);
    };
    const context = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function(kind, ...args) {
      const result = Reflect.apply(context, this, [kind, ...args]);
      if (this.id === 'game' && kind === 'webgl2' && result) ++preposeWitness.gameContext;
      return result;
    };
  });
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username, terrainOnly }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    const probe = terrainOnly ? wasm.probe_wisp_local_terrain : wasm.probe_wisp_local_interactive;
    globalThis.preposeDone = probe(endpoint, username).then(ok => ({ ok }), error => ({ error: String(error) }));
    preposeDone.then(value => { globalThis.preposeValue = value; });
  }, { endpoint: relay.url, username: loginUsername, terrainOnly });

  const canvas = page.locator('#game');
  async function notRendered() {
    for (const key of ['terrain-source', 'frame', 'vertices', 'fixture-render-active'])
      assert.equal(await canvas.getAttribute('data-' + key), null, 'no prepose renderer or draw metadata');
    assert.deepEqual(await page.evaluate(() => [preposeWitness.requests, preposeWitness.gameContext]), [0, 0]);
  }
  await until(async () => seen.length === 1 || tcpClosed ||
    await page.evaluate(() => globalThis.preposeValue !== undefined), 'prepose batch did not reach its strict acknowledgement');
  if (seen.length !== 1) assert.fail('prepose terrain rejected: ' + JSON.stringify(await page.evaluate(() => preposeDone)));
  assert.deepEqual(seen, ['batch-ack']);
  assert.deepEqual(loginPeer.trace, configTrace);
  await notRendered();
  // Keep the anchor entirely off the wire while real RAF time and fresh
  // browser input pass. The TCP verifier allows no extra replies here.
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await page.evaluate(() => preposeWitness.wait());
    await delay(180);
    await page.evaluate(() => preposeWitness.wait());
    await notRendered();
  } finally { await page.keyboard.up('w'); }
  assert.equal(tcpClosed, false);
  assert.deepEqual(seen, ['batch-ack']);
  assert.deepEqual(movements, []);
  assert.equal(await page.evaluate(() => globalThis.preposeValue), undefined);

  stage = 'pose';
  socket.write(frame(position));
  if (relative) {
    await until(async () => await page.evaluate(() => globalThis.preposeValue !== undefined),
      'relative-first correction did not fail closed');
    assert.match((await page.evaluate(() => preposeDone)).error,
      /^invalid login fixture exchange: RelativePositionUnsupported\(1\)$/);
    await notRendered();
    assert.deepEqual(seen, ['batch-ack']);
  } else {
    await until(async () => seen.length === (terrainOnly ? 3 : 5) &&
      await canvas.getAttribute('data-terrain-source') === 'synthetic-network' &&
      await page.locator('#status').getAttribute('data-renderer') === 'webgl2',
    'late absolute position failed to render previously retained terrain and complete its exact echo');
    await until(() => canvas.screenshot({ timeout: 3500 }).then(colored),
      'late absolute pose must expose real previously retained grass and sky pixels');
    assert.ok((await page.evaluate(() => preposeWitness.gameContext)) > 0);
    assert.deepEqual(movements, [], 'prepose W was never retained as postpose movement');
    if (!terrainOnly) {
      await canvas.focus();
      await page.keyboard.down('w');
      try { await until(() => movements.length > 0, 'fresh trusted W movement missing after late pose'); }
      finally { await page.keyboard.up('w'); }
      await page.evaluate(() => preposeWitness.wait());
      socket.end();
    }
    const abort = new AbortController();
    try {
      assert.deepEqual(await Promise.race([
        page.evaluate(() => preposeDone),
        delay(4000, null, { signal: abort.signal }).then(() => assert.fail('late-pose successful probe did not settle')),
      ]), { ok: terrainOnly ? 'Synthetic network terrain loaded' : 'Synthetic interactive session completed' });
    } finally { abort.abort(); }
  }
  await until(() => tcpClosed, 'loopback TCP backend did not close');
  assert.deepEqual(sockets, [relay.url]);
  assert.equal(connections, 1);
  assert.deepEqual(seen, relative ? ['batch-ack'] : terrainOnly
    ? ['batch-ack', 'teleport-ack', 'spawn-echo'] : ['batch-ack', 'teleport-ack', 'spawn-echo', 'keepalive', 'pong']);
  assert.deepEqual(errors, []);
  assert.ok(frames.some(frame => frame.equals(Buffer.from([4, 1, 0, 0, 0, relative ? 3 : 2]))) || !terrainOnly && !relative,
    'fixture close uses correct Wisp stream code');
  console.log(relative ? 'Chromium Wisp: prepose batch ACK allowed; relative-first position cleanly rejected before any renderer or motion.'
    : 'Chromium Wisp: acknowledged prepose stock-height terrain, withheld renderer/input until exact late absolute pose, then painted real pixels on same socket.',
  { terrainOnly });
} finally {
  await browser?.close();
  await relay?.close();
  socket?.destroy();
  app.closeAllConnections();
  for (const server of [app, tcp]) {
    if (server.listening) await new Promise(resolve => server.close(resolve));
  }
}
