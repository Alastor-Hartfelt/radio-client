// Synthetic Direct v5 / Java 26.2 fixed-profile one-shot Survival selection.
// Never accepts an operator endpoint. The browser binding is an integration
// assumption; --wire-only exercises the independent expected vectors.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const HOST = '127.0.0.1', PAGE = '/local-direct-survival-hotbar.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const BINDING = 'probe_eagler_local_survival_hotbar';
const PROFILE = Buffer.from('RadioFixture'), PEER_PROFILE = Buffer.from('Radio');
const SELECT_SECOND = Buffer.from([0x35, 0, 1]);
const HELD_FIRST = Buffer.from([0x69, 0]), HELD_SECOND = Buffer.from([0x69, 1]);
const INVENTORY = Buffer.from([
  0x12, 0, 1, 46, ...Array(36).fill(0),
  1, 0xb7, 7, 0, 0, // menu slot36: one stock stone pickaxe, no components
  1, 0xad, 7, 0, 0, // menu slot37: one stock wooden pickaxe, no components
  ...Array(9).fill(0), // eight other menu cells plus cursor
]);
const board = '<!doctype html><p id="status"></p><button id="off-focus">Outside game</button><canvas id="game" tabindex="0" style="display:block;width:640px;height:390px"></canvas>';

function exactSelection(bytes) {
  assert.deepEqual(bytes, SELECT_SECOND, 'one exact signed-short Select Hotbar index one');
}

if (process.argv.includes('--wire-only')) {
  test('independent exact 776 Survival selection and inventory input vectors', () => {
    exactSelection(Buffer.from('350001', 'hex'));
    for (const wrong of ['3501', '350000', '350002', '35000100', '6901', '380001'])
      assert.throws(() => exactSelection(Buffer.from(wrong, 'hex')));
    assert.deepEqual(HELD_FIRST, Buffer.from('6900', 'hex'));
    assert.deepEqual(HELD_SECOND, Buffer.from('6901', 'hex'));
    assert.deepEqual(INVENTORY.subarray(0, 4), Buffer.from([0x12, 0, 1, 46]));
    assert.deepEqual(INVENTORY.subarray(40, 50), Buffer.from('01b707000001ad070000', 'hex'));
    assert.deepEqual(INVENTORY.subarray(50), Buffer.alloc(9));
  });
} else {
  const { chromium } = await import('playwright');
  const { WebSocketServer } = await import('ws');
  let browser, socket, peer, fault, origin, endpoint;
  let connections = 0, selects = 0, fenceSent = 0, fenceReceived = 0;
  let armed = false, confirmed = false, walk = false;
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
        send(bytes) {
          if (peer.trace.length === 2 && bytes[0] === 5) {
            bytes = Buffer.concat([Buffer.from([5, PROFILE.length]), PROFILE, bytes.subarray(7)]);
          } else if (bytes[0] === 0x31) {
            bytes = Buffer.from(bytes);
            assert.deepEqual(bytes.subarray(-9), Buffer.from([1, 0xff, 0, 1, 0, 0, 0x3f, 0, 0]));
            bytes[bytes.length - 9] = 0; // declared Survival, not Creative
          } else if (bytes[0] === 0x48) {
            bytes = Buffer.from(bytes);
            bytes.writeDoubleBE(8.5, 3);
            bytes.writeDoubleBE(12.5, 19);
          }
          socket.send(bytes);
        },
        validateMovement({ x, y, z, onGround }) {
          const positionValid = Math.abs(x - 8.5) < .01 && Math.abs(y - 1) < .01 && z >= 8.29 && z <= 12.51;
          return positionValid && (walk ? confirmed && onGround : Math.abs(z - 12.5) < .01);
        },
        onPlayMessage(bytes) {
          if (bytes[0] === 0x2d) {
            assert.deepEqual(bytes, Buffer.from([0x2d, 0x63, 0x17, 0, ++fenceReceived]));
            assert.ok(fenceReceived <= fenceSent);
            return true;
          }
          if (bytes[0] !== SELECT_SECOND[0]) return false; // no edits, clicks, actions or chat
          assert.ok(armed && !confirmed && selects === 0, 'unexpected or repeated selection');
          exactSelection(bytes);
          ++selects;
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
          } else if (peer.trace.length === 8 && bytes[0] === 0x1f) {
            assert.equal(bytes.length, 34);
            assert.deepEqual([1, 9, 17].map(at => bytes.readDoubleBE(at)), [8.5, 1, 12.5]);
            bytes = Buffer.from(bytes);
            bytes.writeDoubleBE(8, 1);
            bytes.writeDoubleBE(12, 17);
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
      if (typeof wasm[binding] !== 'function') throw new Error('Private Survival hotbar binding not built');
      globalThis.hotbarDone = null;
      wasm[binding](port).then(
        value => { globalThis.hotbarDone = value; },
        () => { globalThis.hotbarDone = 'rejected'; },
      );
      globalThis.hotbarKeys = [];
      document.querySelector('#game').addEventListener('keydown', e => {
        if (globalThis.hotbarKeys.length < 32) hotbarKeys.push([e.code, e.isTrusted, e.repeat]);
      }, true);
    }, { binding: BINDING, port: proxy.address().port });
    const canvas = page.locator('#game');
    const list = page.locator('#fixture-readonly-hotbar');
    const chosen = list.locator('[aria-current="true"]');
    const chosenText = async () => (await chosen.allTextContents()).map(text => text.trim()).join('|');
    const isSlot = async i => new RegExp('^Slot ' + i + '\\b').test(await chosenText());
    const waitFrames = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const assertUnsent = async () => {
      await waitFrames(); await fence();
      assert.equal(selects, 0);
    };
    await until(async () => peer?.chunkAcks === 1 && peer.keepAliveReplies === 1 &&
      await canvas.getAttribute('data-fixture-render-active') === 'true' &&
      Number(await canvas.getAttribute('data-vertices')) > 0 &&
      await page.locator('#status').getAttribute('data-renderer') === 'webgl2', 'initial real preview canvas');
    await canvas.focus();
    await page.keyboard.press('2'); // before authoritative whole menu / selection
    await assertUnsent();
    peer.sendPlay(INVENTORY);
    await fence();
    await page.keyboard.press('2'); // whole snapshot without explicit held index is insufficient
    await assertUnsent();
    assert.equal(await chosenText(), '');
    peer.sendPlay(HELD_FIRST);
    await fence();
    await until(() => isSlot(1), 'initial held slot published only from server');
    const unchangedBefore = await list.allTextContents();

    await canvas.dispatchEvent('keydown', { code: 'Digit2', key: '2' });
    await canvas.dispatchEvent('keyup', { code: 'Digit2', key: '2' });
    await page.keyboard.press('1'); await page.keyboard.press('3');
    await page.locator('#off-focus').focus();
    await page.keyboard.press('2');
    await canvas.focus();
    await assertUnsent();
    assert.ok(await isSlot(1));
    assert.deepEqual(await list.allTextContents(), unchangedBefore);

    armed = true;
    await page.keyboard.down('2');
    try {
      await until(() => selects === 1, 'one real trusted exact hotbar request');
      await page.keyboard.down('2'); // trusted key repeat while pending
      await waitFrames(); await fence();
      assert.ok(await isSlot(1), 'sent key/repeat do not optimistically change selected label');
      assert.deepEqual(await list.allTextContents(), unchangedBefore);
      peer.sendPlay(HELD_FIRST); // valid old authoritative slot is not confirmation
      await fence();
      assert.ok(await isSlot(1));
    } finally { await page.keyboard.up('2'); }
    confirmed = true;
    peer.sendPlay(HELD_SECOND);
    await fence();
    await until(() => isSlot(2), 'exact server 0x69 must publish selected slot two');
    assert.deepEqual(await list.allTextContents(), unchangedBefore, 'selection cannot move/edit mere stacks');
    await page.keyboard.press('2');
    await waitFrames(); await fence();
    assert.equal(selects, 1);
    assert.ok(await isSlot(2));

    walk = true;
    await page.keyboard.down('w');
    try {
      await until(() => peer.movement.some(move => move.z < 11.59 && move.onGround),
        'fresh trusted grounded motion after selected slot confirmed');
    } finally { await page.keyboard.up('w'); }
    await until(async () => (await page.evaluate(() => hotbarDone)) === 'Direct loopback one-shot survival hotbar completed', 'the scoped browser operator completed');
    const keyTrace = await page.evaluate(() => hotbarKeys);
    for (const [trust, repeat] of [[false, false], [true, false], [true, true]])
      assert.ok(keyTrace.some(k => k[0] === 'Digit2' && k[1] === trust && k[2] === repeat));
    assert.deepEqual([connections, browserSockets, selects], [1, 1, 1]);
    assert.equal(fault, undefined);
    console.log('Synthetic Direct Survival: one trusted hotbar request, server-only selection, unchanged contents and continued grounded movement.');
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
