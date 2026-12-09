// Separate explicit operator mutation witness. Starts no Minecraft server and
// neither authenticates, licenses, downloads nor discovers any target.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { inflateSync } from 'node:zlib';
import { startLocalWispRelay } from './local-wisp-relay.mjs';

const HOST = '127.0.0.1', PAGE = '/local-wisp-creative.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const SAMPLE = '<!doctype html><meta charset="utf-8"><title>Radio disposable Creative witness</title><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';
const START = Buffer.from('290000000200000080010301', 'hex'); // Sole target (8,1,8), South, seq 1.
const SWING = Buffer.from([0x3f, 0]);
const ACK = Buffer.from([4, 1]);
const AIR = Buffer.from('08000002000000800100', 'hex');
const CONNECT = Buffer.concat([Buffer.from([1, 1, 0, 0, 0, 1, 0xdd, 0x63]), Buffer.from('radio-fixture.invalid')]);
const CLOSE = Buffer.from([4, 1, 0, 0, 0, 2]);
const CAP = 256 * 1024, TOTAL = 4 * 1024 * 1024;
export const usage = 'Usage: node tests/local-wisp-creative-break-smoke.mjs --backend-port PORT --authorize-one-creative-stone-break';
function validate({ backendPort, authorized }) {
  if (authorized !== true)
    throw new Error('Explicit authorization is required for one stone break on an already-running disposable loopback backend.');
  if (!Number.isSafeInteger(backendPort) || backendPort < 1024 || backendPort > 65535)
    throw new Error('Supply the canonical unprivileged numeric port of that exact disposable backend.');
}
export function parseCreativeBreakArgs(args) {
  if (args.length === 1 && args[0] === '--help') return { help: true };
  const result = {};
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--backend-port' && result.backendPort === undefined && /^[1-9][0-9]{3,4}$/.test(args[i + 1] ?? ''))
      result.backendPort = Number(args[++i]);
    else if (args[i] === '--authorize-one-creative-stone-break' && result.authorized === undefined)
      result.authorized = true;
    else throw new Error('Unrecognized or repeated Creative break option.');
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

// Observe native Wisp without changing forwarding. The intentionally scoped
// Wasm route and separately prepared backend enforce the mutation boundary.
function auditWire() {
  let incoming = Buffer.alloc(0), outgoing = Buffer.alloc(0);
  let bytesIn = 0, bytesOut = 0, clientFrames = 0;
  let threshold = null, phase = 'login', armed = false, ready = false;
  const moves = [];
  const counts = { connections: 0, greeting: 0, credit: 0, dig: 0, swing: 0, ack: 0, air: 0,
    teleports: 0, playerLoaded: 0, voluntaryClose: 0 };
  function receive(frame) {
    const body = expand(frame, threshold);
    const [id, at] = vint(body) ?? [];
    assert.ok(at);
    if (phase === 'login') {
      if (id === 3) {
        const [n, width] = vint(body.subarray(at)) ?? [];
        assert.ok(width && at + width === body.length && n >= -1 && n <= CAP);
        threshold = n < 0 ? null : n;
      } else if (id === 2) phase = 'configuration';
    } else if (phase === 'configuration') {
      if (body.equals(Buffer.from([3]))) phase = 'awaiting-play';
    } else if (phase === 'awaiting-play') {
      if (id === 0x31) phase = 'play';
    } else if (id === 4) {
      assert.ok(armed && counts.dig === 1 && counts.ack === 0);
      assert.deepEqual(body, ACK);
      ++counts.ack;
    } else if (id === 8 || id === 0x54) {
      assert.ok(armed && counts.dig === 1 && counts.air === 0);
      assert.deepEqual(body, AIR);
      ++counts.air;
    } else if (body.equals(Buffer.from([0x26, 13, 0, 0, 0, 0]))) ready = true;
  }
  function send(frame) {
    if (clientFrames++ < 2 || phase !== 'play') return;
    const body = expand(frame, threshold);
    const [id, at] = vint(body) ?? [];
    assert.ok(at);
    switch (id) {
      case 0x29:
        assert.ok(armed && counts.dig === 0);
        assert.deepEqual(body, START);
        ++counts.dig;
        return;
      case 0x3f:
        assert.ok(armed && counts.dig === 1 && counts.swing === 0);
        assert.deepEqual(body, SWING);
        ++counts.swing;
        return;
      case 0x1f: {
        assert.equal(body.length, 34);
        const [x, y, z] = [1, 9, 17].map(offset => body.readDoubleBE(offset));
        const flags = body[33];
        assert.ok(near(x, 8.5) && near(y, 1) && z >= 6.7 && z <= 13.1 && !(flags & ~3) && moves.length < 180);
        moves.push({ z, ground: Boolean(flags & 1), collided: Boolean(flags & 2) });
        return;
      }
      case 0:
        assert.equal(vint(body.subarray(at))?.[1], body.length - at);
        ++counts.teleports;
        return;
      case 0x2c:
        assert.ok(ready && counts.playerLoaded++ === 0 && body.length === 1);
        return;
      case 0x0b:
      case 0x2d:
        assert.equal(body.length, 5);
        return;
      case 0x1c:
        assert.equal(body.length, 9);
        return;
      default: throw new Error('unexpected Play write');
    }
  }
  return {
    counts, moves,
    arm() { assert.ok(phase === 'play' && !armed && counts.dig === 0); armed = true; },
    received(bytes) {
      assert.ok(Buffer.isBuffer(bytes) && bytes.length >= 5);
      const stream = bytes.readUInt32LE(1);
      if (bytes[0] === 3) {
        assert.equal(bytes.length, 9);
        if (stream === 0) assert.ok(counts.greeting++ === 0 && bytes.readUInt32LE(5) === 0);
        else assert.ok(stream === 1 && bytes.readUInt32LE(5) > 0 && ++counts.credit <= 512);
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
        outgoing = feed(outgoing, bytes.subarray(5), send);
      }
    },
  };
}
function paint(before, after = before) {
  assert.deepEqual([before.width, before.height], [after.width, after.height]);
  let center = 0, changed = 0;
  const colors = new Set();
  for (let i = 0; i < before.data.length; i += 4) {
    colors.add(after.data.readUInt32BE(i));
    if (![0, 1, 2].some(c => Math.abs(before.data[i + c] - after.data[i + c]) > 15)) continue;
    ++changed;
    const x = (i / 4) % before.width, y = Math.floor(i / 4 / before.width);
    if (Math.abs(x - before.width / 2) < 21 && Math.abs(y - before.height / 2) < 21) ++center;
  }
  return { colors: colors.size, changed, center, stable: before.width * before.height - changed };
}

export async function runCreativeBreakSmoke(options) {
  const { backendPort, authorized } = options ?? {};
  validate({ backendPort, authorized });
  let app, browser, relay, origin;
  const witness = {};
  const audit = auditWire(), counts = audit.counts;
  let stage = 'packaged-artifacts', sockets = 0, failure;
  let resolveClosed;
  const closed = new Promise(resolve => { resolveClosed = resolve; });
  const deadline = performance.now() + 14500;
  async function until(check) {
    const stop = Math.min(performance.now() + 3800, deadline);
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
    relay = await startLocalWispRelay({ backendPort, originPort: app.address().port, idleMs: 8000, maxSessionMs: 14000 });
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
    stage = 'render-initial-world';
    await within(page.evaluate(async endpoint => {
      const bindings = await import('/pkg/radio_rust_web.js');
      await bindings.default();
      globalThis.creativeDone = bindings.probe_wisp_local_creative_break(endpoint, 'RadioFixture')
        .then(ok => ({ ok }), error => ({ error: String(error) }));
      globalThis.nativePointer = [];
      globalThis.nativeSelector = [];
      for (const event of ['pointerdown', 'pointerup']) document.querySelector('#game').addEventListener(event, e => {
        if (nativePointer.length < 12) nativePointer.push([event, e.isTrusted, e.pointerType, e.button]);
      }, true);
      document.querySelector('#game').addEventListener('keydown', event => {
        if (event.code === 'Digit1') nativeSelector.push([event.isTrusted, event.code]);
      }, true);
    }, relay.url));
    const canvas = page.locator('#game');
    const snapshot = async () => PNG.sync.read(await canvas.screenshot({ timeout: 2500 }));
    const camera = () => canvas.getAttribute('data-camera').then(cameraPose);
    const revision = () => canvas.getAttribute('data-terrain-revision');
    const tick = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await until(async () => counts.credit > 0 && counts.teleports > 0 && audit.moves.length >= 1 &&
      await canvas.getAttribute('data-fixture-render-active') === 'true' &&
      await page.locator('#status').getAttribute('data-renderer') === 'webgl2' &&
      paint(await snapshot()).colors >= 4);
    const teleports = counts.teleports;
    async function hold(key, predicate) {
      const at = audit.moves.length;
      await canvas.focus();
      await page.keyboard.down(key);
      try { await until(async () => predicate(audit.moves.slice(at), await camera())); }
      finally { await page.keyboard.up(key); }
    }
    stage = 'trusted-before-collision-rejected';
    await canvas.focus();
    await tick();
    const startRevision = await revision();
    const initial = await snapshot();
    // The prepared spawn can already aim at the plug, but no genuine
    // qualifying wall collision has primed the one-shot action yet.
    await canvas.click({ button: 'left' });
    await tick();
    assert.ok(!failure && counts.dig + counts.swing + counts.ack + counts.air === 0);
    assert.equal(await revision(), startRevision);
    assert.equal(paint(initial, await snapshot()).changed, 0);
    stage = 'pre-action-wall-collision';
    await hold('w', (moves, pose) => pose?.[2] < 9.51 && moves.some(move =>
      move.collided && move.ground && move.z >= 9.299 && move.z <= 9.51));
    assert.equal(await canvas.getAttribute('data-collision'), 'blocked');
    assert.equal(counts.dig + counts.air + counts.ack, 0);
    stage = 'fresh-trusted-aim';
    // Stop continuous backing early. A narrow RAF pose interval and
    // throttled wire interval need not overlap in the same poll.
    const backingStart = audit.moves.length;
    await hold('s', (_moves, pose) => pose?.[2] >= 10.90);
    await tick();
    const motionSeen = () => audit.moves.slice(backingStart).some(move =>
      move.z >= 11.30 && move.z <= 11.83 && !move.collided && move.ground);
    for (let pulse = 0; pulse < 8; ++pulse) {
      const settled = await camera();
      assert.ok(settled && settled[2] < 12 && !failure, 'backing must stop safely inside the aim corridor');
      if (settled[2] >= 11.30 && motionSeen()) break;
      assert.ok(settled[2] <= 11.65, 'do not back farther without a qualifying wire witness');
      await delay(105); // Let the existing motion-send throttle expire.
      await page.keyboard.down('s');
      try {
        await within(page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve))), 700);
      } finally {
        await page.keyboard.up('s');
      }
      await tick();
    }
    await until(() => motionSeen());
    const aim = await camera();
    assert.ok(aim?.[2] >= 11.30 && aim[2] <= 12 && near(aim[0], 8.5));
    const before = await snapshot(), beforeRevision = await revision();
    stage = 'non-primary-and-selector-rejected';
    await canvas.click({ button: 'right' });
    await page.keyboard.press('1');
    await tick();
    assert.ok(!failure && counts.dig + counts.swing + counts.ack + counts.air === 0);
    assert.deepEqual(await page.evaluate(() => nativeSelector), [[true, 'Digit1']]);
    assert.equal(await revision(), beforeRevision);
    assert.equal(paint(before, await snapshot()).changed, 0);
    stage = 'untrusted-click-rejected';
    await canvas.dispatchEvent('pointerdown', { pointerId: 1, isPrimary: true, pointerType: 'mouse', button: 0, buttons: 1 });
    await canvas.dispatchEvent('pointerup', { pointerId: 1, isPrimary: true, pointerType: 'mouse', button: 0, buttons: 0 });
    await tick();
    assert.equal(counts.dig + counts.swing + counts.ack + counts.air, 0);
    assert.equal(await revision(), beforeRevision);
    assert.equal(paint(before, await snapshot()).changed, 0);

    stage = 'single-authoritative-stone-break';
    audit.arm();
    await canvas.click({ button: 'left' });
    await until(async () => counts.dig === 1 && counts.swing === 1 &&
      counts.ack === 1 && counts.air === 1 && await revision() !== beforeRevision);
    assert.deepEqual((await page.evaluate(() => nativePointer)).filter(event => event[1]),
      [0, 2, 0].flatMap(button => [['pointerdown', true, 'mouse', button], ['pointerup', true, 'mouse', button]]));
    stage = 'actual-open-pixels';
    let pixels;
    await until(async () => {
      pixels = paint(before, await snapshot());
      return pixels.center > 150 && pixels.changed > 1000 && pixels.stable > 8000 && pixels.colors >= 4;
    });
    assert.deepEqual(await camera(), aim, 'changing camera must not manufacture opening pixels');
    stage = 'same-socket-passage';
    await hold('w', moves => moves.some(move => move.ground && !move.collided && move.z < 7.76));
    assert.equal(counts.teleports, teleports, 'passage must not be a new teleport');
    stage = 'voluntary-teardown';
    assert.deepEqual(await within(page.evaluate(() => creativeDone), Math.max(1, deadline - performance.now())),
      { ok: 'Synthetic Wisp one-shot creative passage completed' });
    await within(closed);
    const drain = await within(relay.waitForIdle());
    assert.ok(drain.orderlyTcp && counts.voluntaryClose === 1);
    assert.ok(!failure && sockets === 1 && counts.connections === 1 && counts.greeting === 1);
    return { ...witness, ok: true, stage, authorizedScope: 'one disposable loopback Creative stone',
      wire: { starts: counts.dig, swings: counts.swing, acknowledgments: counts.ack, authoritativeAirUpdates: counts.air },
      verified: { blockedBefore: true, sameSocketPassage: true, voluntaryTeardown: true, changedPixels: pixels.changed } };
  } catch {
    // Fixed stages only: no private message, raw server bytes, host or path.
    return { ...witness, ok: false, stage, boundary: failure ?? 'proof not met', started: counts.dig > 0,
      guidance: 'Do not blindly retry a sent break. Verify the disposable backend before any separate attempt.' };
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
    const options = parseCreativeBreakArgs(process.argv.slice(2));
    if (options.help) console.log(usage);
    else {
      const report = await runCreativeBreakSmoke(options);
      console.log(JSON.stringify(report, null, 2));
      if (!report.ok) process.exitCode = 1;
    }
  } catch (error) {
    console.error(`${error.message}\n${usage}`);
    process.exitCode = 2;
  }
}
