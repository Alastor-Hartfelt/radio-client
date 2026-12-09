// Modern Player Input (protocol 776) is distinct from movement packet flags.
// All keys here use actual Chromium native dispatch on a strict local-only Direct peer.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const paths = ['/fixture-player-input', '/fixture-player-input-reconnect'];
const packetId = 0x2b;
const sneak = 0x20;
const forward = 0x01;
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
let documents = 0;
const site = createServer(async ({ url }, response) => {
  if (url === '/') {
    ++documents;
    return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
      '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>' +
      '<button id="other-control" type="button">Another local control</button>',
    );
  }
  if (!files.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
site.on('upgrade', (request, socket, head) => {
  if (!paths.includes(request.url) || sessions.has(request.url) ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws, request.url));
});
relay.on('connection', (socket, path) => {
  const masks = [];
  const raw = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes),
    onPlayMessage(packet) {
      if (packet[0] !== packetId) return false;
      assert.equal(packet.length, 2, 'one raw 0x2b and one mask byte; no movement fields or TCP wrapping');
      assert.ok([0, sneak, forward, sneak | forward].includes(packet[1]), 'unexpected or reserved Player Input bits');
      masks.push(packet[1]);
      return true;
    },
  });
  const closed = new Promise(resolve => socket.once('close', resolve));
  sessions.set(path, { peer, socket, masks, raw, closed });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (data, binary) => {
    try {
      assert.ok(raw.length < 160, 'unexpected outgoing fixture rate');
      raw.push(Buffer.from(data));
      peer.receive(data, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected Player Input fixture traffic');
    }
  });
});

async function until(check, label) {
  const end = performance.now() + 4200;
  while (!await check()) {
    assert.deepEqual(errors, []);
    if (performance.now() >= end) assert.fail(label);
    await delay(10);
  }
}

async function bounded(promise, label) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, null, { signal: abort.signal }).then(() => assert.fail(label))]);
  } finally { abort.abort(); }
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
const wsOrigin = origin.replace(/^http:/, 'ws:');
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 760, height: 530 } });
  const sockets = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', ws => sockets.push(ws.url()));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if ((url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) ||
        paths.some(path => wsOrigin + path === url.href)) return route.continue();
    errors.push('unexpected non-fixture resource request');
    return route.abort();
  });
  await page.addInitScript(() => {
    globalThis.fixtureKeyEvents = [];
    for (const type of ['keydown', 'keyup']) window.addEventListener(type, event => {
      if (event.code.startsWith('Shift') || event.code === 'KeyW')
        fixtureKeyEvents.push({ type, code: event.code, trusted: event.isTrusted, focus: event.target.id, repeat: event.repeat });
    }, true);
  });
  await page.goto(origin);
  const canvas = page.locator('#game');
  await canvas.evaluate(el => { globalThis.originalCanvas = el; });
  const mask = () => canvas.getAttribute('data-fixture-input-mask');

  async function open(path) {
    await page.evaluate(async ({ url, username }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      globalThis.inputDone = wasm.probe_eagler_local_player_input(url, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { url: wsOrigin + path, username: directInteractiveUsername });
    await until(() => sessions.get(path)?.peer.keepAliveReplies === 1, 'Play bootstrap/terrain did not start');
    const session = sessions.get(path);
    assert.equal(session.peer.chunkAcks, 1);
    assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
    assert.equal(await canvas.evaluate(el => el === globalThis.originalCanvas), true);
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'true');
    await until(async () => (await mask()) === '0', 'missing neutral initial published input');
    assert.deepEqual(session.masks, [], 'neutral on initialization does not invent an input event');
    return session;
  }

  async function state(session, expected) {
    await until(() => session.masks.length >= expected.length, 'missing exact 0x2b transition ' + JSON.stringify(expected));
    assert.deepEqual(session.masks, expected);
    await until(async () => Number(await mask()) === expected.at(-1), 'rendered control has not published mask');
  }

  async function idleBarrier(session, expected) {
    await page.evaluate(() => new Promise(resolve => {
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    }));
    const want = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === want, 'expected signed heartbeat barrier');
    assert.deepEqual(session.masks, expected, 'no duplicate or stale Player Input packets');
  }

  async function close(session) {
    session.socket.close(1000, 'input fixture complete');
    assert.equal(await bounded(session.closed, 'loopback peer did not close'), 1000);
    assert.deepEqual(await bounded(page.evaluate(() => globalThis.inputDone), 'Player Input probe failed to settle'),
      { ok: 'Synthetic direct EaglerX interactive session completed' });
    assert.equal(await mask(), null, 'closed scene relinquishes input telemetry');
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  }

  async function ordinaryMovement(session) {
    const moving = session.peer.movement.length;
    await page.keyboard.down('w');
    return moving;
  }

  const first = await open(paths[0]);
  await canvas.focus();
  await canvas.evaluate(el => el.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, code: 'ShiftLeft' })));
  await idleBarrier(first, []);
  await page.keyboard.down('ShiftLeft');
  await state(first, [sneak]);
  await page.keyboard.down('ShiftLeft'); // Trusted repeat.
  await page.keyboard.down('ShiftRight');
  await page.keyboard.up('ShiftLeft');
  await idleBarrier(first, [sneak]); // The right-side physical key is still held.
  assert.equal(first.peer.movement.length, 0, 'sneak intent alone did not emit movement or alter vertical pose');
  await page.keyboard.up('ShiftRight');
  await state(first, [sneak, 0]);

  await page.keyboard.down('ShiftLeft');
  await state(first, [sneak, 0, sneak]);
  await page.locator('#other-control').click(); // Real canvas focus loss while key remains down.
  await state(first, [sneak, 0, sneak, 0]);
  await canvas.focus();
  await page.keyboard.down('ShiftLeft'); // Native repeat after refocus is still the same old physical press.
  await idleBarrier(first, [sneak, 0, sneak, 0]);
  await page.keyboard.up('ShiftLeft');
  await idleBarrier(first, [sneak, 0, sneak, 0]);

  await canvas.focus();
  await page.keyboard.down('ShiftRight');
  await state(first, [sneak, 0, sneak, 0, sneak]);
  const moving = await ordinaryMovement(first);
  try {
    await state(first, [sneak, 0, sneak, 0, sneak, sneak | forward]);
    await until(() => first.peer.movement.length > moving, 'normal movement missing while sneaking intent was held');
  } finally { await page.keyboard.up('w'); }
  await state(first, [sneak, 0, sneak, 0, sneak, sneak | forward, sneak]);
  const motion = first.raw.slice(expectedDirectInteractiveTrace().length).filter(body => body[0] === 0x1f);
  assert.ok(motion.length > 0 && motion.every(body => body.length === 34 && (body[33] & ~3) === 0),
    'compatibility movement flags remain independent of the 0x2b mask');
  await close(first); // ShiftRight remains held physically across teardown.
  assert.deepEqual(first.masks, [sneak, 0, sneak, 0, sneak, sneak | forward, sneak],
    'closed socket must not receive an invented neutral transition');
  const oldWireLength = first.raw.length;

  const second = await open(paths[1]);
  await canvas.focus();
  await idleBarrier(second, []); // A pressed key from the previous owner remains inert.
  await page.keyboard.up('ShiftRight');
  await idleBarrier(second, []);
  await page.keyboard.down('ShiftRight');
  await state(second, [sneak]);
  await page.keyboard.up('ShiftRight');
  await state(second, [sneak, 0]);
  assert.equal(first.raw.length, oldWireLength, 'the old connection receives no actions after reconnect');
  const secondMoving = await ordinaryMovement(second);
  try {
    await state(second, [sneak, 0, forward]);
    await until(() => second.peer.movement.length > secondMoving, 'new owner did not send movement');
  } finally { await page.keyboard.up('w'); }
  await state(second, [sneak, 0, forward, 0]);
  await close(second);

  const keyEvents = await page.evaluate(() => globalThis.fixtureKeyEvents);
  assert.ok(keyEvents.some(e => e.code === 'ShiftLeft' && !e.trusted));
  assert.ok(keyEvents.some(e => e.code === 'ShiftLeft' && e.trusted && e.repeat && e.focus === 'game'));
  assert.ok(keyEvents.some(e => e.code === 'ShiftRight' && e.trusted && e.focus === 'game'));
  assert.equal(documents, 1, 'verify reconnect without replacing document or canvas');
  assert.deepEqual(sockets, paths.map(path => wsOrigin + path));
  assert.deepEqual(errors, []);
  console.log('Chromium Direct trusted Player Input, exact dual-Shift/blur/forward transitions and same-page owner reset:', {
    first: first.masks,
    second: second.masks,
  });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
