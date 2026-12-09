// Real Chromium / packaged Wasm / synthetic no-auth Direct v5/776 only.
// Two separate authoritative blocks. No tool or block state invented locally.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1', html = '/local-durability-mining.html', path = '/local-direct-durability-mining';
const interrupt = process.argv.includes('--interrupt');
const front = [8, 2, 8], back = [8, 2, 7];
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function packed([x, y, z]) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return bytes;
}
const action = (status, cell, face, sequence) =>
  Buffer.concat([Buffer.from([0x29, status]), packed(cell), Buffer.from([face, sequence])]);
const swing = Buffer.from([0x3f, 0]);
const expected = [action(0, front, 3, 1), swing, action(2, front, 3, 2),
  action(0, back, 3, 3), swing, interrupt ? action(1, back, 0, 0) : action(2, back, 3, 4)];
const cleanTool = Buffer.concat([Buffer.from([0x12, 0, 1, 46]), Buffer.alloc(36),
  Buffer.from('01b7070000', 'hex'), Buffer.alloc(10)]);
// Set Container Slot; menu 0; state 2; signed BE slot 36; count 1, raw item
// 951, one component addition and zero removals; DAMAGE component 3 = 1.
const wearOne = Buffer.from('140002002401b70701000301', 'hex');
function worn(state, damage) {
  return Buffer.from([0x14, 0, state, 0, 36, 1, 0xb7, 7, 1, 0, 3, damage]);
}
assert.deepEqual(worn(2, 1), wearOne);
function column() {
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  // Dirt behind the front cube makes the real pixels distinct around a
  // second, independently resident stone; its removal exposes the sky.
  blocks.writeBigUInt64BE(0x3333333233333333n, (2 * 16 + 7) * 8);
  blocks.writeBigUInt64BE(2n << 32n, (2 * 16 + 8) * 8);
  const count = Buffer.alloc(4);
  count.writeUInt16BE(273);
  const section = Buffer.concat([count, Buffer.from([4, 4, 0, 9, 1, 10]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 0x7f), section.length >> 7]), section, Buffer.alloc(7)]);
}

const errors = [];
const server = createServer(async ({ url }, reply) => {
  if (url === html) return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>');
  if (!mime.has(url)) return reply.writeHead(404).end();
  try {
    const body = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': mime.get(url) }).end(body);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
server.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  let survival = false;
  let allowed = 0;
  let ackAt = 0;
  const traffic = [];
  let total = 0;
  let walking = false;
  const peer = createDirectInteractivePeer({
    column,
    send(bytes) {
      if (!survival && bytes[0] === 0x31) {
        assert.deepEqual(bytes.subarray(-9), Buffer.from([1, 0xff, 0, 1, 0, 0, 0x3f, 0, 0]));
        bytes = Buffer.from(bytes);
        bytes[bytes.length - 9] = 0; // Server-declared Survival.
        survival = true;
      }
      socket.send(bytes);
    },
    validateMovement({ x, y, z, onGround, collided }) {
      return walking && Math.abs(x - 8) < 0.002 && Math.abs(y - 1) < 0.002 &&
        z > 10.5 && z < 12 && onGround && !collided;
    },
    onPlayMessage(bytes) {
      const i = traffic.length;
      assert.ok(i < allowed, 'unexpected inventory packet, premature STOP, or stale held press replay');
      assert.deepEqual(bytes, expected[i], 'exact raw START/Swing/STOP or ABORT for its own cell');
      if (i === 2 || (i === 5 && !interrupt)) {
        assert.ok(performance.now() - ackAt >= 520, 'no inherited time: 12 continuation ticks only after START acknowledgement');
      }
      traffic.push(Buffer.from(bytes));
      return true;
    },
  });
  session = {
    peer, socket, traffic,
    offer() {
      assert.ok(survival);
      peer.sendPlay(cleanTool);
      peer.sendPlay(Buffer.from([0x69, 0])); // Fresh selected slot is also server authority.
    },
    allowWalking() { assert.equal(traffic.length, 6); walking = true; },
    allowTo(value) { assert.ok(value > allowed && value <= expected.length); allowed = value; },
    ack(value) {
      if (value === 1 || value === 3) ackAt = performance.now();
      peer.sendPlay(Buffer.from([0x04, value]));
    },
    air(cell) { peer.sendPlay(Buffer.concat([Buffer.from([0x08]), packed(cell), Buffer.from([0])])); },
  };
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(++total < 96, 'excess fixture packet activity');
      peer.receive(bytes, binary);
    }
    catch (error) { errors.push(error.message); socket.close(1002, 'unexpected mining fixture traffic'); }
  });
  socket.on('error', error => errors.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});
async function until(check, label) {
  const end = performance.now() + 4000;
  do {
    assert.deepEqual(errors.slice(), [], label);
    if (await check()) return;
    await delay(10);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}
function changed(before, after) {
  assert.deepEqual([before.width, before.height], [after.width, after.height]);
  let pixels = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    if ([0, 1, 2].some(c => Math.abs(before.data[i + c] - after.data[i + c]) > 24)) ++pixels;
  }
  return pixels;
}

await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, host, resolve); });
const origin = `http://${host}:${server.address().port}`;
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext({ viewport: { width: 760, height: 540 } });
  const sockets = [];
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === endpoint) route.connectToServer();
    else { errors.push('unexpected route'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === html || mime.has(url.pathname))) return route.continue();
    errors.push('unexpected resource');
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(origin + html);
  await page.evaluate(async endpoint => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.miningDone = wasm.probe_eagler_local_durability_mining(endpoint, 'Radio')
      .then(ok => ({ ok }), error => ({ error: String(error) }));
    globalThis.contacts = [];
    for (const name of ['pointerdown', 'pointerup']) document.getElementById('game').addEventListener(name, e =>
      contacts.push([name, e.isTrusted, e.pointerType, e.button]), true);
  }, endpoint);
  const canvas = page.locator('#game');
  const revision = async () => Number(await canvas.getAttribute('data-terrain-revision'));
  const pixels = async () => PNG.sync.read(await canvas.screenshot({ timeout: 3300 }));
  const fence = async () => {
    const count = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'signed Play keepalive missing');
  };
  const inputTicks = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() =>
    requestAnimationFrame(resolve))));
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network', 'validated mining terrain missing');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  const box = await canvas.boundingBox();
  assert.ok(box);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await canvas.focus();
  session.offer();
  await fence();
  const firstRev = await revision(), firstView = await pixels();
  let firstDifference, secondDifference;
  session.allowTo(2);
  await page.mouse.down({ button: 'left' });
  try {
    await until(() => session.traffic.length === 2, 'trusted fresh clean-tool press did not emit START and Swing');
    await delay(660);
    await fence();
    assert.equal(session.traffic.length, 2, 'before START ACK there can be no STOP despite held time');
    session.allowTo(3);
    session.ack(1);
    await until(() => session.traffic.length === 3, 'clean stone pickaxe did not STOP on real acknowledged hold');
    session.ack(2);
    await fence();
    assert.equal(await revision(), firstRev);
    assert.equal(changed(firstView, await pixels()), 0, 'STOP and ACK alone cannot change actual pixels');
    session.air(front);
    await until(async () => await revision() > firstRev && (firstDifference = changed(firstView, await pixels())) > 200,
      'only separately sent authoritative AIR may reveal the second stone');
    await fence();
    assert.equal(session.traffic.length, 3, 'first physical hold must not relatch on the revealed stone');
  } finally { await page.mouse.up({ button: 'left' }); }

  await page.mouse.down({ button: 'left' });
  try {
    await inputTicks();
    await fence();
    assert.equal(session.traffic.length, 3, 'a different physical press still cannot open the pending-wear fence');
    session.peer.sendPlay(wearOne);
    await fence();
    await inputTicks();
    await delay(675);
    await fence();
    assert.equal(session.traffic.length, 3, 'same denied primary may not relatch after wear authorizes a new hold');
  } finally { await page.mouse.up({ button: 'left' }); }

  const secondRev = await revision(), secondView = await pixels();
  session.allowTo(5);
  await page.mouse.down({ button: 'left' });
  try {
    await until(() => session.traffic.length === 5, 'fresh physical press with server-worn exact stone pickaxe must start next target');
    session.ack(3);
    if (interrupt) {
      session.allowTo(6);
      session.peer.sendPlay(Buffer.from([0]));
      session.peer.sendPlay(worn(3, 2));
      session.peer.sendPlay(worn(4, 1));
      session.peer.sendPlay(Buffer.from([0]));
      await until(() => session.traffic.length === 6, 'changed then restored damage inside bundle must ABORT the existing hold');
      await delay(675);
      await fence();
      assert.equal(await revision(), secondRev);
      assert.equal(changed(secondView, await pixels()), 0, 'ABORT cannot mutate the second target');
    } else {
      session.allowTo(6);
      await until(() => session.traffic.length === 6, 'server-worn stone pickaxe did not STOP on its fresh timed hold');
      session.ack(4);
      await fence();
      assert.equal(await revision(), secondRev);
      assert.equal(changed(secondView, await pixels()), 0, 'second exact STOP and ACK cannot remove the target');
      session.air(back);
      await until(async () => await revision() > secondRev && (secondDifference = changed(secondView, await pixels())) > 200,
        'second stone only disappears after separate authoritative block update');
    }
  } finally { await page.mouse.up({ button: 'left' }); }
  await inputTicks();
  await fence();
  assert.deepEqual(session.traffic, expected);
  assert.deepEqual(await page.evaluate(() => contacts),
    Array.from({ length: 6 }, (_, i) => [i % 2 ? 'pointerup' : 'pointerdown', true, 'mouse', 0]));
  assert.equal(session.peer.teleportAcks, 0, 'one server login anchor, no action-making teleports');
  assert.deepEqual(sockets, [endpoint]);
  session.allowWalking();
  await canvas.focus();
  await page.keyboard.down('w');
  try { await until(() => session.peer.movement.length > 0, 'post-mining trusted normal Play movement missing'); }
  finally { await page.keyboard.up('w'); }
  await fence();
  session.socket.close(1000, 'durability mining fixture complete');
  await until(() => session.peer.closed?.code === 1000, 'clean fixture socket close missing');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => miningDone),
      delay(4000, null, { signal: abort.signal }).then(() => assert.fail('durability mining fixture did not retire')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  assert.deepEqual(errors, []);
  console.log(interrupt ? 'Chromium: committed damage change and restore ABORT held stone mining without replay.'
    : 'Chromium: two separate stone mines with one exact server-applied durability update between fresh trusted holds.',
  { firstDifference, secondDifference });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
