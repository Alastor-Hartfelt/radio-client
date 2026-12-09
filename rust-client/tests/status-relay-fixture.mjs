import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import http from 'node:http';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';

// Synthetic loopback-only Java status byte stream over WebSocket, not an
// Eaglercraft endpoint, an upstream proxy, a login test, or a gameplay test.
const nonce = -0x1234567890abcdefn;
const status = JSON.stringify({
  version: { name: '26.2', protocol: 776 },
  players: { max: 16, online: 2 },
  description: { text: 'Synthetic Radio status relay — no Minecraft server' },
});

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 0x7f) | (value > 0x7f ? 0x80 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

function frame(payload) {
  return Buffer.concat([varint(payload.length), payload]);
}

const json = Buffer.from(status, 'utf8');
const statusFrame = frame(Buffer.concat([Buffer.from([0]), varint(json.length), json]));
assert.ok(statusFrame[0] & 0x80, 'fixture needs a multi-byte frame length');
const ping = Buffer.alloc(10);
ping.set([9, 1]);
ping.writeBigInt64BE(nonce, 2);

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

const modes = new Set(['/split', '/wrong-nonce', '/coalesced']);
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
server.on('upgrade', (req, socket, head) => {
  const { port } = server.address();
  if (!modes.has(req.url) || req.headers.origin !== `http://127.0.0.1:${port}`) {
    socket.destroy();
    return;
  }
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req));
});

const seen = new Map();
const peerErrors = [];
relay.on('connection', (ws, req) => {
  const port = Buffer.alloc(2);
  port.writeUInt16BE(server.address().port);
  // packet ID 0, protocol 776 = 0x88 0x06, 9-byte address, BE port, state 1.
  const handshake = frame(Buffer.concat([
    Buffer.from([0, 0x88, 0x06, 9]), Buffer.from('127.0.0.1'), port, Buffer.from([1]),
  ]));
  const trace = [];
  seen.set(req.url, trace);
  ws.on('error', error => peerErrors.push(error));
  ws.on('message', (data, binary) => {
    try {
      assert.ok(binary, 'relay only accepts binary messages');
      switch (trace.length) {
        case 0:
          assert.deepEqual(data, handshake, 'status handshake wire bytes');
          trace.push('handshake-776');
          break;
        case 1:
          assert.deepEqual(data, Buffer.from([1, 0]), 'status request wire bytes');
          trace.push('status-request');
          if (req.url === '/coalesced') {
            // A complete status frame followed in the same WS message by an
            // unsolicited Pong. Correct nonce isn't enough without a Ping.
            ws.send(Buffer.concat([statusFrame, ping]));
          } else {
            // Split in the VarInt length, then again within the status body.
            ws.send(statusFrame.subarray(0, 1));
            ws.send(statusFrame.subarray(1, 7));
            ws.send(statusFrame.subarray(7));
          }
          break;
        case 2: {
          assert.notEqual(req.url, '/coalesced', 'must not ping after unsolicited Pong');
          assert.deepEqual(data, ping, 'ping wire bytes and signed 64-bit nonce');
          trace.push('matching-ping');
          const pong = Buffer.from(ping);
          if (req.url === '/wrong-nonce') pong.writeBigInt64BE(nonce + 1n, 2);
          ws.send(pong.subarray(0, 4));
          ws.send(pong.subarray(4));
          break;
        }
        default:
          assert.fail('unexpected client packet');
      }
    } catch (error) {
      peerErrors.push(error);
      ws.close(1002, 'invalid fixture packet');
    }
  });
});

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
    globalThis.queryLocalStatus = bindings.query_local_status;
  });

  for (const mode of modes) {
    const wsUrl = origin.replace(/^http:/, 'ws:') + mode;
    const result = await page.evaluate(async ({ url, nonce }) => {
      let timer;
      try {
        return { status: await Promise.race([
          globalThis.queryLocalStatus(url, BigInt(nonce)),
          new Promise(resolve => { timer = setTimeout(() => resolve(null), 6000); }),
        ]) };
      } catch (error) {
        return { error: error instanceof Error ? error.message : String(error) };
      } finally {
        clearTimeout(timer);
      }
    }, { url: wsUrl, nonce: nonce.toString() });

    assert.deepEqual(peerErrors, [], 'synthetic relay rejected client traffic');
    const expectedTrace = ['handshake-776', 'status-request'];
    if (mode !== '/coalesced') expectedTrace.push('matching-ping');
    assert.deepEqual(seen.get(mode), expectedTrace, mode);
    if (mode === '/split') assert.deepEqual(result, { status }, mode);
    else assert.match(result.error ?? '', mode === '/wrong-nonce' ? /nonce/i : /trail|extra|unsolicited/i, mode);
  }
  assert.deepEqual(pageErrors, [], 'uncaught browser errors');
  console.log('Chromium/WASM passed the synthetic protocol-776 loopback status relay fixture (split frames, signed nonce, invalid coalescing).');
} finally {
  await browser?.close();
  for (const ws of relay.clients) ws.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
