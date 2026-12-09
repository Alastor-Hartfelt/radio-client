import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';

// Independent synthetic peer: literal wire bytes, no Rust helper, legacy
// assets, capture, credentials, public endpoint, or Minecraft server.
const bytes = hex => Buffer.from(hex.replaceAll(' ', ''), 'hex');
const hello = bytes('01 02 00 01 00 05 00 01 03 08 05 52 61 64 69 6f 04 74 65 73 74 00 05 52 61 64 69 6f');
const offer = bytes('02 00 05 03 08 07 46 69 78 74 75 72 65 04 74 65 73 74 00 00 00 00');
const login = bytes('04 05 52 61 64 69 6f 00 00 00 00 00 00');
const allow = bytes('05 05 52 61 64 69 6f 01 23 45 67 89 ab cd ef fe dc ba 98 76 54 32 10 00 00');
const ping = bytes('05 a1 00 12 34');
const finish = bytes('03');
const good = [
  [hello, [offer]], [login, [allow]], [bytes('08'), [bytes('09'), ping]],
  [ping, [finish]], [finish, []],
];
// Independent alternative alias so the test cannot succeed by merely
// copying the fixed Radio brand into the identity field.
const otherName = 'Radio_02';
const otherHello = bytes('01 02 00 01 00 05 00 01 03 08 05 52 61 64 69 6f 04 74 65 73 74 00 08 52 61 64 69 6f 5f 30 32');
const otherLogin = bytes('04 08 52 61 64 69 6f 5f 30 32 00 00 00 00 00 00');
const otherAllow = bytes('05 08 52 61 64 69 6f 5f 30 32 01 23 45 67 89 ab cd ef fe dc ba 98 76 54 32 10 00 00');
const cases = new Map([
  ['/valid', { exchanges: good, success: true }],
  ['/alternate-identity', { username: otherName, exchanges: [[otherHello, [offer]], [otherLogin, [otherAllow]], ...good.slice(2)], success: true }],
  ['/requires-auth', { exchanges: [[hello, [bytes('02 00 05 03 08 00 00 01 00 00 00')]]], error: /authentication/i }],
  ['/split-message', { exchanges: [[hello, [offer.subarray(0, 1), offer.subarray(1)]]], error: /InvalidMessage/i }],
  ['/text', { exchanges: [[hello, ['not binary']]], error: /non-binary/i }],
  ['/empty', { exchanges: [[hello, [Buffer.alloc(0)]]], error: /receive limits|empty/i }],
  ['/oversized', { exchanges: [[hello, [Buffer.alloc(522)]]], error: /receive limits/i }],
  ['/tcp-framed', {
    exchanges: [good[0], good[1], [bytes('08'), [bytes('09'), Buffer.concat([bytes('05'), ping])]]],
    error: /invalid direct Eagler fixture exchange/i,
  }],
  ['/no-reply', { exchanges: [[hello, []]], error: /timed out/i }],
]);

const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript; charset=utf-8'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const server = http.createServer(async (req, res) => {
  if (req.url === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end('<!doctype html>');
    return;
  }
  const type = files.get(req.url);
  if (!type) return res.writeHead(404).end();
  try {
    const body = await readFile(new URL('../site' + req.url, import.meta.url));
    res.writeHead(200, { 'Content-Type': type }).end(body);
  } catch {
    res.writeHead(500).end();
  }
});
const peers = new Map();
const errors = [];
const relay = new WebSocketServer({ noServer: true, maxPayload: 1024 });
server.on('upgrade', (req, socket, head) => {
  if (!cases.has(req.url) || req.headers.origin !== `http://127.0.0.1:${server.address().port}`) {
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req));
});
relay.on('connection', (ws, req) => {
  const exchanges = cases.get(req.url).exchanges;
  const received = [];
  const closed = new Promise(resolve => ws.once('close', resolve));
  peers.set(req.url, { received, closed });
  ws.on('error', error => errors.push(error));
  ws.on('message', (data, binary) => {
    try {
      const next = exchanges[received.length];
      assert.ok(next, `${req.url}: unexpected extra client packet`);
      assert.ok(binary, `${req.url}: client sent a text message`);
      const [expected, replies] = next;
      assert.deepEqual(data, expected, `${req.url}: wrong wire bytes`);
      received.push(data);
      for (const reply of replies) ws.send(reply);
    } catch (error) {
      errors.push(error);
      ws.close(1002, 'invalid fixture packet');
    }
  });
});

function within(promise, label, ms = 8000) {
  let handle;
  const timeout = new Promise((_, reject) => {
    handle = setTimeout(() => reject(new Error(label)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(handle));
}

await new Promise((resolve, reject) => {
  server.once('error', reject);
  server.listen(0, '127.0.0.1', resolve);
});
let browser;
try {
  browser = await chromium.launch();
  const page = await browser.newPage();
  const pageErrors = [];
  page.on('pageerror', error => pageErrors.push(error.message));
  const port = server.address().port;
  await page.goto(`http://127.0.0.1:${port}`);
  await page.evaluate(async () => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    if (typeof wasm.probe_eagler_local_configuration !== 'function') {
      throw new Error('Missing probe_eagler_local_configuration export');
    }
    globalThis.directEagler = wasm.probe_eagler_local_configuration;
  });
  const run = (url, username = 'Radio') => within(page.evaluate(async ({ url, username }) => {
    try {
      return { success: await globalThis.directEagler(url, username) };
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  }, { url, username }), `browser timed out: ${url}`);

  assert.match((await run(`ws://localhost:${port}/valid`)).error ?? '', /127\.0\.0\.1/);
  assert.match((await run(`ws://127.0.0.1:${port}/valid`, 'invalid-Name')).error ?? '', /username/i);
  assert.equal(peers.size, 0, 'bad endpoint or username reached the peer');
  for (const [path, test] of cases) {
    const result = await run(`ws://127.0.0.1:${port}${path}`, test.username ?? 'Radio');
    const peer = peers.get(path);
    assert.ok(peer, `${path}: test never connected`);
    await within(peer.closed, `${path}: client socket did not close`, 3500);
    assert.deepEqual(errors, [], `${path}: peer validation failed`);
    assert.deepEqual(peer.received, test.exchanges.map(([request]) => request), path);
    if (test.success) {
      assert.deepEqual(result, { success: 'Direct EaglerX v5 fixture configuration finished (not in play)' });
    } else {
      assert.match(result.error ?? '', test.error, path);
    }
  }
  assert.deepEqual(pageErrors, [], 'unexpected browser errors');
  console.log('Chromium/Wasm matched direct EaglerX v5/776 no-auth and unframed Configuration ping/finish wire bytes on a local synthetic peer; no Play.');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
