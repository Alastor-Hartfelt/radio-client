// Synthetic Direct v5 / Java 26.2 fixed-profile one-shot Survival stone removal.
// Never accepts an operator endpoint. The browser binding is an integration
// assumption; --wire-only exercises the independent expected vectors.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';

const HOST = '127.0.0.1', PAGE = '/local-direct-survival-stone.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const BINDING = 'probe_eagler_local_survival_stone';
const PROFILE = Buffer.from('RadioFixture'), PEER_PROFILE = Buffer.from('Radio');
const POSE = [8.5, 1, 11.5];
const POS = Buffer.from('0000020000008001', 'hex'); // (8,1,8)
const ACTIONS = ['290000000200000080010301', '3f00',
  '290100000200000080010000', '290000000200000080010302', '3f00',
  '290200000200000080010303'].map(hex => Buffer.from(hex, 'hex'));
const AIR = Buffer.concat([Buffer.from([8]), POS, Buffer.from([0])]);
const ACK = seq => Buffer.from([4, seq]);
const HELD = Buffer.from([0x69, 0]);
const INVENTORY = Buffer.from([0x12, 0, 1, 46, ...Array(36).fill(0),
  1, 0xb7, 7, 0, 0, ...Array(10).fill(0)]);
const ACK_FIRST = process.argv.includes('--ack-first');
const board = '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';

function column() {
  const blocks = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) blocks.writeBigUInt64BE(0x1111111111111111n, z * 8);
  blocks.writeBigUInt64BE(0x222222n << 20n, (16 + 8) * 8);
  blocks.writeBigUInt64BE(0x220222n << 20n, (32 + 8) * 8);
  const counters = Buffer.alloc(4);
  counters.writeUInt16BE(267);
  const section = Buffer.concat([counters, Buffer.from([4, 3, 0, 9, 1]), blocks, Buffer.alloc(2)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9),
    Buffer.from([0x80 | (section.length & 127), section.length >> 7]), section, Buffer.alloc(7)]);
}

function exactAction(index, bytes) {
  assert.ok(index < ACTIONS.length, 'replayed or additional action');
  assert.deepEqual(bytes, ACTIONS[index], 'exact one START/Swing/ABORT then a fresh START/Swing/FINISH');
}

if (process.argv.includes('--wire-only')) {
  test('independent Survival 776 action and authority vectors', () => {
    const position = Buffer.alloc(8);
    position.writeBigUInt64BE((8n << 38n) | (8n << 12n) | 1n);
    const dig = (phase, face, seq) => Buffer.concat([Buffer.from([0x29, phase]), position, Buffer.from([face, seq])]);
    [dig(0,3,1), Buffer.from([0x3f,0]), dig(1,0,0), dig(0,3,2), Buffer.from([0x3f,0]), dig(2,3,3)]
      .forEach((bytes, i) => exactAction(i, bytes));
    assert.throws(() => exactAction(2, dig(2,3,2)));
    assert.throws(() => exactAction(5, dig(2,3,2)));
    assert.throws(() => exactAction(6, dig(0,3,4)));
    assert.deepEqual(ACK(0), Buffer.from('0400', 'hex'));
    assert.deepEqual(ACK(3), Buffer.from('0403', 'hex'));
    assert.deepEqual(AIR, Buffer.from('08000002000000800100', 'hex'));
    assert.deepEqual(INVENTORY.subarray(40,45), Buffer.from('01b7070000', 'hex'));
    assert.deepEqual(INVENTORY.subarray(45), Buffer.alloc(10));
  });
} else {
  const { chromium } = await import('playwright');
  const { createDirectInteractivePeer } = await import('./direct-interactive-peer.mjs');
  const { PNG } = await import('pngjs');
  const { WebSocketServer } = await import('ws');
  let browser, socket, peer, fault, origin, endpoint;
  let connections = 0, actions = 0, fenceSent = 0, fenceReceived = 0;
  let armed = 0, secondAckTime = null, finalAck = false, finalAir = false, walk = false;
  const http = createServer(async (request, response) => {
    if (!origin || request.socket.remoteAddress !== HOST ||
        request.headers.host !== new URL(origin).host || request.method !== 'GET')
      return response.writeHead(403).end();
    if (request.url === PAGE) return response.writeHead(200, {
      'Content-Type': 'text/html; charset=utf-8',
      'Content-Security-Policy': `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src 'self' ${endpoint}; base-uri 'none'`,
    }).end(board);
    if (request.url !== JS && request.url !== WASM) return response.writeHead(404).end();
    try {
      const body = await readFile(new URL('../site' + request.url, import.meta.url));
      assert.ok(body.length > 0 && body.length <= 16 * 1024 * 1024);
      response.writeHead(200, { 'Content-Type': request.url === JS ? 'text/javascript' : 'application/wasm' }).end(body);
    } catch { response.writeHead(500).end(); }
  });
  http.on('connect', (_, client) => client.destroy());
  http.on('upgrade', (_, client) => client.destroy());
  const proxy = createServer((_, response) => response.writeHead(404).end());
  const relay = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
  proxy.on('upgrade', (request, client, head) => {
    if (connections || request.socket.remoteAddress !== HOST || request.method !== 'GET' ||
        request.url !== '/' || request.headers.origin !== origin ||
        request.headers.host !== new URL(endpoint).host || request.headers.cookie !== undefined ||
        request.headers.authorization !== undefined) {
      fault ??= 'unexpected synthetic upgrade';
      client.destroy();
      return;
    }
    ++connections;
    relay.handleUpgrade(request, client, head, accepted => {
      socket = accepted;
      peer = createDirectInteractivePeer({
        column,
        send(bytes) {
          if (peer.trace.length === 2 && bytes[0] === 5) {
            bytes = Buffer.concat([Buffer.from([5, PROFILE.length]), PROFILE, bytes.subarray(7)]);
          } else if (bytes[0] === 0x31) {
            bytes = Buffer.from(bytes);
            assert.deepEqual(bytes.subarray(-9), Buffer.from([1, 0xff, 0, 1, 0, 0, 0x3f, 0, 0]));
            bytes[bytes.length - 9] = 0; // declared Survival, not Creative
          } else if (bytes[0] === 0x48 && bytes.length === 63) {
            bytes = Buffer.from(bytes);
            POSE.forEach((value, i) => bytes.writeDoubleBE(value, 3 + 8*i));
            bytes.writeFloatBE(22, 55);
          }
          socket.send(bytes);
        },
        validateMovement({ x, y, z, yaw, pitch, onGround }) {
          if (Math.abs(x - 8.5) > .015 || Math.abs(y - 1) > .015 ||
              Math.abs(Math.abs(yaw) - 180) > .015 || Math.abs(pitch - 22) > .015) return false;
          return walk ? finalAck && finalAir && onGround && z >= 7 && z <= 11.52
            : Math.abs(z - 11.5) < .015;
        },
        onPlayMessage(bytes) {
          if (bytes[0] === 0x2d) {
            assert.deepEqual(bytes, Buffer.from([0x2d, 0x63, 0x17, 0, ++fenceReceived]));
            assert.ok(fenceReceived <= fenceSent);
            return true;
          }
          if (bytes[0] !== 0x29 && bytes[0] !== 0x3f) return false;
          assert.ok(armed > actions, 'untrusted, premature, duplicate, or unarmed dig');
          exactAction(actions, bytes);
          if (actions === 5) assert.ok(secondAckTime !== null && performance.now() - secondAckTime >= 600,
            'FINISH must wait at least 12 × 50 ms after its own START ACK');
          ++actions;
          return true;
        },
      });
      let frames = 0;
      socket.on('error', () => { fault ??= 'synthetic socket error'; });
      socket.on('message', (wire, binary) => {
        try {
          assert.ok(binary && Buffer.isBuffer(wire) && ++frames <= 120);
          let bytes = wire;
          if (peer.trace.length === 0) {
            assert.deepEqual(bytes.subarray(-PROFILE.length - 2), Buffer.concat([Buffer.from([0, PROFILE.length]), PROFILE]));
            bytes = Buffer.concat([bytes.subarray(0, -PROFILE.length - 1), Buffer.from([PEER_PROFILE.length]), PEER_PROFILE]);
          } else if (peer.trace.length === 1) {
            assert.deepEqual(bytes, Buffer.concat([Buffer.from([4, PROFILE.length]), PROFILE, Buffer.alloc(6)]));
            bytes = Buffer.concat([Buffer.from([4, PEER_PROFILE.length]), PEER_PROFILE, Buffer.alloc(6)]);
          }
          if (peer.trace.length === 8 && bytes[0] === 0x1f) {
            assert.equal(bytes.length, 34);
            assert.deepEqual([1,9,17].map(offset => bytes.readDoubleBE(offset)), POSE);
            assert.equal(bytes.readFloatBE(25), 180);
            assert.equal(bytes.readFloatBE(29), 22);
            assert.equal(bytes[33], 0);
            bytes = Buffer.from(bytes);
            bytes.writeDoubleBE(8, 1);
            bytes.writeDoubleBE(12, 17);
            bytes.writeFloatBE(0, 29);
          }
          peer.receive(bytes, binary);
        } catch (error) {
          fault ??= 'synthetic fixture wire: ' + error.message;
          socket.close(1002);
        }
      });
    });
  });
  async function until(check, reason, ms = 3800) {
    const end = performance.now() + ms;
    while (performance.now() < end) {
      assert.equal(fault, undefined);
      if (await check()) return;
      await delay(15);
    }
    assert.fail(reason);
  }
  async function fence() {
    peer.sendPlay(Buffer.from([0x3d, 0x63, 0x17, 0, ++fenceSent]));
    await until(() => fenceSent === fenceReceived, 'exact requested Play Pong');
  }
  try {
    http.listen(0, HOST); proxy.listen(0, HOST);
    await Promise.all([once(http, 'listening'), once(proxy, 'listening')]);
    origin = `http://${HOST}:${http.address().port}`;
    endpoint = `ws://${HOST}:${proxy.address().port}/`;
    browser = await chromium.launch({ args: [
      `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
      '--disable-background-networking', '--disable-component-update', '--disable-quic', '--disable-sync',
      '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
    ] });
    const context = await browser.newContext({ viewport: { width: 730, height: 590 }, serviceWorkers: 'block' });
    const page = await context.newPage();
    let browserSockets = 0;
    page.on('pageerror', () => { fault ??= 'unexpected browser script'; });
    page.on('websocket', ws => {
      if (++browserSockets !== 1 || ws.url() !== endpoint) fault ??= 'unexpected browser socket';
    });
    const allowed = new Set([PAGE, JS, WASM, '/favicon.ico'].map(path => origin + path));
    await page.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      fault ??= 'unexpected browser HTTP request';
      return route.abort();
    });
    await page.goto(origin + PAGE, { timeout: 4000 });
    await page.evaluate(async ({ binding, port }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      if (typeof wasm[binding] !== 'function') throw new Error('Private Survival stone binding not built');
      globalThis.stoneDone = null;
      wasm[binding](port).then(value => {
        globalThis.stoneDone = value === 'Direct loopback one-shot survival stone completed' ? 'ok' : 'failed';
      }, () => { globalThis.stoneDone = 'failed'; });
    }, { binding: BINDING, port: proxy.address().port });
    const canvas = page.locator('#game');
    const capture = async () => PNG.sync.read(await canvas.screenshot({ timeout: 2500 }));
    const stable = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const pending = async () => assert.equal(await page.evaluate(() => stoneDone), null);
    const changed = (before, after) => {
      assert.deepEqual([before.width, before.height], [after.width, after.height]);
      let count = 0;
      for (let i = 0; i < before.data.length; i += 4) {
        if (Math.abs(before.data[i]-after.data[i]) + Math.abs(before.data[i+1]-after.data[i+1]) +
            Math.abs(before.data[i+2]-after.data[i+2]) > 32) ++count;
      }
      return count;
    };
    await until(async () => peer?.chunkAcks === 1 && peer.keepAliveReplies === 1 &&
      await canvas.getAttribute('data-fixture-render-active') === 'true' &&
      await canvas.getAttribute('data-grounded') === 'true' &&
      Number(await canvas.getAttribute('data-vertices')) > 0 &&
      await page.locator('#status').getAttribute('data-renderer') === 'webgl2', 'initial grounded rendered board');
    const rect = await canvas.boundingBox();
    assert.ok(rect);
    await canvas.focus();
    await page.mouse.move(rect.x + rect.width / 2, rect.y + rect.height / 2);
    await page.mouse.down(); await stable(); await page.mouse.up(); await fence();
    assert.equal(actions, 0, 'full inventory/selection not yet observed');
    peer.sendPlay(INVENTORY); await fence();
    await page.mouse.down(); await stable(); await page.mouse.up(); await fence();
    assert.equal(actions, 0, 'slot selection is independently required');
    peer.sendPlay(HELD); await fence();
    await stable();
    const original = await capture();
    armed = 3;
    await page.mouse.down();
    try { await until(() => actions === 2, 'fresh trusted press emits exact START and swing'); }
    finally { await page.mouse.up(); }
    await until(() => actions === 3, 'early trusted release emits exact ABORT, never FINISH');
    peer.sendPlay(ACK(1)); peer.sendPlay(ACK(0));
    await fence(); await pending();
    assert.equal(changed(original, await capture()), 0, 'ABORT and ACKs leave the original face visible');

    armed = 6;
    await page.mouse.down();
    try {
      await until(() => actions === 5, 'fresh physical press starts independently');
      await delay(670); await fence();
      assert.equal(actions, 5, 'holding before second START ACK must not bank continuation time');
      secondAckTime = performance.now();
      peer.sendPlay(ACK(2));
      await until(() => actions === 6, 'fresh post-ACK hold emits exactly one FINISH');
    } finally { await page.mouse.up(); }
    await fence(); await pending();
    assert.equal(changed(original, await capture()), 0, 'FINISH alone never removes stone');
    const ack = () => { finalAck = true; peer.sendPlay(ACK(3)); };
    const air = () => { finalAir = true; peer.sendPlay(AIR); };
    (ACK_FIRST ? ack : air)();
    await fence(); await pending();
    if (ACK_FIRST) assert.equal(changed(original, await capture()), 0, 'ACK by itself never removes stone');
    else await until(async () => changed(original, await capture()) > 500, 'native AIR may become visible before matching ACK');
    (ACK_FIRST ? air : ack)();
    await fence(); await pending();
    await until(async () => changed(original, await capture()) > 500, 'authoritative AIR exposes the gap');
    walk = true;
    await page.keyboard.down('w');
    try {
      await until(() => peer.movement.some(move => move.z < 7.76 && move.onGround),
        'fresh trusted grounded motion crossed the opened wall');
    } finally { await page.keyboard.up('w'); }
    await until(() => page.evaluate(() => stoneDone === 'ok'), 'exact scoped completion result');
    assert.deepEqual([connections, browserSockets, actions], [1, 1, 6]);
    assert.equal(fault, undefined);
    console.log('Synthetic Direct Survival: exact early abort and acknowledged timed finish, server-only AIR, and grounded passage.');
  } finally {
    await browser?.close();
    socket?.terminate();
    await new Promise(resolve => relay.close(resolve));
    for (const service of [http, proxy]) if (service.listening) {
      service.closeAllConnections();
      await new Promise(resolve => service.close(resolve));
    }
  }
}
