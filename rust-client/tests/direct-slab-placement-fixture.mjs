// Synthetic no-auth Direct EaglerX v5 / Java 26.2, packaged Rust/Wasm only.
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
const fixturePath = '/fixture-stone-slab-creative';
const support = [8, 0, 10];
const slab = [8, 1, 10];
const feet = [8.5, 1, 12];
const topFace = 1;
const slabItem = Buffer.from([0xb7, 0x02]); // Item registry: stone_slab = 311.
const dryLower = Buffer.from([0xd7, 0x68]); // Block state registry: dry bottom stone slab = 13399.
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

function packedBlock([x, y, z]) {
  const result = Buffer.alloc(8);
  result.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return result;
}
function terrainColumn() {
  const packed = Buffer.alloc(2048);
  let count = 0;
  for (let y = 0; y < 16; ++y) {
    for (let z = 0; z < 16; ++z) {
      let word = 0n;
      for (let x = 0; x < 16; ++x) {
        // Grass floor, stone side-face test wall, one stone support below the slab.
        const stone = (x === 8 && y === 0 && z === 10) || (z === 7 && y >= 1 && y <= 3);
        const index = stone ? 2 : y === 0 ? 1 : 0;
        word |= BigInt(index) << BigInt(4 * x);
        if (index) ++count;
      }
      packed.writeBigUInt64BE(word, (16 * y + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(count);
  const section = Buffer.concat([counts, Buffer.from([4, 3, 0, 9, 1]), packed, Buffer.alloc(2)]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 0x7f), section.length >> 7]),
    section, Buffer.alloc(7),
  ]);
}
function inventory() {
  const slots = Array.from({ length: 46 }, (_, index) => index === 36 ?
    Buffer.concat([Buffer.from([2]), slabItem, Buffer.from([0, 0])]) : Buffer.from([0]));
  return Buffer.concat([Buffer.from([0x12, 0, 1, 46]), ...slots, Buffer.from([0])]);
}

const failures = [];
const server = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>',
  );
  if (!mime.has(url)) return response.writeHead(404).end();
  try {
    response.writeHead(200, { 'Content-Type': mime.get(url) })
      .end(await readFile(new URL('../site' + url, import.meta.url)));
  } catch { response.destroy(); }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
server.on('upgrade', (request, socket, head) => {
  if (session || request.url !== fixturePath || request.headers.origin !== `http://${host}:${server.address().port}`) {
    socket.destroy();
    return;
  }
  wsServer.handleUpgrade(request, socket, head, ws => wsServer.emit('connection', ws));
});
wsServer.on('connection', socket => {
  let offered = false;
  let placed = false;
  let armed;
  const actions = [];
  const acknowledged = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes),
    column: terrainColumn,
    validateMovement: ({ x, y, z }) => Math.abs(x - 8.5) < 0.015 &&
      Math.abs(y - 1) < 0.001 && z >= 11.2 && z < 12.01,
    onPlayMessage(message) {
      assert.ok(offered && armed && armed.sequence === actions.length + (armed.sent ? 0 : 1),
        'no block request is permitted in negative or unarmed phases');
      if (message[0] === 0x3f) {
        assert.ok(armed.sent && !armed.swing, 'one swing must follow each block action');
        assert.deepEqual(message, Buffer.from([0x3f, 0]), 'exact raw main hand swing');
        armed.swing = true;
        return true;
      }
      assert.equal(armed.sent, false, 'only one block request per action');
      if (armed.sequence === 2) {
        assert.ok(placed, 'creative removal requires an authoritative slab');
        assert.deepEqual(message, Buffer.concat([
          Buffer.from([0x29, 0]), packedBlock(slab), Buffer.from([topFace, 2]),
        ]), 'exact raw creative Start Destroy on the authoritative slab top');
      } else {
        assert.equal(placed, false, 'cannot merge into an occupied slab');
        assert.equal(message.length, 26, 'one raw Use Item On packet');
        assert.deepEqual(message.subarray(0, 11),
          Buffer.concat([Buffer.from([0x42, 0]), packedBlock(support), Buffer.from([topFace])]),
          'main hand, stone support, and exact top face');
        const cursor = [11, 15, 19].map(offset => message.readFloatBE(offset));
        assert.ok(cursor.every((value, i) => Number.isFinite(value) && value >= 0 && value <= 1 &&
          Math.abs(value - [0.5, 1, 0.38][i]) < 0.02), 'ray hits near the center of the exact stone support');
        assert.deepEqual(message.subarray(23), Buffer.from([0, 0, armed.sequence]), 'flags and consecutive sequence');
      }
      armed.sent = true;
      actions.push(message[0]);
      return true;
    },
  });
  session = {
    peer, socket, actions, acknowledged,
    offer() { assert.equal(offered, false); offered = true; peer.sendPlay(inventory()); },
    arm(sequence) {
      assert.equal(armed, undefined);
      assert.equal(acknowledged.length, sequence - 1);
      armed = { sequence, sent: false, swing: false };
    },
    get completeAction() { return armed?.swing === true; },
    authorize() {
      assert.ok(armed?.sent && armed.swing, 'never synthesize authority for an unobserved action');
      placed = armed.sequence !== 2;
      peer.sendPlay(Buffer.concat([Buffer.from([0x08]), packedBlock(slab), placed ? dryLower : Buffer.from([0])]));
      peer.sendPlay(Buffer.from([0x04, armed.sequence]));
      acknowledged.push(armed.sequence);
      armed = undefined;
    },
  };
  socket.on('error', error => failures.push(error.message));
  socket.on('message', (data, binary) => {
    try { peer.receive(data, binary); }
    catch (error) { failures.push(error.message); socket.close(1002, 'unexpected creative slab fixture traffic'); }
  });
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { failures.push(error.message); }
  });
});

async function until(check, message) {
  const deadline = performance.now() + 4800;
  do {
    assert.deepEqual(failures, [], message);
    if (await check()) return;
    await delay(10);
  } while (performance.now() < deadline);
  assert.deepEqual(failures, [], message);
  assert.fail(message);
}
// The cyan placement guide can legitimately appear/disappear without changing
// terrain. Ignore pixels from either guide and measure actual compositor color.
function changedTerrainPixels(before, after) {
  assert.deepEqual([before.width, before.height], [after.width, after.height]);
  const guide = (bytes, i) => bytes[i] < 95 && bytes[i + 1] > bytes[i] + 25 &&
    bytes[i + 2] > bytes[i] + 25 && bytes[i + 2] >= bytes[i + 1] - 12;
  let count = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    if (guide(before.data, i) || guide(after.data, i)) continue;
    if ([0, 1, 2].some(component => Math.abs(before.data[i + component] - after.data[i + component]) > 16)) ++count;
  }
  return count;
}

await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, host, resolve); });
const origin = `http://${host}:${server.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 760, height: 530 } });
  page.on('pageerror', error => failures.push(error.message));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || mime.has(url.pathname))) return route.continue();
    failures.push('unexpected non-fixture request');
    return route.abort();
  });
  await page.goto(origin);
  await page.evaluate(async ({ url, username }) => {
    const mod = await import('/pkg/radio_rust_web.js');
    await mod.default();
    globalThis.slabPlacementDone = mod.probe_eagler_local_placement(url, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { username: directInteractiveUsername, url: origin.replace(/^http:/, 'ws:') + fixturePath });
  const canvas = page.locator('#game');
  const label = () => canvas.getAttribute('data-placement-outline');
  const revision = async () => Number(await canvas.getAttribute('data-terrain-revision'));
  const screenshot = async () => PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
  const hit = button => canvas.click({ button, position: { x: 320, y: 200 } });
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network', 'initial terrain unavailable');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  const fence = async () => {
    const count = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'missing exact Play heartbeat response');
  };
  const look = async pitch => {
    const count = session.peer.teleportAcks + 1;
    session.peer.sendTeleport({ position: feet, yaw: 180, pitch });
    await until(async () => {
      const [position, rotation] = (await canvas.getAttribute('data-camera'))?.split(';') ?? [];
      const pitchRadians = Number(rotation?.split(',')[1]);
      return session.peer.teleportAcks === count && Number(position?.split(',')[0]) === feet[0] &&
        Math.abs(Math.abs(pitchRadians) - pitch * Math.PI / 180) < 0.002;
    }, 'exact absolute eye pose and wire echo unavailable');
  };
  const assertHeld = async () => assert.match(await page.locator('#fixture-hotbar').textContent(), /\[1: item 311 ×2\]/);
  const assertNoRightClick = async expected => {
    await hit('right');
    const ticked = await page.evaluate(() => new Promise(resolve => {
      let frame;
      const timer = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => { clearTimeout(timer); resolve(true); });
      });
    }));
    assert.ok(ticked, 'allow requested input to reach the rendering loop before its wire fence');
    await fence();
    assert.equal(session.actions.length, expected, 'ineligible right click must not send an action');
  };

  session.offer();
  await until(async () => /\[1: item 311 ×2\]/.test(await page.locator('#fixture-hotbar').textContent()),
    'missing authoritative two-slab stack');
  await look(0); // An unobstructed side-face hit on the verified stone wall.
  await assertNoRightClick(0); // Stone slabs must not accept the side-placement fallback.

  await look(45);
  await until(async () => await label() === slab.join(','), 'top face did not offer a dry bottom stone slab');
  const empty = await screenshot();
  let full;
  for (const sequence of [1, 2, 3]) {
    const prior = await revision();
    const before = sequence === 2 ? full : empty;
    session.arm(sequence);
    await hit(sequence === 2 ? 'left' : 'right');
    await until(() => session.completeAction, 'expected exact action and one swing');
    await fence();
    assert.equal(await revision(), prior, 'locally requested action cannot change terrain');
    assert.equal(changedTerrainPixels(before, await screenshot()), 0, 'no optimistic slab pixels');
    await assertHeld();

    session.authorize();
    await until(async () => {
      if (await revision() <= prior || (await label() === slab.join(',')) !== (sequence === 2)) return false;
      const observed = await screenshot();
      if (sequence === 2) return changedTerrainPixels(empty, observed) === 0 &&
        changedTerrainPixels(full, observed) > 200;
      if (changedTerrainPixels(empty, observed) < 200) return false;
      if (sequence === 3 && changedTerrainPixels(full, observed) !== 0) return false;
      full = observed;
      return true;
    }, 'only the authoritative state should add, remove, and restore the actual slab image');
    await assertHeld();

    if (sequence === 1) {
      await assertNoRightClick(1); // Aim at the slab's own top; merging is outside this slice.
      assert.equal(changedTerrainPixels(full, await screenshot()), 0);
    }
  }

  assert.deepEqual(session.actions, [0x42, 0x29, 0x42]);
  assert.deepEqual(session.acknowledged, [1, 2, 3]);
  await canvas.focus();
  // Turn level before proving ordinary interactive completion after the actions.
  await look(0);
  await page.keyboard.down('w');
  try { await until(() => session.peer.movement.some(sample => sample.z < 11.98), 'trusted movement not observed'); }
  finally { await page.keyboard.up('w'); }
  await fence();
  session.socket.close(1000, 'creative slab fixture complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => globalThis.slabPlacementDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('placement probe did not retire')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  await until(() => session.peer.closed?.code === 1000, 'normal Direct close not observed');
  assert.deepEqual(failures, []);
  console.log('Chromium Direct creative stone slab places, removes, and places with exact authority and unchanged hand count.');
} finally {
  await browser?.close();
  for (const socket of wsServer.clients) socket.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
