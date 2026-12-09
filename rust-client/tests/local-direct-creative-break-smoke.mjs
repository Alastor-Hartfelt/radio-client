// Explicit already-running disposable Direct v5 creative operator smoke. No server,
// proxy, dependencies, permissions, account, or network setup is provisioned.
import assert from 'node:assert/strict';
import { directObserveAudit, isNormalDirectClose } from './local-direct-observe-smoke.mjs';
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const HOST = '127.0.0.1', HTML = '/local-direct-creative.html';
const JS = '/pkg/radio_rust_web.js', WASM = '/pkg/radio_rust_web_bg.wasm';
const SAMPLE = '<!doctype html><meta charset="utf-8"><title>Radio disposable Direct creative witness</title><p id="status"></p><canvas id="game" tabindex="0" style="display:block;width:640px;height:410px"></canvas>';
export const USAGE = 'Usage: node tests/local-direct-creative-break-smoke.mjs --proxy-port PORT --authorize-one-creative-stone-break';
const SCOPE = 'Run only in a caller-provided no-egress, loopback-only environment with an already-running isolated disposable Direct proxy and its local backend. Authorizes exactly one stone break in the prepared fixture. No accounts or external services.';
function validate({ proxyPort, authorized }) {
  if (authorized !== true) throw new Error('Explicit authorization is required for exactly one creative stone break.');
  if (!Number.isSafeInteger(proxyPort) || proxyPort < 1 || proxyPort > 65535)
    throw new Error('Supply one canonical numeric loopback proxy port.');
}
export function parseDirectCreativeArgs(args) {
  if (args.length === 1 && args[0] === '--help') return { help: true };
  const out = {};
  for (let i = 0; i < args.length; ++i) {
    if (args[i] === '--proxy-port' && out.proxyPort === undefined && /^[1-9][0-9]{0,4}$/.test(args[i + 1] ?? '')) {
      out.proxyPort = Number(args[++i]);
    } else if (args[i] === '--authorize-one-creative-stone-break' && out.authorized === undefined) {
      out.authorized = true;
    } else throw new Error('Unknown or repeated Direct creative-break option.');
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
const START = Buffer.from('290000000200000080010301', 'hex');
const SWING = Buffer.from([0x3f, 0]);
const ACK = Buffer.from([4, 1]);
const AIR = Buffer.from('08000002000000800100', 'hex');
const near = (value, expected) => Number.isFinite(value) && Math.abs(value - expected) < 0.015;

// Reuse the exact no-auth startup/liveness audit. The only new player writes
// are one exact creative START and its separate main-hand swing.
export function directCreativeAudit() {
  const startup = directObserveAudit();
  const proof = { starts: 0, swings: 0, acks: 0, air: 0, moved: 0, wall: false, passed: false };
  let stage = 'initial', z = 12.5, count = 0;
  const aimed = () => z >= 11.30 && z <= 11.83;
  return {
    proof, startup: startup.proof,
    get ready() { return startup.ready; },
    beginWall() { assert.ok(stage === 'initial' && startup.ready); stage = 'wall'; },
    beginBacking() { assert.ok(stage === 'wall' && proof.wall); stage = 'backing'; },
    permitClick() { assert.ok(stage === 'backing' && aimed()); stage = 'click'; },
    beginPassage() { assert.ok(stage === 'click' && proof.acks === 1 && proof.air === 1); stage = 'passage'; },
    get aimed() { return aimed(); },
    received(bytes) {
      assert.ok(Buffer.isBuffer(bytes) && bytes.length && ++count <= 4096);
      if (startup.proof.playLogin) {
        if (stage !== 'initial' && bytes[0] === 0x48) throw new Error('unexpected later correction');
        if (bytes[0] === 4) {
          assert.ok(proof.starts === 1 && proof.acks === 0 && bytes.equals(ACK));
          ++proof.acks;
        }
        if (bytes[0] === 8) {
          assert.ok(proof.starts === 1 && proof.air === 0 && bytes.equals(AIR));
          ++proof.air;
        }
      }
      startup.received(bytes);
    },
    sent(bytes) {
      assert.ok(Buffer.isBuffer(bytes) && bytes.length && ++count <= 4096);
      if (startup.ready && bytes[0] === 0x29) {
        assert.ok(stage === 'click' && aimed() && proof.starts === 0 && bytes.equals(START));
        ++proof.starts;
      } else if (startup.ready && bytes[0] === 0x3f) {
        assert.ok(stage === 'click' && proof.starts === 1 && proof.swings === 0 && bytes.equals(SWING));
        ++proof.swings;
      } else if (stage !== 'initial' && bytes[0] === 0x1f) {
        assert.equal(bytes.length, 34);
        assert.ok(near(bytes.readDoubleBE(1), 8.5) && near(bytes.readDoubleBE(9), 1));
        assert.ok(near(Math.abs(bytes.readFloatBE(25)), 180) && near(bytes.readFloatBE(29), 22));
        const next = bytes.readDoubleBE(17), flags = bytes[33];
        assert.ok(Number.isFinite(next) && Math.abs(next - z) <= 0.9 && (flags === 1 || flags === 3));
        if (stage === 'wall') {
          assert.ok(next >= 9.29 && next <= z + 0.002);
          if (flags === 3 && next <= 9.52) proof.wall = true;
        } else if (stage === 'backing') assert.ok(next >= z - 0.002 && next <= 11.91);
        else if (stage === 'click') assert.ok(near(next, z));
        else {
          assert.ok(next >= 7 && next <= z + 0.002);
          if (next < 7.76) proof.passed = true;
        }
        if (Math.abs(next - z) > 0.01) ++proof.moved;
        z = next;
      } else startup.sent(bytes);
    },
  };
}

export async function runDirectCreativeSmoke(options) {
  const { proxyPort, authorized } = options ?? {};
  validate({ proxyPort, authorized });
  const endpoint = `ws://${HOST}:${proxyPort}/`;
  const result = { route: 'loopback Direct EaglerX v5 / Java protocol 776 one-shot creative passage' };
  let app, browser, origin, blocked;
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
    const audit = directCreativeAudit(), proof = audit.proof;
    let sockets = 0;
    const page = await context.newPage();
    page.setDefaultTimeout(3000);
    await page.addInitScript(endpoint => {
      const Native = window.WebSocket;
      globalThis.directClosures = [];
      window.WebSocket = new Proxy(Native, {
        construct(target, args, newTarget) {
          const ws = Reflect.construct(target, args, newTarget);
          if (String(args[0]) === endpoint) ws.addEventListener('close', event => {
            directClosures.push({ code: event.code, clean: event.wasClean });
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
    });
    stage = 'startup';
    await page.goto(origin + HTML, { timeout: 4000 });
    await within(page.evaluate(async proxyPort => {
      const bindings = await import('/pkg/radio_rust_web.js');
      await bindings.default();
      globalThis.directCreativeResult = null;
      bindings.probe_eagler_local_creative_break(proxyPort).then(
        value => { directCreativeResult = value === 'Direct loopback one-shot creative passage completed' ? 'ok' : 'failed'; },
        () => { directCreativeResult = 'failed'; });
    }, proxyPort), 5000);
    const canvas = page.locator('#game');
    const z = async () => Number((await canvas.getAttribute('data-camera'))?.split(';')[0].split(',')[2]);
    const snapshot = async () => PNG.sync.read(await canvas.screenshot({ timeout: 2500 }));
    const tick = () => within(page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve))), 1000);
    async function until(check, ms = 3800) {
      const end = performance.now() + ms;
      do {
        assert.ok(!blocked && await page.evaluate(() => directCreativeResult) !== 'failed');
        if (await check()) return;
        await delay(20);
      } while (performance.now() < end);
      throw new Error('bounded creative evidence missing');
    }
    async function hold(key, check) {
      await page.keyboard.down(key);
      try { await until(check); } finally { await page.keyboard.up(key); }
    }
    await until(async () => audit.ready && Number(await canvas.getAttribute('data-vertices')) > 0 &&
      await page.locator('#status').getAttribute('data-renderer') === 'webgl2');
    await canvas.focus();
    await canvas.click({ button: 'left' }); // Real click before protected scope is primed.
    await tick();
    assert.equal(proof.starts + proof.swings, 0);
    stage = 'initial-wall';
    audit.beginWall();
    await hold('w', async () => await z() < 9.52 && proof.wall);
    stage = 'bounded-backing';
    audit.beginBacking();
    await hold('s', async () => await z() >= 10.9);
    for (let i = 0; i < 8 && !audit.aimed; ++i) {
      await delay(115);
      if (await z() > 11.65) break;
      await page.keyboard.down('s');
      try { await tick(); } finally { await page.keyboard.up('s'); }
    }
    await until(async () => audit.aimed && await z() >= 11.30 && await z() <= 11.90);
    stage = 'negative-input';
    await canvas.click({ button: 'right' });
    await page.keyboard.press('1');
    await canvas.evaluate(element => {
      for (const type of ['mousedown', 'mouseup', 'click']) {
        element.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }));
      }
    });
    await tick();
    assert.equal(proof.starts + proof.swings + proof.acks + proof.air, 0);
    const before = await snapshot();
    assert.ok(new Set(Array.from({ length: Math.floor(before.data.length / 4) }, (_, i) =>
      before.data.readUInt32BE(i * 4) >>> 8)).size >= 4);
    stage = 'one-authoritative-stone-break';
    audit.permitClick();
    await canvas.click({ button: 'left' });
    await until(() => proof.starts === 1 && proof.swings === 1 && proof.acks === 1 && proof.air === 1);
    let changed = 0;
    await until(async () => {
      const after = await snapshot();
      assert.equal(after.width, before.width);
      assert.equal(after.height, before.height);
      changed = 0;
      for (let i = 0; i < before.data.length; i += 4) {
        if ([0, 1, 2].some(channel => Math.abs(before.data[i + channel] - after.data[i + channel]) > 15)) ++changed;
      }
      return changed > 500;
    });
    stage = 'same-socket-passage';
    audit.beginPassage();
    await hold('w', () => proof.passed);
    await until(async () => await page.evaluate(() => directCreativeResult) === 'ok');
    assert.equal(sockets, 1);
    assert.ok(!blocked);
    // A known proxy may report an abnormal close here, despite complete
    // passage. Do not label it clean or infer upstream teardown.
    const closes = await page.evaluate(() => directClosures);
    const close = isNormalDirectClose(closes) ? 'normal' : closes.length === 1 ? 'not-normal' : 'not-observed';
    return { ...result, ok: true, stage, witness: { ...proof, changedPixels: changed, sockets }, browserClose: close,
      scope: 'one exact creative break; upstream teardown and server-side all-cell audit require separate evidence' };
  } catch {
    return { ...result, ok: false, stage, boundary: blocked ?? 'proof-not-met' };
  } finally {
    try { await browser?.close(); } finally {
      if (app?.listening) { app.closeAllConnections(); await new Promise(resolve => app.close(resolve)); }
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const options = parseDirectCreativeArgs(process.argv.slice(2));
    if (options.help) console.log(`${USAGE}\n${SCOPE}`);
    else {
      const report = await runDirectCreativeSmoke(options);
      console.log(JSON.stringify(report, null, 2));
      if (!report.ok) process.exitCode = 1;
    }
  } catch {
    console.error(USAGE);
    process.exitCode = 2;
  }
}
