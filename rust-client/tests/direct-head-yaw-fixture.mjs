// Rust/Wasm + real Chromium pixels for a synthetic protocol-776 head turn.
// Verifies the pig proxy, not general animation, mob AI, or real servers.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';
import { WebSocketServer } from 'ws';

const host = '127.0.0.1';
const path = '/fixture-head-yaw';
const width = 640, height = 416;
const target = 42, other = 43;
const targetX = 7.25, otherX = 8.75;
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const site = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    `<!doctype html><style>body{margin:0}#status{height:32px;margin:0}canvas{display:block;width:${width}px;height:${height}px}</style>` +
    '<p id="status"></p><canvas id="game" tabindex="0"></canvas>',
  );
  if (!files.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
let fixture;
site.on('upgrade', (req, socket, head) => {
  if (fixture || req.url !== path || req.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  const peer = createDirectInteractivePeer({ send: body => socket.send(body) });
  const closed = new Promise(resolve => socket.once('close', resolve));
  const sent = [];
  fixture = { peer, socket, closed, sent };
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (body, binary) => {
    try {
      assert.ok(sent.length < 90, 'unexpected fixture sends');
      sent.push(Buffer.from(body));
      peer.receive(body, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected client packet');
    }
  });
});

function spawn(id, x, uuidByte) {
  const position = Buffer.alloc(24);
  [x, 1, 10.25].forEach((value, axis) => position.writeDoubleBE(value, axis * 8));
  return Buffer.concat([
    Buffer.from([1, id]), Buffer.alloc(16, uuidByte), Buffer.from([100]), position,
    Buffer.alloc(5), // Zero velocity, pitch, yaw, head yaw and data.
  ]);
}
const head = (id, angle) => Buffer.from([0x53, id, angle]);
const remove = id => Buffer.from([0x4d, 1, id]);

async function until(check, label, ms = 4000) {
  const end = performance.now() + ms;
  for (;;) {
    assert.deepEqual(errors, []);
    const value = await check();
    if (value) return value;
    if (performance.now() >= end) assert.fail(label);
    await delay(10);
  }
}

async function bounded(promise, label) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, null, { signal: abort.signal }).then(() => assert.fail(label))]);
  } finally { abort.abort(); }
}

function pinkMasks(image) {
  const left = [], right = [];
  for (let i = 0; i < image.data.length; i += 4) {
    const r = image.data[i], g = image.data[i + 1], b = image.data[i + 2];
    if (r > g + 26 && b > g + 20) ((i / 4) % image.width < image.width / 2 ? left : right).push(i);
  }
  return { left, right };
}

function compare(reference, newer, bodyEnd) {
  assert.deepEqual([newer.width, newer.height], [reference.width, reference.height]);
  const difference = { targetHead: 0, targetBody: 0, otherHalf: 0 };
  for (let i = 0; i < reference.data.length; i += 4) {
    if (reference.data[i] === newer.data[i] && reference.data[i + 1] === newer.data[i + 1] &&
        reference.data[i + 2] === newer.data[i + 2] && reference.data[i + 3] === newer.data[i + 3]) continue;
    const x = (i / 4) % reference.width;
    const y = Math.floor(i / 4 / reference.width);
    const region = x >= reference.width / 2 ? 'otherHalf' : y <= bodyEnd ? 'targetBody' : 'targetHead';
    ++difference[region];
  }
  return difference;
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width, height: height + 32 } });
  const sockets = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', ws => sockets.push(ws.url()));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if ((url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) || url.href === endpoint)
      return route.continue();
    errors.push('unexpected non-fixture request');
    return route.abort();
  });
  await page.addInitScript(() => {
    const prototype = WebGL2RenderingContext.prototype;
    const bufferData = prototype.bufferData;
    const bufferSubData = prototype.bufferSubData;
    const calls = [];
    globalThis.meshUploadFacts = () => calls.slice();
    const record = (context, kind, offset, data) => {
      if (context.canvas.id === 'game' && ArrayBuffer.isView(data)) {
        if (calls.length === 100) throw new Error('fixture exceeded its upload call budget');
        calls.push({ kind, offset, bytes: data.byteLength });
      }
    };
    prototype.bufferData = function (...args) {
      const result = bufferData.apply(this, args);
      record(this, 'full', 0, args[1]);
      return result;
    };
    prototype.bufferSubData = function (...args) {
      const result = bufferSubData.apply(this, args);
      record(this, 'suffix', args[1], args[2]);
      return result;
    };
  });
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.headYawDone = wasm.probe_eagler_local_head_yaw(endpoint, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint, username: directInteractiveUsername });
  await until(() => fixture?.peer.keepAliveReplies === 1, 'exact loopback Direct bootstrap missing');
  const { peer, sent, socket, closed } = fixture;
  assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
  assert.equal(peer.chunkAcks, 1);
  const canvas = page.locator('#game');
  const image = async () => PNG.sync.read(await canvas.screenshot());
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network', null,
    { timeout: 4000 });
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  peer.sendTeleport({ position: [8, 1, 12], yaw: 180, pitch: 27 });
  await until(() => peer.teleportAcks === 1, 'camera did not accept exact fixture pose');
  peer.sendPlay(spawn(target, targetX, 0x44));
  peer.sendPlay(spawn(other, otherX, 0x55));
  await page.waitForFunction(() => document.querySelector('#game').dataset.entities === '2', null, { timeout: 4000 });
  let actors;
  const baseline = await until(async () => {
    const current = await image();
    actors = pinkMasks(current);
    return actors.left.length > 200 && actors.right.length > 200 && current;
  }, 'both control and target pigs must actually be visible');
  const row = index => Math.floor(index / 4 / baseline.width);
  const targetRows = actors.left.map(row);
  const bounds = [Math.min(...targetRows), Math.max(...targetRows)];
  // The downward camera sees the rear torso at the top of the target
  // silhouette; the closer +Z snout projects much lower and can occlude legs.
  const bodyEnd = Math.floor(bounds[0] + (bounds[1] - bounds[0]) / 8);
  assert.ok(actors.left.filter(i => row(i) <= bodyEnd).length > 800, 'rear-body control must include actual pig pixels');
  const baselineView = await canvas.evaluate(el => {
    const { camera, terrainColumnBuilds, terrainMeshBuilds, vertices, entityLeadX } = el.dataset;
    return { camera, terrainColumnBuilds, terrainMeshBuilds, vertices, entityLeadX };
  });
  const headYaw = () => canvas.getAttribute('data-entity-head-yaw');
  const uploads = () => page.evaluate(() => meshUploadFacts());
  // Two exact pig proxies, seven cuboids per pig, 36 vertices per cuboid,
  // 9 packed floats per vertex, and 4 bytes per float.
  const suffixBytes = 2 * 7 * 36 * 9 * 4;
  const prefixBytes = Number(baselineView.vertices) * 9 * 4 - suffixBytes;
  assert.ok(prefixBytes > suffixBytes, 'fixture needs a substantial unchanged terrain prefix');

  async function barrier(...packets) {
    const mark = sent.length;
    const next = peer.keepAliveReplies + 1;
    for (const packet of packets) peer.sendPlay(packet);
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === next, 'head metadata must leave signed heartbeat responsive');
    assert.deepEqual(sent.slice(mark).map(packet => packet[0]), [0x1c], 'head update generates no outgoing gameplay packets');
  }

  assert.equal(await headYaw() ?? '', '');
  await barrier(head(99, 0x40)); // Never-spawned actor is ignored.
  assert.equal(await headYaw() ?? '', '');
  assert.deepEqual(compare(baseline, await image(), bodyEnd), { targetHead: 0, targetBody: 0, otherHalf: 0 });

  const firstTurnUploads = (await uploads()).length;
  await barrier(head(target, 0x40)); // Packed angle 0x40 = +90 degrees.
  await until(async () => Number(await headYaw()) === 90, 'submitted +90 degree head diagnostic missing');
  let diff;
  const clockwise = await until(async () => {
    const current = await image();
    diff = compare(baseline, current, bodyEnd);
    return diff.targetHead > 120 && current;
  }, 'the turned pig head must actually change canvas pixels');
  assert.equal(diff.targetBody, 0, 'the turned head may not change the visible rear torso');
  assert.equal(diff.otherHalf, 0, 'the untouched pig and terrain half must remain pixel-identical');
  assert.deepEqual((await uploads()).slice(firstTurnUploads), [
    { kind: 'suffix', offset: prefixBytes, bytes: suffixBytes },
  ], 'turning a head uploads only the exact dynamic suffix');

  const reverseTurnUploads = (await uploads()).length;
  await barrier(head(target, 0xc0)); // Packed signed -90 is normalized to 270.
  await until(async () => Number(await headYaw()) === 270, 'normalized 270 degree head diagnostic missing');
  let reverseDiff;
  await until(async () => {
    reverseDiff = compare(clockwise, await image(), bodyEnd);
    return reverseDiff.targetHead > 120;
  }, 'reverse swivel must actually change the head pixels again');
  assert.equal(reverseDiff.targetBody, 0);
  assert.equal(reverseDiff.otherHalf, 0);
  assert.deepEqual((await uploads()).slice(reverseTurnUploads), [
    { kind: 'suffix', offset: prefixBytes, bytes: suffixBytes },
  ], 'reverse head turn likewise must not replace the terrain buffer');

  await barrier(remove(target), spawn(target, targetX, 0x66));
  await until(async () => (await headYaw() ?? '') === '' && (await canvas.getAttribute('data-entities')) === '2',
    'new UUID on the reused ID must drop old head yaw');
  await until(async () => {
    const fresh = compare(baseline, await image(), bodyEnd);
    return fresh.targetHead === 0 && fresh.targetBody === 0 && fresh.otherHalf === 0;
  }, 'new lifetime must return exactly to the ordinary head pose, not keep the old turn');
  assert.deepEqual(await canvas.evaluate(el => {
    const { camera, terrainColumnBuilds, terrainMeshBuilds, vertices, entityLeadX } = el.dataset;
    return { camera, terrainColumnBuilds, terrainMeshBuilds, vertices, entityLeadX };
  }), baselineView);

  // An actual authoritative terrain block change must invalidate the prefix.
  const terrainStart = (await uploads()).length;
  const block = Buffer.alloc(9);
  block[0] = 0x08;
  block.writeBigUInt64BE((8n << 38n) | (7n << 12n) | 2n, 1);
  await barrier(Buffer.concat([block, Buffer.from([0xd5, 0x36])])); // Netherrack 6997.
  await until(async () => Number(await canvas.getAttribute('data-terrain-column-builds')) >
    Number(baselineView.terrainColumnBuilds), 'a changed terrain column must be rebuilt');
  assert.ok((await uploads()).slice(terrainStart).some(upload =>
    upload.kind === 'full' && upload.bytes >= prefixBytes), 'changed terrain must use the full buffer path');

  // With the last visible overlay removed in one atomic update, the old
  // suffix is still allocated but must not be drawn or uploaded again.
  const emptyStart = (await uploads()).length;
  const occupiedVertices = Number(await canvas.getAttribute('data-vertices'));
  const currentPrefixBytes = occupiedVertices * 9 * 4 - suffixBytes;
  await barrier(Buffer.from([0]), remove(target), remove(other), Buffer.from([0]));
  await until(async () => {
    if (Number(await canvas.getAttribute('data-entities')) !== 0) return false;
    const colors = pinkMasks(await image());
    return !colors.left.length && !colors.right.length;
  }, 'no old actor pixels after both proxies were removed');
  assert.equal(Number(await canvas.getAttribute('data-vertices')), occupiedVertices - 2 * 7 * 36);
  assert.deepEqual((await uploads()).slice(emptyStart), [], 'removing the whole suffix only changes the draw count');

  // Restore one proxy, which still fits the original allocation. Its half
  // must become visible without resurrecting the removed control actor.
  const regrowStart = (await uploads()).length;
  await barrier(spawn(target, targetX, 0x77));
  await until(async () => {
    if (Number(await canvas.getAttribute('data-entities')) !== 1) return false;
    const colors = pinkMasks(await image());
    return colors.left.length > 200 && !colors.right.length;
  }, 'regrown suffix displays only the current actor');
  assert.equal(Number(await canvas.getAttribute('data-vertices')), occupiedVertices - 7 * 36);
  assert.deepEqual((await uploads()).slice(regrowStart), [
    { kind: 'suffix', offset: currentPrefixBytes, bytes: suffixBytes / 2 },
  ], 'regrowing within the retained buffer must upload just one current proxy');

  await canvas.focus();
  await page.keyboard.down('w');
  try { await until(() => peer.movement.length, 'game movement still uses the normal active canvas'); }
  finally { await page.keyboard.up('w'); }
  socket.close(1000, 'head fixture complete');
  assert.equal(await bounded(closed, 'loopback failed to close'), 1000);
  assert.deepEqual(await bounded(page.evaluate(() => globalThis.headYawDone), 'head probe failed to settle'),
    { ok: 'Synthetic direct EaglerX interactive session completed' });
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(errors, []);
  console.log('Chromium/WebGL2 Direct: independent head turns and byte-identical new lifetime; uploads checked at the actual GL API.', {
    clockwise: diff, reverse: reverseDiff, skippedStaticBytesPerTurn: prefixBytes, dynamicBytesPerTurn: suffixBytes,
  });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
