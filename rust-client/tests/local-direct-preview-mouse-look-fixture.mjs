// Packaged Local Preview desktop look; independent synthetic upstream, no real proxy.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const upstream = createServer((_req, response) => response.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
const sessions = [];
let faults = 0, adapter, browser, exited, lines;
const watchdog = setTimeout(() => {
  adapter?.kill('SIGKILL');
  console.error('Synthetic Local Preview desktop look exceeded its bounded deadline.');
  process.exit(1);
}, 40_000);
const quietName = Buffer.from('RadioFixture');
const standardName = Buffer.from('Radio');
function column() {
  const data = Buffer.alloc(2048);
  for (let z = 0; z < 16; z++) data.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const y of [1, 2]) data.writeBigUInt64BE(0x222222n << 20n, (y * 16 + 8) * 8);
  const section = Buffer.concat([Buffer.from([1, 12, 0, 0, 4, 3, 0, 9, 1]), data, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([128 | (section.length & 127), section.length >> 7]), section, Buffer.alloc(7)]);
}
upstream.on('upgrade', (req, socket, head) => {
  if (req.socket.remoteAddress !== host || req.headers.host !== `${host}:${upstream.address().port}` ||
      req.method !== 'GET' || req.url !== '/' || req.headers.cookie !== undefined ||
      req.headers.authorization !== undefined || sessions.length >= 2 || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = { ws, closed: false };
    sessions.push(record);
    const peer = createDirectInteractivePeer({
      column,
      validateMovement({ x, y, z, onGround }) {
        return x >= 8.49 && x < 9.8 && Math.abs(y - 1) < 0.003 && z >= 9.29 && z <= 12.51 && onGround;
      },
      send(bytes) {
        if (peer.trace.length === 2 && bytes[0] === 5) {
          bytes = Buffer.concat([Buffer.from([5, quietName.length]), quietName, bytes.subarray(7)]);
        } else if (bytes[0] === 0x48) {
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8.5, 3);
          bytes.writeDoubleBE(12.5, 19);
        }
        ws.send(bytes);
      },
    });
    record.peer = peer;
    ws.on('error', () => { faults++; });
    ws.once('close', () => { record.closed = true; });
    ws.on('message', (bytes, binary) => {
      try {
        assert.ok(binary && bytes.length);
        const n = peer.trace.length;
        if (n === 0) {
          assert.ok(bytes.subarray(-quietName.length - 2).equals(
            Buffer.concat([Buffer.from([0, quietName.length]), quietName])));
          bytes = Buffer.concat([bytes.subarray(0, -quietName.length - 1), Buffer.from([standardName.length]), standardName]);
        } else if (n === 1) {
          assert.ok(bytes.equals(Buffer.concat([Buffer.from([4, quietName.length]), quietName, Buffer.alloc(6)])));
          bytes = Buffer.concat([Buffer.from([4, standardName.length]), standardName, Buffer.alloc(6)]);
        } else if (n === 8 && bytes[0] === 0x1f) {
          assert.equal(bytes.length, 34);
          assert.deepEqual([1, 9, 17].map(offset => bytes.readDoubleBE(offset)), [8.5, 1, 12.5]);
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8, 1);
          bytes.writeDoubleBE(12, 17);
        }
        peer.receive(bytes, binary); // Exact startup, ACKs, signed keepalive, or valid motion only.
      } catch {
        faults++;
        ws.close(1002);
      }
    });
  });
});

async function until(predicate, ms, label = 'Expected bounded preview evidence not observed.') {
  const end = performance.now() + ms;
  do {
    assert.equal(faults, 0);
    if (await predicate()) return;
    await delay(25);
  } while (performance.now() < end);
  throw new Error(label);
}
try {
  upstream.listen(0, host);
  await once(upstream, 'listening');
  adapter = spawn(process.execPath, [fileURLToPath(new URL('./serve-local-direct-preview.mjs', import.meta.url)),
    '--authorize-disposable-preview', `--proxy-port=${upstream.address().port}`], { stdio: ['ignore', 'pipe', 'ignore'] });
  exited = Promise.race([once(adapter, 'exit'), once(adapter, 'error')]).then(() => true, () => true);
  lines = createInterface({ input: adapter.stdout });
  const startup = new AbortController();
  let url;
  try {
    url = await Promise.race([
      once(lines, 'line').then(([line]) => line),
      exited.then(() => { throw new Error('Local preview adapter exited before readiness.'); }),
      delay(4000, null, { signal: startup.signal }).then(() => { throw new Error('Local preview adapter did not start.'); }),
    ]);
  } finally {
    startup.abort();
    lines.close();
    adapter.stdout.resume();
  }
  assert.match(url, /^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}\/local-preview\.html$/);
  const origin = new URL(url).origin;
  const wsUrl = `${origin.replace('http:', 'ws:')}/local-direct-preview`;
  browser = await chromium.launch({ timeout: 6500, args: [
    `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--disable-background-networking', '--disable-component-update', '--disable-quic',
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
  ] });
  const allowed = new Set([url, ...['/local-preview.js', '/local-preview.css', '/pkg/radio_rust_web.js',
    '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  async function restrictedPage(options) {
    const page = await browser.newPage({ serviceWorkers: 'block', ...options });
    await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', {value: undefined}));
    await page.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      faults++;
      return route.abort();
    });
    page.on('pageerror', () => { faults++; });
    return page;
  }
  const page = await restrictedPage({ viewport: { width: 1000, height: 760 } });
  const angleStep = (a, b) => Math.atan2(Math.sin(b - a), Math.cos(b - a));
  let sockets = 0;
  page.on('websocket', ws => { if (ws.url() !== wsUrl) faults++; sockets++; });
  await page.goto(url);
  assert.ok(await page.evaluate(() => navigator.maxTouchPoints === 0 && matchMedia('(pointer: fine)').matches));
  const canvas = page.locator('#game');
  const join = page.locator('#local-preview-join');
  const leave = page.locator('#local-preview-leave');
  const seen = (selector, timeout = 4000) => page.locator(selector).waitFor({ state: 'attached', timeout });
  const ready = '#game[data-mouse-look-enabled=true]';
  const camera = async () => (await canvas.getAttribute('data-camera')).split(';').map(part => part.split(',').map(Number));
  async function start(expected) {
    await join.click();
    await seen('#local-preview-status[data-state=active]', 8500);
    assert.equal(sockets, expected);
    assert.equal(sessions.length, expected);
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    assert.equal(await page.locator('#fixture-touch-controls').count(), 0);
    await seen(ready + '[data-mouse-look-active=false]');
    await canvas.scrollIntoViewIfNeeded();
    await canvas.focus();
    await seen('#game[data-grounded=true]', 2500);
    const peer = sessions[expected - 1].peer;
    await until(() => peer.chunkAcks === 1 && peer.keepAliveReplies === 1, 2000);
    return peer;
  }
  async function fence(peer) {
    const expected = peer.keepAliveReplies + 1;
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === expected, 1800);
  }
  async function begin(point) {
    await page.mouse.move(point.x, point.y);
    await page.mouse.down({ button: 'left' });
    await seen(ready + '[data-mouse-look-active=true]', 1600);
  }
  await seen('#local-preview-status[data-state=idle]');
  const peer = await start(1);
  const box = await canvas.boundingBox();
  assert.ok(box && box.width > 280);
  const from = { x: Math.round(box.x + box.width * 0.27), y: Math.round(box.y + box.height * 0.25) };
  const to = { x: from.x + 105, y: from.y + 45 };
  for (const point of [from, to]) assert.ok(await canvas.evaluate((node, { x, y }) =>
    node.contains(document.elementFromPoint(x, y)), point));
  await fence(peer);
  const initial = await camera(), noMotion = peer.movement.length;
  await canvas.evaluate((node, { from, to }) => {
    for (const [type, point] of [['pointerdown', from], ['pointermove', to], ['pointerup', to]])
      node.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerType: 'mouse', pointerId: 1,
        isPrimary: true, button: 0, buttons: type === 'pointerup' ? 0 : 1,
        clientX: point.x, clientY: point.y }));
  }, { from, to });
  await page.mouse.move(from.x, from.y);
  await page.mouse.move(to.x, to.y, { steps: 3 });
  await page.mouse.move(from.x, from.y);
  await page.mouse.down({ button: 'right' });
  try { await page.mouse.move(to.x, to.y, { steps: 3 }); }
  finally { await page.mouse.up({ button: 'right' }); }
  await fence(peer);
  assert.deepEqual(await camera(), initial, 'synthetic events, hover and secondary drag must not look');
  assert.equal(peer.movement.length, noMotion);

  await begin(from);
  try {
    await page.mouse.move(to.x, to.y, { steps: 3 });
    await until(async () => {
      const [, [yaw, pitch]] = await camera();
      return angleStep(initial[1][0], yaw) > 0.10 && pitch < initial[1][1] - 0.035;
    }, 1800, 'Trusted desktop drag did not change yaw and pitch.');
  } finally { await page.mouse.up(); }
  await seen(ready + '[data-mouse-look-active=false]', 1500);
  await fence(peer);
  const looked = await camera();
  assert.deepEqual(looked[0], initial[0], 'pure look must not move feet');
  assert.equal(peer.movement.length, noMotion, 'pure look must not emit a pose or a write');
  assert.equal(await page.evaluate(() => document.pointerLockElement), null);

  await begin(from);
  try {
    await leave.focus();
    await seen('#game[data-mouse-look-enabled=false][data-mouse-look-active=false][data-grounded=false]', 1600);
    await page.mouse.move(to.x, to.y, { steps: 3 });
  } finally { await page.mouse.up(); }
  await canvas.focus();
  await fence(peer);
  assert.deepEqual(await camera(), looked, 'old held primary button must not rearm after blur');
  assert.equal(peer.movement.length, noMotion);
  // Blur retires vertical support. A keepalive reply alone does not
  // establish that the focused preview has settled on its terrain again.
  await seen('#game[data-grounded=true]', 2500);

  await page.keyboard.down('w');
  try {
    await until(() => peer.movement.slice(noMotion).some(p => p.x > 8.54 && p.z < 12.28), 1800);
  } finally { await page.keyboard.up('w'); }
  await fence(peer);
  const displacement = peer.movement.slice(noMotion).filter(p => p.x > 8.54 && p.z < 12.28).at(-1);
  assert.ok(displacement.onGround && !displacement.collided);
  const expectedRatio = Math.sin(looked[1][0]) / Math.cos(looked[1][0]);
  assert.ok(Math.abs((displacement.x - 8.5) / (12.5 - displacement.z) - expectedRatio) < 0.035);

  await leave.click();
  await seen('#local-preview-status[data-state=closed]', 6500);
  await until(() => sessions[0].closed, 2000);
  assert.equal(await page.locator(ready).count(), 0);
  await seen('#local-preview-status[data-can-join=true]', 6500);
  const fresh = await start(2);
  await fence(fresh);
  assert.deepEqual(await camera(), initial, 'no active drag or yaw leaks across a join');
  assert.ok(fresh.movement.every(p => Math.abs(p.x - 8.5) < 0.003 && Math.abs(p.z - 12.5) < 0.003));
  await leave.click();
  await seen('#local-preview-status[data-state=closed]', 6500);
  await until(() => sessions[1].closed, 2000);
  assert.equal(sockets, 2);
  assert.equal(faults, 0);
  console.log('Synthetic desktop Local Preview: trusted primary drag stays local, blur retires it, fresh W follows new heading, and rejoin starts clean.');

} finally {
  try {
    await browser?.close();
  } finally {
    if (adapter && adapter.exitCode === null && adapter.signalCode === null) {
      adapter.kill('SIGTERM');
      const wait = new AbortController();
      try {
        const stopped = await Promise.race([exited, delay(2000, false, { signal: wait.signal })]);
        if (!stopped) {
          adapter.kill('SIGKILL');
          await Promise.race([exited, delay(1000, false, { signal: wait.signal })]);
        }
      } finally { wait.abort(); }
    }
    for (const ws of relay.clients) ws.terminate();
    await new Promise(resolve => relay.close(resolve));
    if (upstream.listening) {
      upstream.closeAllConnections();
      await new Promise(resolve => upstream.close(resolve));
    }
    clearTimeout(watchdog);
  }
}
