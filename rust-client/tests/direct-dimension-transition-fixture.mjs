// Real Chromium and packaged Rust/Wasm, on one synthetic Direct 26.2 socket.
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
import { fixtureRegistries } from './network-terrain-peer.mjs';

const touch = process.argv.includes('--touch');
const readiness = process.argv.includes('--readiness');
assert.ok(!touch || !readiness, 'choose at most one alternate fixture mode');
const touchModule = touch ? await import('./touch-dimension-transition-input.mjs') : null;
const host = '127.0.0.1';
const path = '/fixture-dimension-transition';
const mime = new Map([
  ['/pkg/radio_rust_web.js', 'text/javascript'],
  ['/pkg/radio_rust_web_bg.wasm', 'application/wasm'],
]);
const identifier = value => Buffer.concat([Buffer.from([value.length]), Buffer.from(value)]);
const alternate = identifier('radio:transition');
const prior = identifier('minecraft:overworld');
const dimensionRegistry = identifier('minecraft:dimension_type');
const originalRegistry = fixtureRegistries()[0];
const height = Buffer.from([3, 0, 6, ...Buffer.from('height'), 0, 0, 0, 32]);
const nextRegistry = Buffer.concat([
  Buffer.from([7]), dimensionRegistry, Buffer.from([2]),
  originalRegistry.subarray(2 + dimensionRegistry.length),
  alternate, Buffer.from([1, 10, 3, 0, 5, ...Buffer.from('min_y'), 0, 0, 0, 0]),
  height, Buffer.from([1, 0, 12, ...Buffer.from('has_skylight'), 1, 0]),
]);
const respawn = Buffer.concat([
  Buffer.from([0x52, 1]), alternate, Buffer.alloc(8),
  Buffer.from([1, 0xff, 0, 1, 0, 0, 0, 0]),
]);

// Protocol 776 Game Event, LEVEL_CHUNKS_LOAD_START (13), float data zero.
const loadStartPacket = Buffer.from([0x26, 13, 0, 0, 0, 0]);
const playerLoadedPacket = Buffer.from([0x2c]);

function replacementColumn(x = 0) {
  // Stone floor at Y=3 in a differently sized, exactly two-section column.
  // Y index is the high nibble of all 4096 X-fastest block positions.
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(256);
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(0x1111111111111111n, (3 * 16 + z) * 8);
  const lower = Buffer.concat([counts, Buffer.from([4, 2, 0, 1]), packed, Buffer.alloc(2)]);
  const upper = Buffer.alloc(8); // zero counters; air and biome 0 singletons
  const size = lower.length + upper.length;
  const coordinatesAndHeightmapCount = Buffer.alloc(9);
  coordinatesAndHeightmapCount.writeInt32BE(x);
  return Buffer.concat([
    Buffer.from([0x2d]), coordinatesAndHeightmapCount, Buffer.from([(size & 127) | 128, size >> 7]),
    lower, upper, Buffer.alloc(7),
  ]);
}

const errors = [];
const server = createServer(async ({ url }, response) => {
  if (url === '/') return response.writeHead(200, { 'Content-Type': 'text/html' }).end(
    '<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:400px"></canvas>',
  );
  if (!mime.has(url)) return response.writeHead(404).end();
  try {
    const body = await readFile(new URL('../site' + url, import.meta.url));
    response.writeHead(200, { 'Content-Type': mime.get(url) }).end(body);
  } catch { response.writeHead(500).end(); }
});
const relay = new WebSocketServer({ noServer: true, maxPayload: 4096 });
let session;
server.on('upgrade', (request, socket, head) => {
  if (session || request.url !== path || request.headers.origin !== `http://${host}:${server.address().port}`) {
    socket.destroy();
    return;
  }
  relay.handleUpgrade(request, socket, head, ws => relay.emit('connection', ws));
});
relay.on('connection', socket => {
  let phase = 'first';
  let nextBatch = false;
  let previousWorldFenced = false;
  let nextAck = 0;
  let expectedAcks = 0;
  let readyCount = 0;
  let allowedReadies = 0;
  let sentRegistry = false;
  let sentLogin = false;
  const peer = createDirectInteractivePeer({
    send(bytes) {
      if (bytes.equals(originalRegistry)) {
        assert.equal(sentRegistry, false);
        sentRegistry = true;
        bytes = nextRegistry;
      }
      if (!sentLogin && bytes[0] === 0x31) {
        assert.equal(bytes[6], 1);
        assert.ok(bytes.subarray(7, 7 + prior.length).equals(prior));
        sentLogin = true;
        bytes = Buffer.concat([bytes.subarray(0, 6), Buffer.from([2]), prior, alternate, bytes.subarray(7 + prior.length)]);
      }
      socket.send(bytes);
    },
    validateMovement({ x, y, z, onGround }) {
      // An already-sent old-world sample can be in flight until the ordered
      // first post-respawn heartbeat response reaches the peer.
      const oldWorld = phase === 'first' ||
        (phase === 'between' && !previousWorldFenced && Math.abs(y - 1) < 0.001);
      const touchGroundingOnly = touch && phase === 'between' && nextBatch &&
        Math.abs(y - 4) < 0.001 && Math.abs(z - 12) < 0.001;
      assert.ok(oldWorld || phase === 'second' || touchGroundingOnly,
        'held input leaked into the new dimension without a fresh trusted press');
      return Math.abs(x - 8) < 0.015 && Math.abs(y - (oldWorld ? 1 : 4)) < 0.001 &&
        onGround && z > 8.29 && z < 12.01;
    },
  });
  session = {
    peer, socket,
    get nextAck() { return nextAck; },
    get readyCount() { return readyCount; },
    loadStart() {
      assert.ok(readiness);
      peer.sendPlay(loadStartPacket);
    },
    allowReady() {
      assert.ok(readiness && allowedReadies < 2);
      ++allowedReadies;
    },
    transition() {
      assert.equal(phase, 'first');
      assert.ok(sentRegistry && sentLogin);
      phase = 'between';
      peer.sendPlay(respawn);
    },
    column(x = 0) {
      assert.equal(phase, 'between');
      assert.equal(nextAck, expectedAcks, 'previous batch must be acknowledged');
      assert.ok(x === 0 || (readiness && x === 1 && expectedAcks === 0));
      assert.equal(expectedAcks, readiness && x === 0 ? 1 : 0, 'only expected columns may be delivered');
      nextBatch = true;
      ++expectedAcks;
      peer.sendPlay(Buffer.from([0x0c]));
      peer.sendPlay(replacementColumn(x));
      peer.sendPlay(Buffer.from([0x0b, 1]));
    },
    fencePreviousWorld() { previousWorldFenced = true; },
    rearm() { phase = 'second'; },
  };
  socket.on('error', error => errors.push(error.message));
  socket.on('message', (data, binary) => {
    try {
      if (readiness && peer.complete && data[0] === playerLoadedPacket[0]) {
        assert.equal(binary, true);
        assert.deepEqual(data, playerLoadedPacket, 'Player Loaded must be exactly one raw byte, no payload');
        assert.ok(readyCount < allowedReadies, 'premature or duplicate Player Loaded');
        ++readyCount;
      } else if (nextBatch && data[0] === 0x0b) {
        assert.equal(binary, true);
        assert.ok(nextAck < expectedAcks, 'duplicate replacement batch receipt');
        assert.deepEqual(data, Buffer.from([0x0b, 0x40, 0x80, 0, 0]), 'exact replacement batch receipt');
        ++nextAck;
      } else peer.receive(data, binary);
    } catch (error) { errors.push(error.message); socket.close(1002, 'unexpected transition traffic'); }
  });
  socket.once('close', (code, reason) => {
    try { peer.observeClose(code, reason); }
    catch (error) { errors.push(error.message); }
  });
});

async function until(check, label) {
  const end = performance.now() + 4800;
  do {
    assert.deepEqual(errors, [], label);
    if (await check()) return;
    await delay(10);
  } while (performance.now() < end);
  assert.deepEqual(errors, [], label);
  assert.fail(label);
}
async function pixels(canvas, touchInput) {
  // Playwright's screenshot emulation can disable touch. The touch driver
  // captures the same clipped compositor region without changing emulation.
  const image = PNG.sync.read(touchInput ? await touchInput.screenshot(canvas) :
    await canvas.screenshot({ timeout: 3500, animations: 'disabled' }));
  const hue = { grass: 0, stone: 0, sky: 0 };
  for (let i = 0; i < image.data.length; i += 4) {
    const [r, g, b] = image.data.subarray(i, i + 3);
    if (g > r + 15 && g > b + 22) ++hue.grass;
    if (Math.abs(r - 140) <= 5 && Math.abs(g - 144) <= 5 && Math.abs(b - 154) <= 5) ++hue.stone;
    if (b > r + 18 && b > g + 6) ++hue.sky;
  }
  return hue;
}

await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, host, resolve); });
const origin = `http://${host}:${server.address().port}`;
let browser;
try {
  browser = await chromium.launch({
    args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'],
  });
  const page = await browser.newPage({
    viewport: { width: 760, height: 530 }, ...touchModule?.touchDevice,
  });
  page.on('pageerror', error => errors.push(error.message));
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && (url.pathname === '/' || mime.has(url.pathname))) return route.continue();
    errors.push('unexpected non-fixture HTTP request');
    return route.abort();
  });
  await page.goto(origin);
  const touchInput = touch ? await touchModule.createTouchTransitionInput(page) : null;
  const controls = touchInput ?? {
    hold: () => page.keyboard.down('w'),
    release: () => page.keyboard.up('w'),
  };
  await page.evaluate(async ({ ws, username, probe }) => {
    const mod = await import('/pkg/radio_rust_web.js');
    await mod.default();
    globalThis.transitionDone = mod[probe](ws, username)
      .then(ok => ({ ok }), error => ({ error: String(error) }));
  }, {
    ws: origin.replace(/^http:/, 'ws:') + path, username: directInteractiveUsername,
    probe: touchInput?.probeName ?? 'probe_eagler_local_interactive',
  });
  const canvas = page.locator('#game');
  const number = async key => Number(await canvas.getAttribute('data-' + key));
  const pose = async () => (await canvas.getAttribute('data-camera'))?.split(';')[0].split(',').map(Number) ?? [];
  await until(async () => session?.peer.chunkAcks === 1 && session.peer.keepAliveReplies === 1 &&
    await canvas.getAttribute('data-terrain-remeshed-columns') === '0,0' &&
    (await pixels(canvas, touchInput)).grass > 1000, 'original grass column not rendered');
  assert.deepEqual(session.peer.trace, expectedDirectInteractiveTrace());

  const heartbeat = async () => {
    const count = session.peer.keepAliveReplies + 1;
    session.peer.keepAlive();
    await until(() => session.peer.keepAliveReplies === count, 'missing exact heartbeat response');
  };
  const inputTicks = () => page.evaluate(() => new Promise(resolve => {
    let remaining = 4;
    let frame;
    const timeout = setTimeout(() => { cancelAnimationFrame(frame); resolve(false); }, 2500);
    const tick = () => {
      if (--remaining === 0) { clearTimeout(timeout); resolve(true); }
      else frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
  }));
  const fenceReadiness = async expected => {
    // Allow the browser to compile retained sections and then fence all
    // outbound WebSocket traffic with a matching heartbeat (not a sleep).
    assert.equal(await inputTicks(), true, 'browser animation/input ticks did not run');
    await heartbeat();
    assert.deepEqual(errors, []);
    assert.equal(session.readyCount, expected);
  };
  if (readiness) {
    await fenceReadiness(0); // Loaded pixels and first batch ACK alone are not a request.
    session.allowReady();
    session.loadStart();
    await until(() => session.readyCount === 1, 'first dimension did not report Player Loaded');
    session.loadStart();
    await fenceReadiness(1); // Repeated status is not a second ready.
  }

  if (!touch) await canvas.focus();
  await controls.hold();
  await until(() => session.peer.movement.some(sample => sample.z < 11.98), 'trusted W never reached original world');
  const firstRemesh = await number('terrain-remesh-serial');
  session.transition(); // Deliberately leave the physical W down across reset.
  if (readiness) session.loadStart(); // Arm the new dimension before its absolute anchor.
  await heartbeat();
  session.fencePreviousWorld();
  const oldPoseCount = session.peer.movement.length;
  await until(async () => {
    if (await number('terrain-remesh-serial') <= firstRemesh || await number('vertices') !== 0) return false;
    const colors = await pixels(canvas, touchInput);
    return colors.grass === 0 && colors.stone === 0 && colors.sky > 1000;
  }, 'old terrain must actually disappear before the new absolute anchor');
  assert.equal(await canvas.getAttribute('data-terrain-remeshed-columns'), '');

  session.peer.sendTeleport({ position: [8, 4, 12] });
  await until(() => session.peer.teleportAcks === 1, 'exact fresh teleport ACK and pose echo missing');
  await heartbeat();
  if (readiness) {
    await fenceReadiness(1);
    session.column(1); // Fully receive and actually compile a different column.
    await until(async () => session.nextAck === 1 &&
      await canvas.getAttribute('data-terrain-remeshed-columns') === '1,0',
    'unrelated column did not compile and acknowledge its batch');
    await fenceReadiness(1); // A batch ACK and an unrelated mesh are not spawn readiness.
    session.loadStart(); // Repeating while armed must not reset progress or emit early.
    await fenceReadiness(1);
    session.allowReady();
  }
  session.column();
  await until(async () => session.nextAck === (readiness ? 2 : 1) &&
    (await canvas.getAttribute('data-terrain-remeshed-columns'))?.split(';').includes('0,0') &&
    (await pose())[1] === 5.62 && (await pixels(canvas, touchInput)).stone > 1000,
  'replacement stone column did not render at new feet anchor');
  assert.equal((await pixels(canvas, touchInput)).grass, 0, 'old grass must not reappear over replacement stone');
  if (readiness) {
    await until(() => session.readyCount === 2, 'compiled feet section of the new dimension did not report Player Loaded');
    session.loadStart();
    await fenceReadiness(2);
  }
  await heartbeat();
  assert.equal(await inputTicks(), true, 'browser animation/input ticks did not run');
  const assertNoReplay = () => {
    const newPoses = session.peer.movement.slice(oldPoseCount);
    if (touch) {
      assert.ok(newPoses.every(({ z }) => Math.abs(z - 12) < 0.001),
        'held touch must not replay horizontal movement across respawn');
    } else {
      assert.equal(newPoses.length, 0, 'held W must not replay across respawn');
    }
  };
  assert.deepEqual(errors, []);
  assertNoReplay();

  if (touch) await touchInput.assertResetWithHeldFinger();
  else await canvas.evaluate(element => {
    element.addEventListener('keydown', event => {
      globalThis.transitionRepeat = [event.code, event.isTrusted, event.repeat];
    }, { once: true });
  });
  if (!touch) {
    await page.keyboard.down('w'); // CDP emits a trusted repeat for an already-down key.
    assert.deepEqual(await page.evaluate(() => globalThis.transitionRepeat), ['KeyW', true, true]);
  }
  await heartbeat();
  assert.equal(await inputTicks(), true, 'browser animation/input ticks did not run');
  assert.deepEqual(errors, []);
  assertNoReplay();

  await controls.release();
  session.rearm();
  await controls.hold();
  try {
    await until(() => session.peer.movement.slice(oldPoseCount).some(sample =>
      sample.z < 11.98 && sample.onGround && !sample.collided), 'fresh trusted W did not move in replacement world');
  } finally { await controls.release(); }
  await heartbeat();
  session.socket.close(1000, 'dimension transition complete');
  const abort = new AbortController();
  try {
    assert.deepEqual(await Promise.race([
      page.evaluate(() => globalThis.transitionDone),
      delay(5000, null, { signal: abort.signal }).then(() => assert.fail('transition probe did not retire')),
    ]), { ok: 'Synthetic direct EaglerX interactive session completed' });
  } finally { abort.abort(); }
  await until(() => session.peer.closed?.code === 1000, 'normal same-socket close not observed');
  assert.deepEqual(errors, []);
  assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
  await touchInput?.assertEnded();
  if (readiness) {
    assert.equal(session.readyCount, 2);
    console.log('Player Loaded was exactly one empty packet per dimension, after reason 13 and only matching feet terrain.');
  }
  console.log(`Chromium Direct respawn clears old pixels, accepts new layout/pose, then resumes only fresh trusted ${touch ? 'touch' : 'W'} on the same socket.`);
} finally {
  await browser?.close();
  for (const socket of relay.clients) socket.terminate();
  await new Promise(resolve => relay.close(resolve));
  await new Promise(resolve => server.close(resolve));
}
