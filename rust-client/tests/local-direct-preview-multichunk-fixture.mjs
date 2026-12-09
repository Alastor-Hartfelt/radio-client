// Ordinary packaged Local Preview against an independent synthetic loopback peer.
// This is a browser regression fixture, not evidence of real server compatibility.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const upstream = createServer((_req, res) => res.writeHead(404).end());
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
const preview = Buffer.from('RadioFixture'), fixture = Buffer.from('Radio');
const spawnPose = [13.5, 1, 8.5];
const wallEdge = 20.7;
const near = (a, b, tolerance = .003) => Number.isFinite(a) && Math.abs(a - b) <= tolerance;
let peer, browser, adapter, exited, opened = false, closed = false, faults = [];
const record = error => { if (faults.length < 8) faults.push(error?.message ?? String(error)); };
const watchdog = setTimeout(() => {
  adapter?.kill('SIGKILL');
  console.error('Synthetic Local Preview multichunk fixture exceeded its deadline.', faults);
  process.exit(1);
}, 38_000);

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

function column(x) {
  assert.ok(x === 0 || x === 1);
  const cells = Buffer.alloc(2048);
  let occupied = 0;
  for (let y = 0; y < 16; ++y) {
    for (let z = 0; z < 16; ++z) {
      let word = 0n;
      for (let lx = 0; lx < 16; ++lx) {
        const wall = 16 * x + lx === 21 && y >= 1 && y <= 2 && z >= 5 && z <= 11;
        const palette = y === 0 ? 1 : wall ? 2 : 0;
        if (palette !== 0) ++occupied;
        word |= BigInt(palette) << BigInt(lx * 4);
      }
      cells.writeBigUInt64BE(word, (16 * y + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(occupied);
  const palette = Buffer.concat([Buffer.from([4, 3, 0, 9]), varint(13_247)]);
  const section = Buffer.concat([counts, palette, cells, Buffer.alloc(2)]);
  const header = Buffer.alloc(10);
  header[0] = 0x2d;
  header.writeInt32BE(x, 1);
  return Buffer.concat([header, varint(section.length), section, Buffer.alloc(7)]);
}

upstream.on('upgrade', (req, socket, head) => {
  if (opened || req.socket.remoteAddress !== host || req.method !== 'GET' || req.url !== '/' ||
      req.headers.host !== `${host}:${upstream.address().port}` ||
      req.headers.cookie !== undefined || req.headers.authorization !== undefined) {
    record('unexpected synthetic upstream request');
    socket.destroy();
    return;
  }
  opened = true;
  relay.handleUpgrade(req, socket, head, ws => {
    peer = createDirectInteractivePeer({
      column: () => column(0),
      validateMovement: ({ x, y, z, yaw, pitch, onGround }) =>
        x >= 13.05 && x <= wallEdge + .025 && near(y, 1) && near(z, 8.5) &&
        near(yaw, -90, .01) && near(pitch, 14, .01) && onGround,
      send(bytes) {
        if (peer.trace.length === 2 && bytes[0] === 5) {
          bytes = Buffer.concat([Buffer.from([5, preview.length]), preview, bytes.subarray(7)]);
        }
        ws.send(bytes);
      },
    });
    ws.on('error', record);
    ws.once('close', () => { closed = true; });
    ws.on('message', (bytes, binary) => {
      try {
        assert.ok(binary && bytes.length);
        // The packaged route binds RadioFixture; the reused peer's exact
        // existing handshake vector is named Radio. Rewrite those two names only.
        if (peer.trace.length === 0) {
          const suffix = Buffer.concat([Buffer.from([0, preview.length]), preview]);
          assert.ok(bytes.subarray(-suffix.length).equals(suffix));
          bytes = Buffer.concat([bytes.subarray(0, -preview.length - 1), Buffer.from([fixture.length]), fixture]);
        } else if (peer.trace.length === 1) {
          assert.deepEqual(bytes, Buffer.concat([Buffer.from([4, preview.length]), preview, Buffer.alloc(6)]));
          bytes = Buffer.concat([Buffer.from([4, fixture.length]), fixture, Buffer.alloc(6)]);
        }
        // The reused peer only accepts exact bootstrap/liveness and grounded
        // poses, so new chat, block-use, hotbar, and inventory packets fail.
        peer.receive(bytes, binary);
      } catch (error) {
        record(error);
        ws.close(1002);
      }
    });
  });
});

async function until(check, label, ms = 5700) {
  const due = Date.now() + ms;
  do {
    assert.deepEqual(faults, []);
    if (await check()) return;
    await delay(25);
  } while (Date.now() < due);
  throw Error(label);
}

function orange(image) {
  const { width, height, data } = image;
  let total = 0;
  for (let y = Math.ceil(height * .16); y < Math.floor(height * .88); ++y) {
    for (let x = Math.ceil(width * .16); x < Math.floor(width * .84); ++x) {
      const i = (y * width + x) * 4, [r, g, b] = [data[i], data[i + 1], data[i + 2]];
      if (r > 45 && r >= g * 1.3 + 6 && g >= b * 1.12 + 4) ++total;
    }
  }
  return total;
}

try {
  upstream.listen(0, host);
  await once(upstream, 'listening');
  adapter = spawn(process.execPath, [fileURLToPath(new URL('./serve-local-direct-preview.mjs', import.meta.url)),
    '--authorize-disposable-preview', `--proxy-port=${upstream.address().port}`],
    { stdio: ['ignore', 'pipe', 'ignore'] });
  exited = Promise.race([once(adapter, 'exit'), once(adapter, 'error')]).then(() => true, () => true);
  const lines = createInterface({ input: adapter.stdout });
  const startup = new AbortController();
  let url;
  try {
    url = await Promise.race([
      once(lines, 'line').then(([line]) => line),
      exited.then(() => { throw Error('Local adapter exited before readiness.'); }),
      delay(4000, null, { signal: startup.signal }).then(() => { throw Error('Local adapter startup timeout.'); }),
    ]);
  } finally {
    startup.abort();
    lines.close();
    adapter.stdout.resume();
  }
  assert.match(url, /^http:\/\/127\.0\.0\.1:[1-9][0-9]{0,4}\/local-preview\.html$/);
  const origin = new URL(url).origin, expectedSocket = `${origin.replace('http:', 'ws:')}/local-direct-preview`;
  browser = await chromium.launch({ timeout: 6500, args: [
    `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
    '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
    '--disable-background-networking', '--disable-component-update', '--disable-quic',
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
  ] });
  const allowed = new Set([url, ...['/local-preview.js', '/local-preview.css', '/pkg/radio_rust_web.js',
    '/pkg/radio_rust_web_bg.wasm', '/favicon.ico'].map(path => origin + path)]);
  const page = await browser.newPage({ viewport: { width: 1000, height: 760 }, serviceWorkers: 'block' });
  // This witness requires real WebGL2 pixels and an exact request set.
  await page.addInitScript(() => Object.defineProperty(navigator, 'gpu', {value: undefined}));
  page.on('pageerror', record);
  const sockets = [];
  page.on('websocket', ws => {
    if (ws.url() !== expectedSocket || sockets.length !== 0) record('unexpected browser socket');
    sockets.push(ws.url());
  });
  await page.route('**/*', route => {
    if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
    record('unexpected browser request');
    return route.abort();
  });
  await page.goto(url);
  const status = page.locator('#local-preview-status'), canvas = page.locator('#game');
  const join = page.locator('#local-preview-join'), leave = page.locator('#local-preview-leave');
  const state = () => status.getAttribute('data-state');
  const draw = () => canvas.evaluate(({ dataset: d }) => ({
    x: Number(d.camera?.split(',')[0]), collision: d.collision, built: Number(d.terrainColumnBuilds),
    serial: Number(d.terrainRemeshSerial), cached: d.terrainMeshCache,
    columns: d.terrainRemeshedColumns?.split(';').sort(), vertices: Number(d.vertices), frame:Number(d.frame),
  }));
  const snap = async () => PNG.sync.read(await canvas.screenshot({ timeout: 6000 }));
  assert.equal(await state(), 'idle');
  await join.dispatchEvent('click');
  assert.equal(await state(), 'idle');
  assert.deepEqual(sockets, []);
  await join.click();
  await until(async () => await state() === 'active' && peer?.chunkAcks === 1 && peer.keepAliveReplies === 1,
    'no rendered initial column and signed heartbeat', 8500);
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  const initial = await draw();
  assert.ok(initial.vertices > 0 && initial.cached === 'cached');
  assert.deepEqual(initial.columns, ['0,0']);
  assert.equal(peer.movement.length, 0);

  peer.sendTeleport({ position: spawnPose, yaw: -90, pitch: 14 });
  await until(async () => peer.teleportAcks === 1 && near((await draw()).x, spawnPose[0]),
    'seam approach correction never rendered');
  const before = await snap();
  const previous = await draw();
  peer.sendPlay(column(1)); // Later complete chunk/light receipt; not a second login.
  await until(async () => (await draw()).serial > previous.serial, 'east column did not remesh');
  const loaded = await draw();
  assert.equal(loaded.serial, previous.serial + 1);
  assert.equal(loaded.built, previous.built + 2, 'both seam neighbours need a mesh refresh');
  assert.deepEqual(loaded.columns, ['0,0', '1,0']);
  assert.equal(loaded.cached, 'cached');
  assert.ok(orange(await snap()) > orange(before) + 300, 'added native-format wall must be visibly orange');

  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await until(async () => {
      const current = await draw();
      return current.collision === 'blocked' && near(current.x, wallEdge, .12) &&
        peer.movement.some(p => p.x > 20.58 && p.onGround && p.collided);
    }, 'actual destination wall collision never observed', 8500);
  } finally { await page.keyboard.up('w'); }
  const wall = await draw();
  const forward = peer.movement.length;
  assert.ok(peer.movement.some(p => p.onGround && p.x < 15.94) &&
    peer.movement.some(p => p.onGround && p.x > 16.08));
  assert.ok(wall.frame > loaded.frame);
  assert.equal(wall.serial, loaded.serial);

  await page.keyboard.down('s');
  try {
    await until(async () => (await draw()).x < 14.9 &&
      peer.movement.slice(forward).some(p => p.x < 15 && p.onGround), 'no return to the original column');
  } finally { await page.keyboard.up('s'); }
  assert.ok(peer.movement.slice(forward).some(p => p.x > 16.08 && p.onGround));
  assert.equal((await draw()).serial, loaded.serial);
  const beats = peer.keepAliveReplies;
  peer.keepAlive();
  await until(() => peer.keepAliveReplies === beats + 1, 'post-crossing signed heartbeat missing');
  await leave.click();
  await until(async () => await state() === 'closed' && closed, 'trusted local Leave did not retire the fixture');
  assert.deepEqual(sockets, [expectedSocket]);
  assert.deepEqual(faults, []);
  console.log('Synthetic packaged Local Preview: late second native-format column, shared seam remesh, visible wall, grounded round trip, signed heartbeat, no gameplay writes, local Leave.');
} finally {
  try {
    await browser?.close();
  } finally {
    if (adapter && adapter.exitCode === null && adapter.signalCode === null) {
      adapter.kill('SIGTERM');
      const wait = new AbortController();
      try {
        const stopped = await Promise.race([exited, delay(2000, false, { signal: wait.signal })]);
        if (!stopped) { adapter.kill('SIGKILL'); await Promise.race([exited, delay(1000, false, { signal: wait.signal })]); }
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
