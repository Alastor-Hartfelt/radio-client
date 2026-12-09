// Real Chromium and packaged WASM, isolated no-auth Direct protocol-776 peer.
// Stock north-facing, left-hinged, unpowered oak door only; no model assets.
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
const path = '/fixture-passive-oak-door';
const center = 8.5;
const hinged = 8.35; // body overlaps 3/16 strip, unlike its center ray
const startZ = 11.5;
const doorZ = 8;
const witnessZ = 6;
const closedLower = 5666, closedUpper = 5658, openLower = 5664, openUpper = 5656;
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function varint(value) {
  const output = [];
  do { output.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(output);
}
function position([x, y, z]) {
  const result = Buffer.alloc(8);
  result.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return result;
}
function column() {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const y of [1, 2]) {
    packed.writeBigUInt64BE(2n << 32n, (16 * y + witnessZ) * 8);
    packed.writeBigUInt64BE(BigInt(y + 2) << 32n, (16 * y + doorZ) * 8);
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(260);
  const section = Buffer.concat([
    counts, Buffer.from([4, 5]), ...[0, 9, 1, closedLower, closedUpper].map(varint), packed, Buffer.alloc(2),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}
function openBothHalves() {
  // Section (0,0,0) and one atomic list of VarLong entries. Local position
  // packs X high/Z middle/Y low; stock raw state occupies bits 12+.
  const entry = (state, y) => varint((state << 12) | (8 << 8) | (doorZ << 4) | y);
  return Buffer.concat([Buffer.from([0x54]), Buffer.alloc(8), Buffer.from([2]),
    entry(openLower, 1), entry(openUpper, 2)]);
}

const errors = [];
const site = createServer(async ({ url }, reply) => {
  if (url === '/') return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:680px;height:440px"></canvas>',
  );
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
relay.on('connection', socket => {
  let opened = false;
  let expected = null;
  const receipts = [];
  const raw = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes), column,
    validateMovement({ x, y, z, onGround }) {
      const centerLane = Math.abs(x - center) < 0.008;
      return onGround && Math.abs(y - 1) < 0.001 &&
        (centerLane || Math.abs(x - hinged) < 0.008) &&
        z >= (opened && centerLane ? 7.29 : 9.29) && z < startZ + 0.01;
    },
    onPlayMessage(bytes) {
      assert.ok(opened && expected, 'passive door clicks must never reach the wire');
      if (bytes[0] === 0x42) {
        assert.equal(expected.hit, false, 'only one ordinary witness block action per click');
        assert.equal(bytes.length, 26);
        assert.deepEqual(bytes.subarray(0, 11),
          Buffer.concat([Buffer.from([0x42, 0]), position([8, expected.y, witnessZ]), Buffer.from([3])]),
          'open leaf must reveal the exact backing stone south face');
        const values = [11, 15, 19].map(offset => bytes.readFloatBE(offset));
        for (const [i, value] of [0.5, expected.cursorY, 1].entries())
          assert.ok(Math.abs(values[i] - value) < 0.009, 'exact backing stone cursor');
        assert.deepEqual(bytes.subarray(23), Buffer.from([0, 0, receipts.length + 1]));
        expected.hit = true;
      } else {
        assert.equal(expected.hit, true);
        assert.deepEqual(bytes, Buffer.from([0x3f, 0]), 'one main-hand swing for the ordinary backing stone only');
        receipts.push(expected.y);
        expected = null;
        peer.sendPlay(Buffer.from([4, receipts.length]));
      }
      return true;
    },
  });
  session = {
    peer, socket, receipts, raw,
    open() { assert.equal(opened, false); opened = true; peer.sendPlay(openBothHalves()); },
    backing(y, cursorY) {
      assert.ok(opened && expected === null);
      expected = { y, cursorY, hit: false };
    },
  };
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(raw.length < 128, 'excess fixture wire');
      raw.push(Buffer.from(bytes));
      peer.receive(bytes, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected passive door fixture traffic'); }
  });
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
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

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 850, height: 590 } });
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) return route.continue();
    errors.push('unexpected non-fixture request');
    return route.abort();
  });
  await page.goto(origin);
  await page.evaluate(async ({ ws, username }) => {
    const mod = await import('/pkg/radio_rust_web.js');
    await mod.default();
    globalThis.doorDone = mod.probe_eagler_local_interactive(ws, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { ws: origin.replace(/^http:/, 'ws:') + path, username: directInteractiveUsername });
  const canvas = page.locator('#game');
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-source') === 'synthetic-network', 'initial door terrain unavailable');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  async function aim(x = center, pitch = 0) {
    const next = session.peer.teleportAcks + 1;
    session.peer.sendTeleport({ position: [x, 1, startZ], yaw: 180, pitch });
    await until(async () => {
      const [position, rotation] = (await canvas.getAttribute('data-camera'))?.split(';') ?? [];
      const [cameraX, , cameraZ] = (position ?? '').split(',').map(Number);
      const angle = Number(rotation?.split(',')[1]);
      return session.peer.teleportAcks === next && Math.abs(cameraX - x) < 0.001 &&
        Math.abs(cameraZ - startZ) < 0.001 && Math.abs(Math.abs(angle) - pitch * Math.PI / 180) < 0.002;
    }, 'exact scene pose and teleport echo missing');
  }
  async function frames() {
    const ticked = await page.evaluate(() => new Promise(resolve => {
      let frame;
      const limit = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => { clearTimeout(limit); resolve(true); });
      });
    }));
    assert.equal(ticked, true, 'browser input ticks unavailable');
  }
  async function fence(nonmotion = true) {
    const count = session.peer.keepAliveReplies + 1;
    const marker = session.raw.length;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'missing signed Play heartbeat');
    if (nonmotion) assert.deepEqual(session.raw.slice(marker).map(bytes => bytes[0]), [0x1c]);
  }
  const number = async key => Number(await canvas.getAttribute('data-' + key));
  async function woodPixels() {
    const { data } = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
    let count = 0;
    for (let i = 0; i < data.length; i += 4) {
      const r = data[i], g = data[i + 1], b = data[i + 2];
      if (r > 96 && r > 1.23 * g && g > 1.37 * b && r > 1.75 * b) ++count;
    }
    return count;
  }
  async function tryPassiveLeaf(pitch, caption) {
    await aim(center, pitch);
    const revision = await number('terrain-revision');
    await canvas.click({ button: 'right' });
    await canvas.click({ button: 'left' });
    await frames();
    await fence();
    assert.deepEqual(session.receipts, [], caption);
    assert.equal(await number('terrain-revision'), revision, 'no local terrain mutation from passive clicks');
  }
  async function walk(check, label) {
    const marker = session.peer.movement.length;
    await canvas.focus();
    await page.keyboard.down('w');
    try { await until(() => session.peer.movement.slice(marker).some(check), label); }
    finally { await page.keyboard.up('w'); }
    await frames();
    await fence(false);
  }

  await aim();
  let closedPixels;
  await until(async () => (closedPixels = await woodPixels()) > 1000, 'closed stock door did not draw actual oak proxy pixels');
  await tryPassiveLeaf(0, 'closed upper leaf intercepted both trusted clicks without sending an action');
  await tryPassiveLeaf(18, 'closed lower leaf intercepted both trusted clicks without sending an action');
  // The generic desktop probe rejects overlapping steps instead of
  // clipping to contact. Protocol Z must remain outside the 9.30 plane
  // and less than one verified (0.20) sweep step in front of it.
  const blockedAtLeaf = sample => sample.collided && sample.z >= 9.299 && sample.z < 9.50;
  await aim();
  await walk(blockedAtLeaf,
    'closed south leaf must stop the body at the fore edge plus its radius');

  // Reset to the same camera before comparing pixels and the identical ray.
  await aim();
  const serial = await number('terrain-remesh-serial');
  const builds = await number('terrain-column-builds');
  session.open();
  await until(async () => await number('terrain-remesh-serial') === serial + 1, 'atomic server update did not redraw the leaf');
  assert.equal(await number('terrain-column-builds'), builds + 1, 'both halves remesh together once');
  assert.equal(await canvas.getAttribute('data-terrain-remeshed-columns'), '0,0');
  let openPixels;
  await until(async () => {
    openPixels = await woodPixels();
    return openPixels > 100 && openPixels < closedPixels * 0.78;
  }, 'rotated open leaf must still render while moving out of the center sightline');

  for (const [pitch, y] of [[0, 2], [18, 1]]) {
    await aim(center, pitch);
    const relY = 2.62 - Math.tan(pitch * Math.PI / 180) * (startZ - witnessZ - 1) - y;
    session.backing(y, relY);
    await canvas.click({ button: 'right' });
    await until(() => session.receipts.at(-1) === y, 'open state did not disclose exact backing stone target');
    await fence();
  }
  assert.deepEqual(session.receipts, [2, 1]);
  await aim();
  await walk(sample => sample.z < 7.92 && !sample.collided,
    'authoritative open center must let the body fully cross the original door cell');
  await aim(hinged);
  await walk(blockedAtLeaf,
    'open west hinge strip must still block a body sweeping its actual narrow box');

  session.socket.close(1000, 'passive door fixture complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => globalThis.doorDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('passive door probe did not close')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  await until(() => session.peer.closed?.code === 1000, 'normal loopback close not observed');
  assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  assert.deepEqual(errors, []);
  console.log('Chromium Direct passive oak door: exact closed/open target and body edges, atomic authority, no door-action packets.',
    { closedPixels, openPixels });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
