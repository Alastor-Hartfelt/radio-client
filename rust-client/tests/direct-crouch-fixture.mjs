// Isolated Chromium + packaged WASM. This is not a vanilla movement oracle.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function vint(number) {
  const bytes = [];
  do {
    bytes.push((number & 127) | (number > 127 ? 128 : 0));
    number >>>= 7;
  } while (number);
  return Buffer.from(bytes);
}
function lowRoof() {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; z++) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const z of [7, 8, 9]) {
    // Verified dry top stone slab: a roof at y=2.5 above a y=1 floor.
    packed.writeBigUInt64BE((2n << 28n) | (2n << 32n), (2 * 16 + z) * 8);
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(262);
  const section = Buffer.concat([counts, Buffer.from([4, 3, 0, 9]), vint(13397), packed, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), vint(section.length), section, Buffer.alloc(7)]);
}
const errors = [];
const site = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>',
  );
  if (!files.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
site.on('upgrade', (request, socket, head) => {
  if (request.url !== '/fixture-crouch' || session ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  const masks = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes),
    column: lowRoof,
    validateMovement: ({ x, y, z }) =>
      Math.abs(x - 8) < 0.015 && Math.abs(y - 1) < 0.001 && z >= 3 && z < 12.02,
    onPlayMessage(body) {
      if (body[0] !== 0x2b) return false;
      assert.equal(body.length, 2, 'only keyboard intent bits, independently of feet positions');
      assert.ok([0, 1, 0x20, 0x21].includes(body[1]));
      assert.ok(masks.length < 24);
      masks.push(body[1]);
      return true;
    },
  });
  session = { masks, socket, peer };
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (data, binary) => {
    try { peer.receive(data, binary); }
    catch (error) { errors.push(error.message); socket.close(1002, 'unexpected crouch fixture traffic'); }
  });
});
async function until(check, label) {
  const end = performance.now() + 4800;
  while (!await check()) {
    assert.deepEqual(errors, []);
    if (performance.now() > end) assert.fail(label);
    await delay(10);
  }
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
const ws = origin.replace(/^http:/, 'ws:') + '/fixture-crouch';
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 760, height: 530 } });
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) return route.continue();
    errors.push('unexpected non-fixture resource request');
    return route.abort();
  });
  await page.goto(origin);
  await page.evaluate(async ({ ws, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.crouchDone = wasm.probe_eagler_local_crouch(ws, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { ws, username: directInteractiveUsername });
  const canvas = page.locator('#game');
  const pose = async () => (await canvas.getAttribute('data-camera'))?.split(';')[0].split(',').map(Number) ?? [];
  const stance = () => canvas.getAttribute('data-preview-stance');
  await until(() => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1, 'terrain not ready');
  await canvas.focus();
  await until(async () => (await stance()) === 'standing' &&
    (await pose())[1] === 2.62 && await canvas.getAttribute('data-grounded') === 'true', 'standing anchor unavailable');
  await page.keyboard.down('w');
  try {
    await until(() => session.peer.movement.some(s => s.collided && s.onGround), 'standing body did not hit the roof');
  } finally { await page.keyboard.up('w'); }
  const wall = session.peer.movement.find(s => s.collided);
  assert.ok(wall.z > 10.295 && wall.z < 10.31, 'standing stops one body radius outside roof');
  await page.keyboard.down('ShiftLeft');
  await until(async () => (await stance()) === 'crouching' && (await pose())[1] === 2.27, 'crouch eye did not render');
  await page.keyboard.down('w');
  try {
    await until(() => session.peer.movement.some(s => s.z < 9.5 && !s.collided && s.onGround), 'crouched body did not enter the roof');
  } finally { await page.keyboard.up('w'); }
  await page.keyboard.up('ShiftLeft');
  await until(() => session.masks.at(-1) === 0, 'release did not clear the wire Shift bit');
  await delay(120);
  assert.equal(await stance(), 'crouching', 'release while under the roof cannot claim standing clearance');
  assert.equal((await pose())[1], 2.27);
  const correctedZ = (await pose())[2] + 0.04;
  session.peer.sendTeleport({ position: [8, 1, correctedZ], yaw: 180, pitch: 0 });
  await until(async () => session.peer.teleportAcks === 1 &&
    Math.abs((await pose())[2] - correctedZ) < 0.001, 'authoritative feet correction did not reach the camera');
  assert.equal(await stance(), 'crouching', 'ordinary correction under the verified roof preserves crouch');
  assert.equal((await pose())[1], 2.27);
  await page.keyboard.down('w');
  try {
    await until(async () => (await stance()) === 'standing' &&
      (await pose())[1] === 2.62 && (await pose())[2] < 6.71, 'leaving the roof did not restore standing eye');
  } finally { await page.keyboard.up('w'); }
  assert.ok(session.peer.movement.length > 8 && session.peer.movement.every(s => Math.abs(s.y - 1) < 0.001),
    'camera moves by 0.35 blocks without altering any wire feet Y');
  // Browser input completion is not a server receipt. Wait for the
  // neutral report, then order all preceding reports through a heartbeat.
  const expectedMasks = [1, 0, 0x20, 0x21, 0x20, 0, 1, 0];
  await until(() => session.masks.length >= expectedMasks.length, 'final neutral keyboard report did not reach peer');
  const replies = session.peer.keepAliveReplies;
  session.peer.keepAlive();
  await until(() => session.peer.keepAliveReplies === replies + 1, 'final input heartbeat fence missing');
  assert.deepEqual([...session.masks], expectedMasks);
  assert.deepEqual(errors, []);
  session.socket.close(1000, 'crouch fixture complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => globalThis.crouchDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('crouch fixture did not close')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  assert.equal(await stance(), null, 'old owner relinquishes crouch state on the canvas');
  console.log('Chromium Direct crouch fits verified roof, keeps wire feet at 1, and stands only after clearing it.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
