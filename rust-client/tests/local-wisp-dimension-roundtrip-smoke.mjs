// Separate read-only dimension operator witness. Starts no Minecraft server and
// neither authenticates, licenses, downloads nor discovers any target.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { inflateSync } from 'node:zlib';
import { startLocalWispRelay } from './local-wisp-relay.mjs';

const HOST = '127.0.0.1', PAGE = '/local-wisp-dimensions.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const SAMPLE = '<!doctype html><meta charset="utf-8"><title>Radio disposable dimension witness</title><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';
const CONNECT = Buffer.concat([Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), Buffer.from('radio-fixture.invalid')]);
const CLOSE = Buffer.from([4, 1, 0, 0, 0, 2]);
const CAP = 256 * 1024, TOTAL = 4 * 1024 * 1024;
export const usage = 'Usage: node tests/local-wisp-dimension-roundtrip-smoke.mjs --backend-port PORT --authorize-disposable-dimension-backend';
function validate({ backendPort, authorized }) {
  if (authorized !== true)
    throw new Error('Explicit authorization is required for an already-running disposable loopback backend.');
  if (!Number.isSafeInteger(backendPort) || backendPort < 1024 || backendPort > 65535)
    throw new Error('Supply the canonical unprivileged numeric port of that exact disposable backend.');
}
export function parseDimensionArgs(args) {
  if (args.length === 1 && args[0] === '--help') return { help: true };
  const result = {};
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--backend-port' && result.backendPort === undefined && /^[1-9][0-9]{3,4}$/.test(args[i + 1] ?? ''))
      result.backendPort = Number(args[++i]);
    else if (args[i] === '--authorize-disposable-dimension-backend' && result.authorized === undefined)
      result.authorized = true;
    else throw new Error('Unrecognized or repeated dimension option.');
  }
  validate(result);
  return result;
}
async function artifact(path, limit) {
  const file = await open(new URL('../site' + path, import.meta.url));
  try {
    const stat = await file.stat();
    assert.ok(stat.isFile() && stat.size > 0 && stat.size <= limit);
    return await file.readFile();
  } finally { await file.close(); }
}
function within(work, ms = 4000) {
  const abort = new AbortController();
  return Promise.race([work, delay(ms, null, { signal: abort.signal }).then(() => {
    throw new Error('bounded stage timed out');
  })]).finally(() => abort.abort());
}
const near = (a, b, e = 0.015) => Math.abs(a - b) < e;
function cameraPose(text) {
  const coordinates = text?.split(';')[0]?.split(',').map(Number);
  return coordinates?.length === 3 && coordinates.every(Number.isFinite) ? coordinates : undefined;
}
function vint(bytes) {
  let n = 0;
  for (let i = 0; i < 5 && i < bytes.length; ++i) {
    const byte = bytes[i];
    assert.ok(i < 4 || byte <= 15);
    n |= (byte & 127) << (7 * i);
    if (!(byte & 128)) return [n, i + 1];
  }
  assert.ok(bytes.length < 5);
  return null;
}
function feed(pending, bytes, receive) {
  assert.ok(pending.length + bytes.length <= CAP + 65536);
  pending = Buffer.concat([pending, bytes]);
  while (pending.length) {
    const head = vint(pending);
    if (!head) break;
    const [size, offset] = head;
    assert.ok(size > 0 && size <= CAP);
    if (pending.length < size + offset) break;
    receive(pending.subarray(offset, offset + size));
    pending = pending.subarray(offset + size);
  }
  return pending;
}
function expand(frame, threshold) {
  if (threshold === null) return frame;
  const [size, offset] = vint(frame) ?? [];
  assert.ok(offset && size >= 0 && size <= CAP);
  const data = frame.subarray(offset);
  if (!size) {
    assert.ok(data.length > 0 && data.length < threshold);
    return data;
  }
  assert.ok(size >= threshold);
  const result = inflateSync(data, { maxOutputLength: size, info: true });
  assert.equal(result.buffer.length, size);
  assert.equal(result.engine.bytesWritten, data.length);
  return result.buffer;
}

const worlds = ['minecraft:overworld', 'minecraft:the_nether', 'minecraft:overworld'];
function dimension(body, spawn) {
  let at = 1;
  function next() {
    const [x, width] = vint(body.subarray(at)) ?? [];
    assert.ok(width && x >= 0);
    at += width;
    return x;
  }
  function name() {
    const length = next();
    assert.ok(length > 0 && length <= 128 && at + length <= body.length);
    const value = body.subarray(at, at + length).toString('ascii');
    at += length;
    return value;
  }
  if (spawn) {
    at += 5; // I32 entity, hardcore.
    const count = next();
    assert.ok(count <= 8); // Minestom may use an empty advertised list; Common Spawn below is authoritative.
    for (let i = 0; i < count; ++i) name();
    next(); next(); next(); // Max players, view and simulation distances.
    at += 3;
  }
  next(); // Dimension type registry index.
  return name();
}
export function wireAudit() {
  let incoming = Buffer.alloc(0), outgoing = Buffer.alloc(0);
  let bytesIn = 0, bytesOut = 0, frameNumber = 0, threshold = null, phase = 'login';
  const epochs = [];
  const counts = { connections: 0, greeting: 0, credit: 0, voluntaryClose: 0, writePending: false };
  const current = () => epochs.at(-1);
  function begin(body, spawn) {
    assert.equal(dimension(body, spawn), worlds[epochs.length], 'unexpected realm ordering');
    assert.ok(epochs.length < 3 && (!current() || current().ready === 1));
    epochs.push({ reason: 0, feet: 0, batches: 0, waiting: [], teleportIds: new Set(), corrections: 0, echo: 0, ready: 0,
      motion: [], keepalive: 0 });
  }
  function receive(frame) {
    const body = expand(frame, threshold);
    const [id, at] = vint(body) ?? [];
    assert.ok(at);
    if (phase === 'login') {
      if (id === 3) {
        const [next, width] = vint(body.subarray(at)) ?? [];
        assert.ok(width && at + width === body.length && next >= -1 && next <= CAP);
        threshold = next < 0 ? null : next;
      } else if (id === 2) phase = 'configuration';
      return;
    }
    if (phase === 'configuration') {
      if (body.equals(Buffer.from([3]))) phase = 'awaiting-play';
      return;
    }
    if (phase === 'awaiting-play') {
      if (id === 0x31) { phase = 'play'; begin(body, true); }
      return;
    }
    if (id === 0x52) begin(body, false);
    else if (body.equals(Buffer.from([0x26, 13, 0, 0, 0, 0]))) ++current().reason;
    else if (id === 0x2d) {
      assert.ok(body.length > 10);
      if (body.readInt32BE(at) === 0 && body.readInt32BE(at + 4) === 0) ++current().feet;
    } else if (id === 0x48) {
      const epoch = current();
      const [teleport, width] = vint(body.subarray(at)) ?? [];
      assert.ok(width && teleport >= 0 && epoch.waiting.length < 2 && epoch.corrections < 2 && body.length === at + width + 60);
      const offset = at + width;
      const [x, y, z] = [0, 8, 16].map(i => body.readDoubleBE(offset + i));
      assert.ok(near(x, 8.5) && near(y, 1) && near(z, 12.5));
      assert.equal(body.readUInt32BE(offset + 56) & 7, 0);
      assert.ok(!epoch.teleportIds.has(teleport));
      epoch.teleportIds.add(teleport);
      ++epoch.corrections;
      epoch.waiting.push({ teleport, ack: false, x, y, z });
    }
  }
  function send(frame) {
    if (frameNumber++ < 2 || phase !== 'play') return;
    const body = expand(frame, threshold);
    const [id, at] = vint(body) ?? [];
    assert.ok(at);
    const epoch = current();
    const pending = epoch.waiting[0];
    switch (id) {
      case 0: {
        const [teleport, size] = vint(body.subarray(at)) ?? [];
        assert.ok(pending && !pending.ack && size === body.length - at && teleport === pending.teleport);
        pending.ack = true;
        return;
      }
      case 0x1f: {
        assert.equal(body.length, 34);
        const [x, y, z] = [1, 9, 17].map(offset => body.readDoubleBE(offset));
        const bits = body[33];
        assert.ok(near(x, 8.5) && near(y, 1) && z > 8.8 && z <= 12.51 && !(bits & ~3));
        if (pending) {
          assert.ok(pending.ack && bits === 0 && near(x, pending.x) &&
            near(y, pending.y) && near(z, pending.z));
          epoch.waiting.shift();
          ++epoch.echo;
        } else {
          assert.ok(epoch.echo > 0 && epoch.motion.length < 100);
          epoch.motion.push({ z, ground: Boolean(bits & 1) });
        }
        return;
      }
      case 0x2c:
        assert.deepEqual(body, Buffer.from([0x2c]));
        assert.ok(epoch.reason > 0 && epoch.feet > 0 && epoch.echo > 0 &&
          epoch.waiting.length === 0 && epoch.ready === 0, 'premature or repeated generation readiness');
        ++epoch.ready;
        return;
      case 0x0b:
        assert.equal(body.length, 5);
        ++epoch.batches;
        return;
      case 0x2d: assert.equal(body.length, 5); return;
      case 0x1c: assert.equal(body.length, 9); ++epoch.keepalive; return;
      default: throw new Error('read-only fixture sent a non-liveness Play write');
    }
  }
  return {
    epochs, counts,
    received(bytes) {
      assert.ok(Buffer.isBuffer(bytes) && bytes.length >= 5);
      const stream = bytes.readUInt32LE(1);
      if (bytes[0] === 3) {
        assert.equal(bytes.length, 9);
        if (stream === 0) assert.ok(counts.greeting++ === 0 && bytes.readUInt32LE(5) === 0);
        else {
          assert.ok(stream === 1 && bytes.readUInt32LE(5) > 0 && ++counts.credit <= 1024);
          counts.writePending = false;
        }
        return;
      }
      assert.equal(stream, 1);
      if (bytes[0] === 4) { assert.deepEqual(bytes, CLOSE); return; }
      assert.ok(bytes[0] === 2 && bytes.length > 5 && (bytesIn += bytes.length) < TOTAL);
      incoming = feed(incoming, bytes.subarray(5), receive);
    },
    sent(bytes) {
      assert.ok(Buffer.isBuffer(bytes) && bytes.length >= 5 && bytes.readUInt32LE(1) === 1);
      if (bytes[0] === 1) {
        assert.equal(counts.connections++, 0);
        assert.deepEqual(bytes, CONNECT);
      } else if (bytes[0] === 4) {
        assert.deepEqual(bytes, CLOSE);
        assert.equal(counts.voluntaryClose++, 0);
      } else {
        assert.ok(bytes[0] === 2 && bytes.length > 5 && (bytesOut += bytes.length) < TOTAL);
        counts.writePending = true;
        outgoing = feed(outgoing, bytes.subarray(5), send);
      }
    },
  };
}

function imageColors(image) {
  let rock = 0, nether = 0, sky = 0;
  for (let i = 0; i < image.data.length; i += 4) {
    const [r, g, b] = [image.data[i], image.data[i + 1], image.data[i + 2]];
    if (r > 31 && near(r, g, 14) && near(g, b, 18)) ++rock;
    if (r > 29 && r > 1.45 * g && r > 1.37 * b) ++nether;
    if (b > 120 && b > r * 1.3 && b > g * 1.1) ++sky;
  }
  return { rock, nether, sky };
}

export async function runDimensionSmoke(options) {
  const { backendPort, authorized } = options ?? {};
  validate({ backendPort, authorized });
  let app, browser, relay, origin;
  const witness = {};
  const audit = wireAudit(), counts = audit.counts;
  let stage = 'packaged-artifacts', sockets = 0, failure, resolveClosed;
  const closed = new Promise(resolve => { resolveClosed = resolve; });
  const deadline = performance.now() + 24500;
  async function until(check) {
    const stop = Math.min(performance.now() + 4200, deadline);
    while (!failure && performance.now() < stop) {
      if (await check()) return;
      await delay(15);
    }
    throw new Error('bounded proof absent or scope failed');
  }
  try {
    const [script, binary] = await within(Promise.all([artifact(JS, 1024 ** 2), artifact(WASM, 16 * 1024 ** 2)]));
    assert.equal(binary.readUInt32BE(0), 0x0061736d);
    const hash = bytes => createHash('sha256').update(bytes).digest('hex');
    witness.javascriptSha256 = hash(script);
    witness.wasmSha256 = hash(binary);
    stage = 'exact-loopback-listeners';
    app = createServer({ headersTimeout: 4000, requestTimeout: 4000, maxHeaderSize: 4096 }, (req, reply) => {
      if (req.socket.remoteAddress !== HOST || req.headers.host !== new URL(origin).host || req.method !== 'GET') {
        reply.writeHead(403, { Connection: 'close' }).end(); return;
      }
      if (req.url === PAGE) {
        reply.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8',
          'Content-Security-Policy': `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src 'self' ${relay.url}; base-uri 'none'; form-action 'none'` }).end(SAMPLE);
      } else if (req.url === JS || req.url === WASM) {
        reply.writeHead(200, { 'Content-Type': req.url === JS ? 'text/javascript' : 'application/wasm' })
          .end(req.url === JS ? script : binary);
      } else reply.writeHead(404).end();
    });
    // Same deny-only browser proxy as the read-only operator; no forwarding.
    app.on('connect', (_request, socket) => socket.destroy());
    app.on('upgrade', (_request, socket) => socket.destroy());
    app.maxConnections = 16;
    await within(new Promise((resolve, reject) => { app.once('error', reject); app.listen(0, HOST, resolve); }));
    origin = `http://${HOST}:${app.address().port}`;
    relay = await startLocalWispRelay({ backendPort, originPort: app.address().port, idleMs: 8000, maxSessionMs: 24000 });
    stage = 'chromium-launch';
    const { chromium } = await import('playwright');
    const { PNG } = await import('pngjs');
    browser = await chromium.launch({ timeout: 6000, args: [
      `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
      '--disable-background-networking', '--disable-component-update', '--disable-quic', '--disable-sync',
      '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
    ] });
    const context = await browser.newContext({ viewport: { width: 720, height: 520 }, serviceWorkers: 'block' });
    const allowed = new Set([origin + PAGE, origin + JS, origin + WASM, origin + '/favicon.ico']);
    await context.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      failure ??= 'unexpected resource';
      return route.abort();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(3000);
    page.setDefaultNavigationTimeout(4000);
    page.on('pageerror', () => { failure ??= 'browser script'; });
    page.on('websocket', socket => {
      if (++sockets !== 1 || socket.url() !== relay.url) { failure ??= 'unexpected socket'; return; }
      socket.on('framesent', ({ payload }) => { try { audit.sent(payload); } catch { failure ??= 'client wire'; } });
      socket.on('framereceived', ({ payload }) => { try { audit.received(payload); } catch { failure ??= 'server wire'; } });
      socket.on('close', resolveClosed);
    });
    await page.goto(origin + PAGE);
    stage = 'read-only-observation-start';
    await within(page.evaluate(async endpoint => {
      const bindings = await import('/pkg/radio_rust_web.js');
      await bindings.default();
      const handle = bindings.probe_wisp_local_observe(endpoint, 'RadioFixture', 1000);
      globalThis.dimensionHandle = handle;
      globalThis.dimensionDone = handle.done.then(ok => ({ ok }), error => ({ error: String(error) }));
      globalThis.dimensionW = [];
      for (const event of ['keydown', 'keyup']) document.querySelector('#game').addEventListener(event, e => {
        if (e.code === 'KeyW' && dimensionW.length < 20) dimensionW.push([event, e.isTrusted, e.repeat]);
      }, true);
    }, relay.url));
    const canvas = page.locator('#game');
    const snapshot = async () => PNG.sync.read(await canvas.screenshot({ timeout: 2500 }));
    const camera = () => canvas.getAttribute('data-camera').then(cameraPose);
    const tick = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const frame = async () => Number(await canvas.getAttribute('data-frame'));
    const baseline = [8.5, 2.62, 12.5];
    const anchored = pose => pose?.every((v, i) => near(v, baseline[i]));
    let lastFrame = 0;
    const frames = [];
    async function verifyEpoch(index) {
      await until(async () => audit.epochs[index]?.ready === 1 && audit.epochs[index].batches > 0 &&
        audit.epochs[index].echo > 0 && audit.epochs.length === index + 1 &&
        await canvas.getAttribute('data-fixture-render-active') === 'true' &&
        await page.locator('#status').getAttribute('data-renderer') === 'webgl2' &&
        anchored(await camera()) && await frame() > lastFrame);
      let sample;
      await until(async () => {
        sample = imageColors(await snapshot());
        return index === 1 ? sample.nether > 8000 && sample.sky > 1500
          : sample.rock > 8000 && sample.sky > 1500 && sample.nether < 1500;
      });
      lastFrame = await frame();
      frames.push(sample);
      assert.equal(audit.epochs[index].motion.length, 0);
      assert.equal(audit.epochs[index].ready, 1);
    }
    stage = 'overworld-ready-and-pixels';
    await verifyEpoch(0);
    await canvas.focus();
    for (let index = 1; index <= 2; ++index) {
      stage = index === 1 ? 'held-transfer-to-nether' : 'held-return-to-overworld';
      const previous = audit.epochs.at(-1);
      await page.keyboard.down('w');
      try {
        await verifyEpoch(index);
        assert.ok(previous.motion.some(({ z, ground }) => ground && z <= 11.8));
        // Reissue native down while still physically down. Chromium must
        // deliver a true trusted repeat, and the new world must not move.
        await page.keyboard.down('w');
        await tick();
        await delay(230);
        await tick();
        assert.ok(anchored(await camera()));
        assert.deepEqual(audit.epochs[index].motion, []);
        assert.deepEqual((await page.evaluate(() => dimensionW)).at(-1), ['keydown', true, true]);
        assert.equal(audit.epochs[index].ready, 1);
      } finally { await page.keyboard.up('w'); }
    }
    stage = 'fresh-returned-movement';
    await page.keyboard.down('w');
    try {
      await until(() => audit.epochs[2].motion.some(({ z, ground }) => ground && z <= 11.8));
    } finally { await page.keyboard.up('w'); }
    await tick();
    assert.deepEqual(await page.evaluate(() => dimensionW), [
      ['keydown', true, false], ['keydown', true, true], ['keyup', true, false],
      ['keydown', true, false], ['keydown', true, true], ['keyup', true, false],
      ['keydown', true, false], ['keyup', true, false],
    ]);
    assert.deepEqual(audit.epochs.map(e => e.ready), [1, 1, 1]);
    assert.ok(audit.epochs.every(e => e.corrections >= 1 && e.corrections <= 2 && e.echo === e.corrections));
    assert.ok(frames[1].nether > frames[0].nether + 6500 && frames[1].nether > frames[2].nether + 6500);
    stage = 'read-only-voluntary-teardown';
    await until(() => !counts.writePending);
    const finished = await within(page.evaluate(async () => {
      dimensionHandle.stop();
      const result = await dimensionDone;
      return { result, render: document.querySelector('#game').dataset.fixtureRenderActive };
    }));
    assert.deepEqual(finished, { result: { ok: 'Synthetic read-only Wisp observation completed' }, render: 'false' });
    await within(closed);
    const drain = await within(relay.waitForIdle());
    assert.ok(drain.orderlyTcp && counts.voluntaryClose === 1);
    assert.ok(!failure && sockets === 1 && counts.connections === 1 && counts.greeting === 1);
    return { ...witness, ok: true, stage, sameSocket: true, voluntaryTcpFin: true,
      epochs: audit.epochs.map((e, i) => ({ dimension: worlds[i], reason13: e.reason,
        matchingFeetColumnPackets: e.feet, exactReady: e.ready, exactCorrections: e.corrections, movement: e.motion.length, pixels: frames[i] })),
      staleHeldPhysicalRepeatsRejected: 2 };
  } catch {
    return { ...witness, ok: false, stage, boundary: failure ?? 'proof not met',
      progress: audit.epochs.map(e => ({ reason13: e.reason, feet: e.feet, ready: e.ready,
        corrections: e.corrections, echoed: e.echo, movement: e.motion.length, batches: e.batches })) };
  } finally {
    try { await browser?.close(); } finally {
      try { await relay?.close(); } finally {
        if (app?.listening) { app.closeAllConnections(); await new Promise(resolve => app.close(resolve)); }
      }
    }
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const options = parseDimensionArgs(process.argv.slice(2));
    if (options.help) console.log(usage);
    else {
      const result = await runDimensionSmoke(options);
      console.log(JSON.stringify(result, null, 2));
      if (!result.ok) process.exitCode = 1;
    }
  } catch (error) {
    console.error(`${error.message}\n${usage}`);
    process.exitCode = 2;
  }
}
