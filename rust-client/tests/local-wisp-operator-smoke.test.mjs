import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { deflateSync } from 'node:zlib';
import { parseOperatorArgs, runOperatorSmoke } from './local-wisp-operator-smoke.mjs';
import { startLocalWispTcpPeer } from './local-wisp-tcp-peer.mjs';
import { createLoginPeer, expectedTrace } from './login-relay-peer.mjs';
import { fixtureChunk, fixtureOverworldDimension } from './network-terrain-peer.mjs';

const command = fileURLToPath(new URL('./local-wisp-operator-smoke.mjs', import.meta.url));

function invoke(args) {
  return new Promise((resolve, reject) => {
    execFile(process.execPath, [command, ...args], { timeout: 22_000, maxBuffer: 8192 }, (error, stdout, stderr) => {
      if (error && typeof error.code !== 'number') reject(error);
      else resolve({ status: error?.code ?? 0, stdout, stderr });
    });
  });
}

test('operator CLI requires explicit consent and a single numeric port before any setup', async () => {
  for (const args of [
    [], ['--backend-port', '25565'], ['--authorized-disposable-backend'],
    ['--authorized-disposable-backend', '--backend-port', '127.0.0.1:25565'],
    ['--authorized-disposable-backend', '--backend-port', '0'],
    ['--authorized-disposable-backend', '--backend-port', '65536'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'interactive'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'observe', '--observe-ms', '1200'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'observe', '--observe-ms', '299999'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'observe', '--observe-ms', '600001'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'terrain', '--observe-ms', '300000'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--require-wall-collision'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--mode', 'terrain', '--require-wall-collision'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--backend-host', 'localhost'],
    ['--authorized-disposable-backend', '--backend-port', '25565', '--backend-port', '25566'],
  ]) {
    const result = await invoke(args);
    assert.equal(result.status, 2);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /Usage:/);
  }
  const help = await invoke(['--help']);
  assert.equal(help.status, 0);
  assert.match(help.stdout, /--authorized-disposable-backend/);
  await assert.rejects(runOperatorSmoke({ backendPort: 25565 }), /Explicit authorization/);
  const parse = (...rest) => parseOperatorArgs(['--authorized-disposable-backend', '--backend-port', '25565',
    '--mode', 'observe', ...rest]);
  assert.deepEqual(parse(), { mode: 'observe', authorized: true, backendPort: 25565 });
  assert.equal(parse('--observe-ms', '300000').observationMs, 300000);
  assert.equal(parse('--require-wall-collision').requireWallCollision, true);
  await assert.rejects(runOperatorSmoke({
    backendPort: 25565, authorized: true, mode: 'observe', syntheticObservationMs: 8000,
  }), /Short synthetic observations/);
});

// Opt-in only for the automated browser suite/verification. Even then this
// test selects its own ephemeral synthetic backend; no operator target is used.
const packaged = process.env.RADIO_TEST_OPERATOR_SMOKE === '1';

test('packaged operator harness reports configuration or first pixels via synthetic TCP only',
  { skip: !packaged, timeout: 35_000 }, async t => {
    for (const mode of ['configuration', 'terrain']) {
      const backend = await startLocalWispTcpPeer({ mode });
      try {
        const report = await runOperatorSmoke({ backendPort: backend.port, authorized: true, mode });
        assert.equal(report.ok, true, JSON.stringify(report));
        assert.equal(report.mode, mode);
        assert.equal(report.attemptedProtocol, 776);
        assert.equal(report.greeting, true);
        assert.equal(report.backendConnected, true);
        assert.match(report.browser, /^Chromium /);
        for (const hash of Object.values(report.artifacts)) assert.match(hash, /^[0-9a-f]{64}$/);
        assert.equal(report.stage, mode === 'terrain' ? 'first-column-render' : 'java-configuration');
        assert.equal(backend.connections.length, 1);
        await backend.connections[0].closed;
        assert.equal(backend.connections[0].complete, true);
        assert.equal(backend.connections[0].error, null);
      } finally {
        await backend.close();
      }
    }
  });

test('synthetic backend closing before login makes CLI exit 1 with a bounded failure report',
  { skip: !packaged, timeout: 26_000 }, async t => {
    const sockets = new Set();
    let accepted = 0;
    const peer = createServer(socket => {
      ++accepted;
      sockets.add(socket);
      socket.on('error', () => {});
      socket.on('close', () => sockets.delete(socket));
      socket.once('data', () => socket.end());
    });
    peer.listen(0, '127.0.0.1');
    await once(peer, 'listening');
    t.after(() => new Promise(resolve => {
      for (const socket of sockets) socket.destroy();
      peer.close(resolve);
    }));
    const result = await invoke(['--backend-port', String(peer.address().port), '--authorized-disposable-backend']);
    assert.equal(result.stderr, '');
    assert.equal(result.status, 1, result.stdout);
    const report = JSON.parse(result.stdout);
    assert.equal(report.ok, false);
    assert.equal(report.stage, 'java-exchange', result.stdout);
    assert.equal(report.backendConnected, true);
    assert.equal(accepted, 1);
  });

// A disposable marker to prove that neither valid nor bad components leak.
const privateDisconnectReason = 'Synthetic secret reason for disconnect';
const thresholds = new Map([
  ['/compression-mixed', 8], ['/compression-zero', 0], ['/uncompressed', null],
]);

function frameForMode(body, mode) {
  assert.ok(thresholds.has(mode));
  const threshold = thresholds.get(mode);
  const payload = threshold === null ? body : body.length < threshold
    ? Buffer.concat([Buffer.from([0]), body])
    : Buffer.concat([Buffer.from([body.length]), deflateSync(body)]);
  assert.ok(body.length < 128 && payload.length < 128, 'synthetic helper only writes short frames');
  return Buffer.concat([Buffer.from([payload.length]), payload]);
}

function playDisconnect(kind, mode) {
  const literal = Buffer.from(privateDisconnectReason, 'ascii');
  const len = Buffer.alloc(2);
  len.writeUInt16BE(literal.length + Number(kind === 'malformed'));
  const body = kind === 'compound' ? Buffer.concat([
    Buffer.from([0x20, 10, 8, 0, 4]), Buffer.from('text'), len, literal, Buffer.from([0]),
  ]) : Buffer.concat([Buffer.from([0x20, 8]), len, literal]);
  return frameForMode(body, mode);
}

function lightMask(indices) {
  const word = Buffer.alloc(8);
  let bits = 0n;
  for (const index of indices) bits |= 1n << BigInt(index);
  word.writeBigUInt64BE(bits);
  return Buffer.concat([Buffer.from([1]), word]);
}

function lightArrays(values) {
  return Buffer.concat([
    Buffer.from([values.length]),
    ...values.map(value => Buffer.concat([Buffer.from([0x80, 0x10]), Buffer.alloc(2048, value)])),
  ]);
}

function litStockColumn(invalidPadding) {
  // Protocol 776 uses four VarInt-counted big-endian BitSets. With 24
  // terrain sections, light index 0 is lower padding; terrain y=0 is index
  // 5, and light index 25 is upper padding. Index 26 is out of bounds.
  const column = fixtureChunk(fixtureOverworldDimension);
  assert.deepEqual(column.subarray(-6), Buffer.alloc(6), 'fixture has six empty lighting fields');
  return Buffer.concat([
    column.subarray(0, -6),
    lightMask([0, 5, 25]), // sky arrays, in increasing index order
    lightMask([5]), // block array at surface
    lightMask([1]),
    lightMask(invalidPadding ? [0, 25, 26] : [0, 25]),
    lightArrays([0x11, 0xbb, 0xff]),
    lightArrays([0x33]),
  ]);
}

async function liveSyntheticTcp(t, {
  closeEarly = false, soak = false, disconnect = null, withholdFin = false,
  modes = ['/compression-mixed', '/compression-mixed'], splitLogin = false, dimension, stockLighting = null, stockAdjacent = false,
} = {}) {
  const connections = [];
  const errors = [];
  // This peer actively sends heartbeats during stationary Play, independently
  // of browser movement or the 1.5-second synthetic observation clock.
  const body = Buffer.alloc(9);
  body[0] = 0x2c;
  body.writeBigInt64BE(-0x4312ab1098765432n, 1);
  const peerServer = createServer({ allowHalfOpen: withholdFin }, socket => {
    if (socket.remoteAddress !== '127.0.0.1' || connections.length >= 2) return socket.destroy();
    socket.setNoDelay(true);
    let total = 0;
    let heartbeats = 0;
    let sentTermination = false;
    let finishTimer;
    let loginParts = 0;
    const loginTimers = [];
    const mode = modes[connections.length];
    const heartbeat = frameForMode(body, mode);
    const write = bytes => { if (!socket.destroyed && !socket.writableEnded) socket.write(bytes); };
    const peer = createLoginPeer(mode, 25565, bytes => {
      if (!splitLogin || peer.trace.length !== 2) { write(bytes); return; }
      // The peer emits two negotiated-compression fragments, or three raw
      // fragments that split the multi-byte login-success length. Schedule them
      // as separate TCP writes, including the initial Set Compression + prefix.
      const part = loginParts++;
      assert.ok(part < 3);
      loginTimers.push(setTimeout(() => write(bytes), part * 35));
    }, 'radio-fixture.invalid', true, true, true, stockLighting || stockAdjacent ? sendBody => {
      assert.equal(dimension, fixtureOverworldDimension);
      sendBody(Buffer.from([0x0c])); // Chunk Batch Start
      const first = stockLighting ? litStockColumn(stockLighting === 'extra-bit') : fixtureChunk(dimension);
      sendBody(first);
      if (stockAdjacent) {
        const east = Buffer.from(first);
        east.writeInt32BE(1, 1); // Same verified full-height layout, distinct neighboring x coordinate.
        sendBody(east);
      }
      sendBody(Buffer.from([0x0b, stockAdjacent ? 2 : 1])); // One real Java batch for both columns.
    } : undefined, dimension);
    let sawFin = false;
    socket.once('end', () => {
      sawFin = true;
      if (withholdFin) clearInterval(interval);
    });
    const closed = new Promise(resolve => socket.once('close', hadError => resolve({ hadError, sawFin })));
    const soakConnection = soak && connections.length === 0;
    connections.push({
      socket, peer, closed, get sawFin() { return sawFin; },
      get heartbeats() { return heartbeats; }, get loginParts() { return loginParts; },
    });
    const interval = setInterval(() => {
      if (peer.trace.at(-1) !== 'play-spawn-position') return;
      ++heartbeats;
      write(heartbeat);
      if (soakConnection && (heartbeats === 1 || heartbeats % 12 === 0)) {
        console.log('Synthetic Wisp soak heartbeat checkpoint:', {
          utc: new Date().toISOString(), sent: heartbeats, replies: peer.playPongs,
        });
      }
    }, soakConnection ? 5000 : 220);
    socket.setTimeout(11_000, () => socket.destroy());
    socket.once('close', () => {
      clearInterval(interval);
      clearTimeout(finishTimer);
      for (const timer of loginTimers) clearTimeout(timer);
    });
    socket.on('error', error => errors.push(error.message));
    socket.on('data', bytes => {
      try {
        total += bytes.length;
        assert.ok(total <= 16 * 1024, 'test TCP input cap');
        peer.receive(bytes, true);
        if ((closeEarly || disconnect) && !sentTermination && peer.movement.length >= 1 && peer.playPongs >= 2) {
          sentTermination = true;
          clearInterval(interval);
          if (!disconnect) socket.end();
          else {
            const packet = playDisconnect(disconnect, mode);
            write(packet.subarray(0, 3));
            // Intentionally split the compressed Java frame before closing.
            finishTimer = setTimeout(() => { if (!socket.destroyed) socket.end(packet.subarray(3)); }, 30);
          }
        }
      } catch (error) {
        errors.push(error.message);
        socket.destroy();
      }
    });
  });
  peerServer.listen(0, '127.0.0.1');
  await once(peerServer, 'listening');
  t.after(() => new Promise(resolve => {
    for (const { socket } of connections) socket.destroy();
    peerServer.close(resolve);
  }));
  return { port: peerServer.address().port, connections, errors };
}

test('read-only observation proves trusted W and independent Play heartbeats on both actual synthetic TCP joins',
  { skip: !packaged, timeout: 35_000 }, async t => {
    const { port, connections, errors } = await liveSyntheticTcp(t);
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
    });
    assert.equal(report.ok, true, JSON.stringify({report, errors}));
    assert.equal(report.stage, 'observe-reconnect');
    assert.equal(report.requestedObservationMs, 1600);
    assert.match(report.result, /synthetic.*no real server tested/);
    assert.equal(report.observations.length, 2);
    assert.equal(connections.length, 2);
    for (const [i, { peer, closed, heartbeats }] of connections.entries()) {
      assert.deepEqual(await closed, { hadError: false, sawFin: true });
      const evidence = report.observations[i];
      assert.equal(evidence.stage, i ? 'fresh-reconnect' : 'sustained-play');
      assert.ok(evidence.observedMs >= (i ? 1500 : 1600));
      assert.ok(evidence.movementReports >= 2 && peer.movement.length >= 2, 'wire movement is required on each TCP peer');
      assert.ok(peer.movement.at(-1).z < peer.movement[0].z, 'trusted W must advance actual positions');
      assert.ok(evidence.heartbeatReplies > 0 && heartbeats >= 2 && peer.playPongs >= 2);
      assert.ok(evidence.voluntaryClose && evidence.orderlyTcp);
      assert.deepEqual(peer.trace, expectedTrace('/compression-mixed', true));
      assert.deepEqual(peer.actions, []);
      assert.deepEqual(peer.selections, []);
      assert.equal(peer.swung + peer.entityAttacks + peer.entitySwings, 0);
    }
    assert.deepEqual(errors, []);
  });


test('actual Wisp reconnect renegotiates independent threshold-zero and raw Java streams',
  { skip: !packaged, timeout: 20_000 }, async t => {
    const modes = ['/compression-zero', '/uncompressed'];
    const { port, connections, errors } = await liveSyntheticTcp(t, { modes, splitLogin: true });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
    });
    assert.equal(report.ok, true, JSON.stringify({ report, errors }));
    assert.match(report.result, /synthetic.*no real server tested/);
    assert.equal(report.stage, 'observe-reconnect');
    assert.deepEqual(report.observations.map(item => item.javaCompression),
      [{ mode: 'threshold', threshold: 0 }, { mode: 'uncompressed' }]);
    assert.equal(connections.length, 2);
    for (const [index, { peer, closed, loginParts }] of connections.entries()) {
      assert.deepEqual(await closed, { hadError: false, sawFin: true });
      const proof = report.observations[index];
      assert.equal(loginParts, index ? 3 : 2);
      assert.deepEqual(peer.trace, expectedTrace(modes[index], true));
      assert.ok(proof.heartbeatReplies >= 1 && peer.playPongs >= 2, 'both formats must carry actual TCP heartbeat replies');
      assert.ok(proof.movementReports >= 2 && peer.movement.length >= 2 &&
        peer.movement.at(-1).z < peer.movement[0].z, 'actual W movement required in both modes');
      assert.ok(proof.voluntaryClose && proof.orderlyTcp);
      assert.deepEqual(peer.actions, []);
      assert.deepEqual(peer.selections, []);
      assert.equal(peer.swung + peer.entityAttacks + peer.entitySwings, 0);
    }
    assert.deepEqual(errors, []);
  });

// The known stock-height column places the visible wall at y=1..3 rather
// than at its section-local index (which would misplace the world by 64).
function assertStockWall(peer) {
  assert.equal(peer.chunkAcks, 1, 'each stock-height column batch must be acknowledged');
  assert.equal(peer.playerLoadedAcks, 1, 'each fresh stock-height join reports Player Loaded once');
  const first = peer.movement[0];
  const hit = peer.movement.find(({ collided }) => collided);
  assert.ok(first && first.z > 9, 'first move precedes the controlled stone wall');
  // Wall face z=8 and radius=.30. Wisp rejects a penetrant integration step of
  // at most .20; it does not necessarily snap to the exact contact plane.
  const contact = 8.3;
  assert.ok(hit && hit.z >= contact - 0.001 && hit.z <= contact + 0.20 + 0.001,
    'blocked feet must stay outside the stock-height wall, within one integration step');
  assert.ok(peer.movement.every(({ x, y, z }) =>
    Math.abs(x - 8) < 0.001 && Math.abs(y - 1) < 0.0003 && z >= contact - 0.001),
  'actual wire feet stay on the grass floor and never cross the wall');
  assert.ok(Math.abs(peer.movement.at(-1).z - hit.z) < 0.001, 'release leaves the same supported blocked position');
}

test('explicit read-only wall probe confirms y=1 footing and blocking on both stock-height synthetic joins',
  { skip: !packaged, timeout: 20_000 }, async t => {
    assert.deepEqual(fixtureOverworldDimension, { minY: -64, height: 384 });
    const { port, connections, errors } = await liveSyntheticTcp(t, { dimension: fixtureOverworldDimension });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
      requireWallCollision: true,
    });
    assert.equal(report.ok, true, JSON.stringify({ report, errors }));
    assert.equal(report.requestedWallCollision, true);
    assert.equal(report.stage, 'observe-reconnect');
    assert.match(report.result, /synthetic.*no real server tested/);
    assert.equal(connections.length, 2);
    for (const [i, { peer, closed }] of connections.entries()) {
      assert.deepEqual(await closed, { hadError: false, sawFin: true });
      assertStockWall(peer);
      const result = report.observations[i];
      assert.ok(result.wallCollision.horizontalCollisionReports >= 1 && result.voluntaryClose && result.orderlyTcp);
      assert.equal(result.playerLoadedAcks, 1, 'actual Wisp stream observed one empty Player Loaded');
      assert.deepEqual(peer.actions, []);
      assert.deepEqual(peer.selections, []);
      assert.equal(peer.swung + peer.entityAttacks + peer.entitySwings, 0, 'no mutation packets');
    }
    assert.deepEqual(errors, []);
  });

test('stock-height nonempty padded sky and block lighting reaches real Wisp Play on both synthetic joins',
  { skip: !packaged, timeout: 20_000 }, async t => {
    const { port, connections, errors } = await liveSyntheticTcp(t, {
      dimension: fixtureOverworldDimension, stockLighting: 'valid',
    });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
    });
    assert.equal(report.ok, true, JSON.stringify({ report, errors }));
    assert.equal(report.stage, 'observe-reconnect');
    assert.match(report.result, /synthetic.*no real server tested/);
    assert.equal(connections.length, 2);
    assert.equal(report.observations.length, 2);
    for (const [i, { peer, closed }] of connections.entries()) {
      assert.deepEqual(await closed, { hadError: false, sawFin: true });
      assert.equal(peer.chunkAcks, 1);
      assert.deepEqual(peer.trace, expectedTrace('/compression-mixed', true));
      assert.ok(peer.movement.length >= 2 && peer.playPongs >= 2);
      assert.ok(peer.movement.every(({ y }) => Math.abs(y - 1) < 0.0003));
      assert.ok(report.observations[i].movementReports >= 2 && report.observations[i].orderlyTcp);
      assert.deepEqual(peer.actions, []);
      assert.deepEqual(peer.selections, []);
      assert.equal(peer.swung + peer.entityAttacks + peer.entitySwings, 0);
    }
    assert.deepEqual(errors, []);
  });

test('a two-column stock-height Wisp batch produces two distinct cached meshes on each fresh synthetic join',
  { skip: !packaged, timeout: 20_000 }, async t => {
    const { port, connections, errors } = await liveSyntheticTcp(t, {
      dimension: fixtureOverworldDimension, stockAdjacent: true,
    });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
    });
    assert.equal(report.ok, true, JSON.stringify({ report, errors }));
    assert.equal(report.stage, 'observe-reconnect');
    assert.match(report.result, /synthetic.*no real server tested/);
    assert.equal(report.observations.length, 2);
    assert.equal(connections.length, 2);
    for (const [i, { peer, closed }] of connections.entries()) {
      assert.deepEqual(await closed, { hadError: false, sawFin: true });
      assert.equal(peer.chunkAcks, 1, 'one batch acknowledgement for two stock columns');
      assert.deepEqual(peer.trace, expectedTrace('/compression-mixed', true));
      assert.deepEqual(report.observations[i].cachedMesh, { distinctColumns: 2, countCapped: false },
        'actual cached mesh must observe both encoded column addresses, not remesh the same address twice');
      assert.ok(peer.movement.length >= 2 && peer.playPongs >= 2);
      assert.ok(peer.movement.every(({ y }) => Math.abs(y - 1) < 0.0003));
      assert.ok(report.observations[i].movementReports >= 2 && report.observations[i].orderlyTcp);
      assert.deepEqual(peer.actions, []);
      assert.deepEqual(peer.selections, []);
      assert.equal(peer.swung + peer.entityAttacks + peer.entitySwings, 0);
    }
    assert.deepEqual(errors, []);
  });

test('one active light mask bit beyond stock padding fails before any Wisp column evidence',
  { skip: !packaged, timeout: 12_000 }, async t => {
    const { port, connections, errors } = await liveSyntheticTcp(t, {
      dimension: fixtureOverworldDimension, stockLighting: 'extra-bit',
    });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
    });
    assert.equal(report.ok, false, JSON.stringify({ report, errors }));
    assert.equal(report.stage, 'java-play-first-column');
    assert.equal(report.reason, 'NetworkChunk');
    assert.deepEqual(report.observations, []);
    assert.equal(connections.length, 1, 'invalid lighting must not permit a second connection');
    const { peer, closed } = connections[0];
    await closed;
    assert.deepEqual(peer.trace, expectedTrace('/compression-mixed', true), 'bootstrap itself was valid');
    assert.equal(peer.chunkAcks, 0);
    assert.deepEqual(peer.movement, []);
    assert.deepEqual(errors, []);
  });

test('packaged operator reports missing peer FIN as teardown failure, never a successful reconnect',
  { skip: !packaged, timeout: 12_000 }, async t => {
    const { port, connections, errors } = await liveSyntheticTcp(t, { withholdFin: true });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 1600,
    });
    assert.equal(report.ok, false, JSON.stringify(report));
    assert.equal(report.stage, 'observe-teardown');
    assert.equal(report.reason, 'local TCP relay did not observe an orderly FIN in both directions');
    assert.deepEqual(report.observations, []);
    assert.equal(connections.length, 1, 'failed drain must not start a second session');
    const { peer, sawFin, socket } = connections[0];
    assert.equal(sawFin, true, 'synthetic backend did receive client-side FIN');
    assert.equal(socket.writableEnded, false, 'synthetic backend intentionally never replied with FIN');
    assert.ok(peer.movement.length >= 2 && peer.playPongs >= 2, 'only drain should fail after actual Play');
    assert.deepEqual(errors, []);
  });

test('upstream EOF after actual movement and heartbeats cannot complete a requested observation',
  { skip: !packaged, timeout: 10_000 }, async t => {
    const { port, connections, errors } = await liveSyntheticTcp(t, { closeEarly: true });
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 3000,
    });
    assert.equal(report.ok, false, JSON.stringify(report));
    assert.equal(report.stage, 'java-exchange');
    assert.equal(report.reason, 'backend closed before probe completion');
    assert.equal(report.termination, 'upstream-eof');
    assert.deepEqual(report.observations, []);
    assert.equal(connections.length, 1, 'premature close cannot reach reconnect');
    const { peer, closed } = connections[0];
    await closed;
    assert.ok(peer.movement.length >= 1 && peer.playPongs >= 2, 'drop must occur during real synthetic Play');
    assert.deepEqual(errors, []);
  });


test('fragmented Play disconnect is structurally verified and redacted, unlike a malformed notice',
  { skip: !packaged, timeout: 15_000 }, async t => {
    for (const disconnect of ['literal', 'compound', 'malformed']) {
      const { port, connections, errors } = await liveSyntheticTcp(t, { disconnect });
      const report = await runOperatorSmoke({
        backendPort: port, authorized: true, mode: 'observe', syntheticObservationMs: 3000,
      });
      assert.equal(report.ok, false, JSON.stringify(report));
      assert.deepEqual(report.observations, []);
      assert.ok(!JSON.stringify(report).includes(privateDisconnectReason), 'no server reason text in reports');
      assert.equal(connections.length, 1, 'protocol disconnect cannot be mistaken for a completed session');
      const { peer, closed } = connections[0];
      await closed;
      assert.ok(peer.movement.length >= 1 && peer.playPongs >= 2, 'disconnect must arrive after actual rendered Play');
      assert.deepEqual(errors, []);
      if (disconnect !== 'malformed') {
        assert.equal(report.stage, 'java-play-disconnect');
        assert.equal(report.termination, 'validated-protocol-disconnect');
        assert.equal(report.reason, 'validated Play disconnect; reason not retained');
      } else {
        assert.equal(report.stage, 'java-play');
        assert.equal(report.termination, undefined);
      }
    }
  });

// Never part of the normal browser CI run. This deliberately waits the actual
// operator minimum using a known ephemeral synthetic TCP peer and no real server.
const fiveMinuteSoak = process.env.RADIO_TEST_OPERATOR_SOAK === '1';
test('five-minute synthetic soak keeps real Chromium Wisp Play and a fresh reconnect',
  { skip: !fiveMinuteSoak, timeout: 350_000 }, async t => {
    assert.deepEqual(fixtureOverworldDimension, { minY: -64, height: 384 });
    const { port, connections, errors } = await liveSyntheticTcp(t, {
      soak: true, dimension: fixtureOverworldDimension,
    });
    const startedUtc = new Date().toISOString();
    console.log('Synthetic stock-height Wisp soak starting (not a real Java server):', startedUtc);
    const report = await runOperatorSmoke({
      backendPort: port, authorized: true, mode: 'observe', observationMs: 300_000, requireWallCollision: true,
    });
    const completedUtc = new Date().toISOString();
    assert.equal(report.ok, true, JSON.stringify({ report, errors }));
    assert.equal(report.requestedObservationMs, 300_000);
    assert.equal(report.stage, 'observe-reconnect');
    assert.equal(report.observations.length, 2);
    assert.equal(connections.length, 2);
    for (const [i, { peer, closed, heartbeats }] of connections.entries()) {
      assert.deepEqual(await closed, { hadError: false, sawFin: true });
      const evidence = report.observations[i];
      assert.equal(evidence.stage, i ? 'fresh-reconnect' : 'sustained-play');
      assert.ok(evidence.observedMs >= (i ? 1500 : 300_000));
      assert.ok(evidence.movementReports >= 2 && peer.movement.length >= 2,
        'two actual W movements on each independent TCP session');
      assert.ok(peer.movement.at(-1).z < peer.movement[0].z);
      assert.ok(evidence.heartbeatReplies >= (i ? 1 : 50) && heartbeats >= (i ? 2 : 50) &&
        peer.playPongs >= (i ? 2 : 50), 'independently timed Java heartbeat replies are required');
      assert.ok(evidence.voluntaryClose && evidence.orderlyTcp && evidence.wallCollision.horizontalCollisionReports >= 1);
      assertStockWall(peer);
      assert.deepEqual(peer.trace, expectedTrace('/compression-mixed', true));
      assert.deepEqual(peer.actions, []);
      assert.deepEqual(peer.selections, []);
      assert.equal(peer.swung + peer.entityAttacks + peer.entitySwings, 0);
    }
    assert.deepEqual(errors, []);
    console.log('Synthetic stock-height Wisp soak completed (not a real Java server):', JSON.stringify({
      startedUtc, completedUtc, dimension: fixtureOverworldDimension, artifacts: report.artifacts, observations: report.observations,
      peerHeartbeatReplies: connections.map(({ peer }) => peer.playPongs),
      peerMovementReports: connections.map(({ peer }) => peer.movement.length),
    }));
  });
