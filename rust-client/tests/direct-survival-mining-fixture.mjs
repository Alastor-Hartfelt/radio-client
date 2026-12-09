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
const fixturePath = '/fixture-survival-mining';
const bundledToolChange = process.argv.includes('--tools-bundled');
const tools = bundledToolChange || process.argv.includes('--tools');
const woodPickaxe = 941;
const stonePickaxe = 951;
const dirt = [8, 2, 8];
const stone = [8, 2, 7];
const faces = { down: 0, south: 3 };
const primary = { button: 'left' };
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

function packedBlock([x, y, z]) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return bytes;
}
const action = (status, cell, face, sequence) =>
  Buffer.concat([Buffer.from([0x29, status]), packedBlock(cell), Buffer.from([face, sequence])]);

function terrainColumn() {
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  blocks.writeBigUInt64BE(tools ? 0x3333333233333333n : 0x2222222222222222n, (2 * 16 + 7) * 8);
  blocks.writeBigUInt64BE((tools ? 2n : 3n) << 32n, (2 * 16 + 8) * 8);
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(273);
  const section = Buffer.concat([counts, Buffer.from([4, 4, 0, 9, 1, 10]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 0x7f), section.length >> 7]),
    section, Buffer.alloc(7),
  ]);
}
const emptyInventory = Buffer.concat([Buffer.from([0x12, 0, 1, 46]), Buffer.alloc(47)]);
function toolInventory(item, revision) {
  assert.ok(item === woodPickaxe || item === stonePickaxe);
  assert.ok(revision >= 1 && revision <= 5);
  const selected = Buffer.from([1, (item & 0x7f) | 0x80, item >>> 7, 0, 0]);
  return Buffer.concat([Buffer.from([0x12, 0, revision, 46]), Buffer.alloc(36),
    selected, Buffer.alloc(10)]);
}
const startDirt = action(0, dirt, faces.south, 1);
const stopDirt = action(2, dirt, faces.south, 2);
const startStone = action(0, stone, faces.south, 3);
const abortStone = action(1, stone, faces.down, 0);
const retryStone = action(0, stone, faces.south, 4);
const swing = Buffer.from([0x3f, 0]);
const expected = [startDirt, swing, stopDirt, startStone, swing, abortStone, retryStone, swing, abortStone];
const toolExpected = [
  action(0, dirt, faces.south, 1), swing, action(1, dirt, faces.down, 0),
  action(0, dirt, faces.south, 2), swing, action(2, dirt, faces.south, 3),
  action(0, stone, faces.south, 4), swing, action(2, stone, faces.south, 5),
];
const toolPhases = [
  'wood-held', 'wood-held', 'tool-changed',
  'stone-tool-held', 'stone-tool-held', 'stone-tool-acked',
  'wood-retry-held', 'wood-retry-held', 'wood-retry-acked',
];

const failures = [];
const server = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas><button id="outside">Outside fixture canvas</button>',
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
  let phase = 'unarmed';
  let startAckAt;
  let survivalOffered = false;
  const packets = [];
  const peer = createDirectInteractivePeer({
    column: terrainColumn,
    send(bytes) {
      if (!survivalOffered && bytes[0] === 0x31) {
        assert.deepEqual(bytes.subarray(-9), Buffer.from([1, 0xff, 0, 1, 0, 0, 0x3f, 0, 0]));
        bytes = Buffer.from(bytes);
        bytes[bytes.length - 9] = 0; // Authoritative Survival, not the default Creative fixture.
        survivalOffered = true;
      }
      socket.send(bytes);
    },
    onPlayMessage(bytes) {
      const index = packets.length;
      const phaseByPacket = [
        'dirt-held', 'dirt-held', 'dirt-acked', 'stone-held', 'stone-held', 'stone-released',
        'stone-focus-held', 'stone-focus-held', 'stone-focus-lost',
      ];
      assert.equal(phase, (tools ? toolPhases : phaseByPacket)[index],
        'unexpected action, early STOP or stale packet after release or hand change');
      assert.deepEqual(bytes, (tools ? toolExpected : expected)[index], 'one exact raw Direct Player Action or main-hand swing');
      const minStopMs = tools ? ({ 5: 520, 8: 1040 })[index] : index === 2 ? 650 : undefined;
      if (minStopMs !== undefined) assert.ok(performance.now() - startAckAt >= minStopMs,
        'STOP cannot inherit progress or precede the acknowledged continuation ticks');
      packets.push(Buffer.from(bytes));
      return true;
    },
  });
  session = {
    peer, socket, packets,
    offer() {
      assert.equal(phase, 'unarmed');
      assert.ok(survivalOffered);
      peer.sendPlay(emptyInventory);
    },
    aimDirt() { phase = 'dirt-held'; },
    acknowledgeDirtStart() {
      assert.equal(packets.length, 2);
      phase = 'dirt-acked';
      startAckAt = performance.now();
      peer.sendPlay(Buffer.from([0x04, 1]));
    },
    acknowledgeDirtStop() {
      assert.equal(packets.length, 3);
      phase = 'idle';
      peer.sendPlay(Buffer.from([0x04, 2]));
    },
    removeDirt() {
      assert.equal(phase, 'idle');
      peer.sendPlay(Buffer.concat([Buffer.from([0x08]), packedBlock(dirt), Buffer.from([0])]));
    },
    aimStone() { phase = 'stone-held'; },
    acknowledgeStoneStart() {
      assert.equal(packets.length, 5);
      peer.sendPlay(Buffer.from([0x04, 3]));
    },
    releaseStone() { phase = 'stone-released'; },
    retryStone() { phase = 'stone-focus-held'; },
    acknowledgeRetry() {
      assert.equal(packets.length, 8);
      peer.sendPlay(Buffer.from([0x04, 4]));
    },
    focusLost() { phase = 'stone-focus-lost'; },
    giveTool(item, rev) {
      assert.ok(tools && survivalOffered);
      peer.sendPlay(toolInventory(item, rev));
    },
    bundleRestoreWood() {
      assert.ok(bundledToolChange);
      const delimiter = Buffer.from([0x00]);
      peer.sendPlay(delimiter);
      peer.sendPlay(toolInventory(stonePickaxe, 2));
      peer.sendPlay(toolInventory(woodPickaxe, 3));
      peer.sendPlay(delimiter);
    },
    toolPhase(value) { assert.ok(tools); phase = value; },
    acknowledgeTool(sequence) {
      assert.ok(tools);
      startAckAt = performance.now();
      peer.sendPlay(Buffer.from([0x04, sequence]));
    },
    removeStone(cell) {
      assert.ok(tools && (cell === dirt || cell === stone));
      peer.sendPlay(Buffer.concat([Buffer.from([0x08]), packedBlock(cell), Buffer.from([0])]));
    },
  };
  socket.on('error', error => failures.push(error.message));
  socket.on('message', (data, binary) => {
    try { peer.receive(data, binary); }
    catch (error) { failures.push(error.message); socket.close(1002, 'unexpected survival mining packet'); }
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
// Actual compositor pixels, not simply a wire receipt or revision counter.
function changedPixels(before, after) {
  assert.deepEqual([before.width, before.height], [after.width, after.height]);
  let count = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    if ([0, 1, 2].some(channel => Math.abs(before.data[i + channel] - after.data[i + channel]) > 24)) ++count;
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
    if (typeof mod.probe_eagler_local_mining_fixture !== 'function') throw new Error('mining fixture export unavailable');
    globalThis.miningDone = mod.probe_eagler_local_mining_fixture(url, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { username: directInteractiveUsername, url: origin.replace(/^http:/, 'ws:') + fixturePath });
  const canvas = page.locator('#game');
  const revision = async () => Number(await canvas.getAttribute('data-terrain-revision'));
  const screenshot = async () => PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network', 'initial mining terrain unavailable');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  const fence = async () => {
    const count = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'missing exact Play heartbeat response');
  };
  const inputTicks = async () => {
    const ticked = await page.evaluate(() => new Promise(resolve => {
      let frame;
      const timeout = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => { clearTimeout(timeout); resolve(true); });
      });
    }));
    assert.ok(ticked, 'trusted held input did not reach a browser input frame');
  };
  const position = await canvas.boundingBox();
  assert.ok(position);
  await page.mouse.move(position.x + position.width / 2, position.y + position.height / 2);
  await canvas.focus();

  // Hold a genuine primary press through more than one input tick before
  // delivering inventory; a quick down/up in one animation frame proves less.
  await canvas.evaluate(element => element.addEventListener('pointerdown', event => {
    globalThis.firstMiningPress = [event.isTrusted, event.pointerType, event.button];
  }, { once: true, capture: true }));
  await page.mouse.down(primary);
  try {
    assert.deepEqual(await page.evaluate(() => globalThis.firstMiningPress), [true, 'mouse', 0]);
    await inputTicks();
    await fence();
    assert.equal(session.packets.length, 0);
  } finally { await page.mouse.up(primary); }
  if (tools) {
    async function give(item, serverRevision) {
      session.giveTool(item, serverRevision);
      await fence();
      const bar = page.locator('#fixture-hotbar');
      await until(async () => (await bar.textContent()).includes(`[1: item ${item} ×1]`),
        'server-confirmed selected tool not visible');
    }
    await give(woodPickaxe, 1);
    const initialRevision = await revision();
    const initialPixels = await screenshot();
    session.toolPhase('wood-held');
    await page.mouse.down(primary);
    try {
      await until(() => session.packets.length === 2, 'wood pickaxe did not start the first stone target');
      session.acknowledgeTool(1);
      // Exceed stone's 600ms completion threshold but not wood's 1150ms.
      // A tool-agnostic 12-tick timer would produce an unexpected STOP here.
      await delay(825);
      await fence();
      assert.equal(session.packets.length, 2, 'wood cannot complete at stone speed');
      session.toolPhase('tool-changed');
      if (bundledToolChange) {
        // No intermediate final UI state: the same wood pickaxe is restored
        // in one Play bundle, but the original held attempt must stay spent.
        session.bundleRestoreWood();
        await fence();
        assert.match(await page.locator('#fixture-hotbar').textContent(), /\[1: item 941 ×1\]/);
      } else {
        await give(stonePickaxe, 2);
      }
      await until(() => session.packets.length === 3, 'authoritative replacement did not ABORT the wood attempt');
      await inputTicks();
      await fence();
      assert.equal(session.packets.length, 3, 'same physically held primary must not rearm with the newly selected tool');
    } finally { await page.mouse.up(primary); }
    assert.equal(await revision(), initialRevision);
    assert.equal(changedPixels(initialPixels, await screenshot()), 0, 'tool swap/ABORT cannot alter terrain');

    async function finish(tool, began, before, sequence, target, prior, pixels) {
      session.toolPhase(began);
      await page.mouse.down(primary);
      try {
        await until(() => session.packets.length === before + 2, 'fresh trusted hold did not start tool mining');
        session.toolPhase(tool);
        session.acknowledgeTool(sequence);
        await until(() => session.packets.length === before + 3, 'tool did not STOP while primary remained held');
        session.toolPhase('tool-finished');
        session.acknowledgeTool(sequence + 1);
        await fence();
        assert.equal(await revision(), prior, 'tool STOP ACK cannot change authoritative terrain');
        assert.equal(changedPixels(pixels, await screenshot()), 0, 'tool STOP ACK cannot remove pixels');
      } finally { await page.mouse.up(primary); }
      session.removeStone(target);
      await until(async () => await revision() > prior &&
        changedPixels(pixels, await screenshot()) > 200, 'only separately sent AIR should remove stone pixels');
    }
    if (bundledToolChange) await give(stonePickaxe, 4);
    await finish('stone-tool-acked', 'stone-tool-held', 3, 2, dirt, initialRevision, initialPixels);
    await give(woodPickaxe, bundledToolChange ? 5 : 3);
    const secondRevision = await revision();
    const secondPixels = await screenshot();
    await finish('wood-retry-acked', 'wood-retry-held', 6, 4, stone, secondRevision, secondPixels);
    assert.deepEqual(session.packets, toolExpected);
  } else {
    session.offer();
    await fence();
    const baselineRevision = await revision();
    const dirtPixels = await screenshot();

    session.aimDirt();
    await page.mouse.down(primary);
    await until(() => session.packets.length === 2, 'trusted dirt press did not emit one START and swing');
    await delay(820); // Longer than allowed dirt continuation while START is not yet ACKed.
    await fence();
    assert.equal(session.packets.length, 2, 'unacknowledged START cannot advance into STOP');
    session.acknowledgeDirtStart();
    await until(() => session.packets.length === 3, 'held acknowledged dirt did not emit STOP');
    session.acknowledgeDirtStop();
    await page.mouse.up(primary);
    await fence();
    assert.equal(await revision(), baselineRevision, 'START and STOP ACKs cannot alter authoritative terrain');
    assert.equal(changedPixels(dirtPixels, await screenshot()), 0, 'ACK alone must not remove visible dirt');

    session.removeDirt();
    await until(async () => await revision() > baselineRevision &&
      changedPixels(dirtPixels, await screenshot()) > 200, 'only explicit AIR should reveal stone behind the dirt');
    const stoneRevision = await revision();
    const stonePixels = await screenshot();

    session.aimStone();
    await page.mouse.down(primary);
    await until(() => session.packets.length === 5, 'fresh press did not retarget visible stone and swing');
    session.acknowledgeStoneStart();
    await fence();
    session.releaseStone();
    await page.mouse.up(primary);
    await until(() => session.packets.length === 6, 'early release did not emit exact ABORT/DOWN/seq0');
    await delay(250);
    await fence();
    assert.deepEqual(session.packets, expected.slice(0, 6));
    assert.equal(await revision(), stoneRevision, 'early release must not change the stone');
    assert.equal(changedPixels(stonePixels, await screenshot()), 0, 'cancelled stone remains visibly intact');

    session.retryStone();
    await page.mouse.down(primary);
    try {
      await until(() => session.packets.length === 8, 'new native press did not use next sequence after ABORT');
      session.acknowledgeRetry();
      await fence();
      await canvas.evaluate(element => element.addEventListener('blur', event => {
        globalThis.miningBlurTrusted = event.isTrusted;
      }, { once: true }));
      session.focusLost();
      await page.locator('#outside').focus();
      assert.equal(await page.evaluate(() => globalThis.miningBlurTrusted), true, 'browser-generated focus loss');
      await until(() => session.packets.length === 9, 'focus lost with primary held did not abort exactly once');
      await canvas.focus();
      await inputTicks();
      await fence();
      assert.deepEqual(session.packets, expected, 'refocusing must not reuse the same physically held primary');
    } finally { await page.mouse.up(primary); }
    await inputTicks();
    await fence();
    assert.deepEqual(session.packets, expected, 'release after focus abort cannot send a second ABORT');
    assert.equal(await revision(), stoneRevision, 'focus interruption must not change the stone');
    assert.equal(changedPixels(stonePixels, await screenshot()), 0, 'focus-interrupted stone remains visibly intact');

  }

  await page.keyboard.down('w');
  try { await until(() => session.peer.movement.length > 0, 'trusted movement after mining not observed'); }
  finally { await page.keyboard.up('w'); }
  await fence();
  session.socket.close(1000, 'survival mining fixture complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => globalThis.miningDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('mining probe did not retire')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  await until(() => session.peer.closed?.code === 1000, 'normal Direct close not observed');
  assert.deepEqual(failures, []);
  console.log(tools
    ? `Chromium Direct stone mining verifies authoritative ${bundledToolChange ? 'bundled tool restoration' : 'tool handoff'}, distinct pickaxe timing, and authority-only terrain.`
    : 'Chromium Direct survival mining verifies ACK-gated dirt completion, authority-only terrain, and early stone ABORT.');
} finally {
  await browser?.close();
  for (const socket of wsServer.clients) socket.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
