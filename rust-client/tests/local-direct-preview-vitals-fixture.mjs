// Packaged Local Preview current vitals; independent synthetic upstream, no real proxy.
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
  console.error('Synthetic scoped vitals fixture exceeded its bounded deadline.');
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
      req.headers.authorization !== undefined || sessions.length >= 3 || sessions.some(s => !s.closed)) {
    faults++;
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => {
    const record = { ws, closed: false, readies: 0, allowedReadies: 0, batches: 0, allowedBatches: 0 };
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
        if (peer.complete && bytes[0] === 0x2c) {
          assert.deepEqual(bytes, Buffer.from([0x2c]));
          assert.ok(record.readies < record.allowedReadies, 'premature or duplicate player loaded');
          record.readies++;
        } else if (peer.complete && bytes[0] === 0x0b && peer.chunkAcks === 1) {
          assert.deepEqual(bytes, Buffer.from([0x0b, 0x40, 0x80, 0, 0]));
          assert.ok(record.batches < record.allowedBatches, 'unexpected second batch receipt');
          record.batches++;
        } else peer.receive(bytes, binary); // Exact startup, ACKs, signed keepalive, or valid motion only.
      } catch (error) {
        console.error(error);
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
const loadStart = Buffer.from([0x26, 13, 0, 0, 0, 0]);
function respawn(key) {
  const id = Buffer.from(key);
  return Buffer.concat([Buffer.from([0x52, 0, id.length]), id, Buffer.alloc(8),
    Buffer.from([1, 0xff, 0, 1, 0, 0, 0, 0])]);
}

function health(h, food, saturation) {
  const buffer = Buffer.alloc(10);
  buffer[0] = 0x68;
  buffer.writeFloatBE(h, 1);
  buffer[5] = food;
  buffer.writeFloatBE(saturation, 6);
  return buffer;
}
function xp(progress, level, total) {
  const buffer = Buffer.alloc(7);
  buffer[0] = 0x67;
  buffer.writeFloatBE(progress, 1);
  buffer[5] = level;
  buffer[6] = total;
  return buffer;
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
  const page = await restrictedPage({ viewport: { width: 1100, height: 760 } });
  let sockets = 0;
  page.on('websocket', ws => {
    if (ws.url() !== wsUrl) faults++;
    sockets++;
  });
  await page.goto(url);
  const canvas = page.locator('#game');
  await page.locator('#local-preview-join').click();
  await page.locator('#local-preview-status[data-state=active]').waitFor({ state: 'attached', timeout: 8500 });
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  await until(() => sessions[0]?.peer.chunkAcks === 1 && sessions[0]?.peer.keepAliveReplies === 1, 2000);
  const peer = sessions[0].peer;

  const panel = page.locator('#local-preview-vitals');
  const rows = ['health', 'food', 'xp'].map(name => panel.locator(`#local-preview-${name}`));
  async function expectVitals(values) {
    await until(async () => {
      for (const [index, row] of rows.entries()) {
        if (await row.locator('dd').textContent() !== values[index] ||
            await row.isHidden() !== !values[index]) return false;
      }
      return await panel.isHidden() === values.every(value => !value);
    }, 3000);
  }
  const fence = async (peer) => {
    const expected = peer.keepAliveReplies + 1;
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === expected, 2500);
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  };
  const record = sessions[0];
  const blank = ['', '', ''];
  await expectVitals(blank);
  peer.sendPlay(health(14.5, 13, 3.5));
  await fence(peer);
  assert.equal(record.readies, 0);
  await expectVitals(blank); // Visible terrain and status packets alone are not enough.
  record.allowedReadies++;
  peer.sendPlay(loadStart);
  await until(() => record.readies === 1, 3000);
  await expectVitals(['14.5', '13 / 20', '']);
  assert.ok(Number(await canvas.getAttribute('data-frame')) > 0 &&
    Number(await canvas.getAttribute('data-vertices')) > 0);
  peer.sendPlay(xp(0.25, 7, 55));
  await expectVitals(['14.5', '13 / 20', 'Level 7 · 25% progress']);

  peer.sendPlay(respawn('minecraft:overworld'));
  await fence(peer);
  await expectVitals(blank); // Same world identifier does not keep stale status.
  peer.sendPlay(loadStart);
  peer.sendPlay(xp(0.5, 4, 19));
  await fence(peer);
  assert.equal(record.readies, 1);
  await expectVitals(blank); // Real XP still cannot show before anchor/current draw.
  peer.sendTeleport({ position: [8.5, 1, 12.5] });
  await until(() => peer.teleportAcks === 1, 3000);
  await expectVitals(blank);
  record.allowedReadies++;
  record.allowedBatches++;
  peer.sendPlay(Buffer.from([0x0c]));
  peer.sendPlay(column());
  peer.sendPlay(Buffer.from([0x0b, 1]));
  await until(() => record.readies === 2 && record.batches === 1, 3000);
  await expectVitals(['', '', 'Level 4 · 50% progress']);
  peer.sendPlay(health(11.25, 0, 0));
  await expectVitals(['11.25', '0 / 20', 'Level 4 · 50% progress']);
  await page.locator('#local-preview-leave').click();
  await expectVitals(blank);
  await page.locator('#local-preview-status[data-state=closed]').waitFor({ state: 'attached', timeout: 6000 });
  await until(() => sessions[0].closed, 2000);
  assert.equal(sockets, 1);

  async function fresh(index) {
    await page.locator('#local-preview-status[data-can-join=true]').waitFor({ state:'attached', timeout:7000 });
    await page.locator('#local-preview-join').click();
    await page.locator('#local-preview-status[data-state=active]').waitFor({ state:'attached', timeout:8500 });
    await until(() => sessions[index]?.peer.keepAliveReplies === 1, 2000);
    await expectVitals(blank);
    const next = sessions[index];
    next.allowedReadies++;
    next.peer.sendPlay(loadStart);
    await until(() => next.readies === 1, 3000);
    await expectVitals(blank); // No previous session's health or XP survives ready.
    return next;
  }
  const next = await fresh(1);
  next.peer.sendPlay(health(3.5, 12, 1));
  await expectVitals(['3.5', '12 / 20', '']);
  next.peer.sendPlay(health(NaN, 20, 5));
  await expectVitals(blank);
  await page.locator('#local-preview-status[data-state=error]').waitFor({ state: 'attached', timeout: 6000 });
  await until(() => next.closed, 2000);
  assert.equal(sockets, 2);

  const lost = await fresh(2);
  lost.peer.sendPlay(xp(0.75, 6, 30));
  await expectVitals(['', '', 'Level 6 · 75% progress']);
  await canvas.evaluate(element => {
    const gl = element.getContext('webgl2');
    const extension = gl?.getExtension('WEBGL_lose_context');
    if (!extension) throw new Error('real context-loss extension unavailable');
    extension.loseContext();
  });
  await page.setViewportSize({ width: 930, height: 740 }); // Request an actual next draw even while idle.
  await expectVitals(blank);
  await until(() => lost.closed, 2500);
  assert.equal(sockets, 3, 'renderer failure cannot redial automatically');
  assert.equal(faults, 0);
  console.log('Packaged Local Preview vitals: complete fresh health/food and independent XP, current ready/draw only, clears on same-world reset, Leave, invalid receipt and native WebGL2 context loss.');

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
