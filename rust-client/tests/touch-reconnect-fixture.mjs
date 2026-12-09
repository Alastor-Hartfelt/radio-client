// Actual packaged Chromium, Android-emulated touch, and a single document.
// This covers only the local synthetic Direct fixture, not physical Android.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium, devices } from 'playwright';
import { WebSocketServer } from 'ws';
import { createTouchTerrainPeer, touchTerrainUsername } from './touch-terrain-peer.mjs';

const host = '127.0.0.1';
const paths = ['/touch-first', '/touch-drop', '/touch-reopen'];
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
let pageRequests = 0;
const site = createServer(async ({ url }, res) => {
  if (url === '/') {
    ++pageRequests;
    return res.writeHead(200, { 'Content-Type': 'text/html' }).end(
      '<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">' +
      '<p id="status"></p><canvas id="game" tabindex="0" style="width:min(80vw,480px);height:180px;touch-action:none"></canvas>');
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
site.on('upgrade', (req, socket, head) => {
  if (!paths.includes(req.url) || peers.has(req.url) ||
      req.headers.origin !== 'http://' + host + ':' + site.address().port) return socket.destroy();
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req.url));
});
relay.on('connection', (socket, path) => {
  const peer = createTouchTerrainPeer({
    send: bytes => socket.send(bytes), scenario: path === paths[1] ? 'jump' : 'forward',
  });
  const session = { socket, peer, received: 0, closeCode: null };
  peers.set(path, session);
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(++session.received < 128, 'unexpected excess wire data');
      peer.receive(bytes, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'invalid touch fixture packet');
    }
  });
  socket.once('close', (code, reason) => {
    session.closeCode = code;
    if (code !== 1000) return;
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});

async function eventually(check, label) {
  const deadline = Date.now() + 4500;
  while (!check()) {
    assert.deepEqual(errors, []);
    assert.ok(Date.now() < deadline, label);
    await delay(12);
  }
  assert.deepEqual(errors, []);
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
const origin = 'http://' + host + ':' + site.address().port;
const ws = origin.replace(/^http:/, 'ws:');
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext(devices['Pixel 7 landscape']);
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  const sockets = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', socket => sockets.push(socket.url()));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if ((url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) ||
      paths.some(path => ws + path === url.href)) return route.continue();
    errors.push('unexpected resource request');
    return route.abort();
  });
  await page.addInitScript(() => {
    const raf = window.requestAnimationFrame.bind(window);
    const caf = window.cancelAnimationFrame.bind(window);
    const pending = new Set();
    let runs = 0, cancels = 0, peak = 0;
    window.requestAnimationFrame = callback => {
      const id = raf(timestamp => {
        pending.delete(id);
        ++runs;
        callback(timestamp);
      });
      pending.add(id);
      peak = Math.max(peak, pending.size);
      return id;
    };
    window.cancelAnimationFrame = id => {
      if (pending.delete(id)) ++cancels;
      caf(id);
    };
    window.reconnectFacts = () => ({ pending: pending.size, peak, runs, cancels });
    window.waitNativeFrames = count => new Promise(resolve => {
      const tick = () => { if (--count <= 0) resolve(); else raf(tick); };
      raf(tick);
    });
  });
  await page.goto(origin);
  assert.equal(await page.evaluate(() =>
    navigator.maxTouchPoints > 0 && /Android/.test(navigator.userAgent)), true);
  await page.evaluate(async () => {
    globalThis.originalCanvas = document.querySelector('#game');
    globalThis.radio = await import('/pkg/radio_rust_web.js');
    await radio.default();
    globalThis.panels = [];
  });

  const canvas = page.locator('#game');
  const panel = page.locator('#fixture-touch-controls');
  const facts = () => page.evaluate(() => reconnectFacts());
  const waitFrames = n => page.evaluate(n => waitNativeFrames(n), n);
  const touchEnd = () => cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  async function touchStart(button) {
    const target = panel.getByRole('button', { name: button });
    await target.scrollIntoViewIfNeeded();
    const rect = await target.boundingBox();
    assert.ok(rect && rect.width >= 40 && rect.height >= 40);
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchStart',
      touchPoints: [{ x: rect.x + rect.width / 2, y: rect.y + rect.height / 2, id: 1 }],
    });
  }
  async function open(index) {
    const path = paths[index];
    await page.evaluate(({ url, username }) => {
      globalThis.done = radio.probe_eagler_local_touch(url, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { url: ws + path, username: touchTerrainUsername });
    await eventually(() => peers.get(path)?.peer.keepAliveReplies === 1, 'touch play handshake');
    await page.waitForFunction(() => document.querySelector('#game').dataset.grounded === 'true',
      null, { polling: 20, timeout: 4500 });
    const current = peers.get(path);
    assert.equal(current.peer.chunkAcks, 1);
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'true');
    assert.equal(await canvas.getAttribute('data-terrain-source'), 'synthetic-network');
    assert.equal(await panel.count(), 1);
    assert.equal(await panel.getAttribute('data-state'), 'enabled');
    assert.equal(await panel.evaluate(el => {
      const fresh = document.querySelector('#game') === originalCanvas &&
        panels.every(previous => previous !== el && !previous.isConnected);
      panels.push(el);
      return fresh;
    }), true);
    await waitFrames(10);
    assert.equal((await facts()).pending, 1);
    assert.equal(await canvas.getAttribute('data-touch-active'), 'false');
    const [x, y, z] = (await canvas.getAttribute('data-camera')).split(/[;,]/).map(Number);
    assert.ok(Math.abs(x - 8) < 0.001 && Math.abs(y - 2.62) < 0.001 && Math.abs(z - 12) < 0.001,
      'fresh session must not inherit translation or a held jump');
    assert.ok(current.peer.movement.every(sample => sample.onGround &&
      Math.abs(sample.y - 1) < 0.013 && Math.abs(sample.z - 12) < 0.007), 'no prior finger drives new peer');
    assert.deepEqual(errors, []);
    return current;
  }
  async function close(session, index, aborted = false) {
    if (aborted) session.socket.terminate();
    else session.socket.close(1000, 'touch lifecycle fixture');
    await eventually(() => session.closeCode !== null, 'loopback socket did not close');
    assert.equal(session.closeCode, aborted ? 1006 : 1000);
    await page.waitForFunction(() => document.querySelector('#game').dataset.fixtureRenderActive === 'false',
      null, { polling: 20, timeout: 4500 });
    const result = await page.evaluate(() => done);
    assert.deepEqual(result, aborted
      ? { error: 'direct fixture closed before clean interactive completion' }
      : { ok: 'Synthetic direct EaglerX interactive session completed' });
    assert.equal(await panel.count(), 0);
    const stopped = await facts();
    assert.equal(stopped.pending, 0);
    assert.equal(stopped.cancels, index + 1);
    assert.equal(stopped.peak, 1);
    const frame = await canvas.getAttribute('data-frame');
    await waitFrames(4);
    assert.deepEqual(await facts(), stopped, 'retired renderer cannot run or reschedule');
    assert.equal(await canvas.getAttribute('data-frame'), frame);
  }

  const first = await open(0);
  first.peer.beginForward();
  await touchStart(/forward/i);
  await eventually(() => first.peer.distance > 0.15, 'trusted first finger did not move first peer');
  await close(first, 0); // Held finger intentionally spans teardown and reconnect.
  const oldFirst = first.received;

  const interrupted = await open(1);
  await touchEnd();
  await waitFrames(5);
  assert.equal(await canvas.getAttribute('data-touch-active'), 'false');
  interrupted.peer.beginJump();
  await touchStart(/jump/i);
  await eventually(() => interrupted.peer.jumpState === 'airborne', 'trusted jump never reached peer');
  await close(interrupted, 1, true); // Still held when the socket drops.
  const oldSecond = interrupted.received;

  const reopened = await open(2);
  await touchEnd();
  await waitFrames(5);
  assert.equal(await canvas.getAttribute('data-touch-active'), 'false');
  reopened.peer.beginForward();
  await touchStart(/forward/i);
  await eventually(() => reopened.peer.distance > 0.15, 'fresh trusted finger did not move reopened peer');
  assert.equal(first.received, oldFirst);
  assert.equal(interrupted.received, oldSecond);
  await page.evaluate(() => {
    globalThis.reconnectTouchRelease = null;
    document.addEventListener('touchend', event => {
      globalThis.reconnectTouchRelease = [event.isTrusted, event.touches.length];
    }, { once: true, capture: true });
  });
  reopened.peer.releaseForward({ allowOneHeldPoseBeforeRelease: true });
  await touchEnd();
  await page.waitForFunction(() => globalThis.reconnectTouchRelease?.[0] === true &&
    globalThis.reconnectTouchRelease[1] === 0 && document.querySelector('#game').dataset.touchActive === 'false',
  null, { polling: 20, timeout: 2500 });
  // The browser may force-send its last pose in the same frame that clears
  // touchActive. A signed heartbeat orders that pose before the quiet interval.
  await waitFrames(2);
  const replies = reopened.peer.keepAliveReplies;
  reopened.peer.keepAlive();
  await eventually(() => reopened.peer.keepAliveReplies === replies + 1, 'release heartbeat fence missing');
  reopened.peer.confirmStopped();
  const releasedPose = await canvas.getAttribute('data-camera');
  const releasedReports = reopened.peer.wireReports;
  await waitFrames(10);
  assert.equal(await canvas.getAttribute('data-camera'), releasedPose, 'released finger still drives the camera');
  assert.equal(reopened.peer.wireReports, releasedReports, 'released finger still drives the peer');
  await close(reopened, 2);

  assert.equal(pageRequests, 1);
  assert.deepEqual(sockets, paths.map(path => ws + path));
  assert.deepEqual(errors, []);
  console.log('Android-emulated Chromium: touching through clean and unclean Direct reconnect leaves no stale finger, jump, controls, or RAF.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
