// Explicit already-running disposable Direct v5 operator smoke. No server,
// proxy, dependencies, permissions, account, or network setup is provisioned.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const HOST = '127.0.0.1', HTML = '/local-direct-operator.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const SAMPLE = '<!doctype html><meta charset="utf-8"><title>Radio disposable Direct witness</title><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';
const IDENTITY = 'RadioFixture';
const name = Buffer.from(IDENTITY, 'ascii');
const HELLO = Buffer.concat([Buffer.from('0102000100050001030805526164696f047465737400', 'hex'),
  Buffer.from([name.length]), name]);
const LOGIN = Buffer.concat([Buffer.from([4, name.length]), name, Buffer.alloc(6)]);
const MAX_FRAMES = 384, MAX_TOTAL = 8 * 1024 * 1024;
const COMPLETE = 'Synthetic direct EaglerX terrain loaded';

export const USAGE = 'Usage: node tests/local-direct-operator-smoke.mjs --proxy-port PORT --authorize-disposable-direct-backend';
const SCOPE = 'Run only in a caller-provided no-egress, loopback-only environment with an already-running isolated disposable Direct proxy and its local backend. No accounts or external services.';
function validate({ proxyPort, authorized }) {
  if (authorized !== true) throw new Error('Explicit authorization is required for the already-running disposable Direct backend.');
  if (!Number.isSafeInteger(proxyPort) || proxyPort < 1 || proxyPort > 65535)
    throw new Error('Supply one canonical numeric loopback proxy port.');
}
export function parseDirectOperatorArgs(args) {
  if (args.length === 1 && args[0] === '--help') return { help: true };
  const out = {};
  for (let i = 0; i < args.length; ++i) {
    if (args[i] === '--proxy-port' && out.proxyPort === undefined && /^[1-9][0-9]{0,4}$/.test(args[i + 1] ?? '')) {
      out.proxyPort = Number(args[++i]);
    } else if (args[i] === '--authorize-disposable-direct-backend' && out.authorized === undefined) {
      out.authorized = true;
    } else throw new Error('Unknown or repeated Direct operator option.');
  }
  validate(out);
  return out;
}
function within(value, ms) {
  const abort = new AbortController();
  return Promise.race([value, delay(ms, null, { signal: abort.signal }).then(() => {
    throw new Error('bounded operation timed out');
  })]).finally(() => abort.abort());
}
async function artifact(path, maximum) {
  const file = await open(new URL('../site' + path, import.meta.url));
  try {
    const stat = await file.stat();
    assert.ok(stat.isFile() && stat.size > 0 && stat.size <= maximum);
    return await file.readFile();
  } finally { await file.close(); }
}
function varint(bytes, start = 0) {
  let value = 0;
  for (let i = 0; i < 5 && i + start < bytes.length; ++i) {
    const b = bytes[i + start];
    assert.ok(i < 4 || b <= 15);
    value |= (b & 127) << (i * 7);
    if (!(b & 128)) return [value, i + start + 1];
  }
  throw new Error('truncated or excessive VarInt');
}

// Observe actual Chromium WebSocket frames. Incoming metadata is handled by
// the product decoder; this independent auditor claims only shown milestones.
// No raw frames, names, message bodies, host, or port leave this report.
function wireAudit() {
  let count = 0, bytes = 0;
  let phase = 'hello', selected = false, allowed = false, serverFinish = false;
  let configFinish = false, clientInfo = false, login = false;
  let configToken, configPing, playToken, playPing;
  const pending = [];
  const teleports = new Set();
  const proof = { clientHello: false, protocolSelected: false, loginRequested: false, loginAllowed: false,
    loginFinished: false, configurationFinished: false, playLogin: false, exactTeleportEchoes: 0, columns: 0 };
  const bounded = frame => {
    assert.ok(Buffer.isBuffer(frame) && frame.length > 0 && frame.length <= MAX_TOTAL &&
      ++count <= MAX_FRAMES && (bytes += frame.length) <= MAX_TOTAL);
  };
  const echo = (actual, expected) => { assert.ok(expected); assert.deepEqual(actual, expected); };
  return {
    proof,
    get unansweredCorrections() { return pending.length; },
    get ready() {
      // Capture may close as soon as the first full pose and column have
      // paired. Only actual outgoing acknowledgments/echoes are mandatory.
      return proof.loginFinished && proof.configurationFinished && proof.playLogin &&
        proof.exactTeleportEchoes > 0 && proof.columns > 0;
    },
    received(frame) {
      bounded(frame);
      if (phase === 'version') {
        assert.equal(frame[0], 2);
        assert.equal(frame.readUInt16BE(1), 5);
        assert.equal(frame.readUInt16BE(3), 776);
        assert.equal(selected, false);
        selected = proof.protocolSelected = true;
      } else if (phase === 'allow') {
        assert.equal(frame[0], 5);
        assert.equal(frame.length, 2 + name.length + 16 + 2);
        assert.equal(frame[1], name.length);
        assert.deepEqual(frame.subarray(2, 2 + name.length), name);
        assert.deepEqual(frame.subarray(-2), Buffer.from([0, 0]));
        assert.equal(allowed, false);
        allowed = proof.loginAllowed = true;
      } else if (phase === 'server-finish') {
        assert.deepEqual(frame, Buffer.from([9]));
        serverFinish = proof.loginFinished = true;
        phase = 'config';
      } else if (phase === 'config') {
        if (frame.equals(Buffer.from([3]))) configFinish = true;
        else if (frame[0] === 4 && frame.length === 9) configToken = Buffer.from(frame);
        else if (frame[0] === 5 && frame.length === 5) configPing = Buffer.from(frame);
      } else if (phase === 'play') {
        if (frame[0] === 0x31) {
          assert.equal(login, false);
          login = proof.playLogin = true;
        } else if (frame[0] === 0x48) {
          assert.ok(login && pending.length < 4 && teleports.size < 8);
          const [id, at] = varint(frame, 1);
          assert.ok(id >= 0 && !teleports.has(id) && frame.length === at + 60);
          // The pinned local disposable backend supplies absolute XYZ.
          assert.equal(frame.readUInt32BE(at + 56) & 7, 0);
          const position = frame.subarray(at, at + 24);
          assert.ok([0, 8, 16].every(offset => Number.isFinite(position.readDoubleBE(offset))));
          teleports.add(id);
          pending.push({ id, position: Buffer.from(position), ack: false });
        } else if (frame[0] === 0x2d) {
          assert.ok(login && frame.length > 11);
          ++proof.columns;
        } else if (frame[0] === 0x2c && frame.length === 9) playToken = Buffer.from(frame.subarray(1));
        else if (frame[0] === 0x3d && frame.length === 5) playPing = Buffer.from(frame.subarray(1));
      }
    },
    sent(frame) {
      bounded(frame);
      if (phase === 'hello') {
        assert.deepEqual(frame, HELLO);
        proof.clientHello = true;
        phase = 'version';
      } else if (phase === 'version') {
        assert.ok(selected);
        assert.deepEqual(frame, LOGIN); // No requested server, password, cookie or capabilities.
        proof.loginRequested = true;
        phase = 'allow';
      } else if (phase === 'allow') {
        assert.ok(allowed);
        assert.deepEqual(frame, Buffer.from([8]));
        phase = 'server-finish';
      } else if (phase === 'config') {
        assert.ok(serverFinish);
        switch (frame[0]) {
          case 0: assert.ok(!clientInfo && frame.length > 8 && frame.length <= 64); clientInfo = true; break;
          case 7: assert.deepEqual(frame, Buffer.from([7, 0])); break; // No known packs claimed.
          case 4: echo(frame, configToken); configToken = undefined; break;
          case 5: echo(frame, configPing); configPing = undefined; break;
          case 3:
            assert.ok(clientInfo && configFinish);
            assert.deepEqual(frame, Buffer.from([3]));
            proof.configurationFinished = true;
            phase = 'play';
            break;
          default: throw new Error('unsolicited configuration write');
        }
      } else if (phase === 'play') {
        assert.ok(login);
        const correction = pending[0];
        switch (frame[0]) {
          case 0: {
            const [id, next] = varint(frame, 1);
            assert.ok(correction && !correction.ack && id === correction.id && next === frame.length);
            correction.ack = true;
            break;
          }
          case 0x1f:
            assert.ok(correction?.ack && frame.length === 34 && frame[33] === 0);
            assert.deepEqual(frame.subarray(1, 25), correction.position);
            assert.ok([25, 29].every(at => Number.isFinite(frame.readFloatBE(at))));
            ++proof.exactTeleportEchoes;
            pending.shift();
            break;
          case 0x0b: assert.ok(frame.length === 5 && frame.readFloatBE(1) === 4); break;
          case 0x1c: echo(frame.subarray(1), playToken); playToken = undefined; break;
          case 0x2d: echo(frame.subarray(1), playPing); playPing = undefined; break;
          default: throw new Error('unexpected gameplay write');
        }
      } else throw new Error('unexpected handshake write');
    },
  };
}
function failureType(error) {
  const name = typeof error === 'string' ? error : '';
  if (/unsupportedauthentication|authentication required/i.test(name)) return 'authentication-required';
  if (/unsupportedversion|protocol version/i.test(name)) return 'version-not-accepted';
  if (/UnsupportedPacket/i.test(name)) return 'unimplemented-startup-packet';
  if (/rejected/i.test(name)) return 'proxy-rejected-probe';
  if (/timed out/i.test(name)) return 'native-timeout';
  return 'native-capture-incomplete';
}
function pixels(image) {
  const colors = new Map();
  let dominant = 0;
  for (let i = 0; i < image.data.length; i += 4) {
    const rgb = image.data.readUInt32BE(i) >>> 8;
    const frequency = (colors.get(rgb) ?? 0) + 1;
    colors.set(rgb, frequency);
    dominant = Math.max(dominant, frequency);
  }
  return { distinctColors: colors.size, nonDominantPixels: image.width * image.height - dominant };
}

export async function runDirectOperatorSmoke(options) {
  const { proxyPort, authorized } = options ?? {};
  validate({ proxyPort, authorized });
  const endpoint = `ws://${HOST}:${proxyPort}/`;
  const audit = wireAudit(), result = { route: 'loopback Direct EaglerX v5 / Java protocol 776 terrain capture' };
  let app, browser, origin, socketCount = 0, blocked, closeSocket;
  const closed = new Promise(resolve => { closeSocket = resolve; });
  let stage = 'packaged-assets', classification;
  try {
    const [script, binary] = await within(Promise.all([artifact(JS, 1024 ** 2), artifact(WASM, 16 * 1024 ** 2)]), 4000);
    assert.equal(binary.readUInt32BE(0), 0x0061736d);
    const hash = bytes => createHash('sha256').update(bytes).digest('hex');
    result.artifacts = { javascriptSha256: hash(script), wasmSha256: hash(binary) };
    stage = 'loopback-page';
    app = createServer({ headersTimeout: 4000, requestTimeout: 4000, maxHeaderSize: 4096 }, (req, res) => {
      if (!origin || req.socket.remoteAddress !== HOST || req.headers.host !== new URL(origin).host || req.method !== 'GET') {
        res.writeHead(403, { Connection: 'close' }).end(); return;
      }
      if (req.url === HTML) {
        res.writeHead(200, {
          'Content-Type': 'text/html; charset=utf-8',
          'Content-Security-Policy': `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src 'self' ${endpoint}; base-uri 'none'; form-action 'none'`,
        }).end(SAMPLE);
      } else if (req.url === JS || req.url === WASM) {
        res.writeHead(200, { 'Content-Type': req.url === JS ? 'text/javascript' : 'application/wasm' })
          .end(req.url === JS ? script : binary);
      } else res.writeHead(404).end();
    });
    // Rejecting proxy only. Do not forward HTTP or CONNECT requests.
    app.on('connect', (_req, socket) => socket.destroy());
    app.on('upgrade', (_req, socket) => socket.destroy());
    app.maxConnections = 16;
    await within(new Promise((resolve, reject) => { app.once('error', reject); app.listen(0, HOST, resolve); }), 4000);
    if (app.address().port === proxyPort) throw new Error('page and proxy ports must differ');
    origin = `http://${HOST}:${app.address().port}`;
    stage = 'native-chromium-start';
    const { chromium } = await import('playwright');
    const { PNG } = await import('pngjs');
    browser = await chromium.launch({ timeout: 6000, args: [
      `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
      '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
      '--disable-background-networking', '--disable-component-update', '--disable-quic', '--disable-sync',
      '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
    ] });
    result.browser = `Chromium ${browser.version()}`;
    const context = await browser.newContext({ viewport: { width: 680, height: 480 }, serviceWorkers: 'block' });
    const allowed = new Set([origin + HTML, origin + JS, origin + WASM, origin + '/favicon.ico']);
    await context.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      blocked ??= 'unexpected-http-request';
      return route.abort();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(3000);
    page.on('pageerror', () => { blocked ??= 'unexpected-page-error'; });
    page.on('websocket', socket => {
      if (++socketCount !== 1 || socket.url() !== endpoint) {
        blocked ??= 'unexpected-websocket';
        return;
      }
      socket.on('framesent', ({ payload }) => {
        try { audit.sent(payload); } catch { blocked ??= 'unexpected-client-wire'; }
      });
      socket.on('framereceived', ({ payload }) => {
        try { audit.received(payload); } catch { blocked ??= 'unexpected-server-wire'; }
      });
      socket.once('close', closeSocket);
    });
    await page.goto(origin + HTML, { timeout: 4000 });
    stage = 'direct-first-column-capture';
    const native = await within(page.evaluate(async ({ endpoint, fixture }) => {
      try {
        const bindings = await import('/pkg/radio_rust_web.js');
        await bindings.default();
        return { value: await bindings.probe_eagler_local_terrain(endpoint, fixture) };
      } catch (error) { return { error: String(error).slice(0, 200) }; }
    }, { endpoint, fixture: IDENTITY }), 8000);
    if (native.value !== COMPLETE) {
      classification = failureType(native.error);
      throw new Error('capture did not finish');
    }
    stage = 'native-wire-and-close-verified';
    await within(closed, 4000);
    assert.ok(!blocked && audit.ready && socketCount === 1);
    stage = 'first-column-actual-pixels';
    const canvas = page.locator('#game');
    let proof, vertices;
    const deadline = performance.now() + 4000;
    while (!blocked && performance.now() < deadline) {
      vertices = Number(await canvas.getAttribute('data-vertices'));
      if (vertices > 0 && await canvas.getAttribute('data-terrain-source') === 'synthetic-network' &&
          Number(await canvas.getAttribute('data-frame')) > 0 &&
          await page.locator('#status').getAttribute('data-renderer') === 'webgl2') {
        proof = pixels(PNG.sync.read(await canvas.screenshot({ timeout: 2000 })));
        if (proof.distinctColors >= 4 && proof.nonDominantPixels > 300) break;
      }
      await delay(15);
    }
    assert.ok(proof?.distinctColors >= 4 && proof.nonDominantPixels > 300 && !blocked);
    return { ...result, ok: true, stage, milestones: audit.proof, renderer: 'webgl2',
      websocketClosed: true, unansweredCorrectionsAtCapture: audit.unansweredCorrections, vertices, ...proof, scope: 'first column only; no live movement or gameplay actions' };
  } catch {
    return { ...result, ok: false, stage, boundary: blocked ?? classification ?? 'proof-not-met', milestones: audit.proof };
  } finally {
    try { await browser?.close(); } finally {
      if (app?.listening) { app.closeAllConnections(); await new Promise(resolve => app.close(resolve)); }
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const options = parseDirectOperatorArgs(process.argv.slice(2));
    if (options.help) console.log(`${USAGE}\n${SCOPE}`);
    else {
      const report = await runDirectOperatorSmoke(options);
      console.log(JSON.stringify(report, null, 2));
      if (!report.ok) process.exitCode = 1;
    }
  } catch (error) {
    console.error(`${error.message}\n${USAGE}\n${SCOPE}`);
    process.exitCode = 2;
  }
}
