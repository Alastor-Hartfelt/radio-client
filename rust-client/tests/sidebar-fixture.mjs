// Packaged Chromium/Direct v5 fixture; optional literal server-score sidebar.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { WebSocketServer } from 'ws';
import {
  createDirectInteractivePeer, directInteractiveUsername, expectedDirectInteractiveTrace,
} from './direct-interactive-peer.mjs';
import { initialRows, markupTitle, objective, populate, reset, score, select, sidebarTitle } from './sidebar-peer.mjs';

const host = '127.0.0.1';
const routes = ['/default', '/sidebar', '/sidebar-reconnect'];
const content = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const site = createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><style>body{margin:0}canvas{display:block;width:640px;height:360px}#status{margin:0;height:36px}</style>' +
    '<p id="status"></p><canvas id="game" tabindex="0"></canvas>',
  );
  if (!content.has(url)) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': content.get(url) }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
site.on('upgrade', (request, socket, head) => {
  if (!routes.includes(request.url) || sessions.has(request.url) ||
      request.headers.origin !== `http://${host}:${site.address().port}`) return socket.destroy();
  relay.handleUpgrade(request, socket, head, client => relay.emit('connection', client, request.url));
});
relay.on('connection', (socket, route) => {
  const peer = createDirectInteractivePeer({ send: bytes => socket.send(bytes) });
  const inbound = [];
  const closed = new Promise(resolve => socket.once('close', resolve));
  sessions.set(route, { peer, socket, inbound, closed });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try {
      assert.ok(inbound.length < 128, 'serverbound fixture cap');
      inbound.push(Buffer.from(bytes));
      peer.receive(bytes, binary);
    } catch (error) {
      errors.push(error.message);
      socket.close(1002, 'unexpected fixture packet');
    }
  });
});

async function until(predicate, label) {
  const end = performance.now() + 4500;
  while (!predicate()) {
    assert.deepEqual(errors, []);
    if (performance.now() >= end) assert.fail(label);
    await delay(12);
  }
}

async function settle(promise, label) {
  const abort = new AbortController();
  try {
    return await Promise.race([promise, delay(5000, null, { signal: abort.signal }).then(() => assert.fail(label))]);
  } finally { abort.abort(); }
}

function assetsVisible(png) {
  let grass = 0, stone = 0;
  for (let i = 0; i < png.data.length; i += 4) {
    const [r, g, b] = png.data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 10) ++grass;
    if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(b - g) < 15) ++stone;
  }
  assert.ok(grass > 100 && stone > 100, 'expected actual terrain pixels with playable canvas');
}

await new Promise((resolve, reject) => {
  site.once('error', reject);
  site.listen(0, host, resolve);
});
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({ viewport: { width: 820, height: 680 } });
  const wsBase = origin.replace(/^http:/, 'ws:');
  const urls = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', ws => {
    urls.push(ws.url());
    if (!routes.some(route => wsBase + route === ws.url())) errors.push('unexpected non-fixture WebSocket');
  });
  await page.route('**/*', request => {
    const url = new URL(request.request().url());
    if ((url.origin === origin && (url.pathname === '/' || content.has(url.pathname))) ||
        routes.some(route => wsBase + route === url.href)) return request.continue();
    errors.push('unexpected resource or link request: ' + url.pathname);
    return request.abort();
  });

  const box = page.locator('#fixture-scoreboard');
  const canvas = page.locator('#game');
  const body = page.locator('body');
  const gameActive = () => canvas.evaluate(el => document.activeElement === el);

  async function open(route, optIn) {
    await page.evaluate(async ({ endpoint, optIn, username }) => {
      const wasm = await import('/pkg/radio_rust_web.js');
      await wasm.default();
      const probe = optIn ? wasm.probe_eagler_local_sidebar : wasm.probe_eagler_local_interactive;
      globalThis.sidebarDone = probe(endpoint, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { endpoint: wsBase + route, optIn, username: directInteractiveUsername });
    await until(() => sessions.get(route)?.peer.keepAliveReplies === 1, 'exact synthetic Play bootstrap not reached');
    const session = sessions.get(route);
    assert.equal(session.peer.chunkAcks, 1);
    assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
    return session;
  }

  async function barrier(session, packets) {
    const mark = session.inbound.length;
    const next = session.peer.keepAliveReplies + 1;
    for (const packet of packets) session.peer.sendPlay(packet);
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === next, 'sidebar packets blocked the signed heartbeat');
    assert.deepEqual(session.inbound.slice(mark).map(packet => packet[0]), [0x1c],
      'sidebar metadata must not produce serverbound requests or other actions');
  }

  async function movement(session) {
    const count = session.peer.movement.length;
    await canvas.focus();
    assert.ok(await gameActive(), 'canvas should still be keyboard focusable');
    await page.keyboard.down('w');
    try { await until(() => session.peer.movement.length > count, 'focused game did not send expected movement'); }
    finally { await page.keyboard.up('w'); }
    assert.ok(await gameActive(), 'sidebar should leave existing canvas focus alone');
  }

  async function close(session) {
    session.socket.close(1000, 'sidebar test complete');
    assert.equal(await settle(session.closed, 'loopback socket did not close'), 1000);
    assert.deepEqual(await settle(page.evaluate(() => globalThis.sidebarDone), 'Direct probe did not finish'),
      { ok: 'Synthetic direct EaglerX interactive session completed' });
  }

  async function view(title, rows) {
    await page.waitForFunction(({ title, rows }) => {
      const box = document.querySelector('#fixture-scoreboard');
      const heading = document.querySelector('#fixture-scoreboard-title');
      const owners = [...box?.querySelectorAll('.fixture-scoreboard-owner') ?? []].map(node => node.textContent);
      const scores = [...box?.querySelectorAll('.fixture-scoreboard-score') ?? []].map(node => node.textContent);
      return box && !box.hidden && heading?.textContent === title &&
        owners.length === rows.length && scores.length === rows.length &&
        rows.every(([owner, score], index) => owners[index] === owner && scores[index] === score);
    }, { title, rows }, { timeout: 4000 });
    assert.equal(await box.isVisible(), true);
  }

  async function empty() {
    await page.waitForFunction(() => {
      const box = document.querySelector('#fixture-scoreboard');
      return !box || (box.hidden && !box.textContent.trim());
    }, null, { timeout: 4000 });
  }

  await page.goto(origin);
  const plain = await open('/default', false);
  await barrier(plain, [...populate(), objective(2, markupTitle)]);
  assert.equal(await box.count(), 0, 'ordinary Direct probe does not opt into server presentation');
  assert.ok(!(await body.innerText()).includes(sidebarTitle));
  await movement(plain);
  await close(plain);

  // The fixture renderer owns one frame loop per document. Use a fresh page
  // load for each connection, and separately assert old DOM teardown in place.
  await page.goto(origin);
  const selected = await open('/sidebar', true);
  await empty();
  await canvas.focus();
  const bounds = await canvas.boundingBox();
  await barrier(selected, populate());
  await view(sidebarTitle, initialRows);
  assert.equal(await box.evaluate(node => getComputedStyle(node).pointerEvents), 'none');
  assert.equal(await box.locator('[tabindex], a, button, input, img, iframe, script').count(), 0);
  assert.ok(await gameActive(), 'arriving board cannot move existing focus');
  assert.deepEqual(await canvas.boundingBox(), bounds, 'board cannot replace or move the game canvas');
  assetsVisible(PNG.sync.read(await canvas.screenshot()));

  await barrier(selected, [score('Birch', 21)]);
  await view(sidebarTitle, [['Birch', '21'], ...initialRows.filter(([owner]) => owner !== 'Birch')]);
  await barrier(selected, [reset('Birch')]);
  await view(sidebarTitle, initialRows.filter(([owner]) => owner !== 'Birch'));
  await barrier(selected, [objective(2, markupTitle)]);
  await view(markupTitle, initialRows.filter(([owner]) => owner !== 'Birch'));
  assert.equal(await box.locator('img, iframe, a, script, [src], [href]').count(), 0, 'markup is literal text only');
  await barrier(selected, [select(false)]);
  await empty();
  await barrier(selected, [select()]);
  await view(markupTitle, initialRows.filter(([owner]) => owner !== 'Birch'));
  await barrier(selected, [objective(1)]);
  await empty();
  await barrier(selected, populate());
  await view(sidebarTitle, initialRows);
  await movement(selected);
  await close(selected);
  assert.equal(await box.count(), 0, 'disconnect detaches the previously visible sidebar');

  await page.goto(origin);
  const reconnect = await open('/sidebar-reconnect', true);
  await empty();
  await barrier(reconnect, [select()]); // Old objective not present in this session.
  await empty();
  await barrier(reconnect, [objective(0, 'Fresh radio test'), score('Juniper', 3), select()]);
  await view('Fresh radio test', [['Juniper', '3']]);
  assert.ok(!(await box.innerText()).includes('Ada_1'));
  await close(reconnect);
  assert.equal(await box.count(), 0);
  assert.deepEqual(urls, routes.map(route => wsBase + route));
  assert.deepEqual(errors, []);
  console.log('Chromium/WebGL2 Direct: opt-in literal server sidebar, signed-score sorting/update/reset, safe title text, intact game focus/movement, no unsolicited requests, and fresh reconnect.');
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => site.close(resolve));
}
