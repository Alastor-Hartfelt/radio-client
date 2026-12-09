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
import { createMenuSwapPeer } from './menu-swap-peer.mjs';
import { blockPlacementPath, createBlockPlacementPeer } from './block-placement-peer.mjs';
import { craftPreviewPath, createCraftPreviewPeer } from './craft-preview-peer.mjs';
import { entityMotionPath, createEntityMotionPeer } from './entity-motion-peer.mjs';
import { createJumpTerrainPeer } from './jump-terrain-peer.mjs';
import { fixturePlaceholderChunk, placeholderBlock, placeholderNeighbor, replacePlaceholderWithAir } from './placeholder-terrain-peer.mjs';

const webgpu = process.argv.includes('--webgpu');

const jsPath = '/pkg/radio_rust_web.js';
const wasmPath = '/pkg/radio_rust_web_bg.wasm';
const server = http.createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
  if (url !== jsPath && url !== wasmPath && url !== '/webgpu.js') return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url !== wasmPath ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
const sessions = new Map();
const routes = new Set(['/first', '/reconnect', '/early-close', '/slabs', '/inventory', '/gpu-fallback', '/gpu-handoff', '/jump', '/jump-ceiling', '/placeholder', blockPlacementPath, craftPreviewPath, '/craft-rejected', entityMotionPath]);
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
  if (url === '/placeholder') options.column = fixturePlaceholderChunk;
  const peer = url === entityMotionPath ? createEntityMotionPeer(options) :
    url === craftPreviewPath || url === '/craft-rejected' ? createCraftPreviewPeer(options) :
    url === blockPlacementPath ? createBlockPlacementPeer(options) :
    url === '/inventory' ? createMenuSwapPeer(options) :
    (url === '/jump' || url === '/jump-ceiling') ? createJumpTerrainPeer({ ...options, ceiling: url === '/jump-ceiling' }) :
    createDirectInteractivePeer(options);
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
  await page.evaluate(async ({ url, username, jsPath, backendMode, route }) => {
    const mod = await import(jsPath);
    await mod.default();
    let start = () => mod.probe_eagler_local_interactive(url, username);
    if (route === '/entity-motion') {
      start = () => mod.probe_eagler_local_entities(url, username);
    } else if (route === '/craft-preview' || route === '/craft-rejected') {
      start = () => mod.probe_eagler_local_craft(url, username);
    } else if (route === '/block-placement') {
      start = () => mod.probe_eagler_local_placement(url, username);
    } else if (route === '/inventory') {
      start = () => mod.probe_eagler_local_inventory(url, username);
    } else if (route === '/jump' || route === '/jump-ceiling') {
      start = () => mod.probe_eagler_local_jump(url, username);
    } else if (route === '/placeholder') {
      start = () => mod.probe_eagler_local_placeholder_terrain(url, username);
    } else if (route === '/gpu-handoff') {
      // This injected callback checks the Rust/Wasm adapter, not GPU pixels.
      const calls = { upload: [], draw: 0 };
      globalThis.gpuFixtureCalls = calls;
      start = () => mod.probe_eagler_local_interactive_webgpu(url, username,
        (uniforms, width, height) => {
          if (!(uniforms instanceof Float32Array) || uniforms.length !== 20 ||
              !uniforms.every(Number.isFinite) || width < 1 || height < 1) throw new Error('invalid GPU draw input');
          calls.draw++;
        },
        vertices => {
          if (!(vertices instanceof Float32Array) || vertices.length % 27 !== 0 ||
              !vertices.every(Number.isFinite)) throw new Error('invalid GPU mesh upload');
          calls.upload.push(vertices.length / 9);
        });
    } else if (backendMode !== 'webgl2') {
      const canvas = document.querySelector('#game');
      const status = document.querySelector('#status');
      if (backendMode === 'gpu-fallback') Object.defineProperty(navigator, 'gpu', { value: undefined });
      try {
        const { makeWebGpuRenderer } = await import('/webgpu.js');
        const backend = await makeWebGpuRenderer(canvas, () => new Float32Array(), reason => {
          status.dataset.deviceError = reason;
        });
        start = () => mod.probe_eagler_local_interactive_webgpu(url, username, backend.draw, backend.replaceMesh);
        globalThis.fixtureGpu = backend;
      } catch (error) {
        if (backendMode === 'webgpu') throw error;
        status.dataset.fallback = String(error);
        canvas.replaceWith(canvas.cloneNode(true));
      }
    }
    globalThis.directResult = Promise.resolve(start()).then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { url: origin.replace(/^http:/, 'ws:') + route, username: directInteractiveUsername, jsPath,
    route, backendMode: route === '/gpu-fallback' ? 'gpu-fallback' :
      (webgpu && route !== '/early-close' ? 'webgpu' : 'webgl2') });
  return page;
}
async function result(page) {
  return await page.evaluate(() => globalThis.directResult);
}

try {
  browser = await chromium.launch({
    args: ['--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
      ...(webgpu ? ['--use-angle=vulkan', '--enable-features=Vulkan', '--disable-vulkan-surface',
        '--enable-unsafe-webgpu', '--use-webgpu-adapter=swiftshader'] : ['--use-angle=swiftshader'])],
  });
  const early = await open('/early-close');
  assert.match((await result(early)).error ?? '', /closed before clean interactive completion/);
  await early.close();

  const page = await open('/first');
  const canvas = page.locator('#game');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const { peer, socket } = sessions.get('/first');
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), webgpu ? 'webgpu' : 'webgl2');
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

  await open('/inventory', page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const inv = sessions.get('/inventory');
  await eventually(() => inv.peer.keepAliveReplies === 1 && inv.peer.chunkAcks === 1);
  const swap = page.locator('#fixture-inventory-swap');
  const hotbar = page.locator('#fixture-hotbar');
  async function swapState(state) {
    await page.waitForFunction(state => document.querySelector('#fixture-inventory-swap')?.dataset.state === state,
      state, { timeout: 4000 });
  }
  async function held(label) {
    await page.waitForFunction(label => document.querySelector('#fixture-hotbar')?.textContent.includes(label),
      label, { timeout: 4000 });
  }
  await swapState('waiting');
  assert.ok(await swap.isDisabled());
  await swap.dispatchEvent('click');
  assert.equal(inv.peer.swapClicks, 0);
  inv.peer.offerSnapshot();
  await swapState('ready');
  await held('[1: item 9 ×3]');
  await swap.dispatchEvent('click');
  assert.equal(inv.peer.swapClicks, 0);
  await swap.click();
  await eventually(() => inv.peer.swapClicks === 1);
  await swapState('pending');
  inv.peer.repeatSnapshot();
  inv.peer.sendPartialRevision();
  inv.peer.keepAlive();
  await eventually(() => inv.peer.keepAliveReplies >= 2);
  assert.ok(await swap.isDisabled());
  assert.equal(await swap.getAttribute('data-state'), 'pending');
  assert.match(await hotbar.textContent(), /item 9 ×3/);
  await swap.dispatchEvent('click');
  assert.equal(inv.peer.swapClicks, 1);
  inv.peer.applyFullSwap();
  await swapState('ready');
  await held('[1: item 1 ×2]');
  inv.peer.openForeignScreen();
  await swapState('unavailable');
  assert.ok(await swap.isDisabled());
  await swap.dispatchEvent('click');
  assert.equal(inv.peer.swapClicks, 1);
  await canvas.focus();
  await page.keyboard.down('w');
  try { await eventually(() => inv.peer.movement.length > 0); }
  finally { await page.keyboard.up('w'); }
  inv.socket.close(1000, 'inventory fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => inv.peer.closed?.code === 1000);

  await open('/gpu-fallback', page);
  await page.waitForFunction(() => document.querySelector('#status').dataset.renderer === 'webgl2',
    null, { timeout: 4000 });
  assert.match(await page.locator('#status').getAttribute('data-fallback'), /WebGPU is unavailable/);
  const fallback = sessions.get('/gpu-fallback');
  await canvas.focus();
  await page.keyboard.down('w');
  try { await eventually(() => fallback.peer.movement.length > 0 && fallback.peer.keepAliveReplies === 1 && fallback.peer.chunkAcks === 1); }
  finally { await page.keyboard.up('w'); }
  fallback.socket.close(1000, 'fallback fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => fallback.peer.closed?.code === 1000);

  await open('/gpu-handoff', page);
  await page.waitForFunction(() => document.querySelector('#status').dataset.renderer === 'webgpu' &&
    globalThis.gpuFixtureCalls?.draw > 0, null, { timeout: 4000 });
  const handoff = sessions.get('/gpu-handoff');
  await eventually(() => handoff.peer.keepAliveReplies === 1 && handoff.peer.chunkAcks === 1);
  handoff.peer.forget();
  await page.waitForFunction(() => gpuFixtureCalls.upload.at(-1) === 0, null, { timeout: 4000 });
  handoff.peer.resend();
  await page.waitForFunction(() => gpuFixtureCalls.upload.includes(0) &&
    gpuFixtureCalls.upload.at(-1) > 0, null, { timeout: 4000 });
  await canvas.focus();
  await page.keyboard.down('w');
  try { await eventually(() => handoff.peer.movement.length > 0 && handoff.peer.chunkAcks === 2); }
  finally { await page.keyboard.up('w'); }
  handoff.socket.close(1000, 'gpu handoff complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => handoff.peer.closed?.code === 1000);

  for (const route of ['/jump', '/jump-ceiling']) {
    await open(route, page);
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
      null, { timeout: 4000 });
    const jumping = sessions.get(route);
    await eventually(() => jumping.peer.chunkAcks === 1 && jumping.peer.keepAliveReplies === 1);
    await canvas.focus();
    await page.waitForFunction(() => document.querySelector('#game').dataset.grounded === 'true',
      null, { timeout: 4000 });
    jumping.peer.beginJump();
    await page.keyboard.down('Space');
    try {
      await eventually(() => jumping.peer.jumpState === 'landed');
      const order = jumping.peer.jumpOrder;
      // The short ceiling jump can report its first sampled descent in the
      // same packet that lands; still require a distinct earlier airborne rise.
      assert.ok(order && Number.isInteger(order.riseAt) && Number.isInteger(order.descentAt) && Number.isInteger(order.landingAt) &&
        order.riseAt < order.descentAt &&
        (route === '/jump-ceiling' ? order.descentAt <= order.landingAt : order.descentAt < order.landingAt),
      JSON.stringify({ route, order }));
      if (route === '/jump-ceiling') {
        assert.ok(jumping.peer.peakY <= 1.25, 'head contact must cap jump height');
      } else {
        assert.ok(jumping.peer.peakY > 1.5, 'open jump must clear a half block');
        // One heartbeat after ground contact keeps the held key active across
        // subsequent frames; the peer rejects an unsolicited second rise.
        jumping.peer.keepAlive();
        await eventually(() => jumping.peer.keepAliveReplies === 2);
      }
      assert.equal(await canvas.getAttribute('data-grounded'), 'true');
    } finally {
      await page.keyboard.up('Space');
    }
    jumping.socket.close(1000, 'jump fixture complete');
    assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
    await eventually(() => jumping.peer.closed?.code === 1000);
  }

  await open('/placeholder', page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const unknown = sessions.get('/placeholder');
  await eventually(() => unknown.peer.chunkAcks === 1 && unknown.peer.keepAliveReplies === 1);
  function placeholderPixels(buffer) {
    const { data } = PNG.sync.read(buffer);
    let count = 0;
    for (let p = 0; p < data.length; p += 4) {
      if (data[p] > data[p + 1] + 35 && data[p + 2] > data[p + 1] + 25) count++;
    }
    return count;
  }
  assert.ok(placeholderPixels(await canvas.screenshot()) > 100, 'unknown terrain has explicit placeholder pixels');
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await page.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
      null, { timeout: 4000 });
    await eventually(() => unknown.peer.movement.some(({ collided }) => collided));
  } finally {
    await page.keyboard.up('w');
  }
  const unknownRevision = Number(await canvas.getAttribute('data-terrain-revision'));
  for (const position of [placeholderBlock, placeholderNeighbor]) {
    unknown.peer.sendPlay(replacePlaceholderWithAir(position));
  }
  await page.waitForFunction(revision => Number(document.querySelector('#game').dataset.terrainRevision) >= revision + 2,
    unknownRevision, { timeout: 4000 });
  assert.equal(placeholderPixels(await canvas.screenshot()), 0, 'authoritative air removes the opaque placeholder');
  unknown.socket.close(1000, 'placeholder fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => unknown.peer.closed?.code === 1000);

  await open(blockPlacementPath, page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const placing = sessions.get(blockPlacementPath);
  await eventually(() => placing.peer.chunkAcks === 1 && placing.peer.keepAliveReplies === 1);
  async function lookAtPlacement(cell) {
    await page.waitForFunction(cell => document.querySelector('#game').dataset.placementOutline === cell,
      cell, { timeout: 4000 });
  }
  const rightClick = () => canvas.click({ button: 'right', position: { x: 240, y: 160 } });
  await rightClick(); // No held stack: must never send Place.
  placing.peer.keepAlive();
  await eventually(() => placing.peer.keepAliveReplies === 2);
  assert.equal(placing.peer.placements.length, 0);
  placing.peer.offerHeldItem();
  await lookAtPlacement('8,2,8');
  const outline = PNG.sync.read(await canvas.screenshot());
  let cyan = 0;
  for (let i = 0; i < outline.data.length; i += 4) {
    const [r, g, b] = outline.data.subarray(i, i + 3);
    if (r < 65 && g > r + 35 && b > r + 35 && b >= g - 10) cyan++;
  }
  assert.ok(cyan > 100, 'the prospective cell has an actual cyan outline');
  const baseRev = Number(await canvas.getAttribute('data-terrain-revision'));
  await rightClick();
  await eventually(() => placing.peer.pendingPlacement === 1 && placing.peer.swings === 1);
  assert.equal(Number(await canvas.getAttribute('data-terrain-revision')), baseRev);
  assert.match(await hotbar.textContent(), /\[1: item 1 ×2\]/);
  placing.peer.acceptPlacement();
  await page.waitForFunction(rev => Number(document.querySelector('#game').dataset.terrainRevision) > rev,
    baseRev, { timeout: 4000 });
  await lookAtPlacement('8,2,9');
  await held('[1: item 1 ×1]');
  const confirmedRev = Number(await canvas.getAttribute('data-terrain-revision'));
  await rightClick();
  await eventually(() => placing.peer.pendingPlacement === 2 && placing.peer.swings === 2);
  placing.peer.rejectPlacement();
  placing.peer.keepAlive();
  await eventually(() => placing.peer.keepAliveReplies === 3);
  assert.equal(Number(await canvas.getAttribute('data-terrain-revision')), confirmedRev);
  assert.match(await hotbar.textContent(), /\[1: item 1 ×1\]/);
  await canvas.focus();
  await page.keyboard.down('w');
  try { await eventually(() => placing.peer.movement.length > 0); }
  finally { await page.keyboard.up('w'); }
  placing.socket.close(1000, 'placement fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => placing.peer.closed?.code === 1000);

  for (const route of [craftPreviewPath, '/craft-rejected']) {
    await open(route, page);
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
      null, { timeout: 4000 });
    const craft = sessions.get(route);
    await eventually(() => craft.peer.chunkAcks === 1 && craft.peer.keepAliveReplies === 1);
    const fill = page.locator('#fixture-craft-request');
    const output = page.locator('#fixture-craft-result');
    async function craftState(state) {
      await page.waitForFunction(state => document.querySelector('#fixture-craft')?.dataset.state === state,
        state, { timeout: 4000 });
    }
    await craftState('waiting');
    assert.ok(await fill.isDisabled());
    craft.peer.offerCraftingTable();
    await craftState('ready');
    await fill.dispatchEvent('click');
    assert.equal(craft.peer.requests, 0);
    await fill.click();
    await eventually(() => craft.peer.requests === 1 && craft.peer.pendingPreview);
    await craftState('pending');
    assert.ok(await fill.isDisabled() && await output.isHidden());
    assert.equal(craft.peer.authority.revision, 1);
    assert.deepEqual(craft.peer.lastRequest, Buffer.from([0x27, 2, 7, 0]));
    await fill.dispatchEvent('click');
    assert.equal(craft.peer.requests, 1);
    if (route === craftPreviewPath) {
      craft.peer.applyFullCraftPreview();
      await craftState('confirmed');
      assert.match(await output.textContent(), /item #63 × 4/);
    } else {
      craft.peer.rejectPreview();
      await craftState('unavailable');
      assert.ok(await output.isHidden());
    }
    assert.ok(await fill.isDisabled());
    craft.peer.closeCraftingTable();
    await craftState('closed');
    assert.ok(await output.isHidden());
    await canvas.focus();
    await page.keyboard.down('w');
    try { await eventually(() => craft.peer.movement.length > 0); }
    finally { await page.keyboard.up('w'); }
    craft.socket.close(1000, 'crafting fixture complete');
    assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
    await eventually(() => craft.peer.closed?.code === 1000);
  }

  await open(entityMotionPath, page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const animals = sessions.get(entityMotionPath);
  await eventually(() => animals.peer.chunkAcks === 1 && animals.peer.keepAliveReplies === 1);
  const terrainBuilds = Number(await canvas.getAttribute('data-terrain-mesh-builds'));
  assert.equal(terrainBuilds, 1, 'initial upload caches its base terrain without another rebuild');
  const xView = value => page.waitForFunction(x => {
    const el = document.querySelector('#game');
    return el.dataset.entityRenderX && Math.abs(Number(el.dataset.entityRenderX) - x) < 0.00001;
  }, value, { timeout: 4000 });
  animals.peer.spawnEntity();
  await xView(8.5);
  await page.evaluate(() => {
    globalThis.fixtureEntityTrace = [];
    const canvas = document.querySelector('#game');
    const observer = new MutationObserver(() => {
      if (canvas.dataset.entityRenderX) globalThis.fixtureEntityTrace.push(Number(canvas.dataset.entityRenderX));
    });
    observer.observe(canvas, { attributes: true, attributeFilter: ['data-entity-render-x'] });
  });
  animals.peer.moveEntity();
  await xView(9);
  const positions = await page.evaluate(() => globalThis.fixtureEntityTrace);
  assert.ok(positions.some(x => x > 8.51 && x < 8.99),
    'Chromium must publish a genuine intermediate visual position: ' + JSON.stringify(positions));
  assert.ok(positions.every(x => x >= 8.5 && x <= 9), 'no extrapolation past the authoritative endpoint');
  assert.equal(await canvas.getAttribute('data-entity-lead-x'), '9.000', 'gameplay uses authoritative position');
  assert.equal(Number(await canvas.getAttribute('data-terrain-mesh-builds')), terrainBuilds);
  await page.evaluate(() => { globalThis.fixtureEntityTrace.length = 0; });
  animals.peer.teleportEntity();
  await xView(5.5);
  assert.deepEqual(await page.evaluate(() => [...new Set(globalThis.fixtureEntityTrace)]), [5.5]);
  assert.equal(Number(await canvas.getAttribute('data-terrain-mesh-builds')), terrainBuilds);
  animals.peer.mutateTerrain();
  await page.waitForFunction(n => Number(document.querySelector('#game').dataset.terrainMeshBuilds) === n + 1,
    terrainBuilds, { timeout: 4000 });
  animals.peer.removeEntity();
  await page.waitForFunction(() => {
    const data = document.querySelector('#game').dataset;
    return data.entities === '0' && data.entityRenderX === '';
  }, null, { timeout: 4000 });
  assert.equal(Number(await canvas.getAttribute('data-terrain-mesh-builds')), terrainBuilds + 1);
  await canvas.focus();
  await page.keyboard.down('w');
  try { await eventually(() => animals.peer.movement.length > 0); }
  finally { await page.keyboard.up('w'); }
  animals.socket.close(1000, 'entity fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => animals.peer.closed?.code === 1000);
  assert.deepEqual(errors, []);
  console.log('Chromium/WASM ' + (webgpu ? 'WebGPU' : 'WebGL2') + ': sustained direct EaglerX, dynamic terrain, inventory, jump/ceiling, authoritative placement and recipe fill, cached terrain and entity motion, placeholder terrain and fallback; WebGPU callback handoff checked separately.');
} finally {
  await browser?.close();
  for (const client of wsServer.clients) client.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
