// The packaged Local Door page and an Android-emulated Chromium touch over synthetic Direct v5 / 776.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium, devices } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectInteractivePeer, expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const host = '127.0.0.1';
const html = '/local-door.html';
const path = '/local-direct-door';
const wide = process.argv.includes('--wide');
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
const errors = [];
const site = createServer(async ({ url }, reply) => {
  if (!mime.has(url)) return reply.writeHead(404).end();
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
      assert.ok(raw.length < 145, 'unexpected excess fixture traffic');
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
  const pixel = devices['Pixel 7'];
  const viewport = wide ? { width: 768, height: 780 } : { width: 412, height: 915 };
  const context = await browser.newContext({ ...pixel, viewport, screen: viewport });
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
  const cdp = await context.newCDPSession(page);
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(() => {
    const contacts = [];
    globalThis.localDoorContacts = contacts;
    for (const name of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel']) {
      document.addEventListener(name, event => {
        if (contacts.length < 60) contacts.push([name, event.target.id, event.isTrusted, event.pointerType]);
      }, true);
    }
  });
  assert.equal((await page.goto(origin + html)).status(), 200);
  assert.ok(await page.evaluate(() => navigator.maxTouchPoints > 0 && /Android/.test(navigator.userAgent)));
  const canvas = page.locator('#game');
  const join = page.locator('#local-join');
  const status = page.locator('#local-session-status');
  const panel = page.locator('#fixture-touch-controls');
  const use = panel.getByRole('button', { name: 'Use door', exact: true });
  const forward = panel.getByRole('button', { name: 'Hold to move forward' });
  const hud = page.locator('#local-door-hud');

  async function point(locator, minimum = 40) {
    const b = await locator.boundingBox();
    assert.ok(b && b.width >= minimum && b.height >= minimum, 'usable actual touch target');
    const x = Math.floor(b.x + b.width / 2), y = Math.floor(b.y + b.height / 2);
    const hit = await locator.evaluate((element, [x, y]) => {
      const node = document.elementFromPoint(x, y);
      return { expected: element.id, actual: node?.id, hit: element.contains(node), x, y, w: visualViewport.width, h: visualViewport.height };
    }, [x, y]);
    assert.ok(hit.hit, 'touch center is on screen and not obscured: ' + JSON.stringify(hit));
    return { x, y, id: 1 };
  }
  const touch = (type, point) => cdp.send('Input.dispatchTouchEvent',
    { type, touchPoints: point ? [point] : [] });
  async function tap(locator) {
    await touch('touchStart', await point(locator));
    await touch('touchEnd');
  }
  async function fence() {
    const replies = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === replies, 'signed heartbeat response missing');
  }
  const camera = () => canvas.getAttribute('data-camera');
  const look = async () => Number((await camera())?.split(';')[1]?.split(',')[0]);
  const lookDifference = (a, b) => Math.abs(Math.atan2(Math.sin(a - b), Math.cos(a - b)));
  async function woodPixels() {
    // Playwright element screenshots disable mobile touch emulation. Clip the
    // actual visible canvas using CDP instead, without touching held input.
    const clip = await canvas.evaluate(element => {
      const r = element.getBoundingClientRect();
      const x = Math.ceil(Math.max(0, r.left + 5)), y = Math.ceil(Math.max(0, r.top + 5));
      return { x, y, width: Math.floor(Math.min(r.right - 5, visualViewport.width)) - x,
        height: Math.floor(Math.min(r.bottom - 5, visualViewport.height)) - y, scale: 1 };
    });
    assert.ok(clip.width > 0 && clip.height > 0);
    const { data } = await cdp.send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false, clip });
    const png = PNG.sync.read(Buffer.from(data, 'base64'));
    let oak = 0, sky = 0, grass = 0;
    for (let i = 0; i < png.data.length; i += 4) {
      const [r, g, b] = [png.data[i], png.data[i + 1], png.data[i + 2]];
      if (r > 96 && r > 1.23 * g && g > 1.37 * b && r > 1.75 * b) ++oak;
      if (r > 35 && b > r * 1.20 && b > g * 1.08) ++sky;
      if (g > 80 && g > r * 1.19 && g > b * 1.25) ++grass;
    }
    return { oak, sky, grass, pixels: png.data };
  }
  await until(async () => await join.isEnabled(), 'local door page not ready');
  await join.dispatchEvent('click');
  assert.deepEqual(sockets, []);
  await tap(join);
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await status.getAttribute('data-state') === 'active', 'trusted Android Join did not enter Direct Play');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
  await until(async () => await panel.isVisible() && await use.isVisible() && await forward.isVisible(),
    'Android native door and directional controls absent');
  await point(use);
  await point(forward);
  assert.equal(await panel.getByRole('button', { name: 'Jump', exact: true }).count(), 0);
  session.peer.sendTeleport({ position: [center, 1, startZ], yaw: 180, pitch: 0 });
  await until(async () => session.peer.teleportAcks === 1 && (await camera())?.startsWith('8.500,2.620,11.500;'),
    'exact anchor and rot echo unavailable');
  session.loadStart();
  await until(() => session.loaded === 1, 'exact Player Loaded missing');

  let closed;
  await until(async () => {
    closed = await woodPixels();
    return closed.oak > 500 && closed.sky > 500;
  }, 'closed oak leaves and live background were not visible in actual Chromium pixels');
  session.peer.sendPlay(literal(0x79, 'Android door <b>literal</b>', [0]));
  session.peer.sendPlay(literal(0x57, 'Android same-socket room'));
  session.peer.sendPlay(playerContents(true));
  session.peer.sendPlay(Buffer.from([0x69, 0]));
  await until(async () =>
    (await hud.locator('#fixture-system-chat > li').textContent()) === 'Android door <b>literal</b>' &&
    (await hud.locator('#fixture-action-bar').textContent()) === 'Android same-socket room' &&
    (await hud.locator('[aria-current="true"][data-slot="1"]').textContent())?.endsWith('2 items'),
  'authoritative selected occupied hotbar and literal chat missing');
  assert.equal(await hud.locator('#fixture-system-chat b').count(), 0);
  await tap(use); // Occupied selected slot remains authoritative.
  await fence();
  assert.equal(session.actions.length, 0);
  session.peer.sendPlay(Buffer.from([0x69, 2]));
  await until(async () => await hud.locator('[aria-current="true"][data-slot="3"]').count() === 1,
    'authoritative empty third slot not selected');

  const initialLook = await look();
  assert.ok(Number.isFinite(initialLook));
  const dragStart = await point(canvas);
  await touch('touchStart', dragStart);
  await touch('touchMove', { ...dragStart, x: dragStart.x + 82 });
  await until(async () => lookDifference(await look(), initialLook) > 0.08, 'trusted canvas drag did not change yaw');
  await touch('touchMove', { ...dragStart, x: dragStart.x + 164 });
  await touch('touchEnd');
  await until(async () => lookDifference(await look(), initialLook) > 0.25, 'trusted aim did not clear the complete door width');
  await tap(use); // Looking elsewhere cannot emit a world write.
  await fence();
  assert.equal(session.actions.length, 0);
  await touch('touchStart', dragStart);
  await touch('touchMove', { ...dragStart, x: dragStart.x - 82 });
  await until(async () => lookDifference(await look(), initialLook) < 0.20, 'first reverse move must be consumed before the second');
  await touch('touchMove', { ...dragStart, x: dragStart.x - 164 });
  await touch('touchEnd');
  await until(async () => lookDifference(await look(), initialLook) < 0.001, 'reverse trusted touch drag did not restore exact door aim');

  await use.dispatchEvent('click');
  await use.dispatchEvent('pointerdown', { pointerType: 'touch', pointerId: 1, button: 0, buttons: 1 });
  await use.dispatchEvent('pointerup', { pointerType: 'touch', pointerId: 1, button: 0, buttons: 0 });
  const usePoint = await point(use);
  await touch('touchStart', usePoint);
  await touch('touchCancel');
  await touch('touchStart', usePoint);
  await touch('touchMove', { ...usePoint, x: usePoint.x - 16 });
  await touch('touchMove', usePoint);
  await touch('touchEnd');
  await fence();
  assert.equal(session.actions.length, 0, 'synthetic, canceled and drag-return gestures cannot use the door');
  session.expectUse();
  await tap(use);
  await until(() => session.actions.length === 1, 'trusted mobile Use did not emit exactly one validated packet');
  assert.ok((await woodPixels()).oak > closed.oak * 0.9, 'Use cannot optimistically move the door');

  await touch('touchStart', await point(forward));
  await until(async () => (await forward.getAttribute('aria-pressed')) === 'true' &&
    session.peer.movement.some(sample => sample.collided && sample.z >= 9.299 && sample.z < 9.50),
  'held physical D-pad did not actually reach the closed door collision');
  const closedNear = await woodPixels();
  assert.ok(closedNear.oak > 500, 'still see the closed door from its collision boundary');
  session.peer.sendPlay(Buffer.from([4, 1]));
  await fence();
  assert.ok((await woodPixels()).oak > closedNear.oak * 0.9, 'ACK cannot change either half');
  session.update(2, openUpper);
  let mixed;
  await until(async () => {
    mixed = await woodPixels();
    return mixed.oak > 100 && mixed.oak < closedNear.oak * 0.82 && mixed.sky > 500;
  }, 'upper half authority must redraw before the lower half is received');
  assert.equal(await forward.getAttribute('aria-pressed'), 'true', 'one half cannot invalidate ongoing held contact');
  const nearCamera = await camera();
  const beforeRemesh = Number(await canvas.getAttribute('data-terrain-column-builds'));
  session.finishPair();
  let opened, changed;
  const summary = ({ oak, sky, grass }) => ({ oak, sky, grass });
  await until(async () => {
    opened = await woodPixels();
    assert.equal(opened.pixels.length, mixed.pixels.length);
    changed = 0;
    for (let i = 0; i < opened.pixels.length; i += 4) {
      if ([0, 1, 2].some(c => Math.abs(opened.pixels[i + c] - mixed.pixels[i + c]) > 12)) ++changed;
    }
    // At the collision boundary the remaining lower half is almost below
    // the camera. Require changed actual pixels against a nonblank scene,
    // rather than assuming the lower update must make the whole frame less tan.
    return changed > 30 && opened.sky > 500 && opened.grass > 500 &&
      Number(await canvas.getAttribute('data-terrain-column-builds')) === beforeRemesh + 1;
  }, 'both open leaves must visibly redraw under authoritative updates').catch(error => {
    throw new Error('open-pair compositor did not show the floor and sky where the lower door stood: ' +
      JSON.stringify({ closedNear: summary(closedNear), mixed: summary(mixed), opened: summary(opened), changed }), { cause: error });
  });
  await until(async () => await forward.getAttribute('aria-pressed') === 'false' &&
    await canvas.getAttribute('data-touch-active') === 'false', 'opening did not require fresh D-pad intent');
  assert.equal(await camera(), nearCamera, 'lower authority redraw must not inherit the held look or movement');
  await fence();
  assert.ok(session.peer.movement.every(sample => sample.z >= 9.299), 'pre-open held finger leaked passage');
  await touch('touchEnd');
  const postOpen = session.peer.movement.length;
  const echoes = session.peer.teleportAcks;
  await touch('touchStart', await point(forward));
  try {
    await until(() => session.peer.movement.slice(postOpen).some(sample => sample.z < 7.92),
      'fresh physical D-pad press could not cross the rendered open pair');
  } finally { await touch('touchEnd'); }
  assert.ok(session.peer.movement.slice(postOpen).some(sample => sample.z > 8 && sample.z < 9));
  assert.equal(session.peer.teleportAcks, echoes, 'passage must be actual player movement, not teleport');
  const trace = await page.evaluate(() => localDoorContacts);
  for (const [event, target] of [['pointerdown', 'local-join'], ['pointermove', 'game'],
    ['pointercancel', 'fixture-touch-use-door'], ['pointerup', 'fixture-touch-use-door'],
    ['pointerdown', 'fixture-touch-forward']]) {
    assert.ok(trace.some(s => s[0] === event && s[1] === target && s[2] && s[3] === 'touch'),
      'native trusted Android event observed: ' + event + ' ' + target);
  }
  assert.equal(session.actions.length, 1);
  assert.equal(await hud.locator('#fixture-system-chat > li').textContent(), 'Android door <b>literal</b>');
  assert.match(await hud.locator('[data-slot="1"]').textContent(), /2 items/);
  assert.match(await hud.locator('[aria-current="true"][data-slot="3"]').textContent(), /empty/);
  session.socket.close(1000, 'local touch door fixture complete');
  await until(async () => session.peer.closed?.code === 1000 &&
    await status.getAttribute('data-state') === 'closed', 'trusted mobile passage or its same-live HUD proof incomplete');
  assert.equal(await panel.count(), 0);
  assert.equal(await hud.locator('#fixture-readonly-inventory,#fixture-system-chat,#fixture-action-bar').count(), 0);
  assert.deepEqual(sockets, [endpoint]);
  assert.deepEqual(errors, []);
  console.log('Packaged Android-emulated Local Door: trusted touch use, authoritative rendered pair, fresh D-pad passage and live scoped read-only HUD.',
    { viewport, closed: closed.oak, mixed: mixed.oak, opened: opened.oak, changed });
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
