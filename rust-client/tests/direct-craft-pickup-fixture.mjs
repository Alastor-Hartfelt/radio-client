// Packaged Chromium, synthetic Direct EaglerX v5 / Java 26.2 only.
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
const path = '/fixture-craft-pickup';
const contradictory = process.argv.includes('--contradictory');
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

// 26.2 unframed packets: session-local recipe display 7. PICKUP is menu 2,
// revision 2, slot 0, left button, PICKUP action 0, two changed slots
// (result 0 and center input 5 both empty), and carried oak planks ×4.
const fill = Buffer.from('27020700', 'hex');
const take = Buffer.from('1202020000000002000000000500013f040000', 'hex');
const delimiter = Buffer.from([0x00]);
const empty = Buffer.from([0]);
const log = count => Buffer.from([count, 0xa1, 0x01, 0, 0]);
const oak = count => Buffer.from([count, 0x3f, 0, 0]);
function fullContents(revision, phase, carried = 0) {
  const slots = Array.from({ length: 46 }, (_, id) => {
    if (id === 0 && phase === 'filled') return oak(4);
    if (id === 5 && phase === 'filled') return log(1);
    if (id === 10) return log(phase === 'initial' ? 2 : 1);
    return empty;
  });
  return Buffer.concat([Buffer.from([0x12, 2, revision, slots.length]), ...slots, carried ? oak(carried) : empty]);
}

const failures = [];
const site = createServer(async ({ url }, reply) => {
  if (url === '/') return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>',
  );
  if (!mime.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': mime.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
site.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== `http://${host}:${site.address().port}`) {
    socket.destroy();
    return;
  }
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  let next = null;
  const requests = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes),
    onPlayMessage(bytes) {
      assert.ok(next, 'unexpected, duplicate or unarmed crafting request');
      assert.deepEqual(bytes, next, 'exact dedicated raw recipe fill or hashed PICKUP wire bytes');
      requests.push(Buffer.from(bytes));
      next = null;
      return true;
    },
  });
  session = {
    peer, socket, requests,
    opening() {
      peer.sendPlay(Buffer.from([0x3b, 2, 0x0c, 8, 0, 0]));
      peer.sendPlay(fullContents(1, 'initial'));
    },
    expect(bytes) { assert.equal(next, null); next = bytes; },
    filled() { peer.sendPlay(fullContents(2, 'filled')); },
    setPartialCursor() { peer.sendPlay(Buffer.concat([Buffer.from([0x60]), oak(4)])); },
    authorize() { peer.sendPlay(fullContents(3, 'taken', contradictory ? 3 : 4)); },
    closeMenu() { peer.sendPlay(Buffer.from([0x11, 2])); },
  };
  socket.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) { failures.push(error.message); socket.close(1002, 'invalid crafting fixture traffic'); }
  });
  socket.on('error', error => failures.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { failures.push(error.message); }
  });
});

async function until(check, label) {
  const end = performance.now() + 4500;
  do {
    assert.deepEqual(failures, [], label);
    if (await check()) return;
    await delay(12);
  } while (performance.now() < end);
  assert.deepEqual(failures, [], label);
  assert.fail(label);
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 900, height: 760 } });
  page.on('pageerror', error => failures.push(error.message));
  let delimiterReceipts = 0;
  page.on('websocket', socket => {
    socket.on('framereceived', ({ payload }) => {
      if (Buffer.isBuffer(payload) && payload.equals(delimiter)) ++delimiterReceipts;
    });
  });
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || mime.has(url.pathname))) return route.continue();
    failures.push('unexpected non-fixture resource');
    return route.abort();
  });
  await page.goto(origin);
  const preDial = await page.evaluate(async ({ url, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    if (typeof wasm.probe_eagler_local_craft_pickup !== 'function') throw new Error('craft pickup fixture export unavailable');
    const NativeWebSocket = window.WebSocket;
    let dials = 0;
    const receipt = [];
    // No rejected request may start a dial; the test also prevents one even
    // if a guard regresses. The synthetic address below is never contacted.
    window.WebSocket = new Proxy(NativeWebSocket, {
      construct() { ++dials; throw new Error('unexpected fixture dial attempt'); },
    });
    try {
      for (const [target, profile] of [[url, 'NotRadio'], ['ws://192.0.2.1:9', username]]) {
        try {
          await wasm.probe_eagler_local_craft_pickup(target, profile);
          receipt.push('unexpected success');
        } catch (error) { receipt.push(String(error)); }
      }
    } finally { window.WebSocket = NativeWebSocket; }
    globalThis.craftPickupDone = wasm.probe_eagler_local_craft_pickup(url, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
    return { dials, receipt };
  }, { url: origin.replace(/^http:/, 'ws:') + path, username: directInteractiveUsername });
  assert.deepEqual(preDial, { dials: 0, receipt: [
    'craft pickup fixture requires the Radio profile', 'direct fixture requires ws://127.0.0.1:<port>',
  ] });
  const canvas = page.locator('#game');
  const panel = page.locator('#fixture-craft');
  const fillButton = page.locator('#fixture-craft-request');
  const pickup = page.locator('#fixture-craft-pickup');
  const result = page.locator('#fixture-craft-result');
  const cursor = page.locator('#fixture-craft-cursor');
  const state = name => until(async () => await panel.getAttribute('data-state') === name, `craft-state ${name} missing`);
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-fixture-render-active') === 'true', 'loaded synthetic terrain unavailable');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  const fence = async () => {
    const next = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === next, 'exact Play heartbeat missing');
  };
  const physicalPickup = async () => {
    await pickup.scrollIntoViewIfNeeded();
    const rect = await pickup.boundingBox();
    assert.ok(rect && rect.width > 0 && rect.height > 0, 'visible pickup target');
    await page.mouse.click(rect.x + rect.width / 2, rect.y + rect.height / 2);
  };

  await state('waiting');
  assert.equal(await pickup.isDisabled(), true);
  await physicalPickup();
  await fence();
  assert.equal(session.requests.length, 0);
  session.opening();
  await state('ready');
  assert.equal(await pickup.isDisabled(), true);
  assert.equal(await cursor.isHidden(), true);
  session.expect(fill);
  await fillButton.click();
  await until(() => session.requests.length === 1, 'trusted recipe placement request missing');
  await state('pending');
  assert.ok(await pickup.isDisabled() && await result.isHidden());
  session.filled();
  await state('pickup-ready');
  assert.match(await result.textContent(), /item #63 × 4/);
  assert.ok(await pickup.isEnabled() && await cursor.isHidden());

  await pickup.dispatchEvent('click');
  await pickup.evaluate(button => button.click());
  await fence();
  assert.equal(session.requests.length, 1, 'scripted clicks must not request result pickup');

  const bundleStart = delimiterReceipts;
  session.peer.sendPlay(delimiter);
  await until(() => delimiterReceipts === bundleStart + 1, 'browser did not receive the raw opening delimiter');
  const windowTicked = await page.evaluate(() => new Promise(resolve => {
    let frame;
    const timer = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
    frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => { clearTimeout(timer); resolve(true); });
    });
  }));
  assert.ok(windowTicked, 'browser did not process open-bundle input frames');
  await physicalPickup();
  session.peer.sendPlay(delimiter);
  await fence();
  assert.equal(session.requests.length, 1, 'open bundle must not allow an actual trusted click');
  await state('pickup-ready');

  session.expect(take);
  await pickup.click();
  await until(() => session.requests.length === 2, 'one trusted hashed pickup not sent');
  await state('pickup-pending');
  const assertNoProof = async () => {
    assert.ok(await pickup.isDisabled() && await result.isHidden() && await cursor.isHidden());
    assert.equal(session.requests.length, 2);
  };
  await assertNoProof();
  await physicalPickup();
  await pickup.dispatchEvent('click');
  await fence();
  await assertNoProof();

  session.filled(); // Same-revision full echo cannot authorize the prediction.
  await fence();
  await state('pickup-pending');
  await assertNoProof();
  session.setPartialCursor(); // Even the exact desired carried stack is insufficient alone.
  await fence();
  await state('pickup-pending');
  await assertNoProof();
  session.authorize();
  if (contradictory) {
    await state('unavailable');
    assert.ok(await cursor.isHidden() && await result.isHidden() && await pickup.isDisabled());
    await physicalPickup();
    await fence();
    assert.equal(session.requests.length, 2, 'wrong carried count must not retry or send other actions');
  } else {
    await state('pickup-confirmed');
    assert.equal(await cursor.isVisible(), true);
    assert.match(await cursor.textContent(), /oak planks × 4/);
    assert.ok(await result.isHidden() && await pickup.isDisabled());
    await physicalPickup();
    await fence();
  }
  assert.deepEqual(session.requests, [fill, take]);

  session.closeMenu();
  await state('closed');
  assert.ok(await cursor.isHidden() && await result.isHidden() && await pickup.isDisabled());
  await canvas.focus();
  await page.keyboard.down('w');
  try { await until(() => session.peer.movement.some(sample => sample.z < 11.98), 'trusted W no longer reached the running preview'); }
  finally { await page.keyboard.up('w'); }
  session.socket.close(1000, 'craft pickup fixture complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => globalThis.craftPickupDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('craft pickup probe did not retire')),
    ]), contradictory
      ? { error: 'direct fixture closed before clean interactive completion' }
      : { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  await until(() => session.peer.closed?.code === 1000, 'normal close handshake not observed');
  assert.equal(await panel.count(), 0);
  assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  assert.deepEqual(failures, []);
  console.log(`Chromium Direct dedicated craft pickup: ${contradictory ? 'contradictory' : 'matching'} whole-menu authority, exact one request, no optimistic result.`);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
