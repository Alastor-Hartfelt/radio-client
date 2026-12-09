// Packaged Chromium + a fixed loopback EaglerX v5 / Java 26.2 fixture.
// This tests receipt and unchanged asset-free proxies, not equipment cosmetics.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createEntityMotionPeer, entityMotionUsername } from './entity-motion-peer.mjs';
import { expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const path = '/entity-observation';
const badEquipmentPath = '/entity-observation-bad-equipment';
const badMetadataPath = '/entity-observation-bad-metadata';
const unsupportedComponentPath = '/entity-observation-unsupported-component';
const routes = [path, badEquipmentPath, badMetadataPath, unsupportedComponentPath];
// Entity 42, main-hand iron sword: damage 7, unbreakable, inert name X,
// one inert lore line Y; the helmet after it has an empty patch.
const equipment = Buffer.from('662a8001bf07040003070406080001580b01080001590501e2070000', 'hex');
// Custom-data component ID 0 is known but its shape is not supported here.
const unsupportedComponent = Buffer.from('662a0001bf070100000a00', 'hex');
const badSlot = Buffer.from('662a0800', 'hex'); // Invalid packed slot ordinal 8.
const badSerializer = Buffer.from('632a097fff', 'hex'); // Unknown serializer 127 for a living field.
const metadata = Buffer.from('632a000020090341200000ff', 'hex'); // Base flags + living health.
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const site = createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:640px;height:416px"></canvas>',
  );
  if (!mime.has(url)) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': mime.get(url) }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});

const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
site.on('upgrade', (request, socket, head) => {
  if (!routes.includes(request.url) || sessions.has(request.url) ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(request, socket, head, client => relay.emit('connection', client, request.url));
});
relay.on('connection', (socket, route) => {
  const peer = createEntityMotionPeer({ send: data => socket.send(data) });
  const inbound = []; // Raw, independently checked serverbound fixtures.
  const closed = new Promise(resolve => socket.on('close', resolve));
  sessions.set(route, { peer, socket, inbound, closed });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (data, binary) => {
    try {
      assert.ok(inbound.length < 80, 'unexpected serverbound traffic');
      inbound.push(Buffer.from(data));
      peer.receive(data, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected client fixture packet');
    }
  });
});

async function until(check, label) {
  const deadline = performance.now() + 4500;
  while (!check()) {
    assert.deepEqual(errors, []);
    if (performance.now() >= deadline) assert.fail(label);
    await delay(15);
  }
}

async function within(promise, label) {
  const timeout = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, undefined, { signal: timeout.signal }).then(() => assert.fail(label))]);
  } finally {
    timeout.abort();
  }
}

function measure(image) {
  let grass = 0, stone = 0, pig = 0;
  for (let i = 0; i < image.data.length; i += 4) {
    const [r, g, b] = image.data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 10) ++grass;
    if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(g - b) < 15) ++stone;
    if (r > g + 26 && b > g + 20) ++pig;
  }
  return { grass, stone, pig };
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  for (const route of routes) {
    const page = await browser.newPage({ viewport: { width: 675, height: 480 } });
    const received = [];
    let connections = 0;
    const endpoint = origin.replace(/^http:/, 'ws:') + route;
    page.on('pageerror', error => errors.push(error.message));
    page.on('websocket', socket => {
      ++connections;
      if (socket.url() !== endpoint) errors.push('unexpected non-fixture WebSocket');
      socket.on('framereceived', ({ payload }) => received.push(payload));
    });
    await page.route('**/*', request => {
      const url = request.request().url();
      if (new URL(url).origin === origin || url === endpoint) return request.continue();
      errors.push('unexpected non-fixture request');
      return request.abort();
    });
    await page.goto(origin);
    await page.evaluate(async ({ endpoint, username }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      globalThis.entityObservation = wasm.probe_eagler_local_interactive(endpoint, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint, username: entityMotionUsername });
    const canvas = page.locator('#game');
    const getResult = () => within(page.evaluate(() => globalThis.entityObservation), 'Play probe did not settle');
    await until(() => sessions.get(route)?.peer.keepAliveReplies === 1, 'bootstrap terrain and heartbeat missing');
    const { peer, socket, inbound, closed } = sessions.get(route);
    assert.equal(peer.chunkAcks, 1);
    assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
    assert.equal(connections, 1);
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
      null, { timeout: 4000 });
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    peer.spawnEntity();
    await page.waitForFunction(() => Number(document.querySelector('#game').dataset.entityRenderX) === 8.5,
      null, { timeout: 4000 });
    const before = PNG.sync.read(await canvas.screenshot());
    const pixels = measure(before);
    assert.ok(pixels.grass > 100 && pixels.stone > 100 && pixels.pig > 100,
      'actual terrain and pig pixels required: ' + JSON.stringify(pixels));
    const beforeCalls = inbound.length;
    const builds = await canvas.getAttribute('data-terrain-column-builds');
    if (route === path) {
      peer.sendPlay(equipment);
      peer.sendPlay(metadata);
      peer.keepAlive(); // Response proves preceding receipt-only packets were decoded in Play order.
      await until(() => peer.keepAliveReplies === 2, 'metadata did not reach signed heartbeat barrier');
      assert.deepEqual(inbound.slice(beforeCalls).map(body => body[0]), [0x1c], 'no metadata replies');
      // Server heartbeat can arrive before DevTools delivers the browser's
      // incoming-frame events. Wait for both observables, not just the peer.
      let start = -1;
      await until(() => {
        start = received.findIndex(body => Buffer.isBuffer(body) && body.equals(equipment));
        return start > 0 && received.length >= start + 2;
      }, 'browser did not report the exact equipment and metadata frames');
      assert.deepEqual(received.slice(start, start + 2), [equipment, metadata]);
      assert.equal(await canvas.getAttribute('data-entities'), '1');
      assert.equal(await canvas.getAttribute('data-terrain-column-builds'), builds);
      const after = PNG.sync.read(await canvas.screenshot());
      assert.deepEqual(after.data, before.data, 'metadata must not cosmetically alter pixels');
      assert.equal(await page.locator('a, dialog, input, [role="dialog"]').count(), 0);
      await canvas.focus();
      await page.keyboard.down('w');
      try { await until(() => peer.movement.length, 'expected terrain motion after receipt'); }
      finally { await page.keyboard.up('w'); }
      socket.close(1000, 'observation complete');
      assert.deepEqual(await getResult(), { ok: 'Synthetic direct EaglerX interactive session completed' });
      assert.equal(await within(closed, 'WebSocket did not close'), 1000);
    } else {
      const equipmentCase = route === badEquipmentPath;
      const componentCase = route === unsupportedComponentPath;
      const packet = equipmentCase ? badSlot : componentCase ? unsupportedComponent : badSerializer;
      peer.sendPlay(packet);
      const result = await getResult();
      assert.match(result.error ?? '', equipmentCase ? /Equipment.*InvalidSlot/
        : componentCase ? /Equipment.*UnsupportedComponent/ : /EntityMetadata.*Serializer/);
      await within(closed, 'malformed state did not close socket');
      assert.equal(inbound.length, beforeCalls, 'malformed packet generated a reply');
      await until(() => received.some(body => Buffer.isBuffer(body) && body.equals(packet)),
        'browser did not report the rejected wire frame');
      assert.equal(await canvas.getAttribute('data-entities'), '1');
      assert.equal(await canvas.getAttribute('data-terrain-column-builds'), builds);
      const after = PNG.sync.read(await canvas.screenshot());
      assert.deepEqual(after.data, before.data, 'malformed equipment/metadata must not corrupt the rendered scene');
    }
    assert.deepEqual(errors, []);
    await page.close();
  }
  console.log('Chromium/WebGL2: visible terrain and pig after exact Entity Equipment and Data receipt, including a supported sword patch, unchanged pixels and no replies; invalid slot, component, and serializer rejected.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
