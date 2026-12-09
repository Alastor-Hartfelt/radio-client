// Explicitly started, disposable, loopback-only operator adapter. Not deployed.
import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { pathToFileURL } from 'node:url';
import WebSocket, { WebSocketServer } from 'ws';

const HOST = '127.0.0.1';
const PAGE = '/local-preview.html';
const ROUTE = '/local-direct-preview';
const FRAME_LIMIT = (2 ** 21) - 1;
const BYTE_LIMIT = 32 * 1024 * 1024;
const QUEUE_LIMIT = 2 * 1024 * 1024;
const MAX_MESSAGES = 8192;
const OPEN_TIMEOUT_MS = 3000;
const SESSION_TIMEOUT_MS = 120_000;
const CLOSE_GRACE_MS = 500;
const MAX_SESSIONS = 16;
const ASSETS = new Map([
  [PAGE, ['text/html; charset=utf-8', 128 * 1024]],
  ['/local-preview.js', ['text/javascript; charset=utf-8', 1024 * 1024]],
  ['/webgpu.js', ['text/javascript; charset=utf-8', 1024 * 1024]],
  ['/pkg/radio_rust_web.js', ['text/javascript; charset=utf-8', 1024 * 1024]],
  ['/pkg/radio_rust_web_bg.wasm', ['application/wasm', 16 * 1024 * 1024]],
]);

function canonicalPort(value) {
  if (!/^[1-9][0-9]{0,4}$/.test(value)) return null;
  const port = Number(value);
  return port <= 65535 ? port : null;
}
function parse(args) {
  const portFlag = args.find(arg => arg.startsWith('--proxy-port='));
  const port = canonicalPort(portFlag?.slice('--proxy-port='.length) ?? '');
  if (args.length !== 2 || !args.includes('--authorize-disposable-preview') || port === null) {
    throw new Error('Pass --authorize-disposable-preview --proxy-port=<1..65535>.');
  }
  return port;
}
async function loadAssets() {
  const assets = new Map();
  for (const [path, [type, limit]] of ASSETS) {
    const handle = await open(new URL('../site' + path, import.meta.url), constants.O_RDONLY | constants.O_NOFOLLOW);
    try {
      const stat = await handle.stat();
      if (!stat.isFile() || stat.size < 1 || stat.size > limit) throw new Error('Invalid packaged asset.');
      const bytes = Buffer.alloc(stat.size + 1);
      let length = 0;
      while (length < bytes.length) {
        const { bytesRead } = await handle.read(bytes, length, bytes.length - length, length);
        if (bytesRead === 0) break;
        length += bytesRead;
      }
      if (length !== stat.size) throw new Error('Packaged asset changed during setup.');
      assets.set(path, [type, bytes.subarray(0, length)]);
    } finally { await handle.close(); }
  }
  return assets;
}

function bindSession(browser, proxyPort, onRetired) {
  const proxy = new WebSocket(`ws://${HOST}:${proxyPort}/`, {
    followRedirects: false,
    handshakeTimeout: OPEN_TIMEOUT_MS,
    maxPayload: FRAME_LIMIT,
    perMessageDeflate: false,
  });
  let total = 0, messages = 0;
  let ending = false, retired = false;
  let preOpen = [], preOpenBytes = 0;
  let closeTimer;
  const deadline = setTimeout(() => finish(browser, 1011), SESSION_TIMEOUT_MS);
  function retire() {
    if (retired) return;
    retired = true;
    clearTimeout(closeTimer);
    onRetired();
  }
  function closeEndpoint(endpoint, code) {
    if (endpoint.readyState === WebSocket.OPEN) endpoint.close(code);
    else if (endpoint.readyState === WebSocket.CONNECTING) endpoint.terminate();
  }
  function finish(reportTo, code) {
    if (ending) return;
    ending = true;
    clearTimeout(deadline);
    preOpen = [];
    preOpenBytes = 0;
    closeEndpoint(reportTo === browser ? browser : proxy, code);
    closeEndpoint(reportTo === browser ? proxy : browser, 1001);
    closeTimer = setTimeout(() => {
      if (browser.readyState !== WebSocket.CLOSED) browser.terminate();
      if (proxy.readyState !== WebSocket.CLOSED) proxy.terminate();
      retire();
    }, CLOSE_GRACE_MS);
  }
  function forward(target, bytes) {
    if (target.readyState !== WebSocket.OPEN || target.bufferedAmount + bytes.length > QUEUE_LIMIT) {
      finish(browser, 1011);
      return;
    }
    target.send(bytes, { binary: true }, error => { if (error) finish(browser, 1011); });
  }
  function message(target, bytes, binary) {
    if (ending) return;
    if (!binary || !Buffer.isBuffer(bytes) || bytes.length === 0 || bytes.length > FRAME_LIMIT
        || ++messages > MAX_MESSAGES || (total += bytes.length) > BYTE_LIMIT) {
      finish(browser, 1011);
      return;
    }
    if (target === proxy && proxy.readyState === WebSocket.CONNECTING) {
      if (preOpen.length >= 8 || preOpenBytes + bytes.length > 64 * 1024) {
        finish(browser, 1011);
        return;
      }
      preOpen.push(bytes);
      preOpenBytes += bytes.length;
    } else {
      forward(target, bytes);
    }
  }
  browser.on('message', (bytes, binary) => message(proxy, bytes, binary));
  proxy.on('message', (bytes, binary) => message(browser, bytes, binary));
  proxy.on('open', () => {
    if (ending) return;
    const queued = preOpen;
    preOpen = [];
    preOpenBytes = 0;
    for (const bytes of queued) {
      if (ending) break;
      forward(proxy, bytes);
    }
  });
  for (const [end, other] of [[browser, proxy], [proxy, browser]]) {
    end.on('error', () => finish(browser, 1011));
    end.on('close', code => {
      // Only an actual upstream 1000 close frame permits apparent success.
      // Never forward an upstream reason or a successful code after errors.
      if (!ending) finish(other, end === proxy && code !== 1000 ? 1011 : code === 1000 ? 1000 : 1001);
      if (end.readyState === WebSocket.CLOSED && other.readyState === WebSocket.CLOSED) retire();
    });
  }
  return () => finish(browser, 1001);
}

async function serve(args) {
  const proxyPort = parse(args);
  const assets = await loadAssets();
  const relay = new WebSocketServer({ noServer: true, maxPayload: FRAME_LIMIT, perMessageDeflate: false });
  let host, origin, active, count = 0, shuttingDown = false;
  const admissible = req => !!host && req.socket.remoteAddress === HOST && req.headers.host === host
    && req.headers.authorization === undefined && req.headers.cookie === undefined;
  const app = createServer({ headersTimeout: 4000, requestTimeout: 4000, maxHeaderSize: 4096 }, (req, res) => {
    const constantHeaders = { 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff' };
    const originMatches = req.headers.origin === undefined || req.headers.origin === origin;
    if (!admissible(req) || !originMatches || req.method !== 'GET') {
      res.writeHead(403, { ...constantHeaders, Connection: 'close' }).end();
      return;
    }
    const asset = assets.get(req.url);
    if (!asset) {
      res.writeHead(404, constantHeaders).end();
      return;
    }
    const csp = `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ws://${host}${ROUTE}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
    res.writeHead(200, { ...constantHeaders, 'Content-Type': asset[0], 'Content-Security-Policy': csp }).end(asset[1]);
  });
  app.maxConnections = 16;
  app.on('connect', (_req, socket) => socket.destroy());
  app.on('clientError', (_error, socket) => socket.destroy());
  app.on('upgrade', (req, socket, head) => {
    if (shuttingDown || active || count >= MAX_SESSIONS || !admissible(req)
        || req.method !== 'GET' || req.url !== ROUTE || req.headers.origin !== origin
        || req.headers['sec-websocket-protocol'] !== undefined) {
      socket.destroy();
      return;
    }
    relay.handleUpgrade(req, socket, head, downstream => {
      ++count;
      try {
        active = bindSession(downstream, proxyPort, () => { active = null; });
      } catch {
        downstream.on('error', () => {});
        downstream.close(1011);
      }
    });
  });
  await new Promise((resolve, reject) => { app.once('error', reject); app.listen(0, HOST, resolve); });
  const pagePort = app.address().port;
  if (pagePort === proxyPort) {
    app.close();
    throw new Error('Preview page and proxy must use separate ports.');
  }
  host = `${HOST}:${pagePort}`;
  origin = `http://${host}`;
  const stop = () => {
    if (shuttingDown) return;
    shuttingDown = true;
    active?.();
    relay.close();
    app.close();
  };
  process.once('SIGINT', stop);
  process.once('SIGTERM', stop);
  console.log(origin + PAGE);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  serve(process.argv.slice(2)).catch(error => {
    const known = ['Pass --authorize-disposable-preview --proxy-port=<1..65535>.', 'Preview page and proxy must use separate ports.'];
    console.error(known.includes(error?.message) ? error.message : 'Could not start disposable local Direct preview.');
    process.exitCode = 1;
  });
}
