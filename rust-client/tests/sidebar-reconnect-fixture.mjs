// Actual packaged Chromium, one document/canvas across three local Direct Play
// sessions. The wrapper observes native scheduling/input without invoking WASM internals.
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
import { fixtureChunk } from './network-terrain-peer.mjs';
import { objective, score, select } from './sidebar-peer.mjs';

const host = '127.0.0.1';
const paths = ['/sidebar-first', '/sidebar-unclean', '/sidebar-third'];
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
let pageRequests = 0;
const site = createServer(async ({ url }, res) => {
  if (url === '/') {
    ++pageRequests;
    return res.writeHead(200, { 'Content-Type': 'text/html' }).end(
      '<!doctype html><style>canvas{display:block;width:620px;height:385px}</style>' +
      '<p id="status"></p><canvas id="game" tabindex="0"></canvas>',
    );
  }
  if (!files.has(url)) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});

const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const peers = new Map();
const errors = [];
site.on('upgrade', (request, socket, head) => {
  if (!paths.includes(request.url) || peers.has(request.url) ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws, request.url));
});
relay.on('connection', (socket, path) => {
  const peer = createDirectInteractivePeer({
    send: body => socket.send(body),
    column() {
      const chunk = fixtureChunk();
      if (path === paths[1]) {
        // Exact second raw fixture uses 26.2 CoarseDirt (11) instead of GrassBlock (9).
        assert.deepEqual(chunk.subarray(16, 21), Buffer.from([4, 3, 0, 9, 1]));
        chunk[19] = 11;
      }
      return chunk;
    },
  });
  const raw = [];
  const closed = new Promise(resolve => socket.once('close', resolve));
  peers.set(path, { peer, socket, raw, closed });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (data, binary) => {
    try {
      assert.ok(raw.length < 100, 'excess serverbound fixture wire data');
      raw.push(Buffer.from(data));
      peer.receive(data, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected fixture packet');
    }
  });
});

async function until(check, label) {
  const deadline = performance.now() + 4500;
  while (!check()) {
    assert.deepEqual(errors, []);
    if (performance.now() >= deadline) assert.fail(label);
    await delay(12);
  }
}

async function settle(promise, label) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, null, { signal: abort.signal }).then(() => assert.fail(label))]);
  } finally {
    abort.abort();
  }
}

function terrainPixels(bytes) {
  const image = PNG.sync.read(bytes);
  let grass = 0, brown = 0, stone = 0;
  for (let i = 0; i < image.data.length; i += 4) {
    const [r, g, b] = image.data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 10) ++grass;
    if (r > g + 12 && g > b + 9) ++brown;
    if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(g - b) < 15) ++stone;
  }
  return { grass, brown, stone };
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
const origin = `http://${host}:${site.address().port}`;
const wsOrigin = origin.replace(/^http:/, 'ws:');
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 800, height: 675 } });
  const sockets = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', ws => sockets.push(ws.url()));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if ((url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) ||
        paths.some(path => wsOrigin + path === url.href)) return route.continue();
    errors.push('unexpected resource request');
    return route.abort();
  });

  await page.addInitScript(() => {
    const raf = window.requestAnimationFrame.bind(window);
    const caf = window.cancelAnimationFrame.bind(window);
    const add = EventTarget.prototype.addEventListener;
    const remove = EventTarget.prototype.removeEventListener;
    const frames = new Set();
    const listenerIds = new WeakMap();
    const keyboard = new Set();
    let id = 0, ran = 0, canceled = 0;
    let maxPending = 0;
    const key = (target, type, listener, options) => {
      if (!listener || target.id !== 'game' || !['keydown', 'keyup'].includes(type)) return null;
      if (!listenerIds.has(listener)) listenerIds.set(listener, ++id);
      return [type, listenerIds.get(listener), typeof options === 'boolean' ? options : Boolean(options?.capture)].join(':');
    };
    EventTarget.prototype.addEventListener = function (type, listener, options) {
      const result = add.call(this, type, listener, options);
      const k = key(this, type, listener, options);
      if (k) keyboard.add(k);
      return result;
    };
    EventTarget.prototype.removeEventListener = function (type, listener, options) {
      const result = remove.call(this, type, listener, options);
      const k = key(this, type, listener, options);
      if (k) keyboard.delete(k);
      return result;
    };
    window.requestAnimationFrame = callback => {
      const token = raf(stamp => {
        frames.delete(token);
        ++ran;
        callback(stamp);
      });
      frames.add(token);
      maxPending = Math.max(maxPending, frames.size);
      return token;
    };
    window.cancelAnimationFrame = token => {
      if (frames.delete(token)) ++canceled;
      caf(token);
    };
    window.lifecycleProbe = {
      facts: () => ({ pending: frames.size, maxPending, ran, canceled, keyboard: [...keyboard].sort() }),
      // These test wait frames intentionally do not appear in the renderer ledger.
      waitFrames: count => new Promise(resolve => {
        function next() { if (--count <= 0) resolve(); else raf(next); }
        raf(next);
      }),
    };
  });
  await page.goto(origin);
  const canvas = page.locator('#game');
  const panel = page.locator('#fixture-scoreboard');
  await canvas.evaluate(el => { globalThis.originalGameCanvas = el; });
  const facts = () => page.evaluate(() => globalThis.lifecycleProbe.facts());
  const nativeWait = count => page.evaluate(n => globalThis.lifecycleProbe.waitFrames(n), count);

  for (const [index, path] of paths.entries()) {
    const title = ['First fixture', 'Interrupted fixture', 'Third fixture'][index];
    const owner = ['Ada_1', 'Fir', 'Juniper'][index];
    const code = index === 1 ? 1006 : 1000;
    await page.evaluate(async ({ url, username }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      globalThis.done = wasm.probe_eagler_local_sidebar(url, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { url: wsOrigin + path, username: directInteractiveUsername });
    await until(() => peers.get(path)?.peer.keepAliveReplies === 1, 'same-document Direct bootstrap must complete');
    const { peer, raw, socket, closed } = peers.get(path);
    assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
    assert.equal(peer.chunkAcks, 1);
    await nativeWait(3);
    assert.equal(await canvas.evaluate(el => el === globalThis.originalGameCanvas), true);
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'true');
    assert.equal(await canvas.getAttribute('data-terrain-source'), 'synthetic-network');
    const pose = (await canvas.getAttribute('data-camera')).split(/[;,]/).map(Number);
    const spawnCamera = [8, 2.62, 12, 2 * Math.PI, 0]; // Eye position and radians, not wire feet/degrees.
    assert.ok(pose.length === spawnCamera.length &&
      pose.every((value, i) => Math.abs(value - spawnCamera[i]) < 0.0006),
    'new session should render from spawn, not the previous pose: ' + JSON.stringify(pose));
    assert.equal((await facts()).pending, 1, 'one active render loop');
    assert.equal((await facts()).keyboard.length, 2, 'one active owner of each movement listener');
    assert.equal(await panel.isVisible(), false);
    assert.equal(peer.movement.length, 0, 'old W state must not move the reconnected player');

    const pixels = terrainPixels(await canvas.screenshot());
    assert.ok(pixels.stone > 100, JSON.stringify(pixels));
    if (index === 1) {
      assert.ok(pixels.brown > 100 && pixels.grass < 50, 'new scene must use second synthetic terrain: ' + JSON.stringify(pixels));
    } else {
      assert.ok(pixels.grass > 100 && pixels.brown < 50, 'new scene must use grass: ' + JSON.stringify(pixels));
    }
    if (index > 0) await page.keyboard.up('w'); // Release only after the next fixture demonstrates no inherited press.

    const mark = raw.length;
    for (const packet of [select(), objective(0, title), score(owner, index + 1), select()]) peer.sendPlay(packet);
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === 2, 'must receive exact sidebar + signed heartbeat without extra replies');
    assert.deepEqual(raw.slice(mark).map(body => body[0]), [0x1c]);
    await page.waitForFunction(({ title, owner }) =>
      document.querySelector('#fixture-scoreboard-title')?.textContent === title &&
      [...document.querySelectorAll('.fixture-scoreboard-owner')].map(el => el.textContent).join() === owner,
    { title, owner }, { timeout: 4000, polling: 20 });

    const oldCounts = [...peers.values()].slice(0, index).map(previous => previous.raw.length);
    await canvas.focus();
    await page.keyboard.down('w'); // Trusted Chromium key event, left pressed over teardown.
    await until(() => peer.movement.some(sample => sample.z < 11.99), 'new W does not drive the active connection');
    assert.deepEqual([...peers.values()].slice(0, index).map(previous => previous.raw.length), oldCounts);
    assert.equal((await facts()).maxPending, 1);
    if (code === 1006) socket.terminate(); // No close handshake: the browser must still tear down.
    else socket.close(code, 'local lifecycle fixture');
    const result = await settle(page.evaluate(() => globalThis.done), 'closing fixture did not settle');
    if (code === 1000) assert.deepEqual(result, { ok: 'Synthetic direct EaglerX interactive session completed' });
    else assert.deepEqual(result, { error: 'direct fixture closed before clean interactive completion' });
    assert.equal(await settle(closed, 'actual loopback socket did not close'), code);
    assert.equal(await panel.count(), 0, 'old sidebar detached by Promise settlement');
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
    const stopped = await facts();
    assert.equal(stopped.pending, 0, 'no old requestAnimationFrame callback queued');
    assert.equal(stopped.keyboard.length, 0, 'old canvas keyboard listeners removed');
    assert.equal(stopped.canceled, index + 1, 'each renderer cancels its own scheduled callback once');
    const frozen = await canvas.getAttribute('data-frame');
    await nativeWait(4);
    assert.deepEqual(await facts(), stopped, 'stopped renderer must not run or reschedule');
    assert.equal(await canvas.getAttribute('data-frame'), frozen);
  }

  await page.keyboard.up('w');
  assert.equal(pageRequests, 1, 'no page reload or replacement');
  assert.deepEqual(sockets, paths.map(path => wsOrigin + path));
  assert.deepEqual(errors, []);
  console.log('Chromium/WebGL2 same-document Direct sidebar clean/unclean teardown: same canvas, fresh terrain, one input/render owner, no detached RAF/listeners or stale W/sidebar state.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
