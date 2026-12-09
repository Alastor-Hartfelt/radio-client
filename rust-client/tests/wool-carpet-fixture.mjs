// Real packaged Chromium on strict synthetic Direct Java 26.2 / EaglerX v5.
// Wool carpet IDs and 1/16 full-XZ outline/collision verified from pinned
// mc26-data e8fe6750. Tests flat terrain proxies, not native fabric textures.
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

const host = '127.0.0.1';
const soul = process.argv.includes('--soul-sand');
const sameTick = process.argv.includes('--same-tick');
assert.ok(!soul || !sameTick, 'the one-tick drop requires the shallower wool floor');
const routes = soul ? ['/soul-ray', '/soul-floor'] : ['/carpet-ray', '/carpet-floor'];
const red = soul ? 6998 : 12910, blue = soul ? 6999 : 12907;
const top = soul ? 14 / 16 : 1 / 16, eye = 1.62;
const height = Object.freeze(soul ? { below: 15 / 16, above: 17 / 16 } : { below: 0.5 / 16, above: 1.5 / 16 });
const lanes = Object.freeze({ red: 8, blue: 10 });
const wallY = 3, wallZ = 7;
const floorCell = [10, 1, 11];
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

function varInt(value) {
  const bytes = [];
  do { bytes.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}
function packPos([x, y, z]) {
  const data = Buffer.alloc(8);
  data.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return data;
}
function carpetColumn() {
  const palette = [0, 9, 1, red, blue]; // air, grass, stone and exact raw carpets
  const storage = Buffer.alloc(2048);
  let nonempty = 0;
  for (let y = 0; y < 16; y++) {
    for (let z = 0; z < 16; z++) {
      let word = 0n;
      for (let x = 0; x < 16; x++) {
        let p = y === 0 ? 1 : 0;
        if (y === 1 && z >= 11 && z <= 12) {
          if (x === 10 || x === 11) p = 3;
          if (x === 12 || x === 13) p = 4;
        }
        if (x === lanes.red || x === lanes.blue) {
          if (z === wallZ - 1 && y > 0 && y <= wallY + Number(soul) || z === wallZ && y > 0 && y < wallY) p = 2;
          if (z === wallZ && y === wallY) p = x === lanes.red ? 3 : 4;
        }
        if (p) ++nonempty;
        word |= BigInt(p) << BigInt(x * 4);
      }
      storage.writeBigUInt64BE(word, 8 * (16 * y + z));
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(nonempty);
  const section = Buffer.concat([counts, Buffer.from([4, palette.length]), ...palette.map(varInt), storage, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varInt(section.length), section, Buffer.alloc(7)]);
}

function createCarpetPeer({ send, floor }) {
  let pending = null;
  let removed = false;
  const rays = [];
  const peer = createDirectInteractivePeer({
    send, column: carpetColumn,
    validateMovement({ x, y, z }) {
      if (floor) {
        const bootstrap = Math.abs(x - 8) < 0.01 && Math.abs(z - 12) < 0.01 && Math.abs(y - 1) < 0.01;
        const dropLane = Math.abs(x - 10.5) < 0.01 && Math.abs(z - 11.5) < 0.01 && y >= 0.999 && y <= (soul ? 2.5 : 1.55);
        return bootstrap || dropLane;
      }
      return x > 8.4 && x < 10.6 && z > 9.5 && z <= 11.6 && (soul ? y > 2.25 && y < 2.55 : y > 1.3 && y < 1.55);
    },
    onPlayMessage(packet) {
      if (packet[0] === 0x42) {
        assert.ok(pending && !pending.ack);
        assert.equal(packet.length, 26);
        assert.equal(packet[1], 0, 'main hand');
        assert.deepEqual(packet.subarray(2, 10), packPos(pending.hit), 'raw exact horizontal hit cell');
        assert.equal(packet[10], 3, 'southern face');
        const cursor = [11, 15, 19].map(i => packet.readFloatBE(i));
        assert.ok(cursor.every((value, i) => Math.abs(value - [0.5, height[pending.level] % 1, 1][i]) < 0.003),
          'wire cursor proves traversal just below or above the verified outline');
        assert.deepEqual(packet.subarray(23), Buffer.from([0, 0, rays.length + 1]));
        pending.ack = true;
        return true;
      }
      if (packet[0] === 0x3f) {
        assert.ok(pending?.ack);
        assert.deepEqual(packet, Buffer.from([0x3f, 0]));
        rays.push(pending.hit);
        pending = null;
        peer.sendPlay(Buffer.from([4, rays.length]));
        return true;
      }
      return false;
    },
  });
  return Object.assign(peer, {
    rays,
    aim(lane, level) {
      assert.ok(!floor && !pending && rays.length < 8 && peer.chunkAcks === 1);
      const x = lanes[lane];
      const liveCarpet = !(removed && lane === 'red');
      pending = { level, hit: [x, wallY + Math.floor(height[level]), liveCarpet && level === 'below' ? wallZ : wallZ - 1], ack: false };
      return { position: [x + 0.5, wallY + height[level] - eye, 11.5], yaw: 180, pitch: 0 };
    },
    removeCarpet() {
      assert.ok(!removed && !pending && peer.chunkAcks === 1);
      removed = true;
      const cell = floor ? floorCell : [lanes.red, wallY, wallZ];
      peer.sendPlay(Buffer.concat([Buffer.from([8]), packPos(cell), Buffer.from([0])]));
    },
  });
}

const site = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:720px;height:400px"></canvas>',
  );
  if (!files.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
const sessions = new Map();
site.on('upgrade', (req, socket, head) => {
  if (!routes.includes(req.url) || sessions.has(req.url) || req.headers.origin !== `http://${host}:${site.address().port}`)
    return socket.destroy();
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req.url));
});
relay.on('connection', (socket, route) => {
  const peer = createCarpetPeer({ send: body => socket.send(body), floor: route === routes[1] });
  const closed = new Promise(resolve => socket.once('close', resolve));
  sessions.set(route, { peer, socket, closed });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (body, binary) => {
    try { peer.receive(body, binary); }
    catch (error) { errors.push(error.message); socket.close(1002, 'unexpected fixture packet'); }
  });
});

async function until(check, label, ms = 4000) {
  const end = performance.now() + ms;
  for (;;) {
    assert.deepEqual(errors, []);
    const value = await check();
    if (value) return value;
    if (performance.now() >= end) assert.fail(label);
    await delay(10);
  }
}
async function bounded(promise, label) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, null, { signal: abort.signal }).then(() => assert.fail(label))]);
  } finally { abort.abort(); }
}

function carpetPixels(image) {
  let red = 0, blue = 0, placeholder = 0;
  for (let i = 0; i < image.data.length; i += 4) {
    const r = image.data[i], g = image.data[i + 1], b = image.data[i + 2];
    if (soul) {
      if (Math.abs(r - 88) <= 5 && Math.abs(g - 65) <= 5 && Math.abs(b - 56) <= 5) ++red;
      if (Math.abs(r - 79) <= 5 && Math.abs(g - 56) <= 5 && Math.abs(b - 41) <= 5) ++blue;
    } else {
      if (r > 65 && r > 2 * g && r > 1.75 * b) ++red;
      if (b > 65 && b > 1.6 * g && b > 2 * r) ++blue;
    }
    if (r > b + 15 && r > 2 * g && b > 2 * g) ++placeholder;
  }
  return { red, blue, placeholder };
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  async function open(route) {
    const page = await browser.newPage({ viewport: { width: 780, height: 480 } });
    const endpoint = origin.replace(/^http:/, 'ws:') + route;
    const sockets = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('websocket', ws => sockets.push(ws.url()));
    await page.route('**/*', request => {
      const url = new URL(request.request().url());
      if ((url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) || url.href === endpoint)
        return request.continue();
      errors.push('unexpected non-fixture resource request');
      return request.abort();
    });
    await page.goto(origin);
    if (sameTick && route === routes[1]) await page.evaluate(() => {
      // Keep real Chromium frames, focus, Wasm and socket delivery. Override
      // only the monotonic clock supplied to the vertical sampler, so the
      // regression does not depend on host frame jitter.
      const native = window.requestAnimationFrame.bind(window);
      const clock = globalThis.carpetClock = {
        manual: false, pause: false, amount: 0, time: 0, pending: null,
      };
      window.requestAnimationFrame = callback => {
        const run = actual => {
          if (clock.pause) { native(run); return; }
          if (clock.manual) clock.time += clock.amount;
          else clock.time = actual;
          clock.amount = 0;
          const done = clock.pending;
          clock.pending = null;
          callback(clock.time);
          done?.();
        };
        return native(run);
      };
    });
    await page.evaluate(async ({ endpoint, username, floor }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      const probe = floor ? wasm.probe_eagler_local_jump : wasm.probe_eagler_local_interactive;
      globalThis.carpetDone = probe(endpoint, username).then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint, username: directInteractiveUsername, floor: route === routes[1] });
    await until(() => sessions.get(route)?.peer.keepAliveReplies === 1, 'strict carpet column bootstrap not acknowledged');
    const session = sessions.get(route);
    assert.equal(session.peer.chunkAcks, 1);
    assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
    assert.deepEqual(sockets, [endpoint]);
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
      null, { timeout: 4000 });
    assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
    return { ...session, page, canvas: page.locator('#game') };
  }
  async function aim(session, pose, frozen) {
    const next = session.peer.teleportAcks + 1;
    session.peer.sendTeleport(pose);
    await until(() => session.peer.teleportAcks === next, 'exact teleport and position echo missing');
    if (frozen) {
      const wanted = [pose.position[0], pose.position[1] + eye, pose.position[2]];
      await session.page.waitForFunction(wanted => {
        const position = document.querySelector('#game').dataset.camera?.split(';')[0].split(',').map(Number);
        return position?.every((value, i) => Math.abs(value - wanted[i]) < 0.0006);
      }, wanted, { timeout: 4000 });
    }
  }
  async function remesh(session, mutate) {
    const stats = () => session.canvas.evaluate(({ dataset }) => [
      Number(dataset.terrainRemeshSerial), Number(dataset.terrainColumnBuilds), dataset.terrainRemeshedColumns,
    ]);
    const [serial, builds] = await stats();
    mutate();
    await session.page.waitForFunction(previous => Number(document.querySelector('#game').dataset.terrainRemeshSerial) > previous,
      serial, { timeout: 4000 });
    assert.deepEqual(await stats(), [serial + 1, builds + 1, '0,0']);
  }
  async function close(session) {
    session.socket.close(1000, 'wool carpet fixture completed');
    assert.equal(await bounded(session.closed, 'loopback socket did not close'), 1000);
    assert.deepEqual(await bounded(session.page.evaluate(() => globalThis.carpetDone), 'carpet probe did not settle'),
      { ok: 'Synthetic direct EaglerX interactive session completed' });
    await session.page.close();
  }

  const ray = await open(routes[0]);
  await aim(ray, { position: [9.5, 2, 11.5], yaw: 180, pitch: 12 }, true);
  let counts;
  await until(async () => {
    counts = carpetPixels(PNG.sync.read(await ray.canvas.screenshot()));
    return counts.red > 70 && counts.blue > 70;
  }, 'both original material swatches must actually render');
  assert.equal(counts.placeholder, 0, 'strict terrain is not a magenta placeholder');
  async function hit(lane, level) {
    const count = ray.peer.rays.length;
    await aim(ray, ray.peer.aim(lane, level), true);
    await ray.canvas.click({ button: 'right' });
    await until(() => ray.peer.rays.length === count + 1, `raw carpet ${lane}/${level} hit missing`);
  }
  await hit('red', 'below');
  await hit('red', 'above');
  await hit('blue', 'below');
  await hit('blue', 'above');
  await remesh(ray, () => ray.peer.removeCarpet());
  await hit('red', 'below'); // same lower ray now reaches exact backing stone after server removal
  assert.deepEqual(ray.peer.rays, [[8, 3, 7], [8, 3 + Number(soul), 6], [10, 3, 7], [10, 3 + Number(soul), 6], [8, 3, 6]]);
  await ray.canvas.focus();
  await ray.page.keyboard.down('w');
  try { await until(() => ray.peer.movement.length > 0, 'normal canvas movement did not report'); }
  finally { await ray.page.keyboard.up('w'); }
  await close(ray);

  const floor = await open(routes[1]);
  await floor.canvas.focus();
  if (sameTick) await floor.page.evaluate(() => { carpetClock.manual = true; });
  const index = floor.peer.movement.length;
  await aim(floor, { position: [10.5, soul ? 2.3 : 1.4, 11.5], yaw: 180, pitch: 0 }, false);
  const landed = (start, y) => floor.peer.movement.slice(start).find(pose =>
    pose.onGround && Math.abs(pose.x - 10.5) < 0.001 && Math.abs(pose.z - 11.5) < 0.001 &&
    Math.abs(pose.y - y) < 0.0003);
  const step = ms => bounded(floor.page.evaluate(ms => new Promise(resolve => {
    carpetClock.amount = ms;
    carpetClock.pending = resolve;
    carpetClock.pause = false;
  }), ms), 'manual Chromium frame never reached the renderer');
  if (sameTick) {
    await until(async () => (await floor.canvas.getAttribute('data-camera'))?.startsWith('10.500,3.020'),
      'authoritative drop anchor did not reach the camera before sampled ticks');
    // At 1.4 feet Y, three 50ms ticks land on the carpet. The final frame
    // leaves about 39ms in the accumulator, so a short next frame can step again.
    await step(50);
    await step(50);
    await step(89);
  }
  const onCarpet = await until(() => landed(index, 1 + top), 'feet never rested on the exact fixture floor');
  const removalMarker = floor.peer.movement.length;
  if (sameTick) {
    const before = await floor.canvas.evaluate(canvas => [
      Number(canvas.dataset.terrainRemeshSerial), Number(canvas.dataset.terrainColumnBuilds),
    ]);
    await floor.page.evaluate(() => { carpetClock.pause = true; });
    floor.peer.removeCarpet();
    floor.peer.keepAlive();
    await until(() => floor.peer.keepAliveReplies === 2, 'floor removal heartbeat fence missing');
    // The old and new wire poses are both grounded. This succeeds only if
    // the client sends the 1/16 drop despite the usual 45ms movement throttle.
    // Use 12ms, not exactly 11ms: fractional RAF rounding around the 50ms
    // accumulator boundary could otherwise leave this frame a fraction short.
    await step(12);
    const settled = await floor.canvas.evaluate(canvas => ({
      camera: canvas.dataset.camera, grounded: canvas.dataset.grounded,
      mesh: [Number(canvas.dataset.terrainRemeshSerial), Number(canvas.dataset.terrainColumnBuilds),
        canvas.dataset.terrainRemeshedColumns],
      focused: document.hasFocus() && document.activeElement === canvas,
    }));
    assert.equal(settled.focused, true, 'test must not confuse a focus pause for missing wire');
    assert.equal(settled.grounded, 'true');
    assert.match(settled.camera, /^10\.500,2\.620,/);
    assert.deepEqual(settled.mesh, [before[0] + 1, before[1] + 1, '0,0']);
  } else {
    await remesh(floor, () => floor.peer.removeCarpet());
  }
  const onGrass = await until(() => landed(removalMarker, 1), 'authoritative floor removal did not drop the feet to grass');
  if (sameTick) {
    floor.peer.keepAlive();
    await until(() => floor.peer.keepAliveReplies === 3, 'post-landing heartbeat fence missing');
    assert.deepEqual(floor.peer.movement.slice(removalMarker), [onGrass], 'one final grounded pose only');
  }
  assert.equal(floor.peer.teleportAcks, 1, 'removal and gravity, not a second teleport, changed feet height');
  assert.ok(Math.abs(onCarpet.y - onGrass.y - top) < 0.0005);
  await close(floor);
  assert.deepEqual(errors, []);
  console.log(soul
    ? 'Chromium/WebGL2 strict soul sand: full visual/selection height with 14/16 physical support, exact authority removal.'
    : 'Chromium/WebGL2 strict wool carpet: visible red/blue, exact thin side hits versus backing stone, server removal and one-column remesh, 1/16 support to grass without teleport.', {
    colors: counts, feet: [onCarpet.y, onGrass.y],
  });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
