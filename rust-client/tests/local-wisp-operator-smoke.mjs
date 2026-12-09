// Explicit operator-only Chromium smoke. No game server is started, downloaded,
// discovered, authenticated, or licensed by this tool.
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { pathToFileURL } from 'node:url';

const LOCAL = '127.0.0.1';
const USERNAME = 'RadioFixture';
const JS = '/pkg/radio_rust_web.js';
const WASM = '/pkg/radio_rust_web_bg.wasm';
const BUILD_DIR = new URL('../site/pkg/', import.meta.url);
const MAX_JS = 1024 * 1024;
const MAX_WASM = 16 * 1024 * 1024;
const PAGE = '<!doctype html><meta charset="utf-8"><title>Radio local Wisp smoke</title><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>';
export const USAGE = 'Usage: node tests/local-wisp-operator-smoke.mjs --backend-port PORT --authorized-disposable-backend [--mode configuration|terrain]';

function validate({ backendPort, authorized, mode }) {
  if (authorized !== true) throw new Error('Explicit authorization for an already-running disposable loopback backend is required.');
  if (!Number.isSafeInteger(backendPort) || backendPort < 1 || backendPort > 65535) {
    throw new Error('Supply the numeric --backend-port of that exact loopback backend.');
  }
  if (mode !== 'configuration' && mode !== 'terrain') throw new Error('Mode must be configuration or terrain.');
}

export function parseOperatorArgs(argv) {
  if (argv.length === 1 && argv[0] === '--help') return { help: true };
  const result = { mode: 'configuration', authorized: false };
  const seen = new Set();
  for (let i = 0; i < argv.length; ++i) {
    const key = argv[i];
    if (seen.has(key)) throw new Error('Duplicate operator option.');
    seen.add(key);
    switch (key) {
      case '--authorized-disposable-backend':
        result.authorized = true;
        break;
      case '--backend-port':
        if (!/^\d{1,5}$/.test(argv[++i] ?? '')) throw new Error('The backend port must be numeric.');
        result.backendPort = Number(argv[i]);
        break;
      case '--mode':
        result.mode = argv[++i];
        break;
      default:
        throw new Error('Unrecognized operator option.');
    }
  }
  validate(result);
  return result;
}

function within(promise, ms) {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('stage deadline exceeded')), ms); }),
  ]).finally(() => clearTimeout(timer));
}

async function artifact(filename, maximum) {
  const file = await open(new URL(filename, BUILD_DIR), 'r');
  try {
    const info = await file.stat();
    if (!info.isFile() || info.size < 8 || info.size > maximum) throw new Error('invalid packaged artifact');
    const bytes = Buffer.alloc(info.size + 1);
    let offset = 0;
    while (offset < bytes.length) {
      const { bytesRead } = await file.read(bytes, offset, bytes.length - offset, offset);
      if (bytesRead === 0) break;
      offset += bytesRead;
    }
    if (offset !== info.size) throw new Error('packaged artifact changed while reading');
    return bytes.subarray(0, offset);
  } finally {
    await file.close();
  }
}

function digest(buffer) {
  return createHash('sha256').update(buffer).digest('hex');
}

function classifier(error, evidence) {
  // Wire data, raw exception text, packet contents and resource URLs are never
  // printed. Match only the fixed errors and variant names from known probes.
  const message = typeof error === 'string' ? error : '';
  const close = /^Wisp fixture closed before completion: (\w+)$/.exec(message)?.[1];
  if (['ConnectionRefused', 'ConnectTimedOut', 'HostUnreachable', 'InvalidDestination', 'DestinationBlocked'].includes(close)) {
    return { stage: 'backend-connect', reason: close };
  }
  if (close) return { stage: 'java-exchange', reason: 'backend closed before probe completion' };
  const session = /^invalid login fixture exchange: (\w+)/.exec(message)?.[1];
  if (session === 'Login' || session === 'EncryptionRequired') return { stage: 'java-login', reason: session };
  if (['Configuration', 'ConfigExtra', 'ConfigSafety', 'Catalog', 'Dimension',
    'ConfigurationDisconnected', 'RequiredResourcePackUnsupported', 'ConfigurationTransferBlocked',
    'ConfigurationTermsPending'].includes(session)) {
    return { stage: 'java-configuration', reason: session };
  }
  if (['Play', 'PlayMetadata', 'NetworkChunk', 'MissingBiomeRegistry', 'UnknownDimension',
    'PlayBundle', 'SceneUpdateLimit', 'PlayLiveness'].includes(session)) {
    return { stage: 'java-play-first-column', reason: session };
  }
  if (session === 'Framing') return { stage: 'java-exchange', reason: 'invalid Java packet framing' };
  if (message.startsWith('invalid Wisp fixture exchange:')) return { stage: 'wisp-handshake', reason: 'invalid Wisp exchange' };
  const stage = evidence.backendConnected ? 'java-exchange' : evidence.greeting ? 'backend-connect' : 'wisp-handshake';
  const reason = message === 'login fixture timed out' ? 'probe deadline exceeded'
    : message === 'login fixture disconnected before completion' ? 'connection closed before completion'
    : 'packaged probe did not complete';
  return { stage, reason };
}

function inspectWisp(payload, evidence) {
  if (!Buffer.isBuffer(payload) || payload.length !== 9 || payload[0] !== 3) return;
  if (payload.readUInt32LE(1) === 0 && payload.readUInt32LE(5) === 0) evidence.greeting = true;
  if (payload.readUInt32LE(1) === 1 && payload.readUInt32LE(5) > 0) evidence.backendConnected = true;
}

function renderProof(png) {
  let top = 0;
  const colors = new Map();
  for (let i = 0; i < png.data.length; i += 4) {
    const color = png.data.readUInt32BE(i) >>> 8;
    const count = (colors.get(color) ?? 0) + 1;
    colors.set(color, count);
    top = Math.max(top, count);
  }
  return png.width * png.height - top > 16;
}

export async function runOperatorSmoke(options) {
  const { backendPort, authorized, mode = 'configuration' } = options ?? {};
  validate({ backendPort, authorized, mode });
  const evidence = {
    mode, route: 'loopback Wisp v1 → Java TCP', attemptedProtocol: 776,
    greeting: false, backendConnected: false, browser: null, artifacts: null,
  };
  let browser;
  let relay;
  let server;
  let context;
  let outcome;
  let stage = 'packaged-artifacts';
  let reason = 'missing or invalid site/pkg files; package the existing Rust browser preview first';
  try {
    const [js, wasm] = await within(Promise.all([
      artifact('radio_rust_web.js', MAX_JS), artifact('radio_rust_web_bg.wasm', MAX_WASM),
    ]), 4000);
    if (!wasm.subarray(0, 4).equals(Buffer.from([0, 0x61, 0x73, 0x6d]))) throw new Error('invalid Wasm magic');
    evidence.artifacts = { javascriptSha256: digest(js), wasmSha256: digest(wasm) };

    stage = 'loopback-listeners';
    reason = 'could not bind the isolated page or Wisp relay';
    let origin;
    server = createServer({ headersTimeout: 5000, requestTimeout: 5000, maxHeaderSize: 4096 }, (req, res) => {
      if (req.socket.remoteAddress !== LOCAL || req.headers.host !== new URL(origin).host || req.method !== 'GET') {
        res.writeHead(403, { Connection: 'close' }).end();
        return;
      }
      if (req.url === '/') {
        res.writeHead(200, {
          'Content-Type': 'text/html; charset=utf-8',
          'Content-Security-Policy': `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src 'self' ${relay.url}; base-uri 'none'; form-action 'none'`,
        }).end(PAGE);
      } else if (req.url === JS || req.url === WASM) {
        res.writeHead(200, { 'Content-Type': req.url === JS ? 'text/javascript' : 'application/wasm' })
          .end(req.url === JS ? js : wasm);
      } else {
        res.writeHead(404).end();
      }
    });
    // This listener doubles as a rejecting HTTP proxy for Chromium. It never
    // forwards requests or upgrades and rejects all CONNECT tunnels.
    server.on('connect', (_req, socket) => socket.destroy());
    server.on('upgrade', (_req, socket) => socket.destroy());
    server.maxConnections = 16;
    await within(new Promise((resolve, reject) => {
      server.once('error', reject);
      server.listen(0, LOCAL, resolve);
    }), 4000);
    const port = server.address().port;
    origin = `http://${LOCAL}:${port}`;
    const { startLocalWispRelay } = await import('./local-wisp-relay.mjs');
    relay = await startLocalWispRelay({ backendPort, originPort: port, idleMs: 10_000, maxSessionMs: 15_000 });

    stage = 'chromium-launch';
    reason = 'installed Playwright Chromium could not launch (this tool does not install it)';
    const { chromium } = await import('playwright');
    browser = await chromium.launch({
      timeout: 6000,
      args: [
        `--proxy-server=${origin}`, '--proxy-bypass-list=<-loopback>;127.0.0.1',
        '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1',
        '--disable-background-networking', '--disable-component-update', '--disable-quic',
        '--disable-sync', '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist',
      ],
    });
    evidence.browser = `Chromium ${browser.version()}`;

    stage = 'browser-fixture';
    reason = 'isolated package page or Wasm bindings failed to initialize';
    context = await browser.newContext({ viewport: { width: 550, height: 410 }, serviceWorkers: 'block' });
    const allowed = new Set([origin + '/', origin + JS, origin + WASM, origin + '/favicon.ico']);
    let unexpected = false;
    await context.route('**/*', route => {
      if (route.request().method() === 'GET' && allowed.has(route.request().url())) return route.continue();
      unexpected = true;
      return route.abort();
    });
    // Do not route/mock WebSocket: retain Chromium's native browser path.
    // CSP allows only the exact relay and the egress policy stays deny-only.
    const page = await context.newPage();
    let websocketCount = 0;
    let resolveWsClose;
    const wsClosed = new Promise(resolve => { resolveWsClose = resolve; });
    page.on('pageerror', () => { unexpected = true; });
    page.on('websocket', socket => {
      if (socket.url() !== relay.url) { unexpected = true; return; }
      ++websocketCount;
      socket.on('framereceived', ({ payload }) => inspectWisp(payload, evidence));
      socket.on('close', resolveWsClose);
    });
    await page.goto(origin, { timeout: 4000 });
    await within(page.evaluate(async () => {
      const bindings = await import('/pkg/radio_rust_web.js');
      await bindings.default();
      globalThis.radioSmoke = [bindings.probe_wisp_local_login, bindings.probe_wisp_local_terrain];
      if (globalThis.radioSmoke.some(probe => typeof probe !== 'function')) throw new Error('missing smoke bindings');
    }), 4000);

    stage = 'wisp-handshake';
    reason = 'probe deadline exceeded';
    const result = await within(page.evaluate(async ({ endpoint, username, terrain }) => {
      try {
        return { value: await globalThis.radioSmoke[Number(terrain)](endpoint, username) };
      } catch (error) {
        return { error: String(error instanceof Error ? error.message : error).slice(0, 256) };
      }
    }, { endpoint: relay.url, username: USERNAME, terrain: mode === 'terrain' }), 8000);
    if ('error' in result) {
      outcome = { ok: false, ...classifier(result.error, evidence) };
    } else {
      stage = 'probe-result';
      reason = 'unexpected completion state or out-of-scope browser activity';
      const label = mode === 'terrain' ? 'Synthetic network terrain loaded' : 'Configuration finished (not in play)';
      if (result.value !== label || websocketCount !== 1 || unexpected) throw new Error(reason);
      if (mode === 'terrain') {
        stage = 'first-column-render';
        reason = 'no confirmed network terrain frame with a non-uniform canvas';
        await page.waitForFunction(() => {
          const canvas = document.querySelector('#game');
          return canvas?.dataset.terrainSource === 'synthetic-network' &&
            Number(canvas.dataset.frame) > 0 && Number(canvas.dataset.vertices) > 0 &&
            document.querySelector('#status')?.dataset.renderer === 'webgl2';
        }, null, { timeout: 4000 });
        const { PNG } = await import('pngjs');
        if (!renderProof(PNG.sync.read(await page.locator('#game').screenshot({ timeout: 3000 })))) throw new Error(reason);
      }
      stage = 'websocket-teardown';
      reason = 'probe did not close its WebSocket';
      await within(wsClosed, 3000);
      if (unexpected || !evidence.greeting || !evidence.backendConnected) {
        stage = 'transport-evidence';
        reason = 'missing expected Wisp greeting/credit or unexpected browser activity';
        throw new Error(reason);
      }
      outcome = {
        ok: true,
        stage: mode === 'terrain' ? 'first-column-render' : 'java-configuration',
        result: mode === 'terrain' ? 'rendered first supported column; no gameplay verified' : 'configuration completed; not in Play',
      };
    }
  } catch {
    outcome = stage === 'wisp-handshake'
      ? { ok: false, ...classifier('login fixture timed out', evidence) }
      : { ok: false, stage, reason };
  } finally {
    // Close every local process/listener even when an earlier cleanup rejects.
    await Promise.allSettled([
      (async () => { try { await context?.close(); } finally { await browser?.close(); } })(),
      relay?.close(),
      server?.listening ? new Promise(resolve => {
        server.close(resolve);
        server.closeAllConnections();
      }) : undefined,
    ]);
  }
  return { ...evidence, ...outcome };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const options = parseOperatorArgs(process.argv.slice(2));
    if (options.help) {
      console.log(USAGE);
    } else {
      const report = await runOperatorSmoke(options);
      console.log(JSON.stringify(report, null, 2));
      if (!report.ok) process.exitCode = 1;
    }
  } catch (error) {
    console.error(`${error.message}\n${USAGE}`);
    process.exitCode = 2;
  }
}
