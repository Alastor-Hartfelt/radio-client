// Packaged Local Preview Android touch look; independent synthetic upstream, no real proxy.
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
  console.error('Synthetic Local Preview touch look exceeded its bounded deadline.');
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
    // This witness requires real WebGL2 pixels and an exact request set.
    await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', {value: undefined}));
    await page.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      faults++;
      return route.abort();
    });
    page.on('pageerror', () => { faults++; });
    return page;
  }
  const page = await restrictedPage({ viewport: { width: 390, height: 760 },
    screen: { width: 390, height: 760 }, isMobile: true, hasTouch: true });
  const cdp = await page.context().newCDPSession(page);
  const touch = (type, point) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: point ? [point] : [] });
  const angleStep = (before, after) => Math.atan2(Math.sin(after - before), Math.cos(after - before));
  let sockets = 0;
  page.on('websocket', ws => {
    if (ws.url() !== wsUrl) faults++;
    sockets++;
  });
  await page.goto(url);
  assert.ok(await page.evaluate(() => navigator.maxTouchPoints > 0 && matchMedia('(any-pointer: coarse)').matches));
  const canvas = page.locator('#game');
  const forward = page.locator('#fixture-touch-forward');
  const panel = page.locator('#fixture-touch-controls[data-mode="readonly-preview"]');
  const join = page.locator('#local-preview-join');
  const leave = page.locator('#local-preview-leave');
  const active = (selector, timeout = 4000) => page.locator(selector).waitFor({ state: 'attached', timeout });
  const camera = async () => (await canvas.getAttribute('data-camera')).split(';').map(part => part.split(',').map(Number));
  async function coordinate(node, ratioX, ratioY) {
    const box = await node.boundingBox();
    assert.ok(box);
    const point = { x: Math.round(box.x + box.width * ratioX), y: Math.round(box.y + box.height * ratioY), id: 1 };
    assert.ok(point.x > 0 && point.x < 390 && point.y > 0 && point.y < 760);
    assert.ok(await node.evaluate((element, { x, y }) => element.contains(document.elementFromPoint(x, y)), point));
    return point;
  }
  async function start(expected) {
    await join.tap();
    await active('#local-preview-status[data-state=active]', 8500);
    assert.equal(sockets, expected);
    assert.equal(sessions.length, expected);
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    assert.ok(Number(await canvas.getAttribute('data-vertices')) > 0);
    await active('#game[data-touch-look-enabled=true][data-touch-look-active=false]');
    assert.equal(await panel.locator('button').count(), 5);
    assert.equal(await panel.locator('.fixture-dpad button').count(), 4);
    assert.equal(await panel.getByRole('button', {name:'Jump', exact:true}).count(), 1);
    assert.equal(await panel.locator('[id*=use], [id*=attack]').count(), 0);
    await canvas.focus();
    await active('#game[data-grounded=true]', 2500);
    const peer = sessions[expected - 1].peer;
    await until(() => peer.chunkAcks === 1 && peer.keepAliveReplies === 1, 2000);
    return peer;
  }
  async function fence(peer) {
    const expected = peer.keepAliveReplies + 1;
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === expected, 1800);
  }
  await active('#local-preview-status[data-state=idle]');
  const peer = await start(1);
  await canvas.scrollIntoViewIfNeeded();
  const from = await coordinate(canvas, 0.28, 0.27);
  const to = { ...from, x: from.x + 105, y: from.y + 45 };
  assert.ok(await canvas.evaluate((node, { x, y }) => node.contains(document.elementFromPoint(x, y)), to));
  await canvas.evaluate(node => {
    globalThis.trustedTouchLook = [];
    for (const type of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel']) {
      node.addEventListener(type, event => {
        if (event.isTrusted && event.pointerType === 'touch' && trustedTouchLook.length < 32) trustedTouchLook.push(type);
      });
    }
  });
  await fence(peer);
  const initial = await camera();
  const noMotion = peer.movement.length;

  await canvas.evaluate((element, { from, to }) => {
    const send = (type, point) => element.dispatchEvent(new PointerEvent(type, {
      bubbles: true, pointerType: 'touch', pointerId: 2, isPrimary: true, button: 0, buttons: 1,
      clientX: point.x, clientY: point.y,
    }));
    send('pointerdown', from);
    send('pointermove', to);
    send('pointerup', to);
  }, { from, to });
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  try { await page.mouse.move(to.x, to.y, { steps: 3 }); }
  finally { await page.mouse.up(); }
  await fence(peer);
  assert.deepEqual(await camera(), initial);
  assert.equal(peer.movement.length, noMotion);

  await touch('touchStart', from);
  try {
    await active('#game[data-touch-look-active=true]', 1200);
    for (const fraction of [0.34, 0.67, 1]) {
      await touch('touchMove', { ...from, x: Math.round(from.x + fraction * 105),
        y: Math.round(from.y + fraction * 45) });
    }
    await until(async () => {
      const [, [yaw, pitch]] = await camera();
      return angleStep(initial[1][0], yaw) > 0.12 && pitch < initial[1][1] - 0.045;
    }, 1800, 'No trusted canvas touch-look yaw and pitch.');
  } finally { await touch('touchEnd'); }
  await active('#game[data-touch-look-active=false]', 1200);
  await fence(peer);
  const looked = await camera();
  const contact = await page.evaluate(() => trustedTouchLook.slice());
  assert.equal(contact[0], 'pointerdown');
  assert.ok(contact.includes('pointermove'));
  assert.equal(contact.at(-1), 'pointerup');
  assert.deepEqual(looked[0], initial[0], 'pure look must not move feet');
  assert.equal(peer.movement.length, noMotion, 'pure look must not send movement/rotation');
  assert.ok(angleStep(initial[1][0], looked[1][0]) < 0.25);
  assert.ok(looked[1][1] > initial[1][1] - 0.12);

  // A still physically active finger cannot re-arm the old look gesture
  // after the real focus change. End/cancel it before introducing fresh input.
  await touch('touchStart', from);
  try {
    await active('#game[data-touch-look-active=true]', 1200);
    await leave.focus();
    await active('#game[data-touch-look-active=false]', 1200);
    await touch('touchMove', to);
  } finally { await touch('touchCancel'); }
  await canvas.focus();
  await fence(peer);
  assert.deepEqual(await camera(), looked);
  assert.equal(peer.movement.length, noMotion);

  await forward.scrollIntoViewIfNeeded();
  const padPoint = await coordinate(forward, 0.5, 0.5);
  await touch('touchStart', padPoint);
  try {
    await active('#fixture-touch-forward[data-held=true]', 1200);
    await until(() => peer.movement.slice(noMotion).some(p => p.x > 8.54 && p.z < 12.28), 1600);
  } finally { await touch('touchEnd'); }
  await active('#fixture-touch-forward[data-held=false]', 1100);
  await fence(peer);
  const displacement = peer.movement.slice(noMotion).filter(p => p.x > 8.54 && p.z < 12.28).at(-1);
  assert.ok(displacement.onGround && !displacement.collided);
  const expectedRatio = Math.sin(looked[1][0]) / Math.cos(looked[1][0]);
  assert.ok(Math.abs((displacement.x - 8.5) / (12.5 - displacement.z) - expectedRatio) < 0.025);
  assert.equal(sockets, 1);

  await leave.tap();
  await active('#local-preview-status[data-state=closed]', 6500);
  await until(() => sessions[0].closed, 2000);
  assert.equal(await panel.count(), 0);
  await active('#local-preview-status[data-can-join=true]', 6500);
  assert.equal(sockets, 1);
  const fresh = await start(2);
  await fence(fresh);
  assert.deepEqual(await camera(), initial);
  assert.ok(fresh.movement.every(p => Math.abs(p.x - 8.5) < 0.003 && Math.abs(p.z - 12.5) < 0.003));
  await leave.tap();
  await active('#local-preview-status[data-state=closed]', 6500);
  await until(() => sessions[1].closed, 2000);
  assert.equal(sockets, 2);
  assert.equal(sessions.length, 2);
  assert.equal(faults, 0);
  console.log('Synthetic Android-emulated Local Preview: trusted canvas look sends no movement, retired contacts stay inert, fresh D-pad uses new heading.');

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
