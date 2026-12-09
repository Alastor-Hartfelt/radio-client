// Packaged Chromium, trusted desktop W, synthetic no-auth Direct v5 / 776.
// The server seeds the scene and one anchor, never supplies an ascent.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1', html = '/local-half-step.html', path = '/local-direct-half-step';
const cases = new Map([
  ['slab', { raw: 13333, ceiling: false }], // Exact dry bottom oak slab, local [0, 0.5].
  ['legacy', { raw: 13333, ceiling: false }],
  ['top', { raw: 13331, ceiling: false }], // Dry top oak slab, occupied [0.5, 1].
  ['cube', { raw: 1, ceiling: false }], // Full stone.
  ['ceiling', { raw: 13333, ceiling: true }],
  ['unloaded', { raw: 13333, ceiling: false }],
]);
const scenario = process.argv[2] ?? 'slab';
const variant = cases.get(scenario);
assert.ok(variant, 'choose slab, legacy, top, cube, ceiling or unloaded');
const expectAscent = scenario === 'slab', front = 10;
const unloaded = scenario === 'unloaded';
// The initial AABB is resident. The shallow diagonal meets the x=16
// column seam at almost the same instant as the ledge's z=10 front face.
const anchor = { position: [unloaded ? 15.6 : 8.5, 1, 12], yaw: unloaded ? 183.4 : 180, pitch: 8 };
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function varint(value) {
  const bytes = [];
  do { bytes.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}
function column() {
  const palette = [...new Set([0, 9, variant.raw, 1])];
  const packed = Buffer.alloc(2048);
  let nonempty = 0;
  for (let y = 0; y < 16; ++y) for (let z = 0; z < 16; ++z) {
    let word = 0n;
    for (let x = 0; x < 16; ++x) {
      const floor = y === 0;
      const strip = unloaded ? x >= 14 : x >= 7 && x <= 9;
      const ledge = y === 1 && (z === 8 || z === 9) && strip;
      const lintel = variant.ceiling && y === 3 && (z === 9 || z === 10) && strip;
      const state = floor ? 9 : ledge ? variant.raw : lintel ? 1 : 0;
      word |= BigInt(palette.indexOf(state)) << BigInt(x * 4);
      nonempty += Number(state !== 0);
    }
    packed.writeBigUInt64BE(word, (16 * y + z) * 8);
  }
  const count = Buffer.alloc(4);
  count.writeUInt16BE(nonempty);
  const section = Buffer.concat([
    count, Buffer.from([4, palette.length]), ...palette.map(varint), packed, Buffer.alloc(2),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}
const errors = [];
const site = createServer(async ({ url }, reply) => {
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
site.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
const near = (a, b, tolerance = 0.001) => Math.abs(a - b) < tolerance;
relay.on('connection', socket => {
  const wire = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes), column,
    validateMovement({ x, y, z, onGround, collided }) {
      const atStart = near(x, 8) && near(y, 1) && near(z, 12);
      if (atStart) return onGround && !collided;
      const laneX = unloaded ? x >= 15.599 && x <= 15.701 : near(x, 8.5);
      const inLane = laneX && z <= 12.01 && z > 8.15;
      if (!inLane || !onGround) return false;
      if (near(y, 1)) return z >= front + 0.299;
      return expectAscent && near(y, 1.5) && !collided && z <= front + 0.303;
    },
  });
  session = { peer, socket, wire };
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(wire.length < 130, 'unexpected sustained Play packet activity');
      wire.push(Buffer.from(bytes));
      peer.receive(bytes, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected half-step fixture traffic'); }
  });
  socket.on('error', error => errors.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); } catch (error) { errors.push(error.message); }
  });
});
async function until(check, label) {
  const end = performance.now() + 4200;
  do {
    assert.deepEqual(errors, [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}
async function painted(canvas) {
  const { data } = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
  let grass = 0, ledge = 0, placeholder = 0;
  for (let i = 0; i < data.length; i += 4) {
    const r = data[i], g = data[i + 1], b = data[i + 2];
    if (g > 65 && g > r * 1.21 && g > b * 1.19) ++grass;
    if (variant.raw === 1 ? r > 80 && near(r, g, 17) && near(g, b, 20)
      : r > 70 && r > 1.19 * g && g > 1.29 * b) ++ledge;
    if (r > 80 && r > g * 2 && b > g * 2) ++placeholder;
  }
  return grass > 500 && ledge > 120 && placeholder === 0;
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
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
    const probe = legacy ? wasm.probe_eagler_local_interactive : wasm.probe_eagler_local_half_step;
    globalThis.stepDone = probe(endpoint, 'Radio').then(ok => ({ ok }), error => ({ error: String(error) }));
    globalThis.stepKeys = [];
    for (const name of ['keydown', 'keyup']) document.addEventListener(name, event =>
      stepKeys.push([name, event.code, event.isTrusted]), true);
  }, { endpoint, legacy: scenario === 'legacy' });
  const canvas = page.locator('#game');
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network',
  'packaged Direct session did not render its exact network terrain');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  session.peer.sendTeleport(anchor);
  await until(async () => session.peer.teleportAcks === 1 &&
    (await canvas.getAttribute('data-camera'))?.startsWith(anchor.position[0].toFixed(3) + ',2.620,12.000;'),
  'strict spawn anchor and exact raw acknowledgement missing');
  await until(() => painted(canvas), 'fixture did not show actual ledge and grass pixels without placeholders');

  await canvas.focus();
  if (scenario !== 'legacy') await until(async () => await canvas.getAttribute('data-grounded') === 'true',
    'the starting floor must first be sampled at the focused authoritative anchor');
  const start = session.peer.movement.length;
  await page.keyboard.down('w');
  try {
    if (expectAscent) {
      await until(() => session.peer.movement.slice(start).some(({ y, z }) => near(y, 1.5) && z < 9.72),
        'held W did not raise the feet exactly one half block and continue on top without Space');
    } else if (unloaded) {
      await until(async () => await canvas.getAttribute('data-residency-blocked') === 'true' &&
        session.peer.movement.slice(start).some(({ x, z }) => x > 15.68 && z < 10.49),
      'diagonal approach must reach the actual unloaded neighbor at the slab front');
    } else {
      await until(() => session.peer.movement.slice(start).some(({ z, collided }) => z < 10.52 && collided),
        'held W did not reach the expected geometric obstruction');
    }
  } finally { await page.keyboard.up('w'); }

  const heartbeat = session.peer.keepAliveReplies + 1;
  session.peer.keepAlive();
  await until(() => session.peer.keepAliveReplies === heartbeat, 'exact signed heartbeat fence missing');
  const samples = session.peer.movement.slice(start);
  assert.ok(samples.some(({ y, z }) => near(y, 1) && z > 10.40 && z < 11.99), 'actual level ground approach absent');
  const actualSteps = samples.filter((sample, i) => i !== 0 && sample.y - samples[i - 1].y > 0.25);
  if (expectAscent) {
    assert.equal(actualSteps.length, 1, 'one immediate ascent, no extra vertical transition');
    const step = actualSteps[0];
    assert.ok(near(step.y, 1.5) && step.onGround && !step.collided, 'raw first raised pose must be exactly +0.5, grounded and clear');
    assert.equal(samples.filter(sample => near(sample.y, step.y, 1e-6) && near(sample.z, step.z, 1e-6)).length, 1,
      'do not duplicate the initial raised pose on the wire');
    assert.ok((await canvas.getAttribute('data-camera'))?.startsWith('8.500,3.120,'),
      'compositor camera and wire must both be at the raised support');
  } else {
    assert.equal(actualSteps.length, 0, 'the ordinary route or obstruction must not apply partial/optimistic ascent');
    assert.ok(samples.every(({ y, z }) => near(y, 1) && z >= 10.299));
  }
  assert.equal(session.peer.teleportAcks, 1, 'no teleport or movement helper supplied ascent');
  assert.deepEqual(await page.evaluate(() => stepKeys), [['keydown', 'KeyW', true], ['keyup', 'KeyW', true]]);
  assert.deepEqual(sockets, [endpoint]);
  session.socket.close(1000, 'local half-step fixture complete');
  await until(() => session.peer.closed?.code === 1000, 'transport did not close cleanly');
  assert.deepEqual(await page.evaluate(() => stepDone), { ok: 'Synthetic direct EaglerX interactive session completed' });
  console.log(`Packaged Chromium half-step ${scenario}: ${expectAscent ? 'one grounded +0.5 wire ascent and continued walking' : 'verified level collision only'}.`);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
