// Real packaged strict WebGL2 and a synthetic no-auth Direct protocol-776 peer.
// Uses stock Overworld height, not a live server or a placeholder preview.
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
import { fixtureOverworldDimension, fixtureRegistries } from './network-terrain-peer.mjs';

const MOSS = 30_355, ROOTED = 30_414, DRIPSTONE = 30_208, POINTED = 30_209;
const lane = 8.5, wallZ = 7;
const host = '127.0.0.1';
const [shortDimension] = fixtureRegistries();
const [stockDimension] = fixtureRegistries(fixtureOverworldDimension);
const files = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);

function varint(value) {
  const bytes = [];
  do { bytes.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}

function caveColumn(unsupported) {
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, 8 * z);
  for (const y of [1, 2]) {
    packed.writeBigUInt64BE((3n << 28n) | (2n << 32n) | (4n << 36n), 8 * (16 * y + wallZ));
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(262);
  const surface = Buffer.concat([
    counts, Buffer.from([4, 5]), ...[0, 1, MOSS, ROOTED, unsupported ? POINTED : DRIPSTONE].map(varint),
    packed, Buffer.alloc(2),
  ]);
  const empty = Buffer.alloc(8); // zero counts and singleton air / plains
  const sections = Buffer.concat([...Array(4).fill(empty), surface, ...Array(19).fill(empty)]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(sections.length), sections, Buffer.alloc(7)]);
}

function removeMossOnly() {
  // Section 0,0,0; two exact air updates with x/z/y packed in the low bits.
  const local = y => varint((8 << 8) | (wallZ << 4) | y);
  return Buffer.concat([Buffer.from([0x54]), Buffer.alloc(8), Buffer.from([2]), local(1), local(2)]);
}

function materialPixels(png) {
  const hits = { moss: 0, rooted: 0, dripstone: 0, placeholder: 0 };
  for (let i = 0; i < png.data.length; i += 4) {
    const [r, g, b] = png.data.subarray(i, i + 3);
    // The original flat colors remain distinct under directional darkening.
    if (g > 77 && g > 1.55 * r && r > 1.5 * b) ++hits.moss;
    if (r > 88 && r > 1.65 * g && g > 1.8 * b) ++hits.rooted;
    if (r > 72 && r > 1.24 * g && r < 1.42 * g && g > 1.04 * b && g < 1.16 * b) ++hits.dripstone;
    if (r > 2 * g && b > 2 * g && r > b + 15) ++hits.placeholder;
  }
  return hits;
}

const site = createServer(async ({ url }, reply) => {
  if (url === '/') return reply.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:720px;height:420px"></canvas>',
  );
  if (!files.has(url)) return reply.writeHead(404).end();
  try {
    const bytes = await readFile(new URL('../site' + url, import.meta.url));
    reply.writeHead(200, { 'Content-Type': files.get(url) }).end(bytes);
  } catch { reply.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
const sessions = new Map();
const errors = [];
const baseline = process.argv.includes('--expect-base-reject');
site.on('upgrade', (req, socket, head) => {
  if (!['/cave-air-gap', '/cave-unverified'].includes(req.url) || sessions.has(req.url)
      || socket.remoteAddress !== host || req.headers.origin !== origin) return socket.destroy();
  relay.handleUpgrade(req, socket, head, ws => relay.emit('connection', ws, req.url));
});

relay.on('connection', (socket, route) => {
  let removed = false;
  let stockRegistrySent = false;
  const peer = createDirectInteractivePeer({
    send(bytes) {
      if (bytes.equals(shortDimension)) {
        assert.equal(stockRegistrySent, false);
        stockRegistrySent = true;
        socket.send(stockDimension);
      } else socket.send(bytes);
    },
    column() {
      assert.ok(stockRegistrySent, 'the 24-section column requires its stock registry');
      return caveColumn(route === '/cave-unverified');
    },
    validateMovement({ x, y, z, onGround }) {
      return onGround && Math.abs(x - lane) < 0.004 && Math.abs(y - 1) < 0.002
        && z >= (removed ? 4.25 : 8.295) && z <= 12.01;
    },
  });
  sessions.set(route, {
    socket, peer,
    remove() { assert.equal(removed, false); removed = true; peer.sendPlay(removeMossOnly()); },
  });
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (bytes, binary) => {
    try { peer.receive(bytes, binary); }
    catch (error) { errors.push(error.message); socket.close(1002, 'invalid cave fixture traffic'); }
  });
  if (route === '/cave-air-gap' && !baseline) socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});

async function until(check, label) {
  const end = performance.now() + 4000;
  do {
    assert.deepEqual(errors, [], label);
    if (await check()) return;
    await delay(15);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}

await new Promise((resolve, reject) => { site.once('error', reject); site.listen(0, host, resolve); });
const origin = `http://${host}:${site.address().port}`;
let browser;
try {
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] });
  async function start(route) {
    const page = await browser.newPage({ viewport: { width: 770, height: 520 } });
    page.on('pageerror', error => errors.push(error.message));
    await page.route('**/*', request => {
      const url = new URL(request.request().url());
      if (url.origin === origin && (url.pathname === '/' || files.has(url.pathname))) return request.continue();
      errors.push('unexpected non-fixture request');
      return request.abort();
    });
    await page.goto(origin);
    await page.evaluate(async ({ ws, username }) => {
      const mod = await import('/pkg/radio_rust_web.js');
      await mod.default();
      globalThis.caveDone = mod.probe_eagler_local_interactive(ws, username)
        .then(ok => ({ ok }), error => ({ error: String(error) }));
    }, { ws: origin.replace(/^http:/, 'ws:') + route, username: directInteractiveUsername });
    return [page, page.locator('#game')];
  }
  const route = '/cave-air-gap';
  const [page, canvas] = await start(route);
  if (baseline) {
    const result = await page.evaluate(() => caveDone);
    assert.match(result.error, /UnknownState \{ state: (30355|30414|30208),/);
    assert.equal(await canvas.getAttribute('data-terrain-source'), null);
    assert.deepEqual(errors, []);
    console.log('Old exact strict palette rejected this stock cave column before rendering:', result.error);
  } else {
    await until(async () => sessions.get(route)?.peer.chunkAcks === 1 && sessions.get(route)?.peer.keepAliveReplies === 1
      && await canvas.getAttribute('data-terrain-source') === 'synthetic-network', 'stock-height cave terrain did not render');
    const session = sessions.get(route);
    assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());
    session.peer.sendTeleport({ position: [lane, 1, 12], yaw: 180 });
    await until(async () => session.peer.teleportAcks === 1
      && (await canvas.getAttribute('data-camera'))?.startsWith('8.500,'), 'centered cave camera not published');
    assert.ok(await page.evaluate(() => document.querySelector('#game').getContext('webgl2') instanceof WebGL2RenderingContext));
    const pixels = async () => materialPixels(PNG.sync.read(await canvas.screenshot({ timeout: 3000 })));
    const initial = await pixels();
    assert.equal(initial.placeholder, 0);
    for (const name of ['moss', 'rooted', 'dripstone'])
      assert.ok(initial[name] > 130, `missing distinct ${name} pixels: ${JSON.stringify(initial)}`);
    await canvas.focus();
    await page.keyboard.down('KeyW');
    try {
      await until(() => session.peer.movement.some(sample => sample.collided && sample.z < 8.40),
        'opaque cave substrate did not block real movement at the expected face');
    } finally { await page.keyboard.up('KeyW'); }
    assert.ok(session.peer.movement.every(sample => sample.z >= 8.295));

    // Compare the same centered sightline, not the narrow FOV at collision.
    session.peer.sendTeleport({ position: [lane, 1, 12], yaw: 180 });
    await until(async () => session.peer.teleportAcks === 2
      && (await canvas.getAttribute('data-camera'))?.startsWith('8.500,2.620,12.000'),
    'same-socket comparison camera not published');
    const revision = Number(await canvas.getAttribute('data-terrain-revision'));
    session.remove();
    await until(async () => Number(await canvas.getAttribute('data-terrain-revision')) > revision, 'server air update not rendered');
    const opened = await pixels();
    assert.equal(opened.moss, 0, 'the moss cell must disappear only after its authoritative removal');
    assert.ok(opened.rooted > 100 && opened.dripstone > 100 && opened.placeholder === 0,
      `other substrate neighbors must remain visible: ${JSON.stringify(opened)}`);
    await page.keyboard.down('KeyW');
    try {
      await until(() => session.peer.movement.some(sample => sample.z < 6.85 && !sample.collided),
        'fresh movement did not cross the same server-opened gap');
    } finally { await page.keyboard.up('KeyW'); }
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === 2, 'same signed socket did not remain live');
    session.socket.close(1000, 'cave fixture complete');
    assert.deepEqual(await page.evaluate(() => caveDone), { ok: 'Synthetic direct EaglerX interactive session completed' });
    assert.equal(sessions.size, 1, 'the gap must open on the same session');
    await page.close();

    const [negative, negativeCanvas] = await start('/cave-unverified');
    const rejected = await negative.evaluate(() => caveDone);
    assert.match(rejected.error, /UnknownState \{ state: 30209,/);
    assert.equal(await negativeCanvas.getAttribute('data-terrain-source'), null);
    assert.equal(sessions.get('/cave-unverified').peer.chunkAcks, 0);
    assert.deepEqual(errors, []);
    console.log('Stock-height cave: independent substrate colors, solid moss collision, same-socket passage after exact air, pointed dripstone still strict.');
  }
} finally {
  if (browser) await browser.close();
  for (const socket of relay.clients) socket.terminate();
  relay.close();
  await new Promise(resolve => site.close(resolve));
}
