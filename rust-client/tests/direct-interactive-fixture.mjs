import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';
import { fixtureSlabChunk, slabFixture } from './slab-terrain-peer.mjs';

const jsPath = '/pkg/radio_rust_web.js';
const wasmPath = '/pkg/radio_rust_web_bg.wasm';
const server = http.createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
  if (url !== jsPath && url !== wasmPath) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === jsPath ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
const sessions = new Map();
const routes = new Set(['/first', '/reconnect', '/early-close', '/slabs']);
server.on('upgrade', (req, socket, head) => {
  if (!routes.has(req.url) || req.headers.origin !== 'http://127.0.0.1:' + server.address().port) {
    socket.destroy();
    return;
  }
  wsServer.handleUpgrade(req, socket, head, client => wsServer.emit('connection', client, req));
});
wsServer.on('connection', (socket, { url }) => {
  socket.on('error', error => errors.push(error));
  if (url === '/early-close') {
    socket.close(1000, 'before world');
    return;
  }
  const slabHits = [];
  const options = { send: bytes => socket.send(bytes) };
  if (url === '/slabs') {
    options.column = fixtureSlabChunk;
    options.validateMovement = ({ x, y, z }) =>
      slabFixture.lanes.some(({ approach }) => Math.abs(x - approach.position[0]) < 0.01) &&
      Math.abs(y - 1) < 0.001 && z >= 8.29 && z < 12.01;
    options.onPlayMessage = message => {
      if (message[0] === 0x3f) {
        assert.deepEqual(message, Buffer.from([0x3f, 0]), 'raw main hand swing');
        return true;
      }
      if (message[0] !== 0x42) return false;
      assert.equal(message.length, 26, 'one raw Use Item On packet');
      assert.equal(message[1], 0, 'main hand');
      const position = message.readBigUInt64BE(2);
      const cell = [
        Number(BigInt.asIntN(26, position >> 38n)),
        Number(BigInt.asIntN(12, position)),
        Number(BigInt.asIntN(26, position >> 12n)),
      ];
      assert.equal(message[10], 3, 'the south-facing side was hit');
      const height = message.readFloatBE(15);
      assert.ok(height > 0.5 && height < 1.0, 'ray passed through the upper half of the cell');
      const sequence = slabHits.length + 1;
      assert.equal(message[25], sequence, 'one consecutive bounded block action');
      slabHits.push(cell);
      socket.send(Buffer.from([0x04, sequence]));
      return true;
    };
  }
  const peer = createDirectInteractivePeer(options);
  const session = { peer, socket, slabHits };
  sessions.set(url, session);
  socket.on('message', (bytes, binary) => {
    try {
      peer.receive(bytes, binary);
    } catch (error) {
      errors.push(error);
      socket.close(1002, 'invalid fixture packet');
    }
  });
  socket.once('close', (code, reason) => {
    try {
      peer.observeClose(code, reason);
    } catch (error) {
      errors.push(error);
    }
  });
});

async function eventually(predicate) {
  const deadline = Date.now() + 4000;
  while (!predicate()) {
    assert.deepEqual(errors, []);
    if (Date.now() >= deadline) assert.fail('Direct peer did not observe expected Play packets');
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser;
async function open(route, page = null) {
  page ??= await browser.newPage();
  page.on('pageerror', error => errors.push(error));
  await page.goto(origin);
  await page.evaluate(async ({ url, username, jsPath }) => {
    const mod = await import(jsPath);
    await mod.default();
    globalThis.directResult = Promise.resolve(mod.probe_eagler_local_interactive(url, username))
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { url: origin.replace(/^http:/, 'ws:') + route, username: directInteractiveUsername, jsPath });
  return page;
}
async function result(page) {
  return await page.evaluate(() => globalThis.directResult);
}

try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const early = await open('/early-close');
  assert.match((await result(early)).error ?? '', /closed before clean interactive completion/);
  await early.close();

  const page = await open('/first');
  const canvas = page.locator('#game');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const { peer, socket } = sessions.get('/first');
  assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
  await eventually(() => peer.chunkAcks === 1 && peer.keepAliveReplies === 1);
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await page.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
      null, { timeout: 4000 });
    await eventually(() => peer.movement.some(m => m.collided && m.onGround));
  } finally {
    await page.keyboard.up('w');
  }
  const movements = peer.movement;
  assert.ok(movements.length > 1 && movements.at(-1).z < movements[0].z - 0.2,
    'the direct peer saw actual movement, not just a spawn acknowledgment');

  const before = Number(await canvas.getAttribute('data-terrain-revision'));
  peer.forget();
  await page.waitForFunction(rev => {
    const { dataset } = document.querySelector('#game');
    return Number(dataset.terrainRevision) > rev && Number(dataset.vertices) === 0;
  }, before, { timeout: 4000 });
  peer.resend();
  await page.waitForFunction(rev => {
    const { dataset } = document.querySelector('#game');
    return Number(dataset.terrainRevision) >= rev + 2 && Number(dataset.vertices) > 0;
  }, before, { timeout: 4000 });
  peer.keepAlive();
  await eventually(() => peer.chunkAcks === 2 && peer.keepAliveReplies === 2);
  socket.close(1000, 'fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => peer.closed?.code === 1000);

  // Reload in the same page and establish a fresh WebSocket/Play session.
  await open('/reconnect', page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const reconnect = sessions.get('/reconnect');
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await eventually(() => reconnect.peer.chunkAcks === 1 && reconnect.peer.keepAliveReplies === 1 &&
      reconnect.peer.movement.length > 0);
  } finally {
    await page.keyboard.up('w');
  }
  reconnect.socket.close(1000, 'reconnect complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => reconnect.peer.closed?.code === 1000);
  assert.deepEqual(reconnect.peer.trace, expectedDirectInteractiveTrace());

  await open('/slabs', page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const slabs = sessions.get('/slabs');
  await eventually(() => slabs.peer.chunkAcks === 1 && slabs.peer.keepAliveReplies === 1);
  const meshSize = Number(await canvas.getAttribute('data-vertices'));
  assert.ok(meshSize > 0);
  for (const [index, lane] of slabFixture.lanes.entries()) {
    // Looking down from within interaction reach keeps the ray in the upper half for this lane.
    // It passes through the bottom slab's gap but hits top and double slabs.
    const pose = { ...lane.approach, position: [lane.approach.position[0], 1, 11.4], pitch: 12 };
    slabs.peer.sendTeleport(pose);
    await eventually(() => slabs.peer.teleportAcks === index + 1);
    await page.waitForFunction(x => document.querySelector('#game').dataset.camera?.startsWith(x),
      pose.position[0].toFixed(3) + ',', { timeout: 4000 });
    await canvas.click({ button: 'right', position: { x: 240, y: 160 } });
    await eventually(() => slabs.slabHits.length === index + 1);
    assert.deepEqual(slabs.slabHits[index], index === 0 ? lane.neighbor : lane.specimen);
  }

  const beforeResize = PNG.sync.read(await canvas.screenshot());
  const slabRevision = Number(await canvas.getAttribute('data-terrain-revision'));
  // Replace the right-hand pair with bottom stone slabs, without moving the camera.
  for (const x of [11, 12]) {
    const update = Buffer.alloc(11);
    update[0] = 0x08;
    update.writeBigUInt64BE((BigInt(x) << 38n) | (7n << 12n) | 1n, 1);
    update[9] = (13399 & 127) | 128;
    update[10] = 13399 >>> 7;
    slabs.peer.sendPlay(update);
  }
  await page.waitForFunction(revision => Number(document.querySelector('#game').dataset.terrainRevision) >= revision + 2,
    slabRevision, { timeout: 4000 });
  const afterResize = PNG.sync.read(await canvas.screenshot());
  const changedPixels = afterResize.data.filter((value, i) =>
    i % 4 === 0 && (Math.abs(value - beforeResize.data[i]) > 8 ||
                    Math.abs(afterResize.data[i+1] - beforeResize.data[i+1]) > 8 ||
                    Math.abs(afterResize.data[i+2] - beforeResize.data[i+2]) > 8)).length;
  assert.ok(changedPixels > 100, 'authoritative partial height changed actual Chromium terrain pixels');
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await page.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
      null, { timeout: 4000 });
    await eventually(() => slabs.peer.movement.some(({ collided, onGround }) => collided && onGround));
  } finally {
    await page.keyboard.up('w');
  }
  slabs.socket.close(1000, 'slab fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => slabs.peer.closed?.code === 1000);
  assert.deepEqual(errors, []);
  console.log('Chromium/WASM sustained direct EaglerX loopback movement, collision, unload/reload, keepalive, fresh rejoin, and slab-specific browser hits.');
} finally {
  await browser?.close();
  for (const client of wsServer.clients) client.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
