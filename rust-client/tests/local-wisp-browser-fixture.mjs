// Browser -> Rust/Wasm Wisp v1 -> real loopback WebSocket/TCP adapter ->
// independent synthetic Java 776 TCP peer. Never dials a public destination.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { chromium } from 'playwright';
import { PNG } from 'pngjs';
import { expectedTrace, loginUsername } from './login-relay-peer.mjs';
import { startLocalWispRelay, LOCAL_WISP_PATH } from './local-wisp-relay.mjs';
import { inflateSync } from 'node:zlib';
import { wispMetadataBodies } from './wisp-play-metadata.mjs';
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

// TCP reads and Wisp DATA frames may split/coalesce arbitrarily. Verify the
// independently decoded Java packet suffix before authorizing initial terrain.
function metadataArrived(messages, expected) {
  const data = Buffer.concat(messages
    .filter(body => Buffer.isBuffer(body) && body[0] === 2 && body.readUInt32LE(1) === 1)
    .map(body => body.subarray(5)));
  function readVarInt(start, end) {
    let value = 0;
    for (let i = 0; i < 3 && start + i < end; i++) {
      const byte = data[start + i];
      value |= (byte & 0x7f) << (i * 7);
      if (!(byte & 0x80)) return [value, start + i + 1];
    }
    return null;
  }
  const packets = [];
  for (let offset = 0; offset < data.length;) {
    const header = readVarInt(offset, data.length);
    if (!header) break;
    const [length, start] = header;
    const end = start + length;
    if (end > data.length) break;
    if (!packets.length) {
      assert.deepEqual(data.subarray(start, end), Buffer.from([3, 8]), 'negotiated compression threshold');
      packets.push(data.subarray(start, end));
    } else {
      const [expanded, body] = readVarInt(start, end);
      const packet = expanded ? inflateSync(data.subarray(body, end), { maxOutputLength: expanded })
        : data.subarray(body, end);
      if (expanded) assert.equal(packet.length, expanded);
      packets.push(packet);
    }
    offset = end;
  }
  return packets.length > expected.length
    && packets.slice(-expected.length).every((body, index) => body.equals(expected[index]));
}

async function until(check, label) {
  const deadline = Date.now() + 5000;
  while (!check()) {
    if (Date.now() >= deadline) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

const metadataOnly = process.argv.includes('--metadata');
const overworldOnly = process.argv.includes('--overworld');
assert.ok(!(metadataOnly && overworldOnly));
let shortTerrainVertices;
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

  const modes = metadataOnly ? ['metadata', 'malformed-metadata']
    : overworldOnly ? ['terrain', 'overworld-terrain'] : ['configuration', 'terrain', 'overworld-terrain'];
  for (const mode of modes) {
    const terrain = mode !== 'configuration';
    const malformed = mode === 'malformed-metadata';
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
      await page.evaluate(async ({ endpoint, username, terrain }) => {
        const wasm = await import('/pkg/radio_rust_web.js');
        await wasm.default();
        globalThis.wispProbe = (terrain
          ? wasm.probe_wisp_local_terrain(endpoint, username)
          : wasm.probe_wisp_local_login(endpoint, username))
          .then(ok => ({ ok }), error => ({ error: String(error) }));
      }, { endpoint: relay.url, username: loginUsername, terrain });

      if (metadataOnly) {
        const expected = wispMetadataBodies(malformed);
        await until(() => metadataArrived(inbound, expected), 'exact raw Java metadata never reached Wisp Chromium');
        assert.equal(await page.locator('#game').getAttribute('data-terrain-source'), null);
        assert.equal(await page.locator('#game').getAttribute('data-frame'), null);
        if (malformed) assert.throws(() => backend.connections[0].releaseTerrain(), /not available/);
        else backend.connections[0].releaseTerrain();
      }
      const value = await within(page.evaluate(() => globalThis.wispProbe), `Wasm ${mode} probe timed out`);
      if (malformed) {
        assert.equal(value.error, 'invalid login fixture exchange: Play(CommandTree(Truncated))');
        assert.doesNotMatch(value.error, /Radio|help|overworld/);
      } else {
        assert.deepEqual(value, { ok: terrain ? 'Synthetic network terrain loaded' : 'Configuration finished (not in play)' });
      }

      assert.equal(backend.connections.length, 1, 'one actual loopback TCP backend connection');
      const tcp = backend.connections[0];
      await within(Promise.all([closedBrowserSocket, tcp.closed]),
        `Wisp ${mode} did not voluntarily tear down both WebSocket and TCP`, 4000);
      assert.equal(tcp.error, null);
      assert.equal(tcp.complete, true);
      assert.deepEqual(tcp.trace, expectedTrace('/compression-mixed', terrain));
      assert.equal(websocketCount, 1);
      assert.deepEqual(errors, []);
      assert.deepEqual(inbound[0], Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]), 'real adapter starts with zero credit');
      const grant = Buffer.from([3, 1, 0, 0, 0, 1, 0, 0, 0]);
      assert.ok(inbound.some(frame => Buffer.isBuffer(frame) && frame.equals(grant)), 'real adapter replenishes bounded stream credit');
      assert.deepEqual(outbound[0], Buffer.concat([
        Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), Buffer.from('radio-fixture.invalid'),
      ]), 'exact reserved virtual destination, mapped by adapter to loopback TCP');
      assert.ok(outbound.slice(1, -1).every(frame =>
        Buffer.isBuffer(frame) && frame.length > 5 && frame[0] === 2 && frame.readUInt32LE(1) === 1),
      'only bounded stream DATA follows CONNECT until CLOSE');
      assert.deepEqual(outbound.at(-1), Buffer.from([4, 1, 0, 0, 0, malformed ? 3 : 2]),
        malformed ? 'Wasm sent Wisp network-error CLOSE' : 'Wasm sent voluntary Wisp CLOSE');

      if (terrain && !malformed) {
        await page.waitForFunction(() => document.querySelector('#game').dataset.terrainSource === 'synthetic-network',
          null, { timeout: 4000 });
        assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
        proofOfRendering(await page.locator('#game').screenshot());
        const vertices = Number(await page.locator('#game').getAttribute('data-vertices'));
        assert.ok(vertices > 0, 'actual Chromium geometry count missing');
        if (mode === 'terrain') shortTerrainVertices = vertices;
        if (mode === 'overworld-terrain') {
          // Two isolated full sections, each with 6×16×16 exterior quads,
          // should be meshed in addition to the unchanged spawn geometry.
          assert.equal(vertices, shortTerrainVertices + 2 * 6 * 16 * 16 * 6);
          console.log('Chromium Wisp rendered the 26.2 Overworld height (-64 to 319) with both extreme sections:', vertices);
        }

        assert.deepEqual(errors, []);
      }
      if (metadataOnly) {
        assert.equal(await page.locator('a, dialog, input, [role="dialog"]').count(), 0);
        assert.doesNotMatch(await page.locator('body').innerText(), /help|Radio|radio:fixture|minecraft:overworld|Welcome/i);
        if (malformed) assert.equal(await page.locator('#game').getAttribute('data-frame'), null);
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
  if (metadataOnly) console.log('Chromium/WASM → local Wisp → synthetic Java TCP: exact receipt-only Play metadata before first rendered terrain; malformed known metadata rejected without rendering.');
  else console.log('Chromium/WASM → local Wisp v1 relay → synthetic Java TCP verified Configuration, acknowledged Play spawn and rendered terrain; both connections closed voluntarily.');
} finally {
  try { await browser?.close(); }
  finally {
    if (fixtureHttp.listening) {
      fixtureHttp.closeAllConnections();
      await new Promise((resolve, reject) => fixtureHttp.close(error => error ? reject(error) : resolve()));
    }
  }
}
