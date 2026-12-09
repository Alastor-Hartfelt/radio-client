// Browser -> Rust/Wasm Wisp v1 -> real loopback WebSocket/TCP adapter ->
// independent synthetic Java 776 TCP peer. Never dials a public destination.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { expectedTrace, loginUsername } from './login-relay-peer.mjs';
import { startLocalWispRelay, LOCAL_WISP_PATH } from './local-wisp-relay.mjs';
import { startLocalWispTcpPeer } from './local-wisp-tcp-peer.mjs';

const host = '127.0.0.1';
const jsPath = '/pkg/radio_rust_web.js';
const wasmPath = '/pkg/radio_rust_web_bg.wasm';
const fixtureHttp = createServer(async ({ url }, res) => {
  if (url === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
      .end('<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
    return;
  }
  if (url !== jsPath && url !== wasmPath) {
    res.writeHead(404).end();
    return;
  }
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': url === jsPath ? 'text/javascript' : 'application/wasm' }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});

async function within(promise, condition, ms = 8000) {
  let timeout;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => { timeout = setTimeout(() => reject(new Error(condition)), ms); }),
    ]);
  } finally {
    clearTimeout(timeout);
  }
}

function proofOfRendering(image) {
  const png = PNG.sync.read(image);
  let grass = 0;
  let stone = 0;
  for (let i = 0; i < png.data.length; i += 4) {
    const [r, g, b] = png.data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 10) ++grass;
    if (r >= 74 && r <= 150 && Math.abs(g - r) < 10 && Math.abs(b - g) < 15) ++stone;
  }
  assert.ok(grass > 100 && stone > 100, `expected visible grass and stone pixels, got ${grass}/${stone}`);
}

let browser;
try {
  await new Promise((resolve, reject) => {
    fixtureHttp.once('error', reject);
    fixtureHttp.listen(0, host, resolve);
  });
  const { port: originPort, address } = fixtureHttp.address();
  assert.equal(address, host);
  const origin = `http://${host}:${originPort}`;
  browser = await chromium.launch({ args: [
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
  ] });

  for (const mode of ['configuration', 'terrain']) {
    let backend;
    let relay;
    let page;
    try {
      backend = await startLocalWispTcpPeer({ mode });
      relay = await startLocalWispRelay({ backendPort: backend.port, originPort, idleMs: 10000, maxSessionMs: 15000 });
      const relayUrl = new URL(relay.url);
      assert.equal(relayUrl.protocol, 'ws:');
      assert.equal(relayUrl.hostname, host);
      assert.equal(relayUrl.pathname, LOCAL_WISP_PATH);
      assert.notEqual(Number(relayUrl.port), backend.port);
      assert.equal(backend.connections.length, 0, 'relay may not dial until the scoped WebSocket is accepted');

      page = await browser.newPage({ viewport: { width: 550, height: 410 } });
      const errors = [];
      const inbound = [];
      const outbound = [];
      let websocketCount = 0;
      let resolveClose;
      const closedBrowserSocket = new Promise(resolve => { resolveClose = resolve; });
      page.on('pageerror', error => errors.push(error.message));
      page.on('websocket', ws => {
        ++websocketCount;
        if (ws.url() !== relay.url) errors.push(`unexpected WebSocket URL: ${ws.url()}`);
        ws.on('framereceived', ({ payload }) => inbound.push(payload));
        ws.on('framesent', ({ payload }) => outbound.push(payload));
        ws.once('close', resolveClose);
      });
      // The page may fetch only the loopback fixture and the explicitly bound relay.
      await page.route('**/*', route => {
        const url = new URL(route.request().url());
        if (url.origin === origin || url.href === relay.url) return route.continue();
        errors.push(`unexpected non-fixture request: ${url.href}`);
        return route.abort();
      });
      await page.goto(origin);
      const value = await within(page.evaluate(async ({ endpoint, username, mode }) => {
        const wasm = await import('/pkg/radio_rust_web.js');
        await wasm.default();
        return mode === 'terrain'
          ? await wasm.probe_wisp_local_terrain(endpoint, username)
          : await wasm.probe_wisp_local_login(endpoint, username);
      }, { endpoint: relay.url, username: loginUsername, mode }), `Wasm ${mode} probe timed out`);
      assert.equal(value, mode === 'terrain' ? 'Synthetic network terrain loaded' : 'Configuration finished (not in play)');

      assert.equal(backend.connections.length, 1, 'one actual loopback TCP backend connection');
      const tcp = backend.connections[0];
      await within(Promise.all([closedBrowserSocket, tcp.closed]),
        `Wisp ${mode} did not voluntarily tear down both WebSocket and TCP`, 4000);
      assert.equal(tcp.error, null);
      assert.equal(tcp.complete, true);
      assert.deepEqual(tcp.trace, expectedTrace('/compression-mixed', mode === 'terrain'));
      assert.equal(websocketCount, 1);
      assert.deepEqual(errors, []);
      assert.deepEqual(inbound[0], Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]), 'real adapter starts with zero credit');
      const grant = Buffer.from([3, 1, 0, 0, 0, 1, 0, 0, 0]);
      assert.ok(inbound.some(frame => Buffer.isBuffer(frame) && frame.equals(grant)), 'real adapter replenishes bounded stream credit');
      assert.deepEqual(outbound[0], Buffer.concat([
        Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), Buffer.from('radio-fixture.invalid'),
      ]), 'exact reserved virtual destination, mapped by adapter to loopback TCP');
      assert.deepEqual(outbound.at(-1), Buffer.from([4, 1, 0, 0, 0, 2]), 'Wasm sent voluntary Wisp CLOSE');

      if (mode === 'terrain') {
        await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
          null, { timeout: 4000 });
        assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
        proofOfRendering(await page.locator('#game').screenshot());
        assert.deepEqual(errors, []);
      }
    } finally {
      // Explicit disposal even when a probe, timeout or assertion fails.
      try { await page?.close(); }
      finally {
        try { await relay?.close(); }
        finally { await backend?.close(); }
      }
    }
  }
  console.log('Chromium/WASM → local Wisp v1 relay → synthetic Java TCP verified Configuration, acknowledged Play spawn and rendered terrain; both connections closed voluntarily.');
} finally {
  try { await browser?.close(); }
  finally {
    if (fixtureHttp.listening) {
      fixtureHttp.closeAllConnections();
      await new Promise((resolve, reject) => fixtureHttp.close(error => error ? reject(error) : resolve()));
    }
  }
}
