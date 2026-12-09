// Packaged Local Preview notice presentation; independent synthetic upstream, no real proxy.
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
  console.error('Synthetic Local Preview notices exceeded its bounded deadline.');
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
        return Math.abs(x - 8.5) < 0.003 && Math.abs(y - 1) < 0.003 && z >= 9.29 && z <= 12.5 && onGround;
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

async function until(predicate, ms) {
  const end = performance.now() + ms;
  do {
    assert.equal(faults, 0);
    if (await predicate()) return;
    await delay(25);
  } while (performance.now() < end);
  throw new Error('Expected bounded preview evidence not observed.');
}
function nbtLiteral(text) {
  const value = Buffer.from(text, 'ascii');
  assert.ok(value.length <= 120 && value.toString('ascii') === text);
  const header = Buffer.alloc(3);
  header[0] = 8; // anonymous NBT TAG_String
  header.writeUInt16BE(value.length, 1);
  return Buffer.concat([header, value]);
}
function nativeLiteral(text, declaredType = 'text') {
  // Native Minestom Text NBT: anonymous compound, named String fields.
  const field = (key, value) => Buffer.concat([Buffer.from([8]),
    nbtLiteral(key).subarray(1), nbtLiteral(value).subarray(1)]);
  return Buffer.concat([Buffer.from([10]), field('type', declaredType), field('text', text), Buffer.from([0])]);
}
const system = root => Buffer.concat([Buffer.from([0x79]), root, Buffer.from([0])]);
const bar = root => Buffer.concat([Buffer.from([0x57]), root]);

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
  const page = await restrictedPage({ viewport: { width: 1100, height: 760 } });
  let sockets = 0;
  page.on('websocket', ws => {
    if (ws.url() !== wsUrl) faults++;
    sockets++;
  });
  await page.goto(url);
  const notices = page.locator('#local-preview-notices');
  const chat = page.locator('#local-preview-notices #fixture-system-chat');
  const action = page.locator('#local-preview-notices #fixture-action-bar');
  const canvas = page.locator('#game');
  const status = page.locator('#local-preview-status');
  const join = page.locator('#local-preview-join');
  const leave = page.locator('#local-preview-leave');
  const attach = (selector, timeout = 5000) => page.locator(selector).waitFor({ state: 'attached', timeout });
  const visible = locator => locator.waitFor({ state: 'visible', timeout: 3000 });
  const hidden = locator => locator.waitFor({ state: 'hidden', timeout: 3000 });
  const linesSeen = () => chat.locator('li').allTextContents();
  const focusOnGame = () => canvas.evaluate(element => element === document.activeElement);
  async function noComposer() {
    assert.equal(await page.locator('input, textarea, [contenteditable]:not([contenteditable="false"])').count(), 0);
    assert.equal(await notices.locator('a, button, img, iframe, input, textarea, [contenteditable]').count(), 0);
  }
  async function start(expected) {
    await join.click();
    await attach('#local-preview-status[data-state=active]', 8500);
    assert.equal(sockets, expected);
    assert.equal(sessions.length, expected);
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    assert.ok(Number(await canvas.getAttribute('data-vertices')) > 0);
    const peer = sessions[expected - 1].peer;
    await until(() => peer.chunkAcks === 1 && peer.keepAliveReplies === 1, 2300);
    return peer;
  }
  async function close(expected) {
    await leave.click();
    await attach('#local-preview-status[data-state=closed]', 6500);
    await until(() => sessions[expected - 1].closed, 2000);
    await hidden(notices);
    assert.equal(await chat.count() + await action.count(), 0);
    assert.equal(sockets, expected);
  }

  await attach('#local-preview-status[data-state=idle]');
  assert.equal(await notices.count(), 1);
  await hidden(notices);
  const first = await start(1);
  assert.deepEqual(await linesSeen(), []);
  await canvas.focus();
  await attach('#game[data-grounded=true]');
  const camera = await canvas.getAttribute('data-camera');
  const builds = await canvas.getAttribute('data-terrain-mesh-builds');
  const text = 'Local notice <b>literal</b><img src="/fixture-forbidden">';
  const heading = 'A temporary action hint';
  first.sendPlay(system(nativeLiteral(text)));
  first.sendPlay(bar(nativeLiteral(heading)));
  await visible(notices);
  await visible(chat);
  await visible(action);
  assert.deepEqual(await linesSeen(), [text]);
  assert.equal(await action.textContent(), heading);
  assert.equal(await chat.locator('b, img').count(), 0);
  assert.ok(await focusOnGame());
  await noComposer();
  // The native typed compound with empty text clears the action bar,
  // not the original system notice.
  first.sendPlay(bar(nativeLiteral('')));
  await hidden(action);
  assert.deepEqual(await linesSeen(), [text]);
  assert.ok(await focusOnGame());
  assert.equal(await canvas.getAttribute('data-camera'), camera);
  assert.equal(await canvas.getAttribute('data-terrain-mesh-builds'), builds);
  first.sendPlay(system(nativeLiteral('Unrecognized type must stay hidden', 'selector')));
  first.keepAlive();
  await until(() => first.keepAliveReplies === 2, 2300);
  assert.deepEqual(await linesSeen(), [text]);
  assert.ok(first.movement.every(pose => Math.abs(pose.z - 12.5) < 0.003 && !pose.collided));

  await close(1);
  await attach('#local-preview-status[data-can-join=true]', 6500);
  assert.equal(sockets, 1);
  const second = await start(2);
  assert.deepEqual(await linesSeen(), []);
  await hidden(action);
  assert.doesNotMatch(await notices.textContent(), /Local notice|temporary action hint/);
  second.sendPlay(system(nbtLiteral('Fresh notice only')));
  await until(async () => JSON.stringify(await linesSeen()) === JSON.stringify(['Fresh notice only']), 2200);
  await noComposer();
  await close(2);
  assert.equal(sessions.length, 2);
  assert.equal(faults, 0);
  console.log('Synthetic Local Preview: literal notices and action clear, focus and world unchanged, replay-free fresh Join.');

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
