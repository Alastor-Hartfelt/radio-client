// Synthetic-only witness for an explicitly scoped Direct v5/Java 26.2
// right-click placement. The peer is not Minestom or an official proxy.
// Expected private Wasm seam: probe_eagler_local_creative_place(proxyPort)
// accepts only the exact fixture page below and fixed RadioFixture profile.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { test } from 'node:test';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const HOST = '127.0.0.1';
const PAGE = '/local-direct-creative-place.html';
const JS = '/pkg/radio_rust_web.js';
const WASM = '/pkg/radio_rust_web_bg.wasm';
const BINDING = 'probe_eagler_local_creative_place';
const RESULT = 'Direct loopback one-shot creative placement completed';
const SUPPORT = Buffer.from('0000020000008000', 'hex'); // [8,0,8], face Up.
const PLACE = Buffer.from('08000002000000800101', 'hex'); // [8,1,8] → raw STONE 1.
const ACK = Buffer.from([4, 1]);
const SWING = Buffer.from([0x3f, 0]);
const fullName = Buffer.from('RadioFixture'), simpleName = Buffer.from('Radio');
const finiteNear = (a, b, tolerance) => Number.isFinite(a) && Math.abs(a - b) <= tolerance;

function assertPlacement(bytes) {
  assert.equal(bytes.length, 26, 'exact one unframed Use Item On packet');
  assert.deepEqual(bytes.subarray(0, 11),
    Buffer.concat([Buffer.from([0x42, 0]), SUPPORT, Buffer.from([1])]),
    'main hand, exact support position and Up face');
  const [x, y, z] = [11, 15, 19].map(at => bytes.readFloatBE(at));
  assert.ok(finiteNear(x, 0.5, 0.01) && y === 1 && finiteNear(z, 0.49, 0.04),
    'finite ray cursor on the expected area of the stone top');
  assert.deepEqual(bytes.subarray(23), Buffer.from([0, 0, 1]), 'outside block/border, sequence one');
}

function column() {
  // Floor y=0 is stone. Both blocks at x=8,z=8 are initially air, leaving
  // a real path between y=1/2 wall stacks that placement will obstruct.
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; z++) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const y of [1, 2]) packed.writeBigUInt64BE(0x110111n << 20n, (y * 16 + 8) * 8);
  const section = Buffer.concat([Buffer.from([1, 10, 0, 0, 4, 2, 0, 1]), packed, Buffer.alloc(2)]);
  const length = Buffer.from([0x80 | (section.length & 127), section.length >> 7]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), length, section, Buffer.alloc(7)]);
}
const inventory = Buffer.from([0x12, 0, 1, 46, ...Array(36).fill(0), 1, 1, 0, 0, ...Array(10).fill(0)]);
const selection = Buffer.from([0x69, 0]);

if (process.argv.includes('--wire-only')) {
  test('independent 776 placement grammar rejects unrelated or malformed actions', () => {
    const exact = Buffer.alloc(26);
    Buffer.concat([Buffer.from([0x42, 0]), SUPPORT, Buffer.from([1])]).copy(exact);
    [0.5, 1, 0.49].forEach((n, i) => exact.writeFloatBE(n, 11 + 4 * i));
    exact[25] = 1;
    assertPlacement(exact);
    for (const [at, replacement] of [[0, 0x29], [1, 1], [8, 0x81], [10, 3], [23, 1], [24, 1], [25, 2]]) {
      const wrong = Buffer.from(exact); wrong[at] = replacement;
      assert.throws(() => assertPlacement(wrong));
    }
    const nan = Buffer.from(exact); nan.writeFloatBE(NaN, 11);
    assert.throws(() => assertPlacement(nan));
    assert.throws(() => assertPlacement(exact.subarray(0, -1)));
    assert.deepEqual(PLACE, Buffer.concat([Buffer.from([8]), SUPPORT.subarray(0, 7), Buffer.from([1, 1])]));
    assert.equal(inventory[3], 46);
    assert.deepEqual(inventory.subarray(40, 44), Buffer.from([1, 1, 0, 0]));
    const wireColumn = column();
    const state = (x, y, z) => Number(
      wireColumn.readBigUInt64BE(20 + (y * 16 + z) * 8) >> BigInt(x * 4) & 15n);
    assert.equal(state(8, 0, 8), 1, 'exact support is resident stone');
    assert.equal(state(8, 1, 8), 0, 'destination begins as resident air');
    assert.equal(state(8, 2, 8), 0, 'headroom exists before placement');
    for (const x of [5, 6, 7, 9, 10]) {
      assert.equal(state(x, 1, 8), 1);
      assert.equal(state(x, 2, 8), 1);
    }
  });
} else if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const { chromium } = await import('playwright');
  const { PNG } = await import('pngjs');
  const { WebSocketServer } = await import('ws');
  let origin, endpoint, browser, socket, peer, fault;
  let connects = 0, placements = 0, swings = 0, ackSent = 0, stoneSent = 0, fenceSent = 0, fenceEcho = 0;
  let armed = false;
  const proxy = createServer((_, response) => response.writeHead(404).end());
  const server = createServer(async (request, response) => {
    if (!origin || request.socket.remoteAddress !== HOST || request.method !== 'GET' ||
        request.headers.host !== new URL(origin).host) return response.writeHead(403).end();
    if (request.url === PAGE) {
      return response.writeHead(200, {
        'Content-Type': 'text/html; charset=utf-8',
        'Content-Security-Policy': `default-src 'none'; style-src 'unsafe-inline'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' ${endpoint}; base-uri 'none'`,
      }).end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:640px;height:400px;display:block"></canvas>');
    }
    if (request.url !== JS && request.url !== WASM) return response.writeHead(404).end();
    try {
      const body = await readFile(new URL('../site' + request.url, import.meta.url));
      assert.ok(body.length > 0 && body.length <= 16 * 1024 * 1024);
      response.writeHead(200, { 'Content-Type': request.url === JS ? 'text/javascript' : 'application/wasm' }).end(body);
    } catch { response.writeHead(500).end(); }
  });
  server.on('connect', (_, connection) => connection.destroy());
  server.on('upgrade', (_, connection) => connection.destroy());
  const relay = new WebSocketServer({ noServer: true, perMessageDeflate: false, maxPayload: 4096 });
  proxy.on('upgrade', (request, connection, head) => {
    if (connects || request.socket.remoteAddress !== HOST || request.url !== '/' ||
        request.method !== 'GET' || request.headers.origin !== origin ||
        request.headers.host !== new URL(endpoint).host || request.headers.cookie !== undefined ||
        request.headers.authorization !== undefined) {
      fault ??= 'unexpected synthetic upgrade';
      connection.destroy();
      return;
    }
    ++connects;
    relay.handleUpgrade(request, connection, head, client => { socket = client; attach(); });
  });

  function attach() {
    peer = createDirectInteractivePeer({
      column,
      validateMovement({ x, y, z, yaw, pitch, onGround }) {
        return finiteNear(x, 8.5, 0.01) && finiteNear(y, 1, 0.01) &&
          finiteNear(Math.abs(yaw), 180, 0.01) && finiteNear(pitch, 22, 0.01) &&
          z >= 9.29 && z <= 12.51 && (!stoneSent || onGround);
      },
      send(bytes) {
        if (peer.trace.length === 2 && bytes[0] === 5) {
          bytes = Buffer.concat([Buffer.from([5, fullName.length]), fullName, bytes.subarray(7)]);
        } else if (bytes[0] === 0x48) {
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8.5, 3);
          bytes.writeDoubleBE(12.5, 19);
          bytes.writeFloatBE(22, 55);
        }
        socket.send(bytes);
      },
      onPlayMessage(bytes) {
        if (bytes[0] === 0x2d) {
          assert.deepEqual(bytes, Buffer.from([0x2d, 0x71, 0x18, 0, ++fenceEcho]));
          assert.ok(fenceEcho <= fenceSent);
        } else if (bytes[0] === 0x42) {
          assert.ok(armed && placements++ === 0 && swings === 0);
          assertPlacement(bytes);
        } else if (bytes.equals(SWING)) {
          assert.equal(placements, 1);
          assert.equal(++swings, 1);
        } else {
          return false; // no creative inventory edit, dig, selection, chat or other writes
        }
        return true;
      },
    });
    socket.on('error', () => { fault ??= 'synthetic socket error'; });
    socket.on('message', (wire, binary) => {
      try {
        assert.ok(binary);
        let bytes = wire;
        const n = peer.trace.length;
        if (n === 0) {
          assert.deepEqual(bytes.subarray(-fullName.length - 2), Buffer.concat([Buffer.from([0, fullName.length]), fullName]));
          bytes = Buffer.concat([bytes.subarray(0, -fullName.length - 1), Buffer.from([simpleName.length]), simpleName]);
        } else if (n === 1) {
          assert.deepEqual(bytes, Buffer.concat([Buffer.from([4, fullName.length]), fullName, Buffer.alloc(6)]));
          bytes = Buffer.concat([Buffer.from([4, simpleName.length]), simpleName, Buffer.alloc(6)]);
        } else if (n === 8 && bytes[0] === 0x1f) {
          assert.equal(bytes.length, 34);
          assert.deepEqual([1, 9, 17].map(at => bytes.readDoubleBE(at)), [8.5, 1, 12.5]);
          assert.equal(bytes.readFloatBE(29), 22);
          bytes = Buffer.from(bytes);
          bytes.writeDoubleBE(8, 1); bytes.writeDoubleBE(12, 17); bytes.writeFloatBE(0, 29);
        }
        peer.receive(bytes, binary);
      } catch (error) {
        fault ??= 'synthetic wire: ' + error.message;
        socket.close(1002);
      }
    });
  }

  async function until(check, description, ms = 4000) {
    const limit = performance.now() + ms;
    while (performance.now() < limit) {
      assert.equal(fault, undefined);
      if (await check()) return;
      await delay(15);
    }
    assert.fail(description);
  }
  async function fence() {
    peer.sendPlay(Buffer.from([0x3d, 0x71, 0x18, 0, ++fenceSent]));
    await until(() => fenceEcho === fenceSent, 'exact Play pong fence');
  }

  try {
    proxy.listen(0, HOST); server.listen(0, HOST);
    await Promise.all([once(proxy, 'listening'), once(server, 'listening')]);
    origin = `http://${HOST}:${server.address().port}`;
    endpoint = `ws://${HOST}:${proxy.address().port}/`;
    browser = await chromium.launch({ args: [
      `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
      '--disable-background-networking', '--disable-component-update', '--disable-quic', '--disable-sync',
      '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
    ] });
    const context = await browser.newContext({ viewport: { width: 690, height: 465 }, serviceWorkers: 'block' });
    const page = await context.newPage();
    let seenSockets = 0;
    page.on('websocket', ws => {
      if (++seenSockets !== 1 || ws.url() !== endpoint) fault ??= 'unexpected browser WebSocket';
    });
    page.on('pageerror', () => { fault ??= 'unexpected browser script error'; });
    const allowed = new Set([PAGE, JS, WASM, '/favicon.ico'].map(path => origin + path));
    await context.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      fault ??= 'unexpected browser HTTP request'; return route.abort();
    });
    await page.goto(origin + PAGE, { timeout: 4000 });
    await page.evaluate(async ({ binding, port }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      if (typeof wasm[binding] !== 'function') throw new Error('Scoped private placement binding not built');
      globalThis.localPlacementResult = null;
      wasm[binding](port).then(
        ok => { globalThis.localPlacementResult = { ok }; },
        error => { globalThis.localPlacementResult = { error: String(error) }; },
      );
      globalThis.fixturePointerTrace = [];
      for (const kind of ['pointerdown', 'pointerup']) document.querySelector('#game').addEventListener(kind,
        e => globalThis.fixturePointerTrace.push([kind, e.isTrusted, e.button, e.pointerType]), true);
    }, { binding: BINDING, port: proxy.address().port });
    const canvas = page.locator('#game');
    const tick = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const photo = () => canvas.screenshot({ timeout: 2500 });
    const rev = () => canvas.getAttribute('data-terrain-revision');
    const camera = () => canvas.getAttribute('data-camera');
    await until(async () => peer?.chunkAcks === 1 && peer.keepAliveReplies === 1 &&
      Number(await canvas.getAttribute('data-vertices')) > 0 &&
      await page.locator('#status').getAttribute('data-renderer') === 'webgl2', 'actual initial column');
    await canvas.focus();
    await canvas.click({ button: 'right' }); // trusted, but no authoritative held stack yet
    await tick(); await fence();
    assert.deepEqual([placements, swings], [0, 0]);
    peer.sendPlay(inventory);
    await fence();
    await canvas.click({ button: 'right' }); // stack alone is not the explicit server-selected slot
    await tick(); await fence();
    assert.deepEqual([placements, swings], [0, 0]);
    peer.sendPlay(selection);
    await fence();
    await canvas.click({ button: 'left' });
    await canvas.dispatchEvent('pointerdown', { pointerId: 1, isPrimary: true, pointerType: 'mouse', button: 2, buttons: 2 });
    await canvas.dispatchEvent('pointerup', { pointerId: 1, isPrimary: true, pointerType: 'mouse', button: 2, buttons: 0 });
    await tick(); await fence();
    assert.deepEqual([placements, swings], [0, 0]);
    const beforeRevision = await rev(), beforeCamera = await camera(), before = await photo();
    armed = true;
    await canvas.click({ button: 'right' });
    await until(() => placements === 1 && swings === 1, 'one exact trusted placement and swing');
    peer.sendPlay(ACK); ++ackSent;
    await fence();
    await tick();
    assert.equal(await rev(), beforeRevision, 'ACK alone cannot place');
    assert.equal(await camera(), beforeCamera);
    assert.deepEqual(PNG.sync.read(await photo()).data, PNG.sync.read(before).data, 'ACK alone cannot change pixels');
    peer.sendPlay(PLACE); ++stoneSent;
    await fence();
    await until(async () => await rev() !== beforeRevision, 'authoritative target update did not change terrain');
    const p = PNG.sync.read(before), q = PNG.sync.read(await photo());
    assert.deepEqual([q.width, q.height], [p.width, p.height]);
    let changed = 0, center = 0;
    for (let y = 0; y < p.height; y++) for (let x = 0; x < p.width; x++) {
      const offset = (y * p.width + x) * 4;
      if (![0, 1, 2].some(c => Math.abs(p.data[offset + c] - q.data[offset + c]) > 12)) continue;
      ++changed;
      if (Math.abs(x - p.width / 2) < 36 && Math.abs(y - p.height / 2) < 36) ++center;
    }
    assert.ok(changed > 350 && center > 80, 'authoritative obstruction should visibly occupy the aimed area');
    assert.equal(await camera(), beforeCamera, 'view must not move while comparing exact update');
    await canvas.click({ button: 'right' }); // spent one shot; not allowed even on a fresh press
    await tick(); await fence();
    assert.deepEqual([connects, seenSockets, placements, swings, ackSent, stoneSent], [1, 1, 1, 1, 1, 1]);
    assert.ok((await page.evaluate(() => fixturePointerTrace)).some(event =>
      event[0] === 'pointerup' && event[1] && event[2] === 2 && event[3] === 'mouse'));
    await page.keyboard.down('w');
    try {
      await until(() => peer.movement.some(m => m.collided && m.onGround && m.z >= 9.29 && m.z < 9.55),
        'fresh trusted motion did not collide with the newly placed stone');
    } finally { await page.keyboard.up('w'); }
    let completion;
    await until(async () => {
      completion = await page.evaluate(() => localPlacementResult);
      return completion != null;
    }, 'bounded placement fixture did not complete');
    assert.deepEqual(completion, { ok: RESULT });
    assert.equal(fault, undefined);
    console.log('Synthetic packaged Direct: one trusted stone placement, ACK-only silence, visible authoritative obstruction and grounded collision.');
  } finally {
    await browser?.close();
    socket?.terminate();
    await new Promise(resolve => relay.close(resolve));
    for (const service of [server, proxy]) if (service.listening) {
      service.closeAllConnections();
      await new Promise(resolve => service.close(resolve));
    }
  }
}
