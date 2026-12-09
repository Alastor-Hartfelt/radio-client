// Packaged WASM, a real Chromium WebGL2 canvas, and a local-only peer.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectHurtPeer, hurtFixturePath, hurtFixtureUsername } from './direct-hurt-peer.mjs';
import { expectedDirectInteractiveTrace } from './direct-interactive-peer.mjs';

const media = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const browserWidth = 640, browserHeight = 456;
const server = http.createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' })
    .end('<!doctype html><style>body{margin:0}#status{height:32px;margin:0}canvas{display:block;width:640px;height:416px}</style><p id="status"></p><canvas id="game" tabindex="0"></canvas>');
  if (!media.has(url)) return response.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': media.get(url) }).end(bytes);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
let fixture;
server.on('upgrade', (request, socket, head) => {
  if (request.url !== hurtFixturePath ||
      request.headers.origin !== 'http://127.0.0.1:' + server.address().port) return socket.destroy();
  relay.handleUpgrade(request, socket, head, client => relay.emit('connection', client));
});
relay.on('connection', socket => {
  const peer = createDirectHurtPeer({ send: bytes => socket.send(bytes) });
  fixture = { peer, socket };
  socket.on('error', error => errors.push(error));
  socket.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) { errors.push(error); socket.close(1002, 'invalid fixture packet'); }
  });
  socket.on('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error); }
  });
});

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
async function until(check, label, ms = 3500) {
  const deadline = performance.now() + ms;
  for (;;) {
    assert.deepEqual(errors, []);
    const value = await check();
    if (value) return value;
    if (performance.now() >= deadline) assert.fail(label);
    await sleep(12);
  }
}

function pinkMasks(image) {
  const masks = [[], []];
  for (let y = 32; y < image.height; y++) {
    for (let x = 0; x < image.width; x++) {
      const index = (y * image.width + x) * 4;
      const [red, green, blue] = image.data.subarray(index, index + 3);
      if (red > green + 26 && blue > green + 20)
        masks[Number(x >= image.width / 2)].push(index);
    }
  }
  return masks;
}

function score(image, reference, mask) {
  if (image.width !== reference.width || image.height !== reference.height) return null;
  let warm = 0, changed = 0;
  for (const index of mask) {
    const r = image.data[index], g = image.data[index + 1], b = image.data[index + 2];
    if (r > g + 35 && r > b + 35 && Math.abs(g - b) <= 20 && reference.data[index + 2] > b + 25) ++warm;
    if ([0, 1, 2].some(offset => Math.abs(image.data[index + offset] - reference.data[index + offset]) > 12)) ++changed;
  }
  return { warm, changed };
}

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser, cdp;
try {
  browser = await chromium.launch({
    args: ['--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--use-angle=swiftshader'],
  });
  const page = await browser.newPage({ viewport: { width: browserWidth, height: browserHeight } });
  page.on('pageerror', error => errors.push(error));
  await page.goto(origin);
  await page.evaluate(async ({ url, username }) => {
    const module = await import('/pkg/radio_rust_web.js');
    await module.default();
    if (typeof module.probe_eagler_local_hurt !== 'function') throw new Error('Missing local hurt fixture export');
    globalThis.done = Promise.resolve(module.probe_eagler_local_hurt(url, username))
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { url: origin.replace(/^http:/, 'ws:') + hurtFixturePath, username: hurtFixtureUsername });

  const canvas = page.locator('#game');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network');
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  await until(() => fixture?.peer.chunkAcks === 1 && fixture.peer.keepAliveReplies === 1, 'Direct bootstrap not complete');
  assert.deepEqual(fixture.peer.trace, expectedDirectInteractiveTrace());
  fixture.peer.pose();
  await until(() => fixture.peer.teleportAcks === 1, 'fixture camera pose did not arrive');
  fixture.peer.spawnPair();
  await page.waitForFunction(() => document.querySelector('#game').dataset.entities === '2');
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const builds = await canvas.getAttribute('data-terrain-mesh-builds');
  const columns = await canvas.getAttribute('data-terrain-column-builds');
  assert.equal(Number(builds), 1, 'authoritative terrain should already be cached');
  assert.ok(Number(columns) > 0, 'initial terrain column must be meshed');
  const reference = PNG.sync.read(await page.screenshot());
  const [targetMask, controlMask] = pinkMasks(reference);
  assert.ok(targetMask.length > 150 && controlMask.length > 150,
    'both actual model silhouettes must be visible: ' + [targetMask.length, controlMask.length]);

  await page.evaluate(() => {
    globalThis.hurtFrames = [];
    const game = document.querySelector('#game');
    new MutationObserver(() => {
      hurtFrames.push({ id: game.dataset.entityHurtId ?? '', ms: performance.now() });
    }).observe(game, { attributes: true, attributeFilter: ['data-entity-hurt-id'] });
  });
  const marks = () => page.evaluate(() => globalThis.hurtFrames.slice());
  const current = () => canvas.getAttribute('data-entity-hurt-id');
  // Compositor capture runs continuously through the effect at real speed;
  // it does not freeze the preview clock or rely on one delayed screenshot.
  cdp = await page.context().newCDPSession(page);
  const frames = [];
  cdp.on('Page.screencastFrame', ({ data, sessionId }) => {
    const time = performance.now();
    cdp.send('Page.screencastFrameAck', { sessionId }).catch(() => {});
    frames.push({ data, time });
    if (frames.length > 120) frames.shift();
  });
  await cdp.send('Page.startScreencast', {
    format: 'png', maxWidth: browserWidth, maxHeight: browserHeight, everyNthFrame: 1,
  });
  const compare = image => ({
    target: score(image, reference, targetMask),
    other: score(image, reference, controlMask),
  });
  const recordsSince = since => frames.filter(frame => frame.time >= since).map(frame => {
    frame.result ??= compare(PNG.sync.read(Buffer.from(frame.data, 'base64')));
    return frame;
  }).filter(frame => frame.result.target && frame.result.other);
  const warmThreshold = Math.max(140, Math.round(targetMask.length * 0.4));
  const targetNormal = state => state.target.warm <= 3 && state.target.changed <= 12;
  const controlNormal = state => state.other.warm <= 3 && state.other.changed <= 12;

  for (const kind of ['unrelated', 'local', 'unknown', 'damage']) {
    const since = performance.now();
    const count = fixture.peer.keepAliveReplies + 1;
    fixture.peer.notice(kind);
    fixture.peer.keepAlive(); // Valid response proves earlier notice was read in wire order.
    await until(() => fixture.peer.keepAliveReplies === count, kind + ' barrier not received');
    await sleep(525); // Observe the full possible pulse, including a transient.
    assert.equal(await current() ?? '', '', kind + ' must not tint any actor');
    assert.ok((await marks()).every(mark => mark.id === ''), kind + ' must not pulse even briefly');
    for (const frame of recordsSince(since)) {
      assert.ok(targetNormal(frame.result) && controlNormal(frame.result), kind + ' changed actor pixels');
    }
    const final = compare(PNG.sync.read(await page.screenshot()));
    assert.ok(targetNormal(final) && controlNormal(final), kind + ' changed the final actor pixels');
  }

  async function flash(label) {
    const since = performance.now();
    fixture.peer.notice('target');
    const warm = await until(() => recordsSince(since).find(({ result }) =>
      result.target.warm >= warmThreshold && controlNormal(result)), label + ': no real target-only warm pixels', 1200);
    assert.equal(await current(), '42', label + ': diagnostic must identify the actual rendered target');
    return { since, warm };
  }

  const first = await flash('first flash');
  const normal = await until(() => recordsSince(first.warm.time + 1)
    .find(({ result }) => targetNormal(result) && controlNormal(result)), 'target tint did not clear', 1450);
  assert.ok(normal.time - first.warm.time < 1200, 'expected brief observed effect');
  assert.equal(await current() ?? '', '');
  const pulse = (await marks()).filter(mark => mark.id === '42' || mark.id === '').slice(-2);
  assert.deepEqual(pulse.map(mark => mark.id), ['42', '']);
  assert.ok(pulse[1].ms - pulse[0].ms > 0 && pulse[1].ms - pulse[0].ms < 1200, 'unexpected elapsed tint duration');
  assert.equal(await canvas.getAttribute('data-terrain-mesh-builds'), builds);

  // Keep the production cooldown real, then replace the UUID while the
  // second pulse is still active. Fresh actor pixels must not inherit old tint.
  await sleep(Math.max(0, first.since + 1675 - performance.now()));
  const second = await flash('second flash');
  const replacedAt = performance.now();
  fixture.peer.removeTarget();
  fixture.peer.respawnTarget();
  const replacement = await until(() => recordsSince(replacedAt).find(({ result }) =>
    targetNormal(result) && controlNormal(result)), 'replacement did not draw untinted', 850);
  assert.ok(replacement.time - second.since < 465, 'replacement must be normal before original tint expiry');
  assert.equal(await canvas.getAttribute('data-entities'), '2');
  assert.equal(await current() ?? '', '');
  assert.equal(await canvas.getAttribute('data-terrain-mesh-builds'), builds);
  assert.equal(await canvas.getAttribute('data-terrain-column-builds'), columns);
  assert.deepEqual(fixture.peer.observationTrace(), [
    'spawn-target', 'spawn-other', 'unrelated', 'local', 'unknown', 'damage',
    'target', 'target', 'remove-target', 'respawn-target',
  ]);

  fixture.socket.close(1000, 'observation complete');
  await until(() => fixture.peer.closed?.code === 1000, 'expected normal close');
  assert.deepEqual(await page.evaluate(() => globalThis.done), { ok: 'Synthetic direct EaglerX interactive session completed' });
  assert.deepEqual(errors, []);
  console.log('Chromium/WebGL2: authoritative target-only tint and expiry, ignored notices, fresh actor lifetime, unchanged cached terrain.', {
    targetWarmPixels: first.warm.result.target.warm,
    controlChangedPixels: first.warm.result.other.changed,
    activeMs: Math.round(pulse[1].ms - pulse[0].ms),
    replacementNormalMs: Math.round(replacement.time - second.since),
    terrainBuilds: Number(builds),
    terrainColumnBuilds: Number(columns),
  });
} finally {
  if (cdp) await cdp.send('Page.stopScreencast').catch(() => {});
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
