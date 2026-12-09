// Explicit operator-only Chromium smoke. No game server is started, downloaded,
// discovered, authenticated, or licensed by this tool.
import { createHash } from 'node:crypto';
import { open } from 'node:fs/promises';
import { createServer } from 'node:http';
import { pathToFileURL } from 'node:url';
import { inflateSync } from 'node:zlib';

const LOCAL = '127.0.0.1';
const USERNAME = 'RadioFixture';
const JS = '/pkg/radio_rust_web.js';
const WASM = '/pkg/radio_rust_web_bg.wasm';
const BUILD_DIR = new URL('../site/pkg/', import.meta.url);
const MAX_JS = 1024 * 1024;
const MAX_WASM = 16 * 1024 * 1024;
const PAGE = '<!doctype html><meta charset="utf-8"><title>Radio local Wisp smoke</title><p id="status"></p><canvas id="game" tabindex="0" style="width:480px;height:320px"></canvas>';
const OBSERVE_MIN_MS = 300_000;
const OBSERVE_MAX_MS = 600_000;
const RECONNECT_MS = 1500;
const WALL_HOLD_MS = 2500;
const OBSERVE_OK = 'Synthetic read-only Wisp observation completed';
export const USAGE = 'Usage: node tests/local-wisp-operator-smoke.mjs --backend-port PORT --authorized-disposable-backend [--mode configuration|terrain|observe] [--observe-ms 300000..600000] [--require-wall-collision]';

function validate({ backendPort, authorized, mode, observationMs, requireWallCollision }) {
  if (authorized !== true) throw new Error('Explicit authorization for an already-running disposable loopback backend is required.');
  if (!Number.isSafeInteger(backendPort) || backendPort < 1 || backendPort > 65535) {
    throw new Error('Supply the numeric --backend-port of that exact loopback backend.');
  }
  if (!['configuration', 'terrain', 'observe'].includes(mode)) throw new Error('Mode must be configuration, terrain or observe.');
  if (observationMs !== undefined && (mode !== 'observe' || !Number.isSafeInteger(observationMs) ||
      observationMs < OBSERVE_MIN_MS || observationMs > OBSERVE_MAX_MS)) {
    throw new Error('Observation duration must be 300000..600000 milliseconds and requires observe mode.');
  }
  if (requireWallCollision !== undefined && (typeof requireWallCollision !== 'boolean' ||
      (requireWallCollision && mode !== 'observe'))) throw new Error('Wall collision requires observe mode.');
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
      case '--require-wall-collision':
        result.requireWallCollision = true;
        break;
      case '--observe-ms':
        if (!/^\d{6}$/.test(argv[++i] ?? '')) throw new Error('The observation duration must be numeric milliseconds.');
        result.observationMs = Number(argv[i]);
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
  if (close === 'Voluntary') return {
    stage: 'java-exchange', reason: 'backend closed before probe completion', termination: 'upstream-eof',
  };
  if (close) return { stage: 'java-exchange', reason: 'backend closed before probe completion' };
  const session = /^invalid login fixture exchange: (\w+)/.exec(message)?.[1];
  if (session === 'Login' || session === 'EncryptionRequired') return { stage: 'java-login', reason: session };
  if (message === 'invalid login fixture exchange: PlayDisconnected') return {
    stage: 'java-play-disconnect', reason: 'validated Play disconnect; reason not retained',
    termination: 'validated-protocol-disconnect',
  };
  if (message === 'invalid login fixture exchange: ConfigurationDisconnected') return {
    stage: 'java-configuration', reason: 'ConfigurationDisconnected', termination: 'validated-protocol-disconnect',
  };
  if (['Configuration', 'ConfigExtra', 'ConfigSafety', 'Catalog', 'Dimension',
    'RequiredResourcePackUnsupported', 'ConfigurationTransferBlocked',
    'ConfigurationTermsPending'].includes(session)) {
    return { stage: 'java-configuration', reason: session };
  }
  if (['Play', 'PlayMetadata', 'NetworkChunk', 'MissingBiomeRegistry', 'UnknownDimension',
    'PlayBundle', 'SceneUpdateLimit', 'PlayLiveness'].includes(session)) {
    return { stage: evidence.playRendered ? 'java-play' : 'java-play-first-column', reason: session };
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

// Bounded read-only observation of the browser's actual Wisp stream. Never
// export ports, packet contents, position, server title, player data, or URL.
const FRAME_LIMIT = 16 * 1024;
function readVarInt(bytes, start = 0) {
  let value = 0;
  for (let i = 0; i < 5; ++i) {
    if (start + i >= bytes.length) return null;
    const byte = bytes[start + i];
    if (i === 4 && byte > 0x0f) throw new Error('invalid Java VarInt');
    value |= (byte & 0x7f) << (i * 7);
    if (!(byte & 0x80)) return [value, start + i + 1];
  }
  throw new Error('invalid Java VarInt');
}
function feedFrames(pending, bytes, accept) {
  if (pending.length + bytes.length > FRAME_LIMIT) throw new Error('Java observation frame cap');
  pending = Buffer.concat([pending, bytes]);
  for (;;) {
    const header = readVarInt(pending);
    if (!header) return pending;
    const [length, prefix] = header;
    if (length <= 0 || length > FRAME_LIMIT) throw new Error('invalid Java frame length');
    if (pending.length < prefix + length) return pending;
    if (accept(pending.subarray(prefix, prefix + length)) === false) return Buffer.alloc(0);
    pending = pending.subarray(prefix + length);
  }
}

function observationWire(evidence) {
  let loginPending = Buffer.alloc(0);
  let clientPending = Buffer.alloc(0);
  let negotiated = null;
  let clientFrames = 0;
  let sawInitialPose = false;
  let armed = false;
  let lastPosition;
  const counts = {
    movement: 0, horizontalCollisions: 0, keepAlive: 0, teleports: 0,
    playerLoaded: 0, voluntaryClose: 0, writePending: false, anomaly: false,
  };
  function handle(body) {
    // Handshake and Login Start are always sent before server compression.
    if (clientFrames++ < 2) return;
    if (negotiated?.mode === 'threshold') {
      const expanded = readVarInt(body);
      if (!expanded || expanded[0] < 0 || expanded[0] > FRAME_LIMIT) throw new Error('invalid Java compression length');
      const data = body.subarray(expanded[1]);
      body = expanded[0] ? inflateSync(data, { maxOutputLength: expanded[0] }) : data;
      if (expanded[0] && body.length !== expanded[0]) throw new Error('invalid expanded length');
    }
    // The single-world observer accepts and counts the readiness signal even
    // if it arrives before pixels are sampled to arm movement observation.
    // Unlike the dedicated synthetic test, this does not infer dimension epochs.
    if (body[0] === 0x1f && body.length === 34 && !(body[33] & ~3)) sawInitialPose = true;
    if (body[0] === 0x2c) {
      if (body.length !== 1 || !sawInitialPose || ++counts.playerLoaded !== 1)
        throw new Error('invalid or repeated Player Loaded');
      return;
    }
    if (!armed) return;
    // Explicit non-mutating Play sends supported by the observer. No action,
    // item selection, container, resource, chat, or transfer writes.
    switch (body[0]) {
      case 0x00: if (body.length >= 2 && body.length <= 6) { ++counts.teleports; return; } break;
      case 0x0b: if (body.length === 5) return; break; // chunk batch ack
      case 0x2d: if (body.length === 5) return; break; // pong
      case 0x1c:
        if (body.length === 9) { ++counts.keepAlive; return; }
        break;
      case 0x1f: {
        if (body.length !== 34 || (body[33] & ~3)) break;
        const position = [1, 9, 17].map(at => body.readDoubleBE(at));
        if (!position.every(Number.isFinite)) break;
        if (Math.abs(position[0] - lastPosition[0]) > 0.0001 ||
            Math.abs(position[2] - lastPosition[2]) > 0.0001) ++counts.movement;
        if (body[33] & 2) ++counts.horizontalCollisions;
        lastPosition = position;
        return;
      }
    }
    throw new Error('out-of-scope Play write');
  }
  return {
    counts,
    get javaCompression() { return negotiated; },
    arm(position) {
      if (!Array.isArray(position) || position.length !== 3 || !position.every(Number.isFinite))
        throw new Error('invalid rendered spawn position');
      lastPosition = position;
      armed = true;
    },
    received(body) {
      inspectWisp(body, evidence);
      if (Buffer.isBuffer(body) && body.length === 9 && body[0] === 3 &&
          body.readUInt32LE(1) === 1 && body.readUInt32LE(5) > 0) counts.writePending = false;
      if (negotiated || !Buffer.isBuffer(body) || body.length < 6 || body[0] !== 2 || body.readUInt32LE(1) !== 1) return;
      try {
        loginPending = feedFrames(loginPending, body.subarray(5), frame => {
          if (frame[0] === 3) {
            const threshold = readVarInt(frame, 1);
            if (!threshold || threshold[1] !== frame.length) throw new Error('invalid compression negotiation');
            negotiated = threshold[0] < 0 ? { mode: 'explicitly-disabled' } : { mode: 'threshold', threshold: threshold[0] };
            return false;
          }
          if (frame[0] === 2) {
            negotiated = { mode: 'uncompressed' }; // Login success without Set Compression.
            return false;
          }
        });
      } catch { counts.anomaly = true; }
    },
    sent(body) {
      if (!Buffer.isBuffer(body) || body.length < 6 || body.readUInt32LE(1) !== 1) { counts.anomaly = true; return; }
      if (body.equals(Buffer.from([4, 1, 0, 0, 0, 2]))) { ++counts.voluntaryClose; return; }
      if (body[0] !== 2) return;
      counts.writePending = true;
      try { clientPending = feedFrames(clientPending, body.subarray(5), handle); }
      catch { counts.anomaly = true; }
    },
  };
}

async function observeOperator({ context, relay, origin, evidence, duration, synthetic, requireWallCollision, unexpected }) {
  const { PNG } = await import('pngjs');
  const observations = [];
  const timeout = () => new Promise(resolve => setTimeout(resolve, 20));
  // One full observation and one short fresh independently rendered join/
  // movement proof. Both make a verified voluntary stop.
  for (const [index, ms] of [duration, RECONNECT_MS].entries()) {
    let stage = index ? 'fresh-reconnect' : 'observe-first-column';
    let reason = 'did not render a supported non-uniform terrain frame';
    let page;
    let wrongSocket = false;
    const transportEvidence = { greeting: false, backendConnected: false, playRendered: false };
    try {
      page = await context.newPage();
      const wire = observationWire(transportEvidence);
      let resolveWsClose;
      const closed = new Promise(resolve => { resolveWsClose = resolve; });
      let socketCount = 0;
      page.on('pageerror', () => { wrongSocket = true; });
      page.on('websocket', socket => {
        if (socket.url() !== relay.url) { wrongSocket = true; return; }
        ++socketCount;
        socket.on('framereceived', ({ payload }) => {
          wire.received(payload);
          evidence.greeting ||= transportEvidence.greeting;
          evidence.backendConnected ||= transportEvidence.backendConnected;
        });
        socket.on('framesent', ({ payload }) => wire.sent(payload));
        socket.once('close', resolveWsClose);
      });
      await page.goto(origin, { timeout: 4000 });
      await within(page.evaluate(async ({ endpoint, username, duration }) => {
        const bindings = await import('/pkg/radio_rust_web.js');
        await bindings.default();
        // Collect an aggregate of distinct actual cached remesh markers
        // without exporting coordinates or any world data. Limit it even
        // during a long observation on an operator-owned disposable world.
        const cap = 256;
        const state = { settled: false, value: null, distinctMeshedColumns: 0, meshCountCapped: false };
        const canvas = document.querySelector('#game');
        const locations = new Set();
        const sample = value => {
          if (!value) return;
          if (value.length > cap * 24) { state.meshCountCapped = true; return; }
          for (const marker of value.split(';')) {
            if (!/^-?\d{1,10},-?\d{1,10}$/.test(marker) || locations.has(marker)) continue;
            if (locations.size === cap) { state.meshCountCapped = true; break; }
            locations.add(marker);
          }
          state.distinctMeshedColumns = locations.size;
        };
        const attribute = 'data-terrain-remeshed-columns';
        const observeMeshes = records => {
          for (const record of records) sample(record.oldValue);
          sample(canvas.getAttribute(attribute));
        };
        const observer = new MutationObserver(observeMeshes);
        observer.observe(canvas, { attributes: true, attributeOldValue: true, attributeFilter: [attribute] });
        const finishMeshes = () => {
          observeMeshes(observer.takeRecords());
          observer.disconnect();
          locations.clear();
        };
        const handle = bindings.probe_wisp_local_observe(endpoint, username, duration);
        globalThis.radioObserve = { handle, state };
        handle.done.then(value => {
          finishMeshes();
          state.settled = true;
          state.value = value;
        }, error => {
          finishMeshes();
          state.settled = true;
          state.error = String(error instanceof Error ? error.message : error).slice(0, 256);
        });
      }, { endpoint: relay.url, username: USERNAME, duration: ms }), 5000);
      // Poll from Node rather than using browser-side string evaluation;
      // Chromium's restrictive CSP deliberately denies unsafe-eval.
      let firstFrame = false;
      const renderDeadline = performance.now() + 8000;
      while (!firstFrame && performance.now() < renderDeadline) {
        const status = await page.evaluate(() => {
          const canvas = document.querySelector('#game');
          const ready = canvas?.dataset.terrainSource === 'synthetic-network' &&
            canvas?.dataset.fixtureRenderActive === 'true' && Number(canvas.dataset.frame) > 0 &&
            Number(canvas.dataset.vertices) > 0 && document.querySelector('#status')?.dataset.renderer === 'webgl2';
          return { ...globalThis.radioObserve.state, ready };
        });
        if (status.settled) return { ok: false, ...classifier(status.error, transportEvidence), observations };
        if (status.ready)
          firstFrame = renderProof(PNG.sync.read(await page.locator('#game').screenshot({ timeout: 1500 })));
        if (!firstFrame) await timeout();
      }
      if (!firstFrame) throw new Error(reason);
      transportEvidence.playRendered = true;
      stage = 'observe-transport-scope';
      reason = 'unexpected browser routing or socket count';
      if (socketCount !== 1 || wrongSocket || unexpected()) throw new Error(reason);
      stage = 'observe-framing';
      reason = 'no independently observed Java login framing mode on this WebSocket';
      if (!wire.javaCompression || wire.counts.anomaly) throw new Error(reason);
      stage = 'observe-spawn';
      reason = 'could not establish a finite rendered position baseline';
      wire.arm(await page.locator('#game').evaluate(canvas =>
        canvas.dataset.camera?.split(';')[0].split(',').map(Number)));

      stage = 'observe-movement';
      reason = 'no new finite outbound position from trusted movement on loaded terrain';
      async function nudge() {
        const from = wire.counts.movement;
        const corrections = wire.counts.teleports;
        await page.locator('#game').focus({ timeout: 2000 });
        await page.keyboard.down('w');
        try {
          const deadline = performance.now() + 2000;
          while (wire.counts.movement <= from && !wire.counts.anomaly && performance.now() < deadline) await timeout();
        } finally {
          await page.keyboard.up('w');
        }
        if (wire.counts.movement <= from || wire.counts.teleports !== corrections || wire.counts.anomaly)
          throw new Error(reason);
      }
      await nudge();
      // Count the requested duration after a displayed column and verified
      // movement, not while compiling, booting, or connecting.
      const started = performance.now();
      const heartbeat = wire.counts.keepAlive;
      stage = 'observe-sustained-play';
      reason = 'session did not stay live, or no post-join Java heartbeat reply was observed';
      while (performance.now() - started < ms) {
        const remaining = ms - (performance.now() - started);
        await new Promise(resolve => setTimeout(resolve, Math.min(250, Math.max(1, remaining))));
        const snapshot = await page.evaluate(() => globalThis.radioObserve.state);
        if (snapshot.settled) return { ok: false, ...classifier(snapshot.error, transportEvidence), observations };
        if (wire.counts.anomaly || wrongSocket || unexpected()) throw new Error(reason);
      }
      if (index === 0 && wire.counts.keepAlive <= heartbeat) throw new Error(reason);
      let wallCollision;
      if (requireWallCollision) {
        // An operator must explicitly opt in and prepare a disposable flat
        // walking lane facing a nearby wall. This is W only, never an action.
        stage = 'observe-wall-collision';
        reason = 'bounded held W produced no new horizontal-collision flag and matching canvas state';
        const before = wire.counts.horizontalCollisions;
        const movementBefore = wire.counts.movement;
        const corrections = wire.counts.teleports;
        const canvas = page.locator('#game');
        await canvas.focus({ timeout: 2000 });
        await page.keyboard.down('w');
        try {
          const deadline = performance.now() + WALL_HOLD_MS;
          while (!wire.counts.anomaly && wire.counts.teleports === corrections && performance.now() < deadline) {
            const remaining = Math.max(1, Math.min(150, Math.ceil(deadline - performance.now())));
            if (wire.counts.horizontalCollisions > before &&
                await canvas.getAttribute('data-collision', { timeout: remaining }) === 'blocked') {
              wallCollision = { horizontalCollisionReports: wire.counts.horizontalCollisions - before };
              break;
            }
            await timeout();
          }
        } finally {
          await page.keyboard.up('w');
        }
        if (!wallCollision || wire.counts.movement <= movementBefore || wire.counts.anomaly ||
            wire.counts.teleports !== corrections) throw new Error(reason);
      } else {
        stage = 'observe-movement';
        reason = 'second trusted movement did not travel through the still-live connection';
        await nudge();
      }
      const elapsed = Math.floor(performance.now() - started);

      stage = 'observe-teardown';
      reason = 'no voluntary Wisp CLOSE or renderer remained mounted';
      await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      const drainDeadline = performance.now() + 1500;
      while (wire.counts.writePending && performance.now() < drainDeadline) await timeout();
      if (wire.counts.writePending) throw new Error(reason);
      const finalState = await within(page.evaluate(async () => {
        const { handle, state } = globalThis.radioObserve;
        handle.stop();
        try { await handle.done; } catch {}
        return { ...state, rendererActive: document.querySelector('#game')?.dataset.fixtureRenderActive };
      }), 4000);
      await within(closed, 4000);
      const relayIdle = await within(relay.waitForIdle(), 2000);
      if (!relayIdle.orderlyTcp) {
        reason = 'local TCP relay did not observe an orderly FIN in both directions';
        throw new Error(reason);
      }
      if (finalState.value !== OBSERVE_OK || finalState.rendererActive !== 'false' ||
          wire.counts.voluntaryClose !== 1 || wire.counts.anomaly || socketCount !== 1 ||
          wrongSocket || unexpected() || !transportEvidence.greeting || !transportEvidence.backendConnected) throw new Error(reason);
      observations.push({
        stage: index ? 'fresh-reconnect' : 'sustained-play',
        observedMs: elapsed, movementReports: wire.counts.movement, heartbeatReplies: wire.counts.keepAlive,
        playerLoadedAcks: wire.counts.playerLoaded,
        voluntaryClose: true, orderlyTcp: true, javaCompression: wire.javaCompression,
        cachedMesh: { distinctColumns: finalState.distinctMeshedColumns, countCapped: finalState.meshCountCapped },
        ...(wallCollision ? { wallCollision } : {}),
      });
    } catch {
      // A peer can disconnect between the processing, movement, and drain
      // checks. Keep proven terminal variants instead of masking them with
      // the current wait stage; never print the reason/payload itself.
      if (page && !wrongSocket && !unexpected()) {
        const result = await within(page.evaluate(() => globalThis.radioObserve?.state), 400).catch(() => null);
        if (result?.settled && result.error) {
          const ending = classifier(result.error, transportEvidence);
          if (ending.termination) return { ok: false, ...ending, observations };
        }
      }
      return { ok: false, stage, reason, observations };
    } finally {
      await page?.close();
    }
  }
  return {
    ok: true, stage: 'observe-reconnect', observations,
    result: synthetic ? 'short synthetic observation and fresh reconnect; no real server tested'
      : 'bounded read-only loopback observation and fresh reconnect; no multiplayer parity verified',
  };
}

export async function runOperatorSmoke(options) {
  const { backendPort, authorized, mode = 'configuration', observationMs, syntheticObservationMs,
    requireWallCollision = false } = options ?? {};
  validate({ backendPort, authorized, mode, observationMs, requireWallCollision });
  const synthetic = syntheticObservationMs !== undefined;
  if (synthetic && (mode !== 'observe' || observationMs !== undefined || !Number.isSafeInteger(syntheticObservationMs) ||
      syntheticObservationMs < 1000 || syntheticObservationMs > 5000)) {
    throw new Error('Short synthetic observations are programmatic only and must be 1000..5000 milliseconds.');
  }
  const duration = syntheticObservationMs ?? observationMs ?? OBSERVE_MIN_MS;
  const evidence = {
    mode, route: 'loopback Wisp v1 → Java TCP', attemptedProtocol: 776,
    greeting: false, backendConnected: false, browser: null, artifacts: null,
  };
  if (mode === 'observe') {
    evidence.requestedObservationMs = duration;
    if (requireWallCollision) evidence.requestedWallCollision = true;
  }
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
    relay = await startLocalWispRelay({
      backendPort, originPort: port, idleMs: mode === 'observe' ? 60_000 : 10_000,
      maxSessionMs: mode === 'observe' ? duration + 20_000 : 15_000,
    });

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
    if (mode === 'observe') {
      outcome = await observeOperator({
        context, relay, origin, evidence, duration, synthetic, requireWallCollision, unexpected: () => unexpected,
      });
      return { ...evidence, ...outcome };
    }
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
