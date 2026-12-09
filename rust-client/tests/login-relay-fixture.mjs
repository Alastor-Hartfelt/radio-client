import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createLoginPeer, expectedTrace, loginModes, loginUsername } from './login-relay-peer.mjs';

// All connections are isolated loopback fixtures. Completing this test is not entering Play.
const siteFiles = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript; charset=utf-8'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const server = http.createServer(async (req, res) => {
  if (req.url === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
      .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0"></canvas>');
    return;
  }
  const type = siteFiles.get(req.url);
  if (!type) {
    res.writeHead(404).end();
    return;
  }
  try {
    const data = await readFile(new URL('../site' + req.url, import.meta.url));
    res.writeHead(200, { 'Content-Type': type }).end(data);
  } catch {
    res.writeHead(500).end();
  }
});
const wispPath = '/synthetic-wisp-v1/';
const spawnPath = '/synthetic-wisp-v1-spawn/';
const terrainPath = '/synthetic-wisp-v1-terrain/';
const livePath = '/synthetic-wisp-v1-interactive/';
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
server.on('upgrade', (req, socket, head) => {
  const { port } = server.address();
  if ((!loginModes.includes(req.url) && req.url !== wispPath && req.url !== spawnPath && req.url !== terrainPath && req.url !== livePath) || req.headers.origin !== `http://127.0.0.1:${port}`) {
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req));
});

const seen = new Map();
const peerErrors = [];
relay.on('connection', (ws, req) => {
  const live = req.url === livePath;
  const terrain = live || req.url === terrainPath;
  const spawn = terrain || req.url === spawnPath;
  const wisp = spawn || req.url === wispPath;
  const dataHeader = Buffer.from([2, 1, 0, 0, 0]);
  const peer = createLoginPeer(wisp ? '/compression-mixed' : req.url,
    wisp ? 25565 : server.address().port,
    packet => ws.send(wisp ? Buffer.concat([dataHeader, packet]) : packet),
    wisp ? 'radio-fixture.invalid' : undefined, spawn, terrain, live);
  let connected = false;
  let ended = false;
  if (wisp) ws.send(Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]));
  let closed;
  const completion = new Promise(resolve => { closed = resolve; });
  const grant = () => ws.send(Buffer.from([3, 1, 0, 0, 0, 1, 0, 0, 0]));
  seen.set(req.url, {
    peer, trace: peer.trace, completion, ended: () => ended,
    finish() { ws.send(Buffer.from([4, 1, 0, 0, 0, 2])); },
  });
  ws.on('error', error => peerErrors.push(error));
  ws.on('close', closed);
  ws.on('message', (data, binary) => {
    try {
      if (!wisp) {
        peer.receive(data, binary);
        return;
      }
      assert.ok(binary && data.length >= 5);
      assert.equal(data.readUInt32LE(1), 1);
      if (!connected) {
        assert.deepEqual(data, Buffer.concat([
          Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), Buffer.from('radio-fixture.invalid'),
        ]));
        connected = true;
        grant();
      } else if (data[0] === 2 && !ended) {
        peer.receive(data.subarray(5), true);
        grant();
      } else {
        assert.deepEqual(data, Buffer.from([4, 1, 0, 0, 0, 2]));
        ended = true;
      }
    } catch (error) {
      peerErrors.push(error);
      ws.close(1002, 'invalid fixture packet');
    }
  });
});

function timeout(promise, milliseconds, label) {
  let timer;
  const expiration = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(label)), milliseconds);
  });
  return Promise.race([promise, expiration]).finally(() => clearTimeout(timer));
}

await new Promise((resolve, reject) => {
  server.once('error', reject);
  server.listen(0, '127.0.0.1', resolve);
});
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage();
  const pageErrors = [];
  page.on('pageerror', error => pageErrors.push(error.message));
  const origin = `http://127.0.0.1:${server.address().port}`;
  const unexpectedRequests = [];
  const guardRequests = page => page.route('**/*', route => {
    const actualOrigin = new URL(route.request().url()).origin;
    if (actualOrigin === origin || actualOrigin === origin.replace(/^http:/, 'ws:')) return route.continue();
    unexpectedRequests.push('non-loopback request');
    return route.abort();
  });
  await guardRequests(page);
  await page.goto(origin);
  await page.evaluate(async () => {
    const bindings = await import('/pkg/radio_rust_web.js');
    await bindings.default();
    if (typeof bindings.probe_local_login !== 'function') throw new Error('Missing probe_local_login export');
    globalThis.probeLocalLogin = bindings.probe_local_login;
    globalThis.probeWispLogin = bindings.probe_wisp_local_login;
    globalThis.probeWispSpawn = bindings.probe_wisp_local_spawn;
    globalThis.probeWispTerrain = bindings.probe_wisp_local_terrain;
  });

  for (const mode of loginModes) {
    const url = origin.replace(/^http:/, 'ws:') + mode;
    const result = await timeout(page.evaluate(async ({ url, username }) => {
      try {
        return { success: await globalThis.probeLocalLogin(url, username) };
      } catch (error) {
        return { error: error instanceof Error ? error.message : String(error) };
      }
    }, { url, username: loginUsername }), 8000, `browser login timed out: ${mode}`);

    const peer = seen.get(mode);
    assert.ok(peer, `login probe did not open the synthetic relay: ${mode}`);
    // Wait for peer close so queued acknowledgements cannot race the assertions.
    await timeout(peer.completion, 3500, `login probe did not close its loopback socket: ${mode}`);
    assert.deepEqual(peerErrors, [], 'synthetic relay rejected the client traffic');
    assert.deepEqual(peer.trace, expectedTrace(mode), mode);

    if (mode === '/trailing-zlib') assert.match(result.error ?? '', /zlib|trailing|frame/i, mode);
    else if (mode === '/invalid-registry') assert.match(result.error ?? '', /presence|registry/i, mode);
    else if (mode === '/encryption') assert.match(result.error ?? '', /encrypt|authenticat/i, mode);
    else assert.deepEqual(result, { success: 'Configuration finished (not in play)' }, mode);
  }
  const wispUrl = origin.replace(/^http:/, 'ws:') + wispPath;
  const proxied = await timeout(page.evaluate(url => globalThis.probeWispLogin(url, 'RadioFixture'), wispUrl),
    8000, 'browser Wisp probe timed out');
  assert.equal(proxied, 'Configuration finished (not in play)');
  const wispPeer = seen.get(wispPath);
  await timeout(wispPeer.completion, 3500, 'Wisp fixture did not close');
  assert.deepEqual(peerErrors, []);
  assert.equal(wispPeer.ended(), true);
  assert.deepEqual(wispPeer.trace, expectedTrace('/compression-mixed'));
  console.log('Chromium/WASM verified Java login through a synthetic Wisp v1 relay with zero-credit startup.');
  const spawnUrl = origin.replace(/^http:/, 'ws:') + spawnPath;
  const result = await timeout(page.evaluate(url => globalThis.probeWispSpawn(url, 'RadioFixture'), spawnUrl),
    8000, 'browser Wisp spawn probe timed out');
  assert.equal(result, 'Synthetic Play spawn acknowledged');
  const spawnPeer = seen.get(spawnPath);
  await timeout(spawnPeer.completion, 3500, 'spawn fixture did not close');
  assert.deepEqual(peerErrors, []);
  assert.equal(spawnPeer.ended(), true);
  assert.deepEqual(spawnPeer.trace, expectedTrace('/compression-mixed', true));
  console.log('Chromium/WASM acknowledged an absolute synthetic Play spawn over Wisp v1 (no chunks or gameplay).');
  const terrainUrl = origin.replace(/^http:/, 'ws:') + terrainPath;
  assert.equal(await timeout(page.evaluate(url => globalThis.probeWispTerrain(url, 'RadioFixture'), terrainUrl),
    8000, 'browser terrain fixture timed out'), 'Synthetic network terrain loaded');
  const terrainPeer = seen.get(terrainPath);
  await timeout(terrainPeer.completion, 3500, 'terrain fixture did not close');
  assert.deepEqual(peerErrors, []);
  assert.equal(terrainPeer.ended(), true);
  assert.deepEqual(terrainPeer.trace, expectedTrace('/compression-mixed', true));
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network');
  const canvas = page.locator('#game');
  const before = PNG.sync.read(await canvas.screenshot());
  let grass = 0;
  let stone = 0;
  for (let i = 0; i < before.data.length; i += 4) {
    const [r, g, b] = before.data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 10) grass++;
    if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(b - g) < 15) stone++;
  }
  assert.ok(grass > 100 && stone > 100, `expected visible grass floor and stone wall: ${grass}/${stone}`);
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await page.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
      null, { timeout: 4000 });
  } finally {
    await page.keyboard.up('w');
  }
  const [x, y, z] = (await canvas.getAttribute('data-camera')).split(';')[0].split(',').map(Number);
  assert.ok(Math.abs(x - 8) < 0.01 && Math.abs(y - 2.62) < 0.01 && z >= 8.29 && z < 8.7,
    `camera must stop short of the server-provided wall, got ${x},${y},${z}`);
  const after = PNG.sync.read(await canvas.screenshot());
  assert.ok(!after.data.equals(before.data), 'W should move toward the wall and change the rendered image');
  console.log('Chromium/WASM rendered the loopback server’s terrain; W moved and stopped at its stone wall.');
  const liveUrl = origin.replace(/^http:/, 'ws:') + livePath;
  for (let attempt = 0; attempt < 2; ++attempt) {
    const livePage = await browser.newPage();
    livePage.on('pageerror', error => pageErrors.push(error.message));
    await guardRequests(livePage);
    const offOrigin = [];
    livePage.on('request', request => { if (!request.url().startsWith(origin + '/')) offOrigin.push(request.url()); });
    await livePage.addInitScript(() => {
      const start = AudioBufferSourceNode.prototype.start;
      globalThis.fixtureAudioStarts = [];
      AudioBufferSourceNode.prototype.start = function(...args) {
        const pcm = this.buffer.getChannelData(0);
        globalThis.fixtureAudioStarts.push({ frames: pcm.length, sampleRate: this.buffer.sampleRate,
          nonZero: pcm.some(value => Math.abs(value) > 0.005) });
        return start.apply(this, args);
      };
    });
    await livePage.goto(origin);
    await livePage.evaluate(async url => {
      const bindings = await import('/pkg/radio_rust_web.js');
      await bindings.default();
      globalThis.interactive = bindings.probe_wisp_local_interactive(url, 'RadioFixture')
        .then(value => ({ value }), error => ({ error: String(error) }));
    }, liveUrl);
    await livePage.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
      null, { timeout: 4500 });
    const active = seen.get(livePath);
    const liveCanvas = livePage.locator('#game');
    const hotbar = livePage.locator('#fixture-hotbar');
    await livePage.waitForFunction(() => document.querySelector('#fixture-hotbar')?.textContent.includes('item 9 ×3'),
      null, { timeout: 3500 });
    await liveCanvas.focus();
    await livePage.keyboard.press('2');
    await livePage.waitForFunction(() => {
      const bar = document.querySelector('#fixture-hotbar');
      return bar?.dataset.selected === '2' && bar.textContent.includes('[2: item 9 ×2]');
    }, null, { timeout: 3500 });
    assert.deepEqual(active.peer.selections, [1]);
    assert.equal(await hotbar.getAttribute('data-selected'), '2');
    assert.equal(active.peer.packDeclines, 1);
    assert.equal(active.peer.playTokenPongs, 1);
    assert.deepEqual(offOrigin, [], 'pack decline must not fetch the offered URL');

    const status = livePage.locator('#fixture-player-status');
    assert.match(await status.textContent(), /Health 17\.5 · Food 18 · XP level 7 · Creative/);
    const audio = livePage.locator('#fixture-audio');
    assert.equal(await audio.getAttribute('data-state'), 'disabled');
    active.peer.stoneSound();
    await livePage.waitForFunction(() => Number(document.querySelector('#fixture-audio').dataset.discarded) >= 1,
      null, { timeout: 3500 });
    assert.deepEqual(await livePage.evaluate(() => globalThis.fixtureAudioStarts), []);
    await audio.click();
    await livePage.waitForFunction(() => document.querySelector('#fixture-audio').dataset.state === 'ready',
      null, { timeout: 3500 });
    active.peer.stoneSound();
    await livePage.waitForFunction(() => Number(document.querySelector('#fixture-audio').dataset.played) === 1,
      null, { timeout: 3500 });
    const tones = await livePage.evaluate(() => globalThis.fixtureAudioStarts);
    assert.equal(tones.length, 1);
    assert.equal(tones[0].sampleRate, 22050);
    assert.ok(tones[0].nonZero && tones[0].frames > 100);
    active.peer.spawnEntity();
    await livePage.waitForFunction(() => document.querySelector('#game').dataset.bundleOpen === 'true',
      null, { timeout: 3500 });
    assert.equal(await liveCanvas.getAttribute('data-entities'), '0', 'entity must not be visible in incomplete bundle');
    active.peer.closeBundle();
    await livePage.waitForFunction(() => document.querySelector('#game').dataset.entities === '1',
      null, { timeout: 3500 });
    const figure = PNG.sync.read(await liveCanvas.screenshot());
    let cyan = 0;
    for (let i = 0; i < figure.data.length; i += 4) {
      const [r, g, b] = figure.data.subarray(i, i + 3);
      if (r < 75 && b > g + 10 && g > r + 35 && b > 95) cyan++;
    }
    assert.ok(cyan > 100, 'remote entity must render its cyan proxy rather than only terrain');
    active.peer.moveEntity(3072);
    await livePage.waitForFunction(() => document.querySelector('#game').dataset.entityLeadX === '8.750');
    const movedEntity = PNG.sync.read(await liveCanvas.screenshot());
    assert.ok(!figure.data.equals(movedEntity.data), 'position packet must move rendered entity pixels');
    active.peer.moveEntity(-3072);
    await livePage.waitForFunction(() => document.querySelector('#game').dataset.entityLeadX === '8.000');
    await liveCanvas.click();
    await livePage.waitForFunction(() => document.querySelector('#game').dataset.entities === '0',
      null, { timeout: 3500 });
    assert.equal(active.peer.entityAttacks, 1);
    assert.equal(active.peer.entitySwings, 1);
    const bright = PNG.sync.read(await liveCanvas.screenshot());
    const lightRevision = Number(await liveCanvas.getAttribute('data-terrain-revision'));
    active.peer.ambient(2);
    await livePage.waitForFunction(revision => Number(document.querySelector('#game').dataset.terrainRevision) > revision,
      lightRevision, { timeout: 3500 });
    const dim = PNG.sync.read(await liveCanvas.screenshot());
    let darker = 0;
    for (let i = 0; i < bright.data.length; i += 4) {
      if (bright.data[i] > dim.data[i] + 12 && bright.data[i + 1] > dim.data[i + 1] + 12) darker++;
    }
    assert.ok(darker > 100, 'server light delta must visibly darken rendered terrain');
    await liveCanvas.focus();
    await livePage.keyboard.down('w');
    try {
      await livePage.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
        null, { timeout: 4500 });
      const start = Date.now();
      while (!active.peer.movement.some(move => move.collided) && Date.now() - start < 1800) {
        await new Promise(resolve => setTimeout(resolve, 15));
      }
    } finally {
      await livePage.keyboard.up('w');
    }
    assert.deepEqual(peerErrors, [], "relay rejected interactive data");
    assert.ok(active.peer.movement.length >= 2 && active.peer.movement.some(move => move.collided));
    assert.ok(active.peer.playPongs >= 1, 'server should receive a live Play keepalive response');
    assert.equal(active.peer.chunkAcks, 1, 'client should acknowledge the initial chunk batch');
    const wallRevision = Number(await liveCanvas.getAttribute('data-terrain-revision'));
    await liveCanvas.click();
    await livePage.waitForFunction(revision => Number(document.querySelector('#game').dataset.terrainRevision) >= revision + 2,
      wallRevision, { timeout: 3500 });
    assert.deepEqual(active.peer.actions, ['break'], 'targeted creative fixture dig reached the server');
    assert.equal(active.peer.swung, 1);
    await livePage.keyboard.down('w');
    try {
      await livePage.waitForFunction(() => Number(document.querySelector('#game').dataset.camera.split(';')[0].split(',')[2]) < 6.9,
        null, { timeout: 3500 });
    } finally {
      await livePage.keyboard.up('w');
    }
    active.peer.forget();
    await livePage.waitForFunction(() => Number(document.querySelector('#game').dataset.vertices) === 0,
      null, { timeout: 3000 });
    active.peer.resend();
    await livePage.waitForFunction(() => Number(document.querySelector('#game').dataset.vertices) > 0,
      null, { timeout: 3000 });
    assert.equal(active.peer.chunkAcks, 2, 'reloaded chunk batch should be acknowledged');
    active.finish();
    assert.deepEqual(await timeout(livePage.evaluate(() => globalThis.interactive),
      4500, 'interactive session did not settle'), { value: 'Synthetic interactive session completed' });
    await timeout(active.completion, 3500, 'interactive relay socket did not close');
    assert.deepEqual(peerErrors, []);
    await livePage.close();
  }
  console.log('Chromium/WASM exchanged live loopback movement and keepalives, sent a block action, crossed the server-opened wall, acknowledged chunk batches, applied light, verified hotbar and pack refusal, played an original cue after consent, updated HUD stats, committed an entity bundle, and reconnected.');
  assert.deepEqual(pageErrors, [], 'uncaught browser errors');
  assert.deepEqual(unexpectedRequests, [], 'server metadata must not trigger a request');
  console.log('Chromium/WASM passed synthetic protocol-776 login and configuration (compression, split/coalesced frames, and explicit failures).');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
