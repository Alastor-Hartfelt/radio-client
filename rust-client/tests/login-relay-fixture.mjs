import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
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
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
server.on('upgrade', (req, socket, head) => {
  const { port } = server.address();
  if (!loginModes.includes(req.url) || req.headers.origin !== `http://127.0.0.1:${port}`) {
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req));
});

const seen = new Map();
const peerErrors = [];
relay.on('connection', (ws, req) => {
  const peer = createLoginPeer(req.url, server.address().port, packet => ws.send(packet));
  let closed;
  const completion = new Promise(resolve => { closed = resolve; });
  seen.set(req.url, { trace: peer.trace, completion });
  ws.on('error', error => peerErrors.push(error));
  ws.on('close', closed);
  ws.on('message', (data, binary) => {
    try {
      peer.receive(data, binary);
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
  await page.goto(origin);
  await page.evaluate(async () => {
    const bindings = await import('/pkg/radio_rust_web.js');
    await bindings.default();
    if (typeof bindings.probe_local_login !== 'function') throw new Error('Missing probe_local_login export');
    globalThis.probeLocalLogin = bindings.probe_local_login;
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
  assert.deepEqual(pageErrors, [], 'uncaught browser errors');
  console.log('Chromium/WASM passed synthetic protocol-776 login and configuration (compression, split/coalesced frames, explicit failures; no Play).');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
