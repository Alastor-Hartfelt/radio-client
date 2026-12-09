// Packaged Local Preview current player presence; independent synthetic upstream, no real proxy.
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
  console.error('Synthetic scoped player presence fixture exceeded its bounded deadline.');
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
const peerUuid = Buffer.alloc(16, 2);
const lateUuid = Buffer.alloc(16, 3);
const hiddenUuid = Buffer.alloc(16, 4);
const unsafeUuid = Buffer.alloc(16, 5);
const ownUuid = Buffer.from('0123456789abcdeffedcba9876543210','hex');
function profile(uuid, name) {
  const raw = Buffer.from(name, 'ascii');
  return Buffer.concat([Buffer.from([0x46, 1, 1]), uuid, Buffer.from([raw.length]), raw, Buffer.from([0])]);
}
function displayName(uuid, name) {
  const raw = Buffer.from(name, 'ascii');
  return Buffer.concat([Buffer.from([0x46, 0x20, 1]), uuid, Buffer.from([1,8,0,raw.length]), raw]);
}
function spawnPlayer(id, uuid, x, z) {
  const packet = Buffer.alloc(49);
  packet.set([0x01, id]);
  uuid.copy(packet,2);
  packet.set([0x9c,1],18); // Player (156), two-byte canonical VarInt.
  [x, 1, z].forEach((v, axis) => packet.writeDoubleBE(v, 20 + axis * 8));
  return packet;
}
function syncPlayer(id, x, z) {
  const packet = Buffer.alloc(59);
  packet.set([0x23, id]);
  [x, 1, z].forEach((v, axis) => packet.writeDoubleBE(v, 2 + 8 * axis));
  packet[58] = 1;
  return packet;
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

  const panel = page.locator('#local-preview-players');
  const names = panel.locator('#fixture-visible-players li');
  const awaitNames = async expected => until(async () =>
    JSON.stringify(await names.allTextContents()) === JSON.stringify(expected), 2600);
  const fence = async () => {
    const expected = peer.keepAliveReplies + 1;
    peer.keepAlive();
    await until(() => peer.keepAliveReplies === expected, 2500);
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  };
  assert.equal(await panel.isHidden(), true);

  peer.sendPlay(profile(peerUuid,'Radio_Peer'));
  await fence();
  await awaitNames([]); // Profile on its own is never a roster.

  peer.sendPlay(spawnPlayer(42, peerUuid, 8.5, 10.75));
  await awaitNames(['Radio_Peer']);
  assert.ok(Number(await canvas.getAttribute('data-frame')) > 0);
  assert.equal(await panel.isVisible(), true);
  peer.sendPlay(displayName(peerUuid,'<b>Fake</b>'));
  await fence();
  await awaitNames(['Radio_Peer']);
  assert.equal(await panel.locator('b').count(), 0);

  peer.sendPlay(profile(ownUuid,'LocalName'));
  peer.sendPlay(spawnPlayer(43, ownUuid, 8.0, 10.75));
  peer.sendPlay(profile(hiddenUuid,'BehindWall'));
  peer.sendPlay(spawnPlayer(44, hiddenUuid, 8.5, 6.5)); // Behind a resident opaque wall.
  peer.sendPlay(spawnPlayer(45, lateUuid, 9.0, 10.75));
  peer.sendPlay(profile(lateUuid,'LateName')); // Can't borrow a name after Spawn.
  peer.sendPlay(profile(unsafeUuid,'<b>Bad</b>'));
  peer.sendPlay(spawnPlayer(46, unsafeUuid, 8.0, 11.0));
  await fence();
  await awaitNames(['Radio_Peer']);

  peer.sendPlay(syncPlayer(42, 8.5, 14.5)); // Behind the current camera.
  await awaitNames([]);
  peer.sendPlay(syncPlayer(42, 8.5, 10.75));
  await awaitNames(['Radio_Peer']);

  peer.sendPlay(Buffer.concat([Buffer.from([0x45,1]),peerUuid]));
  await awaitNames([]);
  assert.equal(await panel.isHidden(), true);
  assert.ok(Number(await canvas.getAttribute('data-entities')) > 0,
    'identity removal must not manufacture entity removal');
  peer.sendPlay(profile(peerUuid,'ReAdded'));
  await fence();
  await awaitNames([]);

  peer.sendPlay(Buffer.from([0x4d, 1, 42]));
  peer.sendPlay(spawnPlayer(42, peerUuid, 8.5, 10.75));
  await fence();
  await awaitNames([]); // Old/unbound metadata does not follow ID reuse.

  const fresh = Buffer.alloc(16, 7);
  peer.sendPlay(Buffer.from([0x4d, 1, 42]));
  peer.sendPlay(profile(fresh,'Fresh_Peer'));
  peer.sendPlay(spawnPlayer(42, fresh, 8.5, 10.75));
  await awaitNames(['Fresh_Peer']);
  await page.locator('#local-preview-leave').click();
  await awaitNames([]);
  assert.equal(await panel.isHidden(), true);
  await page.locator('#local-preview-status[data-state=closed]').waitFor({ state: 'attached', timeout: 6000 });
  await until(() => sessions[0].closed, 2000);
  assert.equal(sockets, 1);
  const join = page.locator('#local-preview-join');
  await page.locator('#local-preview-status[data-can-join=true]').waitFor({ state:'attached', timeout:7000 });
  await join.click();
  await page.locator('#local-preview-status[data-state=active]').waitFor({ state:'attached', timeout:8500 });
  await until(() => sessions[1]?.peer.keepAliveReplies === 1, 2000);
  await awaitNames([]);
  assert.equal(await panel.isHidden(), true);
  assert.equal(await panel.locator('#fixture-visible-players').count(), 1, 'one new list and no detached old owner');
  assert.equal(sockets, 2);
  await page.locator('#local-preview-leave').click();
  await until(() => sessions[1].closed, 2000);
  assert.equal(faults, 0);
  console.log('Packaged Local Preview: exact current remote names only, no local/late/occluded/markup names, retirement on removal and Leave.');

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
