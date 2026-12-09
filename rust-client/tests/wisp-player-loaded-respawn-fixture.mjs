// Actual packaged Chromium/Wasm over a manually credited synthetic Wisp v1
// WebSocket. The Java peer is synthetic and in process; no live server/TCP.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { deflateSync, inflateSync } from 'node:zlib';
import { chromium } from 'playwright';
import { WebSocketServer } from 'ws';
import { createLoginPeer, expectedTrace, loginUsername } from './login-relay-peer.mjs';
import { fixtureChunk, fixtureOverworldDimension, terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

const portalCorrection = process.argv.includes('--portal-correction');
const queuedMotion = process.argv.includes('--queued-motion');
assert.ok(!(portalCorrection && queuedMotion));
const host = '127.0.0.1';
const path = '/fixture-readiness-credit';
const mode = '/compression-mixed';
const ready = Buffer.from([0x2c]);
const reason = Buffer.from([0x26, 13, 0, 0, 0, 0]);
const ping = Buffer.from([0x3d, 0xaa, 0x12, 0x34, 0x56]);
const chunk = fixtureChunk(fixtureOverworldDimension);
const dimension = Buffer.from('minecraft:overworld');
const respawn = Buffer.concat([
  Buffer.from([0x52, 0, dimension.length]), dimension, Buffer.alloc(8),
  Buffer.from([1, 0xff, 0, 1, 0, 0, 0, portalCorrection ? 3 : 0]),
]);
const nextTeleportId = 45;
const position = Buffer.alloc(62);
position.set([0x48, nextTeleportId]);
const expectedPose = Buffer.alloc(34);
expectedPose[0] = 0x1f;
const newFeet = portalCorrection ? [9, 1, 11] : terrainSpawn;
newFeet.forEach((value, index) => {
  position.writeDoubleBE(value, 2 + 8 * index);
  expectedPose.writeDoubleBE(value, 1 + 8 * index);
});
// Stock portal-style relative flags: yaw/pitch, XYZ velocity and rotation
// of the previous velocity (zero here), but absolute XYZ. The initial
// synthetic server position has yaw 180, pitch 0, and zero velocity.
position.writeFloatBE(portalCorrection ? -31.25 : terrainYaw, 50);
if (portalCorrection) {
  position.writeFloatBE(12.5, 54);
  position.writeUInt32BE(0x1f8, 58);
}
expectedPose.writeFloatBE(portalCorrection ? 148.75 : terrainYaw, 25);
if (portalCorrection) expectedPose.writeFloatBE(12.5, 29);
const expectedAck = Buffer.from([0, nextTeleportId]);

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}
function frame(body) {
  const encoded = body.length < 8 ? Buffer.concat([Buffer.from([0]), body])
    : Buffer.concat([varint(body.length), deflateSync(body)]);
  return Buffer.concat([varint(encoded.length), encoded]);
}
function int(bytes, start) {
  for (let i = 0, value = 0; i < 3; ++i) {
    assert.ok(start + i < bytes.length, 'truncated fixture VarInt');
    const byte = bytes[start + i];
    value |= (byte & 127) << (7 * i);
    if (!(byte & 128)) return [value, start + i + 1];
  }
  assert.fail('overlong fixture VarInt');
}
function frames(bytes) {
  const results = [];
  for (let start = 0; start < bytes.length;) {
    const [length, body] = int(bytes, start);
    assert.ok(length > 0 && body + length <= bytes.length);
    const [size, data] = int(bytes, body);
    const packed = bytes.subarray(data, body + length);
    const unpacked = size ? inflateSync(packed, { maxOutputLength: 4096 }) : packed;
    assert.ok(size ? size >= 8 && unpacked.length === size : packed.length > 0 && packed.length < 8);
    results.push(unpacked);
    start = body + length;
  }
  return results;
}
const meta = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const server = createServer(async ({ url }, res) => {
  if (url === '/') return res.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>');
  if (!meta.has(url)) return res.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    res.writeHead(200, { 'Content-Type': meta.get(url) }).end(bytes);
  } catch {
    res.writeHead(500).end();
  }
});
const wsServer = new WebSocketServer({ noServer: true, maxPayload: 4096, perMessageDeflate: false });
const errors = [];
const received = [];
let ws, peer, streamCredits = 0;
let manual = false;
let upgraded = 0;
let staged = false;
let connected = false;
let bytesSeen = 0;
let networkClose = false;
const wispData = Buffer.from([2, 1, 0, 0, 0]);
const wispClose = Buffer.from([4, 1, 0, 0, 0, 2]);
function credit(count) {
  streamCredits = count;
  const bytes = Buffer.from([3, 1, 0, 0, 0, 0, 0, 0, 0]);
  bytes.writeUInt32LE(count, 5);
  ws.send(bytes);
}
function data(bytes) {
  assert.ok(bytes.length > 0 && bytes.length <= 4096);
  ws.send(Buffer.concat([wispData, bytes]));
}
function play(...bodies) {
  data(Buffer.concat(bodies.map(frame)));
}
server.on('upgrade', (req, socket, head) => {
  if (upgraded || socket.remoteAddress !== host || req.url !== path ||
      req.headers.origin !== `http://${host}:${server.address().port}`) {
    socket.destroy();
    return;
  }
  ++upgraded;
  wsServer.handleUpgrade(req, socket, head, candidate => {
    ws = candidate;
    ws.on('error', error => errors.push(error.message));
    peer = createLoginPeer(mode, 25565, data, 'radio-fixture.invalid', true, true, true,
      () => { staged = true; }, fixtureOverworldDimension);
    ws.send(Buffer.from([3, 0, 0, 0, 0, 0, 0, 0, 0]));
    ws.on('message', (body, binary) => {
      try {
        assert.ok(binary);
        if (!connected) {
          assert.deepEqual(body, Buffer.concat([
            Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), Buffer.from('radio-fixture.invalid'),
          ]));
          connected = true;
          credit(1);
          return;
        }
        if (body.equals(wispClose)) return;
        if (body.equals(Buffer.from([4, 1, 0, 0, 0, 3]))) {
          networkClose = true;
          return;
        }
        assert.deepEqual(body.subarray(0, 5), wispData, 'only Wisp stream-1 DATA');
        assert.ok(streamCredits > 0, 'client attempted DATA at explicit zero credit');
        --streamCredits;
        const wire = body.subarray(5);
        bytesSeen += wire.length;
        assert.ok(bytesSeen < 16 * 1024);
        if (manual) received.push({ wire, packets: frames(wire) });
        else {
          const before = peer.trace.at(-1);
          peer.receive(wire, true);
          if (portalCorrection && before !== 'play-spawn-position' && peer.trace.at(-1) === 'play-spawn-position') {
            const initial = frames(wire).find(packet => packet[0] === 0x1f);
            assert.ok(initial && initial.length === 34, 'exact initial authored pose was echoed');
            assert.deepEqual([initial.readFloatBE(25), initial.readFloatBE(29)], [180, 0]);
          }
          credit(1);
        }
      } catch (error) {
        errors.push(error.message);
        ws.close(1011);
      }
    });
  });
});

async function until(check, label) {
  const deadline = performance.now() + 4500;
  while (!await check()) {
    assert.deepEqual(errors, []);
    if (performance.now() >= deadline) assert.fail(label);
    await new Promise(resolve => setTimeout(resolve, 15));
  }
}

let browser;
try {
  server.listen(0, host);
  await once(server, 'listening');
  const origin = `http://${host}:${server.address().port}`;
  const endpoint = `ws://${host}:${server.address().port}${path}`;
  browser = await chromium.launch({ args: [
    '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
  ] });
  const page = await browser.newPage({ viewport: { width: 550, height: 410 } });
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', socket => {
    if (socket.url() !== endpoint) errors.push('unexpected fixture socket');
  });
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin || url.href === endpoint) return route.continue();
    errors.push('unexpected non-fixture request');
    return route.abort();
  });
  await page.goto(origin);
  await page.evaluate(async ({ endpoint, username, queuedMotion }) => {
    const wasm = await import('/pkg/radio_rust_web.js');
    await wasm.default();
    const completion = queuedMotion
      ? wasm.probe_wisp_local_observe(endpoint, username, 600_000).done
      : wasm.probe_wisp_local_interactive(endpoint, username);
    globalThis.staleReadyDone = completion.then(ok => ({ ok }), error => ({ error: String(error) }));
  }, { endpoint, username: loginUsername, queuedMotion });

  await until(() => staged && peer.playTokenPongs === 1 && peer.playPongs === 1,
    'bootstrap reason 13 and independently decoded Java heartbeat replies never completed');
  assert.deepEqual(peer.trace, expectedTrace(mode, true));
  manual = true;
  credit(0);
  // Pair zero credit with a real old-world column; no batch wrapper/ping is
  // needed, so no old ordinary ACK obscures the ordering of readiness.
  play(chunk);
  const canvas = page.locator('#game');
  const field = async name => Number(await canvas.getAttribute(`data-${name}`));
  await until(async () => await field('frame') > 0 && await field('vertices') > 0,
    'marked old feet section did not actually compile and draw under zero credit');
  assert.equal(await page.locator('#status').getAttribute('data-renderer'), 'webgl2');
  const oldRemesh = await field('terrain-remesh-serial');
  assert.ok(oldRemesh > 0);
  assert.deepEqual(received, [], 'explicit zero credit forbids sending the compiled old readiness');
  const z = async () => Number((await canvas.getAttribute('data-camera'))?.split(';')[0]?.split(',')[2]);
  if (queuedMotion) {
    await canvas.focus();
    await page.keyboard.down('w');
    await until(async () => (await z()) < terrainSpawn[2] - 0.3,
      'trusted old-world input never moved the actual canvas while at zero credit');
    assert.deepEqual(received, [], 'old movement must remain wholly unsent at zero credit');
  }

  play(respawn, position, reason);
  await until(async () => networkClose ||
    (await field('terrain-remesh-serial') > oldRemesh && await field('vertices') === 0),
  'valid Respawn did not clear the compiled old feet section');
  if (networkClose) assert.fail(JSON.stringify(await page.evaluate(() => globalThis.staleReadyDone)));
  assert.deepEqual(received, [], 'new teleport replies are queued at zero credit as well');
  credit(1);
  await until(() => received.length >= 1, 'new teleport packet pair did not drain');
  assert.deepEqual(received[0].packets, [expectedAck, expectedPose],
    'first post-Respawn grant must send only the exact NEW teleport ACK and pose; never OLD readiness or movement');
  assert.equal(received.length, 1, 'one resumed credit permits only one Wisp DATA');

  // New same-coordinate feet are withheld until the exact reset replies are
  // received. The new readiness may be pending and must survive a later grant.
  const emptyRemesh = await field('terrain-remesh-serial');
  play(chunk);
  await until(async () => await field('terrain-remesh-serial') > emptyRemesh && await field('vertices') > 0,
    'fresh same-coordinate authoritative feet section never compiled');
  assert.equal(received.length, 1);
  credit(1);
  await until(() => received.length >= 2, 'new readiness did not survive later credit');
  assert.deepEqual(received[1].packets, [ready]);
  assert.deepEqual(received[1].wire, Buffer.from([2, 0, 0x2c]), 'fresh empty Play 776 Player Loaded wire');

  play(reason, chunk, ping);
  credit(1);
  await until(() => received.length >= 3, 'post-readiness repeat-input ping fence missing');
  assert.deepEqual(received[2].packets, [Buffer.from([0x2d, ...ping.subarray(1)])],
    'after credited readiness, duplicates must stay silent while ordinary replies drain');
  assert.deepEqual(received.flatMap(event => event.packets).filter(packet => packet[0] === 0x2c), [ready]);
  if (queuedMotion) {
    // A real browser repeat is not fresh input. Credit is available now so
    // either leaked or newly replayed W would reject this branch.
    credit(4);
    await page.evaluate(() => {
      document.addEventListener('keydown', event => {
        if (event.code === 'KeyW') globalThis.wispRepeatProof = [event.isTrusted, event.repeat];
      }, { once: true });
    });
    await page.keyboard.down('w');
    const repeat = await page.evaluate(() => globalThis.wispRepeatProof);
    assert.deepEqual(repeat, [true, true]);
    // The renderer intentionally skips unchanged draws. Count real browser
    // callbacks (independent of rendering) while pose and wire stay quiet.
    const repeatStart = await page.evaluate(() => performance.now());
    await page.waitForFunction(start => performance.now() - start >= 175,
      repeatStart, { polling: 'raf', timeout: 2500 });
    assert.ok(Math.abs((await z()) - terrainSpawn[2]) < 0.02);
    assert.equal(received.length, 3);
    await page.keyboard.up('w');
    await page.keyboard.down('w');
    await until(() => received.length >= 4, 'no wire movement after a freshly pressed W');
    await page.keyboard.up('w');
    const motion = received[3].packets;
    assert.equal(motion.length, 1);
    assert.equal(motion[0][0], 0x1f);
    assert.ok(motion[0].readDoubleBE(17) < terrainSpawn[2]);
    console.log('Packaged Wisp: queued old-world W retires; exact new teleport/ready and fresh trusted movement survive.');
  }
  assert.deepEqual(errors, []);
  console.log(portalCorrection
    ? 'Packaged Wisp: stock-style 0x1f8 correction after keep3 Respawn echoed exact absolute XYZ and resolved yaw/pitch before new terrain readiness.'
    : 'Packaged Wisp: old queued Player Loaded discarded across Respawn; new exact teleport pair drained first, then one new 776 Player Loaded with no duplicate.');
} finally {
  await browser?.close();
  ws?.terminate();
  await new Promise(resolve => wsServer.close(resolve));
  server.closeAllConnections();
  if (server.listening) await new Promise(resolve => server.close(resolve));
}
