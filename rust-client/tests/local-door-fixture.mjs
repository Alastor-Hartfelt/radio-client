// The packaged Local Door page and one synthetic no-auth Direct v5 / 776 peer.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const html = '/local-door.html';
const path = '/local-direct-door';
const halfOnly = process.argv.includes('--half-only');
const noPassage = process.argv.includes('--no-passage');
const noChat = process.argv.includes('--missing-chat');
const noHotbar = process.argv.includes('--missing-hotbar');
const clearChat = process.argv.includes('--clear-chat');
const resetScene = process.argv.includes('--respawn-clears');
const coarseOnly = process.argv.includes('--coarse-without-touch');
const touchOnly = process.argv.includes('--touch-without-coarse');
assert.ok(!(coarseOnly && touchOnly), 'choose one contradictory input capability');
const incomplete = [halfOnly, noPassage, noChat, noHotbar, clearChat, resetScene];
assert.ok(incomplete.filter(Boolean).length <= 1, 'choose one independent incomplete scenario');
const completes = !incomplete.some(Boolean);
const center = 8.5, startZ = 11.5;
const closedLower = 5666, closedUpper = 5658, openLower = 5664, openUpper = 5656;
const mime = new Map([
  [html, 'text/html'],
  ['/local-door.js', 'text/javascript'],
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
function varint(value) {
  const output = [];
  do { output.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(output);
}
function pos([x, y, z]) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return bytes;
}
function literal(id, text, suffix = []) {
  const value = Buffer.from(text, 'ascii');
  const length = Buffer.alloc(2);
  length.writeUInt16BE(value.length);
  return Buffer.concat([Buffer.from([id, 8]), length, value, Buffer.from(suffix)]);
}
function playerContents(populated) {
  const slots = Array.from({ length: 46 }, (_, index) =>
    populated && index === 36 ? Buffer.from([2, 1, 0, 0]) :
      populated && index === 37 ? Buffer.from([3, 9, 0, 0]) : Buffer.from([0]));
  return Buffer.concat([Buffer.from([0x12, 0, 1, slots.length]), ...slots, Buffer.from([0])]);
}
function respawnSameWorld() {
  const name = Buffer.from('minecraft:overworld');
  return Buffer.concat([Buffer.from([0x52, 0, name.length]), name, Buffer.alloc(8),
    Buffer.from([1, 0xff, 0, 1, 0, 0, 0, 0])]);
}
function column() {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const y of [1, 2]) {
    packed.writeBigUInt64BE((BigInt(y + 2) << 32n) | (2n << 40n), (16 * y + 8) * 8);
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(260);
  const section = Buffer.concat([
    counts, Buffer.from([4, 5]), ...[0, 9, 1, closedLower, closedUpper].map(varint), packed, Buffer.alloc(2),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}
function verifyUse(bytes) {
  assert.equal(bytes.length, 26, 'exact raw protocol 776 Use Item On');
  assert.deepEqual(bytes.subarray(0, 11), Buffer.concat([Buffer.from([0x42, 0]), pos([8, 2, 8]), Buffer.from([3])]),
    'main hand on exact closed upper oak door south face');
  for (const [i, expected] of [0.5, 0.62, 1].entries())
    assert.ok(Math.abs(bytes.readFloatBE(11 + 4 * i) - expected) < 0.009, 'exact ray hit cursor');
  assert.deepEqual(bytes.subarray(23), Buffer.from([0, 0, 1]), 'outside block and border, sequence one');
}
const assets = [];
const errors = [];
const site = createServer(async ({ url }, reply) => {
  if (!mime.has(url)) return reply.writeHead(404).end();
  assets.push(url);
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': mime.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
site.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  let expectUse = false;
  let expectLoaded = false;
  let loaded = 0;
  let completedPair = false;
  const raw = [];
  const actions = [];
  const peer = createDirectInteractivePeer({
    send: bytes => socket.send(bytes), column,
    validateMovement({ x, y, z, onGround }) {
      return onGround && Math.abs(y - 1) < 0.002 && Math.abs(x - center) < 0.008 &&
        z >= (completedPair ? 7.2 : 9.299) && z <= startZ + 0.01;
    },
    onPlayMessage(bytes) {
      if (bytes[0] === 0x2c) {
        assert.ok(expectLoaded && loaded === 0, 'only one expected Player Loaded in this dimension');
        assert.deepEqual(bytes, Buffer.from([0x2c]));
        ++loaded;
      } else {
        assert.ok(expectUse && actions.length === 0, 'extra unsolicited door action, swing, or other wire message');
        verifyUse(bytes);
        actions.push(Buffer.from(bytes));
        expectUse = false;
      }
      return true;
    },
  });
  session = {
    peer, socket, raw, actions,
    get loaded() { return loaded; },
    expectUse() { assert.equal(expectUse, false); expectUse = true; },
    loadStart() { expectLoaded = true; peer.sendPlay(Buffer.from([0x26, 13, 0, 0, 0, 0])); },
    update(y, state) {
      peer.sendPlay(Buffer.concat([Buffer.from([8]), pos([8, y, 8]), varint(state)]));
    },
    finishPair() {
      completedPair = true;
      this.update(1, openLower);
    },
  };
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(raw.length < 104, 'unexpected excess fixture traffic');
      raw.push(Buffer.from(bytes));
      peer.receive(bytes, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected active door fixture traffic'); }
  });
  socket.on('error', error => errors.push(error.message));
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});
async function until(check, label) {
  const end = performance.now() + 5000;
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
const endpoint = origin.replace(/^http:/, 'ws:') + path;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const context = await browser.newContext({ viewport: { width: 1030, height: 830 } });
  if (coarseOnly || touchOnly) {
    await context.addInitScript(({ coarseOnly }) => {
      Object.defineProperty(navigator, 'maxTouchPoints', { value: coarseOnly ? 0 : 1 });
      const media = matchMedia.bind(window);
      window.matchMedia = query => query === '(any-pointer: coarse)'
        ? { matches: coarseOnly }
        : media(query);
    }, { coarseOnly });
  }
  const sockets = [];
  await context.routeWebSocket('**/*', route => {
    sockets.push(route.url());
    if (route.url() === endpoint) route.connectToServer();
    else { errors.push('unexpected route'); route.close(); }
  });
  await context.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && mime.has(url.pathname)) return route.continue();
    errors.push('unexpected resource');
    return route.abort();
  });
  const page = await context.newPage();
  page.on('pageerror', error => errors.push(error.message));
  assert.equal((await page.goto(origin + html)).status(), 200, 'packaged Local Door page missing');
  const join = page.locator('#local-join');
  const status = page.locator('#local-session-status');
  const canvas = page.locator('#game');
  const chat = page.locator('#fixture-system-chat');
  const line = chat.locator(':scope > li');
  const bar = page.locator('#fixture-action-bar');
  const readonly = page.locator('#fixture-readonly-inventory');
  const selected = () => readonly.locator('[aria-current="true"]');
  const hotbarSlot = id => readonly.locator(`.fixture-readonly-hotbar-slot[data-slot="${id}"]`);
  await until(async () => await status.getAttribute('data-state') === 'idle' && await join.isEnabled(), 'local door page not ready');
  await join.dispatchEvent('click');
  assert.deepEqual(sockets, []);
  assert.equal(assets.some(asset => asset.startsWith('/pkg/')), false, 'no Wasm before a trusted Join');
  await join.click();
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await status.getAttribute('data-state') === 'active' && await canvas.getAttribute('data-fixture-render-active') === 'true',
  'trusted Join did not reach the packaged Direct door scenario');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  assert.equal(await page.locator('#fixture-touch-controls').count(), 0,
    'desktop or contradictory touch capabilities must preserve mouse controls');
  assert.match(await status.textContent(), /right-click once/, 'matching desktop guidance');


  async function aim(x, pitch = 0) {
    const count = session.peer.teleportAcks + 1;
    session.peer.sendTeleport({ position: [x, 1, startZ], yaw: 180, pitch });
    await until(async () => {
      const [location, rotation] = (await canvas.getAttribute('data-camera'))?.split(';') ?? [];
      const [cameraX, , cameraZ] = (location ?? '').split(',').map(Number);
      const angle = Number(rotation?.split(',')[1]);
      return session.peer.teleportAcks === count && Math.abs(cameraX - x) < 0.001 &&
        Math.abs(cameraZ - startZ) < 0.001 && Math.abs(Math.abs(angle) - pitch * Math.PI / 180) < 0.002;
    }, 'exact aimed pose and teleport echo unavailable');
  }
  async function frames() {
    assert.equal(await page.evaluate(() => new Promise(resolve => {
      let frame;
      const timer = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2000);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => { clearTimeout(timer); resolve(true); });
      });
    })), true);
  }
  async function fence() {
    const marker = session.raw.length;
    const count = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'exact Play heartbeat missing');
    assert.deepEqual(session.raw.slice(marker).map(bytes => bytes[0]), [0x1c]);
  }
  async function noAction(button, count = 0) {
    await canvas.click({ button });
    await frames();
    await fence();
    assert.equal(session.actions.length, count);
  }
  async function woodPixels() {
    const { data } = PNG.sync.read(await canvas.screenshot({ timeout: 3500 }));
    let count = 0;
    for (let i = 0; i < data.length; i += 4) {
      const r = data[i], g = data[i + 1], b = data[i + 2];
      if (r > 96 && r > 1.23 * g && g > 1.37 * b && r > 1.75 * b) ++count;
    }
    return count;
  }

  await aim(center);
  let closedPixels;
  await until(async () => (closedPixels = await woodPixels()) > 1000, 'both closed halves did not produce real oak pixels');
  await noAction('right'); // Terrain without load announcement or inventory recognition.
  session.loadStart();
  await until(() => session.loaded === 1, 'exact Player Loaded missing after compiled spawn');
  await noAction('right'); // Player Loaded alone does not prove empty main hand.
  if (!noChat) {
    if (!clearChat) session.peer.sendPlay(literal(0x79, 'Door room <b>literal</b>', [0]));
    session.peer.sendPlay(literal(0x57, 'Door room overlay'));
  }
  session.peer.sendPlay(playerContents(!noHotbar));
  session.peer.sendPlay(Buffer.from([0x69, 0]));
  await fence();

  async function paneProofs() {
    const hud = page.locator('#local-door-hud');
    assert.equal(await hud.count(), 1);
    if (noChat) {
      assert.equal(await line.count(), 0);
      assert.equal(await bar.isHidden(), true);
    } else {
      await until(async () => await bar.isVisible() && (await bar.textContent()) === 'Door room overlay',
        'actual literal door overlay did not render');
      assert.equal(await hud.locator('#fixture-action-bar').count(), 1);
      assert.equal(await hud.locator('#fixture-system-chat').count(), 1);
      if (clearChat) assert.equal(await line.count(), 0, 'clear case has no alternate chat proof');
      else {
        await until(async () => await line.count() === 1 && await line.textContent() === 'Door room <b>literal</b>',
          'literal door room chat did not render concurrently with the overlay');
        assert.equal(await chat.locator('b,a,img').count(), 0, 'literal chat cannot create DOM markup or links');
      }
    }
    const expectedSlot = noHotbar ? 1 : 3;
    await until(async () => await readonly.isVisible() && await selected().count() === 1 &&
      await selected().getAttribute('data-slot') === String(expectedSlot) &&
      (await selected().textContent())?.endsWith('empty'),
    'numeric server-confirmed selected empty slot not visible');
    assert.equal(await hud.locator('#fixture-readonly-inventory').count(), 1);
    if (noHotbar) {
      assert.equal((await readonly.locator('.fixture-readonly-hotbar-slot').allTextContents())
        .every(text => text.endsWith('empty')), true, 'no unrelated occupied hotbar slot');
    } else {
      assert.match(await hotbarSlot(1).textContent(), /2 items/);
      assert.match(await hotbarSlot(2).textContent(), /3 items/);
    }
  }
  if (!noHotbar) {
    await until(async () => await selected().count() === 1 && await selected().getAttribute('data-slot') === '1' &&
      (await selected().textContent())?.includes('2 items'), 'occupied selected slot not visibly authoritative');
    await noAction('right'); // An unselected empty slot cannot authorize use.
    session.peer.sendPlay(Buffer.from([0x69, 2])); // Same snapshot, different verified empty selection.
    await fence();
  }
  await paneProofs();
  await canvas.focus();
  await page.keyboard.press('1'); // Cannot select occupied slot locally or send change.
  await page.keyboard.press('t');
  await page.keyboard.press('Enter');
  await frames();
  await fence();
  assert.equal(session.actions.length, 0);
  await paneProofs();

  await aim(10.5);
  await noAction('right'); // Exact ordinary stone lane, never a door request.
  await aim(center);
  await canvas.dispatchEvent('pointerdown', { button: 2, buttons: 2, pointerType: 'mouse', pointerId: 1 });
  await canvas.dispatchEvent('pointerup', { button: 2, buttons: 0, pointerType: 'mouse', pointerId: 1 });
  await canvas.dispatchEvent('click', { button: 2 });
  await noAction('left');

  session.update(2, openUpper); // A mixed authoritative pair is visible but ineligible.
  let mixed;
  await until(async () => (mixed = await woodPixels()) > 100 && mixed < closedPixels * 0.80,
    'mixed authoritative pair did not redraw one leaf');
  await aim(center, 18); // Ray still hits the closed lower half, but cannot request action.
  await noAction('right');
  await aim(center);
  session.update(2, closedUpper);
  await until(async () => await woodPixels() > closedPixels * 0.90, 'server-restored closed pair not visible');

  await paneProofs();
  session.expectUse();
  await canvas.click({ button: 'right' });
  await until(() => session.actions.length === 1, 'one exact trusted right-click did not reach the server');
  await frames();
  await fence();
  assert.ok(await woodPixels() > closedPixels * 0.90, 'request must not change oak pixels');
  assert.deepEqual(session.peer.movement, []);
  session.peer.sendPlay(Buffer.from([4, 1]));
  await noAction('right', 1); // ACK neither rotates pixels nor authorizes repeat.
  assert.ok(await woodPixels() > closedPixels * 0.90, 'ACK must not open either door half');

  session.update(2, openUpper);
  await until(async () => {
    const count = await woodPixels();
    return count > 100 && count < closedPixels * 0.80;
  }, 'single authoritative upper half must render without completing opening proof');
  await noAction('right', 1);
  if (halfOnly) {
    await canvas.focus();
    await page.keyboard.down('w');
    try { await until(() => session.peer.movement.some(sample =>
      sample.collided && sample.z >= 9.299 && sample.z < 9.50),
    'open upper half alone must not let the centered body through'); }
    finally { await page.keyboard.up('w'); }
  } else {
    session.finishPair();
    await until(async () => {
      const count = await woodPixels();
      return count > 100 && count < mixed * 0.85;
    }, 'rendered pair must show both leaves rotated');
    await fence();
    if (!noPassage) {
      const echoes = session.peer.teleportAcks;
      await canvas.focus();
      await page.keyboard.down('w');
      try { await until(() => session.peer.movement.some(sample => sample.z < 7.92),
        'fresh trusted W must cross both door ends on the same socket'); }
      finally { await page.keyboard.up('w'); }
      assert.ok(session.peer.movement.some(sample => sample.z > 9.01), 'observable approach began on the south side');
      assert.equal(session.peer.teleportAcks, echoes, 'only trusted normal movement crosses after authority');
    }
  }
  assert.equal(session.actions.length, 1);
  await paneProofs();
  if (clearChat) {
    session.peer.sendPlay(literal(0x57, ''));
    await fence();
    await until(async () => await line.count() === 0 && await bar.isHidden(),
      'authoritative overlay clear left stale visible chat');
  }
  if (resetScene) {
    session.peer.sendPlay(respawnSameWorld());
    await fence();
    await until(async () => await line.count() === 0 && await bar.isHidden() && await readonly.isHidden(),
      'same-socket Respawn did not clear both old visible HUD owners');
    assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'true', 'Respawn retires proof without reopening socket');
  }
  session.socket.close(1000, 'local door fixture complete');
  await until(async () => session.peer.closed?.code === 1000 && await join.isEnabled() &&
    await status.getAttribute('data-state') === (completes ? 'closed' : 'error'),
  'transport closure misclassified the passage proof');
  assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  assert.equal(await chat.count(), 0);
  assert.equal(await bar.count(), 0);
  assert.equal(await readonly.count(), 0);
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(errors, []);
  console.log(`Packaged Local Door: ${halfOnly ? 'one half and ACK remain incomplete'
    : noPassage ? 'open pair without fresh passage remains incomplete'
    : noChat ? 'passage and hotbar without visible chat remain incomplete'
    : noHotbar ? 'passage and chat without unrelated hotbar item remain incomplete'
    : clearChat ? 'authoritatively cleared overlay invalidates earlier HUD proof'
    : resetScene ? 'Respawn clears old HUD and passage proof on the same socket'
    : 'one trusted native use, rendered pair and fresh passage with both authoritative HUD panes'}.`);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
