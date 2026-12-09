// Explicit already-running disposable Direct v5 operator smoke. No server,
// proxy, dependencies, permissions, account, or network setup is provisioned.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const HOST = '127.0.0.1', HTML = '/local-direct-observe.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const SAMPLE = '<!doctype html><meta charset="utf-8"><title>Radio disposable Direct witness</title><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';
const IDENTITY = 'RadioFixture';
const name = Buffer.from(IDENTITY, 'ascii');
const HELLO = Buffer.concat([Buffer.from('0102000100050001030805526164696f047465737400', 'hex'),
  Buffer.from([name.length]), name]);
const LOGIN = Buffer.concat([Buffer.from([4, name.length]), name, Buffer.alloc(6)]);
const MAX_FRAMES = 4096, MAX_TOTAL = 16 * 1024 * 1024;
const COMPLETE = 'Direct loopback observation completed';
const REQUIRED_MS = 300_500;

export const USAGE = 'Usage: node tests/local-direct-observe-smoke.mjs --proxy-port PORT --authorize-disposable-direct-backend';
const SCOPE = 'Run only in a caller-provided no-egress, loopback-only environment with an already-running isolated disposable Direct proxy and its local backend. No accounts or external services.';
function validate({ proxyPort, authorized }) {
  if (authorized !== true) throw new Error('Explicit authorization is required for the already-running disposable Direct backend.');
  if (!Number.isSafeInteger(proxyPort) || proxyPort < 1 || proxyPort > 65535)
    throw new Error('Supply one canonical numeric loopback proxy port.');
}
export function parseDirectObserveArgs(args) {
  if (args.length === 1 && args[0] === '--help') return { help: true };
  const out = {};
  for (let i = 0; i < args.length; ++i) {
    if (args[i] === '--proxy-port' && out.proxyPort === undefined && /^[1-9][0-9]{0,4}$/.test(args[i + 1] ?? '')) {
      out.proxyPort = Number(args[++i]);
    } else if (args[i] === '--authorize-disposable-direct-backend' && out.authorized === undefined) {
      out.authorized = true;
    } else throw new Error('Unknown or repeated Direct observe option.');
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

// Native WebSocket audit for one isolated session. No artifacts contain raw
// payloads, packet values, names, coordinates, ports, or chat.
export function directObserveAudit() {
  let count = 0, bytes = 0;
  let phase = 'hello', selected = false, allowed = false, serverFinish = false;
  let configFinish = false, clientInfo = false, login = false, mayMove = false;
  let configToken, configPing, playPing;
  const pending = [];
  const teleports = new Set();
  const inbound = new Set();
  const replied = new Set();
  const proof = { protocolSelected: false, loginFinished: false, configurationFinished: false,
    playLogin: false, exactTeleportEchoes: 0, columns: 0, ready: 0,
    movementReports: 0, displacementReports: 0, horizontalCollisions: 0, playHeartbeats: 0 };
  const bounded = frame => {
    assert.ok(Buffer.isBuffer(frame) && frame.length > 0 && frame.length <= MAX_TOTAL &&
      ++count <= MAX_FRAMES && (bytes += frame.length) <= MAX_TOTAL);
  };
  const echo = (actual, expected) => { assert.ok(expected); assert.deepEqual(actual, expected); };
  let lastZ = 12.5;
  return {
    proof,
    get ready() {
      return proof.loginFinished && proof.configurationFinished && proof.playLogin &&
        proof.exactTeleportEchoes > 0 && proof.columns > 0 && pending.length === 0;
    },
    allowWalking() { assert.ok(!mayMove && this.ready); mayMove = true; },
    received(frame) {
      bounded(frame);
      if (phase === 'version') {
        assert.equal(frame[0], 2);
        assert.equal(frame.readUInt16BE(1), 5);
        assert.equal(frame.readUInt16BE(3), 776);
        assert.equal(selected, false);
        selected = proof.protocolSelected = true;
      } else if (phase === 'allow') {
        assert.equal(frame.length, 2 + name.length + 16 + 2);
        assert.equal(frame[0], 5);
        assert.equal(frame[1], name.length);
        assert.deepEqual(frame.subarray(2, 2 + name.length), name);
        assert.deepEqual(frame.subarray(-2), Buffer.alloc(2));
        assert.equal(allowed, false);
        allowed = true;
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
          // A fresh session can have two initial same-anchor corrections.
          // No later server pose is accepted as measured local movement.
          assert.ok(login && !mayMove && pending.length < 2 && teleports.size < 2);
          const [id, at] = varint(frame, 1);
          assert.ok(id >= 0 && !teleports.has(id) && frame.length === at + 60);
          assert.equal(frame.readUInt32BE(at + 56) & 7, 0);
          const position = frame.subarray(at, at + 24);
          assert.ok(close(position.readDoubleBE(0), 8.5) && close(position.readDoubleBE(8), 1)
            && close(position.readDoubleBE(16), 12.5));
          teleports.add(id);
          pending.push({ id, position: Buffer.from(position), ack: false });
        } else if (frame[0] === 0x2d) {
          assert.ok(login && frame.length > 11);
          ++proof.columns;
        } else if (frame[0] === 0x2c) {
          assert.equal(frame.length, 9);
          const key = frame.readBigInt64BE(1);
          assert.ok(!inbound.has(key) && inbound.size < 4 && replied.size < 256);
          inbound.add(key);
        } else if (frame[0] === 0x3d && frame.length === 5) playPing = Buffer.from(frame.subarray(1));
      }
    },
    sent(frame) {
      bounded(frame);
      if (phase === 'hello') { assert.deepEqual(frame, HELLO); phase = 'version'; }
      else if (phase === 'version') {
        assert.ok(selected);
        assert.deepEqual(frame, LOGIN);
        phase = 'allow';
      } else if (phase === 'allow') {
        assert.ok(allowed);
        assert.deepEqual(frame, Buffer.from([8]));
        phase = 'server-finish';
      } else if (phase === 'config') {
        assert.ok(serverFinish);
        switch (frame[0]) {
          case 0: assert.ok(!clientInfo && frame.length > 8 && frame.length <= 64); clientInfo = true; break;
          case 7: assert.deepEqual(frame, Buffer.from([7, 0])); break;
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
          case 0x1f: {
            assert.ok(frame.length === 34 && [25, 29].every(at => Number.isFinite(frame.readFloatBE(at))));
            if (correction) {
              assert.ok(correction.ack && frame[33] === 0);
              assert.deepEqual(frame.subarray(1, 25), correction.position);
              ++proof.exactTeleportEchoes;
              pending.shift();
            } else {
              const [x, y, z] = [1, 9, 17].map(i => frame.readDoubleBE(i));
              if (!mayMove) {
                // Focus may publish initial grounded status without a
                // displacement. It is not evidence of the W traversal.
                assert.ok(frame[33] === 1 && close(x, 8.5) && close(y, 1) && close(z, 12.5));
                break;
              }
              assert.ok(frame[33] === 1 || frame[33] === 3);
              assert.ok(close(x, 8.5) && close(y, 1) && z >= 9.29 && z <= lastZ + 0.002 && lastZ - z <= 0.85);
              ++proof.movementReports;
              if (lastZ - z > 0.01) ++proof.displacementReports;
              if (frame[33] & 2) {
                assert.ok(z <= 9.52);
                ++proof.horizontalCollisions;
              }
              lastZ = z;
            }
            break;
          }
          case 0x0b: assert.ok(frame.length === 5 && frame.readFloatBE(1) === 4); break;
          case 0x1c: {
            assert.equal(frame.length, 9);
            const key = frame.readBigInt64BE(1);
            assert.ok(inbound.delete(key));
            replied.add(key);
            proof.playHeartbeats = replied.size;
            break;
          }
          case 0x2d: echo(frame.subarray(1), playPing); playPing = undefined; break;
          case 0x2c:
            assert.ok(proof.exactTeleportEchoes > 0 && proof.columns > 0 && frame.length === 1 && proof.ready === 0);
            ++proof.ready;
            break;
          default: throw new Error('read-only Direct sent a gameplay write');
        }
      } else throw new Error('unexpected handshake write');
    },
  };
}
export function isNormalDirectClose(events) {
  return Array.isArray(events) && events.length === 1 && events[0]?.code === 1000 && events[0]?.clean === true;
}
const close = (actual, expected) => Number.isFinite(actual) && Math.abs(actual - expected) < 0.015;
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
function classify(value) {
  if (/UnsupportedPacket/i.test(value)) return 'unsupported-startup-packet';
  if (/unsupportedauthentication|authentication required/i.test(value)) return 'authentication-required';
  if (/unsupportedversion|protocol version/i.test(value)) return 'version-not-accepted';
  if (/rejected/i.test(value)) return 'proxy-rejected-probe';
  if (/timed out/i.test(value)) return 'native-timeout';
  return 'observation-not-completed';
}
export async function runDirectObserveSmoke(options) {
  const { proxyPort, authorized } = options ?? {};
  validate({ proxyPort, authorized });
  const endpoint = `ws://${HOST}:${proxyPort}/`;
  const result = { route: 'loopback Direct EaglerX v5 / Java protocol 776 read-only observation',
    observations: [] };
  let app, browser, origin, blocked, current;
  let stage = 'packaged-assets';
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
    for (let index = 0; index < 2; ++index) {
      const audit = directObserveAudit(), proof = audit.proof;
      current = { number: index + 1, proof };
      let sockets = 0, wsClosed;
      const observedClose = new Promise(resolve => { wsClosed = resolve; });
      const page = await context.newPage();
      page.setDefaultTimeout(3000);
      await page.addInitScript(endpoint => {
        const native = window.WebSocket;
        globalThis.directObserveClosures = [];
        // Observe browser-native close event data. Keep the actual constructor,
        // transport, and network connection; no WebSocket route or mock.
        window.WebSocket = new Proxy(native, {
          construct(target, args, newTarget) {
            const ws = Reflect.construct(target, args, newTarget);
            if (String(args[0]) === endpoint) ws.addEventListener('close', event => {
              directObserveClosures.push({ code: event.code, clean: event.wasClean });
            }, { once: true });
            return ws;
          },
        });
      }, endpoint);
      page.on('pageerror', () => { blocked ??= 'unexpected-page-error'; });
      page.on('websocket', ws => {
        if (++sockets !== 1 || ws.url() !== endpoint) { blocked ??= 'unexpected-websocket'; return; }
        ws.on('framesent', ({ payload }) => {
          try { audit.sent(payload); } catch { blocked ??= 'unexpected-client-wire'; }
        });
        ws.on('framereceived', ({ payload }) => {
          try { audit.received(payload); } catch { blocked ??= 'unexpected-server-wire'; }
        });
        ws.once('close', wsClosed);
      });
      stage = index === 0 ? 'first-join' : 'fresh-second-join';
      await page.goto(origin + HTML, { timeout: 4000 });
      await within(page.evaluate(async proxyPort => {
        const bindings = await import('/pkg/radio_rust_web.js');
        await bindings.default();
        const handle = bindings.probe_eagler_local_observe(proxyPort);
        globalThis.directObserver = handle;
        globalThis.directResult = undefined;
        handle.done.then(value => { directResult = { value }; }, error => {
          directResult = { error: String(error).slice(0, 180) };
        });
        globalThis.directW = [];
        for (const name of ['keydown', 'keyup']) document.getElementById('game').addEventListener(name, event => {
          if (event.code === 'KeyW' && directW.length < 8) directW.push([name, event.isTrusted, event.repeat]);
        }, true);
      }, proxyPort), 5000);

      const canvas = page.locator('#game');
      async function noPrematureEnd() {
        assert.equal(blocked, undefined);
        const state = await page.evaluate(() => directResult);
        if (state) {
          blocked = state.error ? classify(state.error) : 'native-observer-ended-before-stop';
          throw new Error('premature Direct end');
        }
      }
      async function until(check, ms) {
        const end = performance.now() + ms;
        do {
          await noPrematureEnd();
          if (await check()) return;
          await delay(25);
        } while (performance.now() < end);
        throw new Error('bounded Direct evidence missing');
      }
      let actualPixels, vertices;
      await until(async () => {
        vertices = Number(await canvas.getAttribute('data-vertices'));
        if (!audit.ready || vertices <= 0 || Number(await canvas.getAttribute('data-frame')) <= 0 ||
            await canvas.getAttribute('data-fixture-render-active') !== 'true' ||
            await canvas.getAttribute('data-terrain-source') !== 'synthetic-network' ||
            await page.locator('#status').getAttribute('data-renderer') !== 'webgl2') return false;
        actualPixels = pixels(PNG.sync.read(await canvas.screenshot({ timeout: 2000 })));
        return actualPixels.distinctColors >= 4 && actualPixels.nonDominantPixels > 300;
      }, 7500);
      const began = performance.now(); // Conservative: after witnessing actual WebGL pixels.
      current.began = began;
      stage = index === 0 ? 'first-trusted-wall-contact' : 'fresh-second-trusted-wall-contact';
      await canvas.focus();
      await until(async () => await canvas.getAttribute('data-grounded') === 'true', 1800);
      audit.allowWalking();
      await page.keyboard.down('w');
      try {
        await until(async () => proof.displacementReports >= 2 && proof.horizontalCollisions > 0 &&
          await canvas.getAttribute('data-collision') === 'blocked', 3300);
      } finally { await page.keyboard.up('w'); }
      assert.deepEqual((await page.evaluate(() => directW)).filter(entry => !entry[2]),
        [['keydown', true, false], ['keyup', true, false]]);

      stage = index === 0 ? 'first-five-minute-observation' : 'second-five-minute-observation';
      while (performance.now() - began < REQUIRED_MS) {
        await noPrematureEnd();
        await delay(Math.min(250, Math.max(1, REQUIRED_MS - (performance.now() - began))));
      }
      await noPrematureEnd();
      const elapsed = Math.floor(performance.now() - began);
      assert.ok(elapsed >= REQUIRED_MS && proof.playHeartbeats >= 2);
      stage = index === 0 ? 'first-normal-close' : 'second-normal-close';
      const completion = await within(page.evaluate(async () => {
        directObserver.stop();
        try { return { ok: await directObserver.done }; }
        catch (error) { return { error: String(error).slice(0, 180) }; }
      }), 5000);
      if (completion.ok !== COMPLETE) {
        blocked = classify(completion.error ?? '');
        throw new Error('Direct stop did not succeed');
      }
      await within(observedClose, 4000);
      assert.ok(isNormalDirectClose(await page.evaluate(() => directObserveClosures)));
      assert.equal(await canvas.getAttribute('data-fixture-render-active'), 'false');
      assert.ok(!blocked && sockets === 1);
      result.observations.push({ observedMs: elapsed, renderer: 'webgl2', vertices, ...actualPixels,
        milestones: { ...proof }, normalWebSocketClose: true, freshDocument: true });
      await page.close();
    }
    return { ...result, ok: true, stage: 'two-fresh-five-minute-observations',
      scope: 'read-only; upstream proxy/TCP teardown requires separate operator evidence' };
  } catch {
    return { ...result, ok: false, stage, boundary: blocked ?? 'proof-not-met',
      ...(current ? { incompleteAttempt: { number: current.number, milestones: { ...current.proof },
        elapsedSincePixelsMs: current.began === undefined ? 0 : Math.floor(performance.now() - current.began) } } : {}) };
  } finally {
    try { await browser?.close(); } finally {
      if (app?.listening) { app.closeAllConnections(); await new Promise(resolve => app.close(resolve)); }
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const options = parseDirectObserveArgs(process.argv.slice(2));
    if (options.help) console.log(`${USAGE}\n${SCOPE}`);
    else {
      const report = await runDirectObserveSmoke(options);
      console.log(JSON.stringify(report, null, 2));
      if (!report.ok) process.exitCode = 1;
    }
  } catch (error) {
    console.error(`${error.message}\n${USAGE}\n${SCOPE}`);
    process.exitCode = 2;
  }
}
