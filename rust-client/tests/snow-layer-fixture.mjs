// Packaged Wasm + real Chromium over a strict, synthetic loopback Direct peer.
// Tests visual depth, ray selection and resting height, not snow behavior.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createSnowLayerPeer, snowPose, snowFloorPath, snowRayPath, snowUsername,
} from './snow-layer-peer.mjs';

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
  if (![snowRayPath, snowFloorPath].includes(req.url) || sessions.has(req.url) ||
      req.headers.origin !== `http://${host}:${site.address().port}`) return connection.destroy();
  relay.handleUpgrade(req, connection, head, ws => relay.emit('connection', ws, req.url));
});
relay.on('connection', (socket, path) => {
  const peer = createSnowLayerPeer({ send: bytes => socket.send(bytes), gravity: path === snowFloorPath });
  sessions.set(path, { socket, peer });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) {
      errors.push(error.message);
      socket.close(1002, 'invalid snow fixture packet');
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

function centerSnowPixels(png) {
  // The front face's original flat snow swatch, in the central lane only.
  let count = 0;
  for (let x = Math.floor(png.width * 0.43); x < png.width * 0.57; ++x) {
    for (let y = 0; y < png.height; ++y) {
      const i = (y * png.width + x) * 4;
      if ([161, 172, 178].every((value, channel) => Math.abs(value - png.data[i + channel]) <= 7)) ++count;
    }
  }
  return count;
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
      globalThis.snowFixtureResult = run(endpoint, username).then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint: origin.replace(/^http:/, 'ws:') + path, username: snowUsername, floor: path === snowFloorPath });
    await until(() => sessions.get(path)?.peer.chunkAcks === 1 && sessions.get(path).peer.keepAliveReplies === 1,
      'strict snow column was not acknowledged');
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainMeshCache === 'cached',
      null, { timeout: 4000 });
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    return { page, canvas: page.locator('#game'), ...sessions.get(path) };
  }
  async function close({ page, socket, peer }) {
    socket.close(1000, 'snow layer fixture complete');
    await until(() => peer.closed?.code === 1000, 'direct snow layer fixture did not close cleanly');
    assert.deepEqual(await page.evaluate(() => globalThis.snowFixtureResult),
      { ok: 'Synthetic direct EaglerX interactive session completed' });
    await page.close();
  }
  async function aim(session, pose, frozen) {
    const next = session.peer.teleportAcks + 1;
    session.peer.sendTeleport(pose);
    await until(() => session.peer.teleportAcks === next, 'raw teleport / echo not acknowledged');
    if (frozen) {
      const [x, feet, z] = pose.position;
      // DOM debug coordinates show milliblock precision. Rust and JS can
      // round exact halfway heights differently; wire rays are checked separately.
      await session.page.waitForFunction(expected => {
        const actual = document.querySelector('#game').dataset.camera?.split(';')[0].split(',').map(Number);
        return actual?.length === 3 && actual.every((value, axis) => Math.abs(value - expected[axis]) <= 0.00051);
      }, [x, feet + 1.62, z], { timeout: 4000 });
    }
  }

  const ray = await open(snowRayPath);
  async function hit(lane, height) {
    const count = ray.peer.rays.length;
    await aim(ray, ray.peer.armRay(lane, height), true);
    await ray.canvas.click({ button: 'right' });
    await until(() => ray.peer.rays.length === count + 1, `missing raw ${lane} height ${height} hit and swing`);
  }
  await hit('one', 0); // At 1/16, layer 1 is selectable.
  await hit('one', 1); // At 3/16, the same beam hits backing stone.
  await hit('eight', 2); // At 15.5/16, layer 8 still targets to the full block top.
  assert.deepEqual(ray.peer.rays, [[8, 3, 7], [8, 3, 6], [10, 3, 7]]);

  await aim(ray, snowPose('one', 2), true);
  const before = PNG.sync.read(await ray.canvas.screenshot());
  const shallow = centerSnowPixels(before);
  assert.ok(shallow > 30, 'layer 1 must occupy real snow-colored front pixels');
  const stats = () => ray.canvas.evaluate(({ dataset }) =>
    [Number(dataset.terrainRemeshSerial), Number(dataset.terrainColumnBuilds), dataset.terrainRemeshedColumns]);
  const [serial, builds] = await stats();
  ray.peer.deepenSnow();
  await ray.page.waitForFunction(n => Number(document.querySelector('#game').dataset.terrainRemeshSerial) > n,
    serial, { timeout: 4000 });
  assert.deepEqual(await stats(), [serial + 1, builds + 1, '0,0']);
  const full = centerSnowPixels(PNG.sync.read(await ray.canvas.screenshot()));
  assert.ok(full > shallow * 3, `authoritative layer 8 must visibly deepen the center surface, got ${shallow}/${full}`);
  await hit('one', 1);
  assert.deepEqual(ray.peer.rays.at(-1), [8, 3, 7], 'authoritative depth also changes the ray target');
  await ray.canvas.focus();
  await ray.page.keyboard.down('w');
  try { await until(() => ray.peer.movement.length > 0, 'ray session did not produce Play movement'); }
  finally { await ray.page.keyboard.up('w'); }
  await close(ray);

  const gravity = await open(snowFloorPath);
  await gravity.canvas.focus();
  const landings = [];
  for (const [x, expectedY] of [[8.5, 1], [10.5, 1 + 14 / 16], [4.5, 2]]) {
    const first = gravity.peer.movement.length;
    await aim(gravity, { position: [x, 2.28, 12], yaw: 180, pitch: 0 }, false);
    let landing;
    await until(() => {
      landing = gravity.peer.movement.slice(first).find(pose => pose.onGround &&
        Math.abs(pose.x - x) < 0.001 && Math.abs(pose.y - expectedY) < 0.0003);
      return Boolean(landing);
    }, `did not settle onto expected floor ${expectedY} at x=${x}`);
    landings.push(landing.y);
  }
  assert.ok(Math.abs(landings[0] - 1) < 0.0005, 'layer 1 does not support feet above underlying grass');
  assert.ok(Math.abs(landings[1] - landings[2] + 2 / 16) < 0.0005, 'layer 8 support is below a full block');
  await close(gravity);
  assert.deepEqual(errors, []);
  console.log('Chromium/WASM strict snow verified layer 1 visible/targetable with no support, layer 8 full target and 14/16 support, and authoritative depth updates.');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
