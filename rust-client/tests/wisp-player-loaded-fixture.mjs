// Packaged Rust/Wasm → real local Wisp relay → independent synthetic Java
// 26.2/776 TCP peer. No authentication, real server, or production route.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer as createHttp } from 'node:http';
import { createServer as createTcp } from 'node:net';
import { inflateSync } from 'node:zlib';
import { chromium } from 'playwright';
import { createLoginPeer, expectedTrace, loginUsername } from './login-relay-peer.mjs';
import { startLocalWispRelay } from './local-wisp-relay.mjs';
import { fixtureChunk, fixtureOverworldDimension } from './network-terrain-peer.mjs';

const host = '127.0.0.1';
const mode = '/compression-mixed';
const reason13 = Buffer.from([0x26, 13, 0, 0, 0, 0]);
const ready = Buffer.from([0x2c]); // Serverbound Play (not the clientbound Keep Alive).
const ping = Buffer.from([0x3d, 0xff, 0x80, 0x12, 0x34]);
const wispData = frames => Buffer.concat(frames.filter(frame =>
  Buffer.isBuffer(frame) && frame.length > 5 && frame[0] === 2 && frame.readUInt32LE(1) === 1,
).map(frame => frame.subarray(5)));

async function until(check, label) {
  const deadline = performance.now() + 4000;
  while (!check()) {
    if (performance.now() >= deadline) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

// Reassemble Java over Wisp DATA independently of the test TCP peer. Use
// negotiated compression threshold 8 after handshake and Login Start.
function playerLoadedWire(frames) {
  const data = wispData(frames);
  assert.ok(data.length <= 16 * 1024);
  const matches = [];
  function int(offset, end) {
    let value = 0;
    for (let i = 0; i < 3 && offset + i < end; ++i) {
      const byte = data[offset + i];
      value |= (byte & 127) << (7 * i);
      if (!(byte & 128)) return [value, offset + i + 1];
    }
    return null;
  }
  for (let i = 0, offset = 0; offset < data.length; ++i) {
    const header = int(offset, data.length);
    if (!header) break;
    const [size, start] = header;
    const end = start + size;
    if (end > data.length) break;
    assert.ok(size > 0);
    if (i >= 10) {
      const [expanded, bodyAt] = int(start, end);
      const body = expanded
        ? inflateSync(data.subarray(bodyAt, end), { maxOutputLength: 4096 })
        : data.subarray(bodyAt, end);
      if (expanded) assert.equal(body.length, expanded);
      if (body[0] === ready[0]) {
        assert.deepEqual(body, ready, 'exact serverbound Play Player Loaded body');
        matches.push(data.subarray(offset, end));
      }
    }
    offset = end;
  }
  return matches;
}

const surface = fixtureChunk(fixtureOverworldDimension);
const neighbor = Buffer.from(surface);
neighbor.writeInt32BE(1, 1); // Valid stock layout and visible mesh; not the feet column.
const app = createHttp(async ({ url }, res) => {
  if (url === '/') {
    res.writeHead(200, { 'Content-Type': 'text/html' }).end(
      '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
    return;
  }
  const type = { '/pkg/radio_rust_web.js': 'text/javascript', '/pkg/radio_rust_web_bg.wasm': 'application/wasm' }[url];
  if (!type) { res.writeHead(404).end(); return; }
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': type }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});
const errors = [];
const outbound = [];
const inbound = [];
let socket, peer, sendBody;
let readyCount = 0;
let connections = 0;
let feetReleased = false;
const tcp = createTcp(candidate => {
  if (++connections !== 1 || candidate.remoteAddress !== host) { candidate.destroy(); return; }
  socket = candidate;
  socket.setNoDelay(true);
  socket.on('error', error => errors.push(error.message));
  peer = createLoginPeer(mode, 25565, bytes => socket.write(bytes), 'radio-fixture.invalid',
    true, true, true, send => { sendBody = send; }, fixtureOverworldDimension, () => {
      ++readyCount;
      assert.ok(feetReleased, 'Player Loaded reached the backend before the feet column was released');
      assert.equal(readyCount, 1, 'the backend must never receive duplicate Player Loaded');
    });
  let received = 0;
  socket.on('data', bytes => {
    try {
      received += bytes.length;
      assert.ok(received < 16 * 1024);
      peer.receive(bytes, true);
    } catch (error) {
      errors.push(error.message);
      socket.destroy();
    }
  });
});

let browser, relay;
try {
  app.listen(0, host);
  tcp.listen(0, host);
  await Promise.all([once(app, 'listening'), once(tcp, 'listening')]);
  const originPort = app.address().port;
  const origin = `http://${host}:${originPort}`;
  relay = await startLocalWispRelay({ backendPort: tcp.address().port, originPort,
    idleMs: 10000, maxSessionMs: 15000 });
  browser = await chromium.launch({ args: [
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
  ] });
  const page = await browser.newPage({ viewport: { width: 550, height: 410 } });
  page.on('pageerror', error => errors.push(error.message));
  let wsCount = 0;
  page.on('websocket', ws => {
    ++wsCount;
    if (ws.url() !== relay.url) errors.push('unexpected socket URL');
    ws.on('framesent', ({ payload }) => outbound.push(payload));
    ws.on('framereceived', ({ payload }) => inbound.push(payload));
  });
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin || url.href === relay.url) return route.continue();
    errors.push('unexpected non-fixture request');
    return route.abort();
  });
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    globalThis.wispDone = wasm.probe_wisp_local_interactive(endpoint, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint: relay.url, username: loginUsername });

  function quiet(label) {
    assert.deepEqual(errors, []);
    assert.equal(readyCount, 0, label);
    assert.deepEqual(playerLoadedWire(outbound), [], label);
  }
  await until(() => sendBody && peer.playPongs === 1 && peer.playTokenPongs === 1 || errors.length,
    'reason-13 login did not reach both post-bootstrap heartbeat fences');
  assert.deepEqual(peer.trace, expectedTrace(mode, true));
  assert.deepEqual(inbound[0], Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]), 'real relay begins with zero send credit');
  quiet('reason 13, bootstrap teleport/echo and healthy transport alone must not send Player Loaded');

  function column(body) {
    sendBody(Buffer.from([0x0c]));
    sendBody(body);
    sendBody(Buffer.from([0x0b, 1]));
    sendBody(ping);
  }

  column(neighbor);
  await until(() => peer.chunkAcks === 1 && peer.playTokenPongs === 2 || errors.length,
    'alternate column did not reach ordinary chunk-ack and ping fences');
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  quiet('even a nonempty acknowledged stock-height neighbor is not the feet column');

  feetReleased = true;
  column(surface);
  await until(() => readyCount === 1 && peer.chunkAcks === 2 && peer.playTokenPongs === 3 || errors.length,
    'matching stock-height feet column never produced a single byte-exact Player Loaded');
  assert.deepEqual(errors, []);
  const canvas = page.locator('#game');
  await page.waitForFunction(() => {
    const canvas = document.querySelector('#game');
    return canvas?.dataset.fixtureRenderActive === 'true' && Number(canvas.dataset.frame) > 0
      && Number(canvas.dataset.vertices) > 0 && document.querySelector('#status')?.dataset.renderer === 'webgl2';
  });

  // Trigger both qualifying inputs repeatedly after readiness. Neither a
  // repeated reason-13 event nor a matching repeat column should re-send.
  sendBody(reason13);
  column(surface);
  await until(() => peer.chunkAcks === 3 && peer.playTokenPongs === 4 || errors.length,
    'repeat inputs did not reach chunk-ack and ping fences');
  await canvas.focus();
  await page.keyboard.down('w');
  try {
    await until(() => peer.movement.length >= 1 || errors.length, 'trusted movement did not remain usable');
  } finally {
    await page.keyboard.up('w');
  }
  socket.end();
  assert.deepEqual(await page.evaluate(() => globalThis.wispDone), { ok: 'Synthetic interactive session completed' });
  assert.equal(readyCount, 1);
  assert.deepEqual(playerLoadedWire(outbound), [Buffer.from([2, 0, 0x2c])],
    'exactly one data-reassembled Java frame with size 2 and zero compression length');
  assert.equal(wsCount, 1);
  assert.equal(connections, 1);
  assert.deepEqual(errors, []);
  console.log('Packaged Wisp Player Loaded: reason 13 held through nonmatching terrain; matching stock-height feet column sent one exact 776 packet and duplicate inputs stayed silent.');
} finally {
  await browser?.close();
  await relay?.close();
  socket?.destroy();
  app.closeAllConnections();
  for (const server of [app, tcp]) {
    if (server.listening) await new Promise(resolve => server.close(resolve));
  }
}
