// Test-only Wisp v1 adapter for a single operator-authorized local TCP target.
// Wire reference: https://github.com/MercuryWorkshop/wisp-protocol/blob/v1/protocol.md
// No DNS, no external host/port supplied by clients, no Minecraft implementation.
import { createServer } from 'node:http';
import { createConnection } from 'node:net';
import { pathToFileURL } from 'node:url';
import { WebSocket, WebSocketServer } from 'ws';

const HOST = '127.0.0.1';
const STREAM = 1;
const HEADER_BYTES = 5;
const WISP_PORT = 25565;
const WISP_HOST = Buffer.from('radio-fixture.invalid', 'ascii');
const CONNECT = 1, DATA = 2, CONTINUE = 3, CLOSE = 4;
const CONNECT_TIMEOUT_MS = 5_000;
const CLOSE_TIMEOUT_MS = 1_000;
const DEFAULT_IDLE_MS = 60_000;
const MAX_SESSION_MS = 15 * 60_000;
const MAX_WS_BUFFER = 512 * 1024;
const MAX_TCP_READ = 1024 * 1024;
export const LOCAL_WISP_PATH = '/local-wisp-v1/';
export const MAX_WISP_DATA_BYTES = 256 * 1024;

function integer(name, value, min, max) {
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    throw new RangeError(`${name} must be an integer between ${min} and ${max}`);
  }
  return value;
}

function frame(kind, stream, bytes) {
  const packet = Buffer.allocUnsafe(HEADER_BYTES + bytes.length);
  packet[0] = kind;
  packet.writeUInt32LE(stream, 1);
  bytes.copy(packet, HEADER_BYTES);
  return packet;
}

function credit(stream, amount) {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32LE(amount);
  return frame(CONTINUE, stream, bytes);
}

function serveStream(ws, backendPort, idleMs, maxSessionMs) {
  let phase = 'awaiting-connect';
  let tcp;
  let canWrite = false;
  let forwarding = false;
  let upstreamEnded = false;
  let peerFin = false;
  let wsGone = false;
  let tcpGone = true;
  let orderlyTcp = false;
  let drainFailed = false;
  let resolveDone;
  const done = new Promise(resolve => { resolveDone = resolve; });
  let drainTimer;
  let dialTimer;
  let closeTimer;
  let idleTimer;
  const totalTimer = setTimeout(() => finish(0x47, 1008), maxSessionMs);

  function touch() {
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => finish(0x47, 1008), idleMs);
  }

  function clearTrafficTimers() {
    clearTimeout(dialTimer);
    clearTimeout(idleTimer);
    clearTimeout(totalTimer);
    canWrite = false;
  }

  function completeIfClosed() {
    if (wsGone && tcpGone) resolveDone({ orderlyTcp });
  }

  function stopTcp() {
    clearTrafficTimers();
    tcp?.destroy();
  }

  function drainVoluntaryTcp() {
    phase = 'draining';
    clearTrafficTimers();
    // After a valid client Wisp CLOSE, queue TCP FIN behind data already
    // accepted for writing. Read/discard any late upstream data until the
    // peer's FIN instead of destroying a paused/readable TCP socket.
    drainTimer = setTimeout(() => {
      drainFailed = true;
      tcp.destroy();
    }, CLOSE_TIMEOUT_MS);
    tcp.resume();
    tcp.end();
  }

  function finishDrain() {
    clearTimeout(drainTimer);
    if (ws.readyState === WebSocket.OPEN) ws.close(orderlyTcp ? 1000 : 1011);
    if (!wsGone) closeTimer = setTimeout(() => ws.terminate(), CLOSE_TIMEOUT_MS);
  }

  function send(packet, complete = () => {}) {
    if (ws.readyState !== WebSocket.OPEN || ws.bufferedAmount + packet.length > MAX_WS_BUFFER) {
      finish(undefined, 1011);
      return false;
    }
    ws.send(packet, { binary: true, compress: false }, error => {
      if (error) {
        finish(undefined, 1011);
      } else {
        complete();
      }
    });
    return true;
  }

  function finish(reason, code = 1000) {
    if (phase === 'closing' || phase === 'draining') return;
    const hadStream = phase !== 'awaiting-connect';
    phase = 'closing';
    stopTcp();
    if (ws.readyState !== WebSocket.OPEN) {
      ws.terminate();
      return;
    }
    closeTimer = setTimeout(() => ws.terminate(), CLOSE_TIMEOUT_MS);
    if (hadStream && reason !== undefined) {
      // Do not recurse into send() on a congested connection. If there is
      // space, enqueue CLOSE behind DATA already sent, then end WebSocket.
      const close = frame(CLOSE, STREAM, Buffer.from([reason]));
      if (ws.bufferedAmount + close.length <= MAX_WS_BUFFER) {
        ws.send(close, { binary: true, compress: false }, error => {
          if (error) ws.terminate();
          else ws.close(code);
        });
        return;
      }
    }
    ws.close(code);
  }

  function grant() {
    if (phase !== 'open') return;
    canWrite = true;
    send(credit(STREAM, 1));
  }

  function forwardOut(chunk) {
    if (phase !== 'open') return;
    if (forwarding || chunk.length > MAX_TCP_READ) {
      finish(0x49, 1011);
      return;
    }
    tcp.pause(); // One bounded Node read is retained, never an unbounded queue.
    forwarding = true;
    touch();
    function next(offset) {
      if (phase !== 'open') return;
      if (offset >= chunk.length) {
        forwarding = false;
        if (upstreamEnded) finish(0x02);
        else tcp.resume();
        return;
      }
      const boundary = Math.min(offset + MAX_WISP_DATA_BYTES, chunk.length);
      send(frame(DATA, STREAM, chunk.subarray(offset, boundary)), () => next(boundary));
    }
    next(0);
  }

  function connect() {
    phase = 'dialing';
    // The address is always numeric IPv4. Neither hostname nor port from a
    // client packet is passed to this call or any host resolver.
    tcpGone = false;
    tcp = createConnection({
      host: HOST, port: backendPort, family: 4, autoSelectFamily: false,
      lookup: () => { throw new Error('local relay must never resolve DNS'); },
    });
    dialTimer = setTimeout(() => finish(0x43, 1011), CONNECT_TIMEOUT_MS);
    tcp.setNoDelay(true);
    tcp.on('error', error => {
      if (phase === 'draining') { drainFailed = true; return; }
      finish(error.code === 'ECONNREFUSED' ? 0x44 : 0x03, 1011);
    });
    tcp.on('connect', () => {
      if (phase !== 'dialing') return;
      clearTimeout(dialTimer);
      phase = 'open';
      touch();
      grant();
    });
    tcp.on('data', forwardOut);
    tcp.on('end', () => {
      upstreamEnded = true;
      peerFin = true;
      if (phase !== 'draining' && !forwarding) finish(0x02);
    });
    tcp.on('close', hadError => {
      tcpGone = true;
      upstreamEnded = true;
      if (phase === 'draining') {
        orderlyTcp = !drainFailed && !hadError && peerFin && tcp.writableFinished;
        finishDrain();
      } else if (!forwarding) finish(0x02);
      completeIfClosed();
    });
  }

  ws.on('error', () => finish(undefined, 1002));
  ws.on('close', () => {
    wsGone = true;
    if (phase !== 'draining') {
      phase = 'closing';
      stopTcp();
    }
    clearTimeout(closeTimer);
    completeIfClosed();
  });
  ws.on('message', (data, binary) => {
    if (phase === 'closing' || phase === 'draining') return;
    if (!binary || !Buffer.isBuffer(data) || data.length < HEADER_BYTES
        || data.readUInt32LE(1) !== STREAM) {
      finish(undefined, 1002);
      return;
    }
    const kind = data[0];
    const body = data.subarray(HEADER_BYTES);
    if (phase === 'awaiting-connect') {
      if (kind !== CONNECT) {
        finish(undefined, 1002);
        return;
      }
      if (body.length !== WISP_HOST.length + 3 || body[0] !== 1
          || body.readUInt16LE(1) !== WISP_PORT || !body.subarray(3).equals(WISP_HOST)) {
        // The stream header was valid but the request is out of scope.
        phase = 'denied';
        finish(0x48, 1008);
        return;
      }
      touch();
      connect();
      return;
    }

    if (kind === CLOSE && body.length === 1 && [1, 2, 3, 0x81].includes(body[0])) {
      if (body[0] === 2 && phase === 'open' && !upstreamEnded && tcp.writable) drainVoluntaryTcp();
      else finish(undefined);
      return;
    }
    if (phase !== 'open' || kind !== DATA || !canWrite || body.length === 0
        || body.length > MAX_WISP_DATA_BYTES) {
      finish(0x49, 1002);
      return;
    }
    canWrite = false;
    touch();
    // Wisp CONTINUE replaces, not adds to, credit. Grant exactly one credit
    // only when the previous bounded write leaves the Node write queue.
    tcp.write(body, error => {
      if (error) finish(0x03, 1011);
      else grant();
    });
  });

  touch();
  // Existing Radio fixtures use zero initial send credit and wait for a grant
  // on stream 1 after CONNECT. This is not a general UDP/multiplexed Wisp relay.
  send(credit(0, 0));
  return done;
}

export async function startLocalWispRelay({
  backendPort,
  originPort,
  listenPort = 0,
  idleMs = DEFAULT_IDLE_MS,
  maxSessionMs = MAX_SESSION_MS,
} = {}) {
  integer('backendPort', backendPort, 1, 65535);
  integer('originPort', originPort, 1, 65535);
  integer('listenPort', listenPort, 0, 65535);
  integer('idleMs', idleMs, 1, MAX_SESSION_MS);
  integer('maxSessionMs', maxSessionMs, 1, MAX_SESSION_MS);

  const allowedOrigin = originPort === 80 ? `http://${HOST}` : `http://${HOST}:${originPort}`;
  const server = createServer({
    headersTimeout: CONNECT_TIMEOUT_MS,
    requestTimeout: CONNECT_TIMEOUT_MS,
    connectionsCheckingInterval: 1000,
    maxHeaderSize: 4096,
  }, (_req, res) => res.writeHead(404, { Connection: 'close' }).end());
  server.maxConnections = 16;
  const relay = new WebSocketServer({
    noServer: true, perMessageDeflate: false, maxPayload: HEADER_BYTES + MAX_WISP_DATA_BYTES,
  });
  let stopping = false;
  let active;
  let latestClose = Promise.resolve({ orderlyTcp: false });
  server.on('upgrade', (req, socket, head) => {
    const address = server.address();
    if (stopping || active || socket.remoteAddress !== HOST || req.url !== LOCAL_WISP_PATH
        || req.headers.origin !== allowedOrigin
        || req.headers.host !== (address?.port === 80 ? HOST : `${HOST}:${address?.port}`)
        || req.headers['sec-websocket-protocol'] !== undefined) {
      socket.destroy();
      return;
    }
    relay.handleUpgrade(req, socket, head, ws => {
      active = ws;
      latestClose = serveStream(ws, backendPort, idleMs, maxSessionMs).then(result => {
        if (active === ws) active = undefined;
        return result;
      });
    });
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(listenPort, HOST, () => {
      server.removeListener('error', reject);
      resolve();
    });
  });
  const port = server.address().port;
  let closing;
  function close() {
    if (closing) return closing;
    stopping = true;
    active?.terminate();
    closing = Promise.all([
      new Promise(resolve => relay.close(resolve)),
      new Promise(resolve => server.close(resolve)),
      latestClose,
    ]).then(() => {});
    server.closeAllConnections();
    return closing;
  }
  if (port === backendPort) {
    await close();
    throw new Error('the relay and backend must use different ports');
  }
  return Object.freeze({ url: `ws://${HOST}:${port}${LOCAL_WISP_PATH}`, close, waitForIdle: () => latestClose });
}

function parseCli(argv) {
  const names = new Map([
    ['--backend-port', 'backendPort'],
    ['--origin-port', 'originPort'],
    ['--listen-port', 'listenPort'],
  ]);
  const options = {};
  for (let i = 0; i < argv.length; i += 2) {
    const name = names.get(argv[i]);
    const value = argv[i + 1];
    if (!name || Object.hasOwn(options, name) || value === undefined || !/^\d{1,5}$/.test(value)) {
      throw new Error('usage: node tests/local-wisp-relay.mjs --backend-port PORT --origin-port PORT [--listen-port PORT]');
    }
    options[name] = Number(value);
  }
  return options;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const relay = await startLocalWispRelay(parseCli(process.argv.slice(2)));
    console.log(relay.url);
    for (const signal of ['SIGINT', 'SIGTERM']) {
      process.once(signal, async () => { await relay.close(); });
    }
  } catch (error) {
    console.error(`Local Wisp relay did not start: ${error.message}`);
    process.exitCode = 1;
  }
}
