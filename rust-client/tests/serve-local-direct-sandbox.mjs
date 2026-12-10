// Disposable loopback-only Sandbox operator adapter. Not deployed or in the normal Preview route.
import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createServer as createTlsServer } from 'node:https';
import { pathToFileURL } from 'node:url';
import WebSocket, { WebSocketServer } from 'ws';

const HOST = '127.0.0.1';
const PAGE = '/local-sandbox.html';
const ROUTE = '/local-direct-sandbox';
const REJOIN = '/local-sandbox-rejoin';
const FRAME_LIMIT = (2 ** 21) - 1;
const BYTE_LIMIT = 32 * 1024 * 1024;
const QUEUE_LIMIT = 2 * 1024 * 1024;
const MAX_MESSAGES = 8192;
const OPEN_TIMEOUT_MS = 3000;
const SESSION_TIMEOUT_MS = 350_000; // Absolute relay backstop; Wasm owns 15s setup and 340s total.
const CLOSE_GRACE_MS = 500;
const MAX_SESSIONS = 2;
const REJOIN_COOLDOWN_MS = 1000;
const ASSETS = new Map([
  [PAGE, ['text/html; charset=utf-8', 128 * 1024]],
  ['/local-creative-roundtrip.css', ['text/css; charset=utf-8', 128 * 1024]],
  ['/local-sandbox.js', ['text/javascript; charset=utf-8', 1024 * 1024]],
  ['/pkg/radio_rust_web.js', ['text/javascript; charset=utf-8', 1024 * 1024]],
  ['/pkg/radio_rust_web_bg.wasm', ['application/wasm', 16 * 1024 * 1024]],
]);

function parse(args) {
  if (args.length !== 1 || args[0] !== "--authorize-disposable-sandbox") {
    throw new Error("Pass --authorize-disposable-sandbox.");
  }
}
const PROXY_PORT = 30267;
async function loadAssets(page = PAGE) {
  const assets = new Map();
  for (const [assetPath, [type, limit]] of ASSETS) {
    const path = assetPath === PAGE ? page : assetPath;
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

function bindSession(browser, onRetired) {
  const proxy = new WebSocket(`ws://${HOST}:${PROXY_PORT}/`, {
    followRedirects: false,
    handshakeTimeout: OPEN_TIMEOUT_MS,
    maxPayload: FRAME_LIMIT,
    perMessageDeflate: false,
  });
  let total = 0, messages = 0;
  let ending = false, retired = false;
  let browserClosed = false, proxyClosed = false, forced = false, faulted = false;
  let browserLeaveAt;
  let preOpen = [], preOpenBytes = 0;
  let closeTimer;
  const deadline = setTimeout(() => finish(1011, 1001), SESSION_TIMEOUT_MS);
  function retire() {
    if (retired || !browserClosed || !proxyClosed) return;
    retired = true;
    clearTimeout(closeTimer);
    const allowed = Number.isFinite(browserLeaveAt) && !forced && !faulted;
    onRetired(allowed ? browserLeaveAt + REJOIN_COOLDOWN_MS : null);
  }
  function closeEndpoint(endpoint, code) {
    if (endpoint.readyState === WebSocket.OPEN) endpoint.close(code);
    else if (endpoint.readyState === WebSocket.CONNECTING) endpoint.terminate();
  }
  function finish(browserCode, proxyCode) {
    if (ending) return;
    ending = true;
    clearTimeout(deadline);
    preOpen = [];
    preOpenBytes = 0;
    closeTimer = setTimeout(() => {
      // Force is a failure, never a permission to create a second socket.
      if (!browserClosed || !proxyClosed) forced = true;
      if (!browserClosed && browser.readyState !== WebSocket.CLOSED) browser.terminate();
      if (!proxyClosed && proxy.readyState !== WebSocket.CLOSED) proxy.terminate();
      retire();
    }, CLOSE_GRACE_MS);
    closeEndpoint(browser, browserCode);
    closeEndpoint(proxy, proxyCode);
  }
  function forward(target, bytes) {
    if (target.readyState !== WebSocket.OPEN || target.bufferedAmount + bytes.length > QUEUE_LIMIT) {
      finish(1011, 1001);
      return;
    }
    target.send(bytes, { binary: true }, error => {
      if (error) {
        faulted = true;
        finish(1011, 1001);
      }
    });
  }
  function message(target, bytes, binary) {
    if (ending) return;
    if (!binary || !Buffer.isBuffer(bytes) || bytes.length === 0 || bytes.length > FRAME_LIMIT
        || ++messages > MAX_MESSAGES || (total += bytes.length) > BYTE_LIMIT) {
      finish(1011, 1001);
      return;
    }
    if (target === proxy && proxy.readyState === WebSocket.CONNECTING) {
      if (preOpen.length >= 8 || preOpenBytes + bytes.length > 64 * 1024) {
        finish(1011, 1001);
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
  for (const end of [browser, proxy]) {
    end.on('error', () => {
      faulted = true;
      finish(1011, 1001);
    });
  }
  browser.addEventListener('close', event => {
    browserClosed = true;
    if (!ending && !faulted && event.code === 1000 && event.wasClean && proxy.readyState === WebSocket.OPEN) {
      // This proves only the browser-to-adapter handshake. The upstream code
      // is not reported as normal merely because its socket later retires.
      browserLeaveAt = performance.now();
      finish(1001, 1000);
    } else if (!ending) {
      finish(1011, 1001);
    }
    retire();
  });
  proxy.on('close', code => {
    proxyClosed = true;
    // The pinned proxy may retire after browser Leave without a close frame
    // (1006 is then local ws observation). Peer-first and other failure
    // codes never qualify, nor does a closure forced by our deadline.
    if (!Number.isFinite(browserLeaveAt) || (code !== 1000 && code !== 1006)) {
      faulted = true;
    }
    if (!ending) finish(1011, 1001);
    retire();
  });
  return () => finish(1001, 1001);
}

async function serve(args, tls = null) {
  if (tls) {
    if (args.length !== 1 || args[0] !== "--authorize-disposable-secure-sandbox") {
      throw new Error("Pass --authorize-disposable-secure-sandbox.");
    }
  } else {
    parse(args);
  }
  const page = tls ? '/local-secure-sandbox.html' : PAGE;
  const route = tls ? '/local-direct-secure-sandbox' : ROUTE;
  const rejoin = tls ? '/local-secure-sandbox-rejoin' : REJOIN;
  const assets = await loadAssets(page);
  const relay = new WebSocketServer({ noServer: true, maxPayload: FRAME_LIMIT, perMessageDeflate: false });
  let host, origin, active, count = 0, shuttingDown = false;
  let firstRejoinAt = null;
  const canRejoin = () => count === 1 && !active && !shuttingDown
    && firstRejoinAt !== null && performance.now() >= firstRejoinAt;
  const admissible = req => !!host && req.socket.remoteAddress === HOST && req.headers.host === host
    && req.headers.authorization === undefined && req.headers['proxy-authorization'] === undefined
    && req.headers.cookie === undefined && (!tls || req.socket.getProtocol() === 'TLSv1.3');
  const transport = { headersTimeout: 4000, requestTimeout: 4000, maxHeaderSize: 4096 };
  const serveRequest = (req, res) => {
    const constantHeaders = { 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff' };
    const originMatches = req.headers.origin === undefined || req.headers.origin === origin;
    if (!admissible(req) || !originMatches || req.method !== 'GET') {
      res.writeHead(403, { ...constantHeaders, Connection: 'close' }).end();
      return;
    }
    if (req.url === rejoin) {
      if (req.headers['sec-fetch-site'] !== 'same-origin' || req.headers['sec-fetch-mode'] !== 'same-origin'
          || req.headers.referer !== origin + page) {
        res.writeHead(403, { ...constantHeaders, Connection: 'close' }).end();
        return;
      }
      const pending = !shuttingDown && count === 1 && (active || firstRejoinAt !== null);
      res.writeHead(canRejoin() ? 204 : pending ? 425 : 409, constantHeaders).end();
      return;
    }
    const asset = assets.get(req.url);
    if (!asset) {
      res.writeHead(404, constantHeaders).end();
      return;
    }
    const csp = `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src ${origin}/pkg/radio_rust_web_bg.wasm ${origin}${rejoin} ${tls ? 'wss' : 'ws'}://${host}${route}; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`;
    res.writeHead(200, { ...constantHeaders, 'Content-Type': asset[0], 'Content-Security-Policy': csp }).end(asset[1]);
  };
  const app = tls
    ? createTlsServer({ ...transport, key: tls.key, cert: tls.cert, minVersion: 'TLSv1.3' }, serveRequest)
    : createServer(transport, serveRequest);
  app.maxConnections = 16;
  app.on('tlsClientError', (_error, socket) => socket.destroy());
  app.on('connect', (_req, socket) => socket.destroy());
  app.on('clientError', (_error, socket) => socket.destroy());
  app.on('upgrade', (req, socket, head) => {
    if (shuttingDown || active || count >= MAX_SESSIONS || (count === 1 && !canRejoin()) || !admissible(req)
        || req.method !== 'GET' || req.url !== route || req.headers.origin !== origin
        || req.headers['sec-websocket-protocol'] !== undefined) {
      socket.destroy();
      return;
    }
    relay.handleUpgrade(req, socket, head, downstream => {
      ++count;
      try {
        active = bindSession(downstream, rejoinAt => {
          if (count === 1) firstRejoinAt = rejoinAt;
          active = null;
        });
      } catch {
        downstream.on('error', () => {});
        downstream.close(1011);
      }
    });
  });
  await new Promise((resolve, reject) => { app.once('error', reject); app.listen(0, HOST, resolve); });
  const pagePort = app.address().port;
  if (pagePort === PROXY_PORT) {
    app.close();
    throw new Error('Sandbox page and proxy must use separate ports.');
  }
  host = `${HOST}:${pagePort}`;
  origin = `${tls ? 'https' : 'http'}://${host}`;
  const stop = () => {
    if (shuttingDown) return;
    shuttingDown = true;
    active?.();
    relay.close();
    app.close();
  };
  process.once('SIGINT', stop);
  process.once('SIGTERM', stop);
  if (!tls) console.log(origin + page);
  return { page: origin + page, socket: `${tls ? 'wss' : 'ws'}://${host}${route}`, stop };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  serve(process.argv.slice(2)).catch(error => {
    const known = ['Pass --authorize-disposable-sandbox.', 'Sandbox page and proxy must use separate ports.'];
    console.error(known.includes(error?.message) ? error.message : 'Could not start the disposable Local Sandbox.');
    process.exitCode = 1;
  });
}

// Used by the disposable TLS witness with an ephemeral loopback leaf.
export function serveOwnedTlsCreative(key, cert) {
  return serve(['--authorize-disposable-secure-sandbox'], { key, cert });
}
