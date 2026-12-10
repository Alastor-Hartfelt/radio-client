// Real Chromium and the packaged no-auth EaglerX direct terrain probe.
// This loopback test proves receipt/readiness, not metadata UI or command execution.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { expectedDirectPlayTrace } from './direct-play-peer.mjs';
import {
  createPlayMetadataPeer, expectedMetadata, playMetadataPath, malformedMetadataPath, playMetadataUsername,
} from './play-metadata-peer.mjs';
import {
  createPresentationPeer, invalidBossBarPath, invalidScoreboardPath, invalidTeamsPath,
  presentationFrames, presentationPath, presentationRoutes, presentationText,
} from './play-presentation-peer.mjs';

const host = '127.0.0.1';
const js = '/pkg/radio_rust_web.js';
const wasm = '/pkg/radio_rust_web_bg.wasm';
const presentation = process.argv.includes('--presentation');
const routes = presentation ? [playMetadataPath, ...presentationRoutes] : [playMetadataPath, malformedMetadataPath];
const decodeFailure = new Map([
  [malformedMetadataPath, 'CommandTree(Truncated)'],
  [invalidScoreboardPath, 'Scoreboard(UnsupportedNumberFormat)'],
  [invalidTeamsPath, 'Team(InvalidAction)'],
  [invalidBossBarPath, 'BossBar(UnknownFlags)'],
]);
const site = createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
  if (url !== js && url !== wasm) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === js ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch { res.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const peers = new Map();
const errors = [];
site.on('upgrade', (req, connection, head) => {
  if (!routes.includes(req.url) || peers.has(req.url) ||
      req.headers.origin !== `http://${host}:${site.address().port}`) return connection.destroy();
  relay.handleUpgrade(req, connection, head, ws => relay.emit('connection', ws, req.url));
});
relay.on('connection', (socket, path) => {
  const build = presentationRoutes.includes(path) ? createPresentationPeer : createPlayMetadataPeer;
  const peer = build({ path, send: bytes => socket.send(bytes) });
  const closed = new Promise(resolve => socket.once('close', resolve));
  peers.set(path, { peer, closed });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (data, binary) => {
    try { peer.receive(data, binary); }
    catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected client fixture packet');
    }
  });
});

async function until(predicate, label) {
  const deadline = Date.now() + 5000;
  while (!predicate()) {
    assert.deepEqual(errors, [], label);
    if (Date.now() >= deadline) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

async function within(promise, label) {
  let timer;
  try {
    return await Promise.race([
      promise, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(label)), 5000); }),
    ]);
  } finally { clearTimeout(timer); }
}

function assertTerrainPixels(bytes) {
  const { data } = PNG.sync.read(bytes);
  let grass = 0;
  let stone = 0;
  for (let i = 0; i < data.length; i += 4) {
    const [r, g, b] = data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 10) ++grass;
    if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(b - g) < 15) ++stone;
  }
  assert.ok(grass > 100 && stone > 100, `expected first-column grass and stone pixels, got ${grass}/${stone}`);
  return data;
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
let browser;
try {
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  const origin = `http://${host}:${site.address().port}`;
  let controlPixels;
  for (const path of routes) {
    const page = await browser.newPage({ viewport: { width: 550, height: 410 } });
    const frames = [];
    const sent = [];
    let socketCount = 0;
    const endpoint = origin.replace(/^http:/, 'ws:') + path;
    page.on('pageerror', error => errors.push(error.message));
    page.on('websocket', socket => {
      ++socketCount;
      if (socket.url() !== endpoint) errors.push('unexpected non-fixture websocket');
      socket.on('framereceived', ({ payload }) => frames.push(payload));
      socket.on('framesent', ({ payload }) => sent.push(payload));
    });
    await page.route('**/*', route => {
      const url = route.request().url();
      if (new URL(url).origin === origin || url === endpoint) return route.continue();
      errors.push('unexpected non-fixture request');
      return route.abort();
    });
    await page.goto(origin);
    await page.evaluate(async ({ endpoint, username }) => {
      const module = await import('/pkg/radio_rust_web.js');
      await module.default();
      globalThis.playMetadataFixture = module.probe_eagler_local_terrain(endpoint, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint, username: playMetadataUsername });
    await until(() => peers.get(path)?.peer.metadataPhase === 'holding-terrain', 'exact spawn reply not observed');
    const { peer, closed } = peers.get(path);
    const canvas = page.locator('#game');
    const expected = presentationRoutes.includes(path) ? presentationFrames(path) : expectedMetadata(path);
    const labels = expected.map(frame => frame[0]);
    // The WebSocket peer can finish receiving the spawn echo before Chrome
    // has delivered its corresponding inspector events to the test process.
    // Fence on the exact nine startup frames before sending new metadata.
    const expectedStartup = expectedDirectPlayTrace('/terrain').length;
    await until(() => sent.length >= expectedStartup, 'Chromium inspector did not report the exact startup frames');
    assert.equal(sent.length, expectedStartup, 'unexpected frame before staged Play metadata');
    const sentBefore = expectedStartup;
    const start = () => frames.findIndex(body => Buffer.isBuffer(body) && body.equals(expected[0]));

    peer.sendMetadata();
    await until(() => start() >= 0 && frames.length >= start() + expected.length, 'browser did not receive staged Play metadata');
    assert.deepEqual(frames.slice(start()), expected, 'all metadata messages arrive before any chunk');
    assert.equal(await canvas.getAttribute('data-terrain-source'), null);
    assert.equal(await canvas.getAttribute('data-frame'), null);

    if (path === playMetadataPath || path === presentationPath) {
      peer.releaseTerrain();
      assert.deepEqual(await within(page.evaluate(() => globalThis.playMetadataFixture), 'first terrain never resolved'),
        { ok: 'Synthetic direct EaglerX terrain loaded' });
      await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
        null, { timeout: 4000 });
      assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
      const pixels = assertTerrainPixels(await canvas.screenshot());
      if (path === playMetadataPath) controlPixels = pixels;
      else assert.deepEqual(pixels, controlPixels, 'active presentation packets did not obscure/render over terrain');
      assert.deepEqual(peer.metadataEvents, [...labels, 0x2d]);
    } else {
      const result = await within(page.evaluate(() => globalThis.playMetadataFixture), 'known truncated packet did not reject');
      assert.match(result.error ?? '', /invalid direct Eagler terrain exchange/i);
      assert.ok(result.error.includes(decodeFailure.get(path)), 'the intended field validator should reject the fixture');
      assert.doesNotMatch(result.error, /Radio|help/);
      assert.equal(await canvas.getAttribute('data-frame'), null);
      for (const value of presentationText) assert.ok(!result.error.includes(value));
      assert.deepEqual(peer.metadataEvents, labels);
      assert.throws(() => peer.releaseTerrain(), /never releases/);
    }
    await within(closed, 'fixture websocket did not tear down');
    assert.equal(socketCount, 1);
    assert.equal(sent.length, sentBefore, 'metadata or initial terrain produced no additional outgoing frames');
    const visibleText = await page.locator('body').innerText();
    for (const value of presentationText) {
      assert.ok(!visibleText.includes(value), 'packet text must stay out of the fixture UI');
    }
    assert.deepEqual(peer.trace, expectedDirectPlayTrace('/terrain'), 'no replies beyond exact login, config and spawn');
    assert.equal(await page.locator('input, textarea, button, a, [role="combobox"], [role="listbox"]').count(), 0,
      'receiving metadata must not create an interactive command, profile or recipe surface');
    assert.deepEqual(errors, []);
    await page.close();
  }
  if (presentation) console.log('Chromium/WASM strict Direct validated scoreboard, team and boss metadata before visible terrain with unchanged pixels and no new sends or UI. Bad variants failed before drawing.');
  else console.log('Chromium/WASM strict Play validated commands, player info and recipes before first terrain without replies/UI; known truncated metadata rejected before rendering.');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
