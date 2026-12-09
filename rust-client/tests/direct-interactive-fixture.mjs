import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';

const jsPath = '/pkg/radio_rust_web.js';
const wasmPath = '/pkg/radio_rust_web_bg.wasm';
const server = http.createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' })
    .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
  if (url !== jsPath && url !== wasmPath) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === jsPath ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const errors = [];
const sessions = new Map();
const routes = new Set(['/first', '/reconnect', '/early-close']);
server.on('upgrade', (req, socket, head) => {
  if (!routes.has(req.url) || req.headers.origin !== 'http://127.0.0.1:' + server.address().port) {
    socket.destroy();
    return;
  }
  wsServer.handleUpgrade(req, socket, head, client => wsServer.emit('connection', client, req));
});
wsServer.on('connection', (socket, { url }) => {
  socket.on('error', error => errors.push(error));
  if (url === '/early-close') {
    socket.close(1000, 'before world');
    return;
  }
  const peer = createDirectInteractivePeer({ send: bytes => socket.send(bytes) });
  const session = { peer, socket };
  sessions.set(url, session);
  socket.on('message', (bytes, binary) => {
    try {
      peer.receive(bytes, binary);
    } catch (error) {
      errors.push(error);
      socket.close(1002, 'invalid fixture packet');
    }
  });
  socket.once('close', (code, reason) => {
    try {
      peer.observeClose(code, reason);
    } catch (error) {
      errors.push(error);
    }
  });
});

async function eventually(predicate) {
  const deadline = Date.now() + 4000;
  while (!predicate()) {
    assert.deepEqual(errors, []);
    if (Date.now() >= deadline) assert.fail('Direct peer did not observe expected Play packets');
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser;
async function open(route, page = null) {
  page ??= await browser.newPage();
  page.on('pageerror', error => errors.push(error));
  await page.goto(origin);
  await page.evaluate(async ({ url, username, jsPath }) => {
    const mod = await import(jsPath);
    await mod.default();
    globalThis.directResult = Promise.resolve(mod.probe_eagler_local_interactive(url, username))
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { url: origin.replace(/^http:/, 'ws:') + route, username: directInteractiveUsername, jsPath });
  return page;
}
async function result(page) {
  return await page.evaluate(() => globalThis.directResult);
}

try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const early = await open('/early-close');
  assert.match((await result(early)).error ?? '', /closed before clean interactive completion/);
  await early.close();

  const page = await open('/first');
  const canvas = page.locator('#game');
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const { peer, socket } = sessions.get('/first');
  assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
  await eventually(() => peer.chunkAcks === 1 && peer.keepAliveReplies === 1);
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await page.waitForFunction(() => document.querySelector('#game').dataset.collision === 'blocked',
      null, { timeout: 4000 });
    await eventually(() => peer.movement.some(m => m.collided && m.onGround));
  } finally {
    await page.keyboard.up('w');
  }
  const movements = peer.movement;
  assert.ok(movements.length > 1 && movements.at(-1).z < movements[0].z - 0.2,
    'the direct peer saw actual movement, not just a spawn acknowledgment');

  const before = Number(await canvas.getAttribute('data-terrain-revision'));
  peer.forget();
  await page.waitForFunction(rev => {
    const { dataset } = document.querySelector('#game');
    return Number(dataset.terrainRevision) > rev && Number(dataset.vertices) === 0;
  }, before, { timeout: 4000 });
  peer.resend();
  await page.waitForFunction(rev => {
    const { dataset } = document.querySelector('#game');
    return Number(dataset.terrainRevision) >= rev + 2 && Number(dataset.vertices) > 0;
  }, before, { timeout: 4000 });
  peer.keepAlive();
  await eventually(() => peer.chunkAcks === 2 && peer.keepAliveReplies === 2);
  socket.close(1000, 'fixture complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => peer.closed?.code === 1000);

  // Reload in the same page and establish a fresh WebSocket/Play session.
  await open('/reconnect', page);
  await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
    null, { timeout: 4000 });
  const reconnect = sessions.get('/reconnect');
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await eventually(() => reconnect.peer.chunkAcks === 1 && reconnect.peer.keepAliveReplies === 1 &&
      reconnect.peer.movement.length > 0);
  } finally {
    await page.keyboard.up('w');
  }
  reconnect.socket.close(1000, 'reconnect complete');
  assert.deepEqual(await result(page), { ok: 'Synthetic direct EaglerX interactive session completed' });
  await eventually(() => reconnect.peer.closed?.code === 1000);
  assert.deepEqual(reconnect.peer.trace, expectedDirectInteractiveTrace());
  assert.deepEqual(errors, []);
  console.log('Chromium/WASM sustained direct EaglerX loopback movement, collision, unload/reload, keepalive, and a fresh rejoin.');
} finally {
  await browser?.close();
  for (const client of wsServer.clients) client.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
