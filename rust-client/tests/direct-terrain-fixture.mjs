import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import { createDirectPlayPeer, directPlayModes, expectedDirectPlayTrace, directTerrainUsername } from './direct-play-peer.mjs';

const types = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript; charset=utf-8'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const server = http.createServer(async (req, res) => {
  if (req.url === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
      .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
    return;
  }
  const type = types.get(req.url);
  if (!type) return res.writeHead(404).end();
  try {
    const data = await readFile(new URL('../site' + req.url, import.meta.url));
    res.writeHead(200, { 'Content-Type': type }).end(data);
  } catch {
    res.writeHead(500).end();
  }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const peers = new Map();
const errors = [];
server.on('upgrade', (req, socket, head) => {
  if (!directPlayModes.includes(req.url) || req.headers.origin !== 'http://127.0.0.1:' + server.address().port) {
    socket.destroy();
    return;
  }
  wsServer.handleUpgrade(req, socket, head, ws => wsServer.emit('connection', ws, req));
});
wsServer.on('connection', (socket, request) => {
  const peer = createDirectPlayPeer({ mode: request.url, send: data => {
    if (request.url === '/terrain' && data[0] === 0x2d) {
      socket.send(Buffer.from([0xee, 0xff, 2, 2, 0xa0, 0x5a, 1, 0xa1]));
    }
    socket.send(data);
  } });
  const closed = new Promise(resolve => socket.once('close', resolve));
  peers.set(request.url, { peer, closed });
  socket.on('error', error => errors.push(error));
  socket.on('message', (bytes, binary) => {
    try {
      peer.receive(bytes, binary);
    } catch (error) {
      errors.push(error);
      socket.close(1002, 'invalid fixture packet');
    }
  });
});

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
let browser;
function withTimeout(promise, timeout) {
  let pending;
  return Promise.race([promise, new Promise((_, reject) => {
    pending = setTimeout(() => reject(new Error('direct terrain fixture timed out')), timeout);
  })]).finally(() => clearTimeout(pending));
}

try {
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  const origin = 'http://127.0.0.1:' + server.address().port;
  for (const route of directPlayModes) {
    const page = await browser.newPage();
    page.on('pageerror', e => errors.push(e));
    await page.goto(origin);
    const result = await withTimeout(page.evaluate(async ({ url, username }) => {
      try {
        const module = await import('/pkg/radio_rust_web.js');
        await module.default();
        return { ok: await module.probe_eagler_local_terrain(url, username) };
      } catch (error) {
        return { error: String(error) };
      }
    }, { url: origin.replace(/^http:/, 'ws:') + route, username: directTerrainUsername }), 7000);
    const observation = peers.get(route);
    assert.ok(observation?.peer.complete, JSON.stringify(result));
    await withTimeout(observation.closed, 2500);
    assert.deepEqual(observation.peer.trace, expectedDirectPlayTrace(route));
    assert.deepEqual(errors, []);

    if (route !== '/terrain') {
      assert.match(result.error ?? '', /invalid direct Eagler terrain exchange/i);
      await page.close();
      continue;
    }
    assert.deepEqual(result, { ok: 'Synthetic direct EaglerX terrain loaded' });
    await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
      null, { timeout: 3500 });
    const canvas = page.locator('#game');
    const img = PNG.sync.read(await canvas.screenshot());
    let grass = 0;
    let stone = 0;
    for (let i = 0; i < img.data.length; i += 4) {
      const [r, g, b] = img.data.subarray(i, i + 3);
      if (g > b + 14 && g > r + 8) grass++;
      if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(b - g) < 15) stone++;
    }
    assert.ok(grass > 100 && stone > 100, 'direct fixture chunk must draw actual grass and stone pixels');
    await canvas.focus();
    await page.keyboard.down('w');
    try {
      await page.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
        null, { timeout: 4000 });
    } finally {
      await page.keyboard.up('w');
    }
    await page.close();
  }
  console.log('Chromium/WASM rendered a loopback direct EaglerX chunk; rejected raw boundary errors and TCP-prefixed terrain.');
} finally {
  await browser?.close();
  for (const client of wsServer.clients) client.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
