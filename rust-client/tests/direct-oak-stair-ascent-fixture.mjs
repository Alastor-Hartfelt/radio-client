// Actual packaged Chromium, native W, local synthetic Direct v5/776 only.
// The peer supplies immutable test terrain and one anchor; never a lift.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1', html = '/local-stair-ascent.html', path = '/local-direct-stair-ascent';
const scenario = process.argv[2] ?? 'stair';
assert.ok(['stair', 'legacy', 'cube', 'ceiling', 'backward', '--bundled'].includes(scenario), 'unknown stair ascent scenario');
const bundled = scenario === '--bundled', ascending = scenario === 'stair' || bundled;
const reverse = scenario === 'backward', cube = scenario === 'cube';
const anchor = { position: [8.5, 1, reverse ? 7 : 12], yaw: reverse ? 0 : 180, pitch: 8 };
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const near = (a, b, e = 0.001) => Math.abs(a - b) < e;
function varint(value) {
  const bytes = [];
  do { bytes.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}
function column() {
  // Floor y0 throughout; one exact dry north/bottom straight stair at
  // (8,1,9), its lower south tread z9.5..10 and its upper north z9..9.5.
  // Full stone at y1 northward forms a continuous raised patio at foot y2.
  const palette = [0, 9, 1, 3918];
  const blocks = Buffer.alloc(2048);
  let nonempty = 0;
  for (let y = 0; y < 16; ++y) for (let z = 0; z < 16; ++z) {
    let word = 0n;
    for (let x = 0; x < 16; ++x) {
      const run = x >= 7 && x <= 9;
      const step = !bundled && y === 1 && x === 8 && z === 9;
      const plateau = !bundled && !reverse && run && y === 1 && z >= 5 && z <= 8;
      const ceiling = scenario === 'ceiling' && run && y === 3 && z >= 9 && z <= 10;
      const idx = y === 0 ? 1 : step ? (cube ? 2 : 3) : plateau || ceiling ? 2 : 0;
      word |= BigInt(idx) << BigInt(x * 4);
      nonempty += Number(idx !== 0);
    }
    blocks.writeBigUInt64BE(word, (16 * y + z) * 8);
  }
  const count = Buffer.alloc(4);
  count.writeUInt16BE(nonempty);
  const section = Buffer.concat([
    count, Buffer.from([4, palette.length]), ...palette.map(varint), blocks, Buffer.alloc(2),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}
function staircaseUpdate() {
  const record = (x, y, z, raw) => varint((raw << 12) | (x << 8) | (z << 4) | y);
  const records = [record(8, 1, 9, 3918)];
  for (let z = 5; z <= 8; ++z) for (let x = 7; x <= 9; ++x) records.push(record(x, 1, z, 1));
  return Buffer.concat([Buffer.from([0x54]), Buffer.alloc(8), varint(records.length), ...records]);
}
const errors = [];
const server = createServer(async ({ url }, reply) => {
  if (url === html) return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:680px;height:440px"></canvas>');
  if (!files.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
server.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  let count = 0;
  let committed = !bundled;
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes), column,
    validateMovement(sample) {
      const { x, y, z, onGround, collided } = sample;
      if (!onGround) return false;
      // The old spawn can publish one grounded pose before the fixture's
      // one explicit aiming teleport; this is not part of the walk.
      if (near(x, 8) && near(y, 1) && near(z, 12)) return !collided;
      if (!near(x, 8.5)) return false;
      if (!committed) return near(y, 1) && z >= 9.4 && z <= 12.3 && !collided;
      if (reverse) return near(y, 1) && z >= 6.999 && z <= 8.701;
      if (z > 12.001) return false;
      if (near(y, 1)) return z >= 10.299;
      if (!ascending || collided) return false;
      if (near(y, 1.5)) return z <= 10.302 && z >= 9.799;
      return near(y, 2) && z <= 9.802 && z > 7.95;
    },
  });
  session = {
    peer, socket,
    stage() {
      assert.ok(bundled && !committed);
      peer.sendPlay(Buffer.from([0]));
      peer.sendPlay(staircaseUpdate());
    },
    commit() {
      assert.ok(bundled && !committed);
      committed = true;
      peer.sendPlay(Buffer.from([0]));
    },
  };
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(++count < 125, 'unexpected excess fixture traffic');
      peer.receive(bytes, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected stair-ascent fixture traffic'); }
  });
  socket.on('error', error => errors.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); } catch (error) { errors.push(error.message); }
  });
});
async function until(check, label) {
  const end = performance.now() + 4200;
  do {
    assert.deepEqual(errors.slice(), [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}
async function painted(canvas) {
  const { data } = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
  let grass = 0, stair = 0;
  for (let i = 0; i < data.length; i += 4) {
    const [r, g, b] = [data[i], data[i + 1], data[i + 2]];
    if (g > 65 && g > r * 1.21 && g > b * 1.19) ++grass;
    if (cube ? r > 80 && near(r, g, 17) && near(g, b, 20)
      : r > 70 && r > 1.19 * g && g > 1.29 * b) ++stair;
  }
  return grass > 500 && stair > 120;
}
await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, host, resolve); });
const origin = `http://${host}:${server.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext({ viewport: { width: 780, height: 550 } });
  const sockets = [];
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === endpoint) route.connectToServer();
    else { errors.push('unexpected route'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === html || files.has(url.pathname))) return route.continue();
    errors.push('unexpected resource');
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(origin + html);
  await page.evaluate(async ({ endpoint, legacy }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    const probe = legacy ? wasm.probe_eagler_local_interactive : wasm.probe_eagler_local_stair_ascent;
    globalThis.stairAscentDone = probe(endpoint, 'Radio').then(ok => ({ ok }), error => ({ error: String(error) }));
    globalThis.stairKeys = [];
    for (const name of ['keydown', 'keyup']) document.addEventListener(name, event =>
      stairKeys.push([name, event.code, event.isTrusted]), true);
  }, { endpoint, legacy: scenario === 'legacy' });
  const canvas = page.locator('#game');
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network',
  'packaged stair ascent did not reach compiled strict network terrain');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  session.peer.sendTeleport(anchor);
  await until(async () => session.peer.teleportAcks === 1 && (await canvas.getAttribute('data-camera'))
    ?.startsWith('8.500,2.620,' + anchor.position[2].toFixed(3) + ';'), 'exact authoritative aiming anchor missing');
  const scene = async () => canvas.getAttribute('data-terrain-revision');
  const initialScene = await scene();
  const fence = async () => {
    const heartbeat = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === heartbeat, 'signed Play heartbeat fence absent');
  };
  await canvas.focus();
  if (scenario !== 'legacy') await until(async () => await canvas.getAttribute('data-grounded') === 'true',
    'the renderer must sample the initial authoritative floor before walking');

  if (bundled) {
    // Traversal over the exact would-be stair while updates are pending
    // must remain level. Walk back using fresh S, no replacement teleport.
    session.stage();
    await until(async () => await canvas.getAttribute('data-bundle-open') === 'true',
      'real scene never staged the isolated Play bundle');
    async function pendingWalk(key, predicate) {
      const marker = session.peer.movement.length;
      await page.keyboard.down(key);
      try { await until(() => session.peer.movement.slice(marker).some(predicate),
        'trusted precommit terrain traversal did not reach the expected level position'); }
      finally { await page.keyboard.up(key); }
    }
    await pendingWalk('w', ({ y, z }) => near(y, 1) && z < 10.08);
    await pendingWalk('s', ({ y, z }) => near(y, 1) && z > 11.54);
    assert.equal(await scene(), initialScene, 'queued section updates cannot publish terrain or any lift');
    session.commit();
    await fence();
    await until(async () => await canvas.getAttribute('data-bundle-open') === 'false' && await scene() !== initialScene,
      'explicit bundle close must publish the exact stair and plateau');
  }
  await until(() => painted(canvas), 'actual stair/grass compositor pixels missing');
  const committedScene = await scene();
  const start = session.peer.movement.length;
  await page.keyboard.down('w');
  try {
    if (ascending) {
      await until(() => session.peer.movement.slice(start).some(({ y, z }) => near(y, 2) && z < 8.65),
        'one trusted forward hold did not ascend both committed treads and cross onto the raised plateau');
    } else {
      await until(() => session.peer.movement.slice(start).some(({ z, collided }) => collided &&
        (reverse ? z > 8.49 && z <= 8.701 : z < 10.51 && z >= 10.299)),
      'did not reach actual collision in the expected non-ascent geometry');
    }
  } finally { await page.keyboard.up('w'); }
  await fence();
  const samples = session.peer.movement.slice(start);
  const lifts = samples.filter((sample, i) => i !== 0 && sample.y - samples[i - 1].y > 0.25);
  assert.ok(samples.some(({ y, z }) => near(y, 1) &&
    (reverse ? z > 7.01 && z < 8.49 : z > 10.48 && z < 11.99)), 'real level approach missing');
  if (ascending) {
    assert.equal(lifts.length, 2, 'two independent grounded lifts, not an implicit one-block lift');
    assert.ok(near(lifts[0].y, 1.5) && lifts[0].z > 9.83 && lifts[0].z <= 10.302);
    assert.ok(near(lifts[1].y, 2) && lifts[1].z > 9.49 && lifts[1].z <= 9.802);
    assert.ok(lifts.every(({ onGround, collided }) => onGround && !collided));
    for (const lift of lifts) {
      assert.equal(samples.filter(pose => near(pose.y, lift.y, 1e-6) && near(pose.z, lift.z, 1e-6)).length,
        1, 'exact raised wire pose is not duplicated');
    }
    assert.ok((await canvas.getAttribute('data-camera'))?.startsWith('8.500,3.620,'),
      'visible eye/ground height did not settle on the raised stone plateau');
  } else {
    assert.equal(lifts.length, 0);
    assert.ok(samples.every(({ y }) => near(y, 1)), 'negative may not jump or change vertical position');
  }
  assert.equal(await scene(), committedScene, 'client cannot change the fixed terrain');
  assert.equal(session.peer.teleportAcks, 1);
  const presses = bundled ? ['KeyW', 'KeyS', 'KeyW'] : ['KeyW'];
  assert.deepEqual(await page.evaluate(() => stairKeys),
    presses.flatMap(code => [['keydown', code, true], ['keyup', code, true]]));
  assert.deepEqual(sockets, [endpoint]);
  session.socket.close(1000, 'local stair ascent fixture complete');
  await until(() => session.peer.closed?.code === 1000, 'loopback peer did not finish cleanly');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => stairAscentDone),
      delay(4000, null, { signal: abort.signal }).then(() => assert.fail('stair ascent fixture did not retire')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  assert.deepEqual(errors, []);
  console.log(`Packaged Chromium stair ${scenario}: ${ascending ? 'two separate grounded +0.5 lifts and plateau crossing' : 'verified level collision only'}.`,
    lifts.map(({ y, z }) => ({ y, z })));
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
