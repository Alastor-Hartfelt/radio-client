// Packaged Wasm + real Chromium over a strict, synthetic loopback Direct peer.
// Tests flat preview pixels and target/floor geometry, not vanilla farming.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createThinTerrainPeer, thinRayPose, thinTerrainFloorPath, thinTerrainRayPath, thinTerrainUsername, thinTop,
} from './thin-terrain-peer.mjs';

const host = '127.0.0.1';
const js = '/pkg/radio_rust_web.js';
const wasmPath = '/pkg/radio_rust_web_bg.wasm';
const site = createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:720px;height:400px"></canvas>');
  if (url !== js && url !== wasmPath) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === js ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch { res.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
site.on('upgrade', (req, connection, head) => {
  if (![thinTerrainRayPath, thinTerrainFloorPath].includes(req.url) || sessions.has(req.url) ||
      req.headers.origin !== `http://${host}:${site.address().port}`) return connection.destroy();
  relay.handleUpgrade(req, connection, head, ws => relay.emit('connection', ws, req.url));
});
relay.on('connection', (socket, path) => {
  const peer = createThinTerrainPeer({ send: bytes => socket.send(bytes), floor: path === thinTerrainFloorPath });
  sessions.set(path, { socket, peer });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) {
      errors.push(error.message);
      socket.close(1002, 'invalid thin fixture packet');
    }
  });
  socket.on('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});

async function until(predicate, label) {
  const deadline = Date.now() + 5000;
  while (!predicate()) {
    assert.deepEqual(errors, [], label);
    if (Date.now() >= deadline) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

function proveVisibleThinSurfaces(png) {
  let farmland = 0;
  let path = 0;
  let placeholder = 0;
  for (let i = 0; i < png.data.length; i += 4) {
    const [r, g, b] = png.data.subarray(i, i + 3);
    if ([94, 58, 36].every((value, channel) => Math.abs(value - png.data[i + channel]) <= 7)) ++farmland;
    if ([120, 92, 56].every((value, channel) => Math.abs(value - png.data[i + channel]) <= 7)) ++path;
    if (r > b + 15 && r > 2 * g && b > 2 * g) ++placeholder;
  }
  assert.ok(farmland > 100 && path > 100, `distinct actual farmland and path pixels required, got ${farmland}/${path}`);
  assert.equal(placeholder, 0, 'strict probe must not render a placeholder');
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
let browser;
try {
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  const origin = `http://${host}:${site.address().port}`;

  async function open(path) {
    const page = await browser.newPage({ viewport: { width: 780, height: 480 } });
    page.on('pageerror', error => errors.push(error.message));
    await page.goto(origin);
    await page.evaluate(async ({ endpoint, username, floor }) => {
      const bindings = await import('/pkg/radio_rust_web.js');
      await bindings.default();
      const run = floor ? bindings.probe_eagler_local_jump : bindings.probe_eagler_local_interactive;
      globalThis.thinFixtureResult = run(endpoint, username).then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint: origin.replace(/^http:/, 'ws:') + path, username: thinTerrainUsername, floor: path === thinTerrainFloorPath });
    await until(() => sessions.get(path)?.peer.chunkAcks === 1 && sessions.get(path).peer.keepAliveReplies === 1,
      'strict thin column was not acknowledged');
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainMeshCache === 'cached',
      null, { timeout: 4000 });
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    return { page, canvas: page.locator('#game'), ...sessions.get(path) };
  }
  async function close({ page, socket, peer }) {
    socket.close(1000, 'thin terrain fixture complete');
    await until(() => peer.closed?.code === 1000, 'direct thin terrain fixture did not close cleanly');
    assert.deepEqual(await page.evaluate(() => globalThis.thinFixtureResult),
      { ok: 'Synthetic direct EaglerX interactive session completed' });
    await page.close();
  }
  async function aim(session, pose, frozen) {
    const next = session.peer.teleportAcks + 1;
    session.peer.sendTeleport(pose);
    await until(() => session.peer.teleportAcks === next, 'raw teleport / echo not acknowledged');
    if (frozen) {
      const [x, feet, z] = pose.position;
      const camera = `${x.toFixed(3)},${(feet + 1.62).toFixed(3)},${z.toFixed(3)};`;
      await session.page.waitForFunction(prefix => document.querySelector('#game').dataset.camera?.startsWith(prefix),
        camera, { timeout: 4000 });
    }
  }

  const ray = await open(thinTerrainRayPath);
  async function hit(lane, height) {
    const count = ray.peer.rays.length;
    await aim(ray, ray.peer.armRay(lane, height), true);
    await ray.canvas.click({ button: 'right' });
    await until(() => ray.peer.rays.length === count + 1, `missing raw ${lane} ${height} hit/swing`);
  }
  await hit('farmland', 'below');
  await hit('farmland', 'above');
  await hit('path', 'below');
  await hit('path', 'above');
  assert.deepEqual(ray.peer.rays.map(sample => sample.hit), [[8, 2, 7], [8, 2, 6], [10, 2, 7], [10, 2, 6]]);

  await aim(ray, thinRayPose('farmland', 'above'), true);
  const before = PNG.sync.read(await ray.canvas.screenshot());
  proveVisibleThinSurfaces(before);
  const stats = () => ray.canvas.evaluate(({ dataset }) =>
    [Number(dataset.terrainRemeshSerial), Number(dataset.terrainColumnBuilds), dataset.terrainRemeshedColumns]);
  const [serial, builds] = await stats();
  ray.peer.wetFarmland();
  await ray.page.waitForFunction(older => Number(document.querySelector('#game').dataset.terrainRemeshSerial) > older,
    serial, { timeout: 4000 });
  assert.deepEqual(await stats(), [serial + 1, builds + 1, '0,0']);
  const after = PNG.sync.read(await ray.canvas.screenshot());
  assert.ok(before.data.equals(after.data), 'moisture state differs but flat color and silhouette must be conserved');
  await hit('farmland', 'below');
  await hit('farmland', 'above');
  assert.deepEqual(ray.peer.rays.slice(-2).map(sample => sample.hit), [[8, 2, 7], [8, 2, 6]]);
  await ray.canvas.focus();
  await ray.page.keyboard.down('w');
  try { await until(() => ray.peer.movement.length > 0, 'ray session did not produce a Play movement report'); }
  finally { await ray.page.keyboard.up('w'); }
  await close(ray);

  const floor = await open(thinTerrainFloorPath);
  await floor.canvas.focus();
  const landings = [];
  for (const [x, expectedY] of [[8.5, thinTop], [10.5, thinTop], [4.5, 1]]) {
    const beforeMove = floor.peer.movement.length;
    await aim(floor, { position: [x, 1.32, 12], yaw: 180, pitch: 0 }, false);
    let landing;
    await until(() => {
      landing = floor.peer.movement.slice(beforeMove).find(pose => pose.onGround &&
        Math.abs(pose.x - x) < 0.001 && Math.abs(pose.y - expectedY) < 0.0003);
      return Boolean(landing);
    }, `did not settle onto the ${expectedY} floor at x=${x}`);
    landings.push(landing.y);
  }
  assert.ok(Math.abs(landings[0] - landings[2] + 1 / 16) < 0.0005);
  assert.ok(Math.abs(landings[1] - landings[2] + 1 / 16) < 0.0005);
  await close(floor);
  assert.deepEqual(errors, []);
  console.log('Chromium/WASM strict farmland/path verified visible pixels, 15/16 ray pass-through, conserved wet geometry, and settled 15/16 versus full-block feet heights.');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
