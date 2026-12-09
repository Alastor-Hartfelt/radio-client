// Synthetic no-auth direct EaglerX v5/776 interactive peer. The runner supplies a
// loopback socket, with one receive call per message. No Java TCP framing.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectPlayPeer, directTerrainUsername, expectedDirectPlayTrace } from './direct-play-peer.mjs';
import { fixtureChunk, terrainSpawn } from './network-terrain-peer.mjs';

export const directInteractiveUsername = directTerrainUsername;
export const expectedDirectInteractiveTrace = () => expectedDirectPlayTrace('/terrain');

const cap = 4096;
const movementLimit = 1024;
const heartbeatBase = -0x4312ab1098765432n;

function defaultValidateMovement({ x, y, z }) {
  const [spawnX, spawnY, spawnZ] = terrainSpawn;
  return Math.abs(x - spawnX) < 0.01 && Math.abs(y - spawnY) < 0.001 &&
    z >= 8.29 && z < spawnZ + 0.01;
}

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

export function createDirectInteractivePeer({
  send, column = fixtureChunk, validateMovement = defaultValidateMovement, onPlayMessage = null,
}) {
  assert.equal(typeof send, 'function');
  assert.equal(typeof column, 'function');
  assert.equal(typeof validateMovement, 'function');
  assert.ok(onPlayMessage === null || typeof onPlayMessage === 'function');
  const movement = [];
  let chunkAcks = 0;
  let keepAliveReplies = 0;
  let loaded = false;
  let pendingBatch = false;
  let pendingHeartbeat = null;
  let pendingTeleport = null;
  let nextTeleportId = 301;
  let teleportAcks = 0;
  let closed = null;

  function sendMessage(message) {
    assert.ok(!closed && Buffer.isBuffer(message) && message.length > 0 && message.length <= cap,
      'invalid direct interactive outbound message');
    send(Buffer.from(message));
  }

  function sendColumn() {
    assert.ok(!loaded && !pendingBatch, 'duplicate or outstanding fixture column');
    const body = column();
    assert.ok(Buffer.isBuffer(body) && body.length > 9 && body.length <= cap && body[0] === 0x2d &&
      body.readBigInt64BE(1) === 0n, 'fixture column must be one raw 776 packet at (0,0)');
    pendingBatch = true;
    loaded = true;
    sendMessage(Buffer.from([0x0c])); // Start a chunk batch.
    sendMessage(body);
    sendMessage(Buffer.from([0x0b, 1])); // Finish: one accepted column expected.
  }

  function keepAlive() {
    assert.ok(bootstrap.complete && pendingHeartbeat === null, 'fixture heartbeat already pending or Play not ready');
    pendingHeartbeat = heartbeatBase + BigInt(keepAliveReplies);
    const message = Buffer.alloc(9);
    message[0] = 0x2c;
    message.writeBigInt64BE(pendingHeartbeat, 1);
    sendMessage(message);
  }

  function sendTeleport({ position, yaw = 180, pitch = 0 }) {
    assert.ok(bootstrap.complete && loaded && !pendingBatch && !closed && pendingTeleport === null,
      'fixture teleport requires an active loaded Play stream with no pending teleport');
    assert.ok(Array.isArray(position) && position.length === 3 &&
      position.every(value => Number.isFinite(value) && value >= 0 && value < 16),
    'fixture teleport must stay inside the loaded column and section');
    assert.ok(Number.isFinite(yaw) && Math.abs(yaw) <= 360 &&
      Number.isFinite(pitch) && Math.abs(pitch) <= 90, 'invalid fixture teleport angles');
    assert.ok(nextTeleportId <= 0x7fffffff, 'fixture ran out of teleport IDs');
    const id = nextTeleportId++;
    const idBytes = varint(id);
    const poseFields = Buffer.alloc(60);
    position.forEach((value, axis) => poseFields.writeDoubleBE(value, 8 * axis));
    poseFields.writeFloatBE(yaw, 48);
    poseFields.writeFloatBE(pitch, 52);

    const echo = Buffer.alloc(34);
    echo[0] = 0x1f;
    poseFields.copy(echo, 1, 0, 24);
    poseFields.copy(echo, 25, 48, 56);
    pendingTeleport = { ack: Buffer.concat([Buffer.from([0]), idBytes]), echo, acknowledged: false };
    sendMessage(Buffer.concat([Buffer.from([0x48]), idBytes, poseFields]));
    return id;
  }

  const bootstrap = createDirectPlayPeer({
    mode: '/terrain',
    send(message) {
      if (bootstrap.complete && message[0] === 0x2d) {
        sendColumn();
        keepAlive();
      } else {
        sendMessage(message);
      }
    },
  });

  function receive(message, binary) {
    assert.ok(!closed, 'received a message after clean close');
    if (!bootstrap.complete) return bootstrap.receive(message, binary);
    assert.equal(binary, true, 'expected one binary WebSocket message');
    assert.ok(Buffer.isBuffer(message) && message.length > 0 && message.length <= cap,
      'invalid direct interactive inbound message size');
    switch (message[0]) {
      case 0: // Acknowledge an explicitly sent fixture teleport.
        assert.ok(pendingTeleport && !pendingTeleport.acknowledged, 'unsolicited teleport ACK');
        assert.deepEqual(message, pendingTeleport.ack, 'raw matching fixture teleport ACK');
        pendingTeleport.acknowledged = true;
        break;
      case 0x0b: // Chunk Batch Received, distinct from clientbound Batch Finish.
        assert.ok(pendingBatch, 'unsolicited chunk batch ACK');
        assert.deepEqual(message, Buffer.from([0x0b, 0x40, 0x80, 0, 0]), 'raw 4.0 chunk batch ACK');
        pendingBatch = false;
        ++chunkAcks;
        break;
      case 0x1c: // Play Keep Alive response.
        assert.notEqual(pendingHeartbeat, null, 'unsolicited Play Keep Alive response');
        assert.equal(message.length, 9, 'one unframed Play Keep Alive response');
        assert.equal(message.readBigInt64BE(1), pendingHeartbeat, 'preserve the full signed heartbeat');
        pendingHeartbeat = null;
        ++keepAliveReplies;
        break;
      case 0x1f: { // Position+rotation with two validated movement flags.
        assert.equal(message.length, 34, 'one unframed Position+Rotation');
        const [x, y, z] = [1, 9, 17].map(i => message.readDoubleBE(i));
        const yaw = message.readFloatBE(25);
        const pitch = message.readFloatBE(29);
        const flags = message[33];
        assert.ok(Number.isFinite(yaw) && Number.isFinite(pitch) && (flags & ~3) === 0,
          'invalid rotation or movement flags');
        if (pendingTeleport?.acknowledged) {
          assert.deepEqual(message, pendingTeleport.echo, 'exact fixture teleport position/rotation echo');
          pendingTeleport = null;
          ++teleportAcks;
          break;
        }
        const sample = { x, y, z, yaw, pitch, onGround: Boolean(flags & 1), collided: Boolean(flags & 2) };
        assert.ok(Number.isFinite(x) && Number.isFinite(y) && Number.isFinite(z) &&
          validateMovement({ ...sample }) === true, 'position bypassed fixture terrain or left its walking lane');
        if (movement.length === movementLimit) movement.shift();
        movement.push(sample);
        break;
      }
      default:
        assert.ok(onPlayMessage?.(Buffer.from(message)) === true,
          `unexpected direct Play message: 0x${message[0].toString(16)}`);
    }
  }

  return {
    receive,
    get trace() { return bootstrap.trace.slice(); },
    get complete() { return bootstrap.complete; },
    get movement() { return movement.slice(); },
    get keepAliveReplies() { return keepAliveReplies; },
    get chunkAcks() { return chunkAcks; },
    get teleportAcks() { return teleportAcks; },
    get closed() { return closed; },
    keepAlive,
    sendTeleport,
    sendPlay(message) {
      assert.ok(bootstrap.complete, 'Play must be ready before sending a fixture packet');
      sendMessage(message);
    },
    forget() {
      assert.ok(bootstrap.complete && loaded && !pendingBatch, 'fixture column must be fully received before forgetting');
      loaded = false;
      sendMessage(Buffer.from([0x25, 0, 0, 0, 0, 0, 0, 0, 0])); // Forget (X=0,Z=0).
    },
    resend() {
      assert.ok(bootstrap.complete && !loaded, 'forget the fixture column before reloading');
      sendColumn();
    },
    observeClose(code, reason = '') {
      assert.ok(!closed && bootstrap.complete && !pendingBatch &&
        pendingHeartbeat === null && pendingTeleport === null,
        'socket closed before the expected exchange finished');
      assert.equal(code, 1000, 'expected a normal WebSocket closing handshake');
      closed = { code, reason: String(reason) };
    },
  };
}

// Register unit tests only for direct invocation, not when the Chromium
// harness imports this peer. Each test uses literal client wire data.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const open = [
    '0102000100050001030805526164696f04746573740005526164696f',
    '0405526164696f000000000000', '08', '0005656e5f75730800017f01000000',
    '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(value => Buffer.from(value, 'hex'));

  const ack = Buffer.from([0x0b, 0x40, 0x80, 0, 0]);
  const reply = packet => Buffer.concat([Buffer.from([0x1c]), packet.subarray(1)]);
  const move = Buffer.from('1f40200000000000003ff00000000000004021000000000000433400000000000003', 'hex');

  function start(options = {}) {
    const sent = [];
    const peer = createDirectInteractivePeer({ ...options, send: message => sent.push(message) });
    for (const request of open) peer.receive(request, true);
    assert.deepEqual(peer.trace, expectedDirectInteractiveTrace());
    return { peer, sent };
  }

  test('direct Play maintains raw heartbeat, collision, reload, and clean close', () => {
    const { peer, sent } = start();
    assert.deepEqual(sent.slice(-4).map(body => body[0]), [0x0c, 0x2d, 0x0b, 0x2c]);
    assert.deepEqual(sent.at(-3), fixtureChunk());
    peer.receive(ack, true);
    peer.receive(reply(sent.at(-1)), true);
    peer.receive(move, true);
    assert.deepEqual(peer.movement, [{ x: 8, y: 1, z: 8.5, yaw: 180, pitch: 0, onGround: true, collided: true }]);

    peer.forget();
    assert.deepEqual(sent.at(-1), Buffer.from([0x25, 0, 0, 0, 0, 0, 0, 0, 0]));
    peer.resend();
    assert.deepEqual(sent.slice(-3).map(body => body[0]), [0x0c, 0x2d, 0x0b]);
    peer.receive(ack, true);
    peer.keepAlive();
    const heartbeat = sent.at(-1);
    assert.equal(heartbeat.readBigInt64BE(1), heartbeatBase + 1n);
    peer.receive(reply(heartbeat), true);
    assert.equal(peer.chunkAcks, 2);
    assert.equal(peer.keepAliveReplies, 2);
    peer.observeClose(1000, Buffer.from('fixture complete'));
    assert.deepEqual(peer.closed, { code: 1000, reason: 'fixture complete' });
    assert.throws(() => peer.receive(move, true), /after clean close/);
  });

  test('custom slab column, teleport, and explicitly allowed raw Play packet remain bounded', async () => {
    const { fixtureSlabChunk, slabFixture } = await import('./slab-terrain-peer.mjs');
    const customIds = [];
    const swap = Buffer.from([0x10, 0, 0, 36, 0, 0, 0]);
    const { peer, sent } = start({
      column: fixtureSlabChunk,
      validateMovement: sample => sample.x === 4.5 && sample.y === 1 && sample.z >= 8.29,
      onPlayMessage: message => {
        if (!message.equals(swap)) return false;
        customIds.push(message[0]);
        return true;
      },
    });
    assert.deepEqual(sent.at(-3), fixtureSlabChunk());
    peer.receive(ack, true);
    peer.receive(reply(sent.at(-1)), true);
    assert.throws(() => peer.sendTeleport({ position: [16, 1, 12] }), /inside the loaded/);
    const id = peer.sendTeleport(slabFixture.lanes[0].approach);
    assert.equal(id, 301);
    const teleport = sent.at(-1);
    assert.equal(teleport.length, 63);
    assert.deepEqual(teleport.subarray(0, 3), Buffer.from([0x48, 0xad, 2]));
    assert.deepEqual([3, 11, 19].map(offset => teleport.readDoubleBE(offset)), [4.5, 1, 12]);
    assert.deepEqual([51, 55].map(offset => teleport.readFloatBE(offset)), [180, 15]);
    assert.equal(teleport.readUInt32BE(59), 0);
    assert.throws(() => peer.observeClose(1000), /before the expected exchange finished/);
    assert.throws(() => peer.receive(Buffer.from([0, 0xac, 2]), true), /matching fixture teleport ACK/);
    peer.receive(Buffer.from([0, 0xad, 2]), true);
    assert.equal(peer.teleportAcks, 0);
    assert.throws(() => peer.receive(move, true), /position\/rotation echo/);
    const echo = Buffer.from('1f40120000000000003ff00000000000004028000000000000433400004170000000', 'hex');
    peer.receive(echo, true);
    assert.equal(peer.teleportAcks, 1);
    const walk = Buffer.from(echo);
    walk.writeDoubleBE(8.5, 17);
    walk[33] = 3;
    peer.receive(walk, true);
    assert.deepEqual(peer.movement, [{ x: 4.5, y: 1, z: 8.5, yaw: 180, pitch: 15, onGround: true, collided: true }]);
    assert.throws(() => peer.receive(Buffer.from([0x10]), true), /unexpected direct Play message/);
    peer.receive(swap, true);
    assert.deepEqual(customIds, [0x10]);
    peer.sendPlay(Buffer.from([0x0a, 2, 0]));
    assert.deepEqual(sent.at(-1), Buffer.from([0x0a, 2, 0]));
    assert.throws(() => peer.sendPlay(Buffer.alloc(4097)), /outbound message/);
    peer.forget();
    peer.resend();
    assert.deepEqual(sent.at(-2), fixtureSlabChunk());
    peer.receive(ack, true);
    peer.observeClose(1000);
  });

  test('direct Play rejects coalescing, lost heartbeat, wall crossing and premature close', () => {
    const { peer, sent } = start();
    assert.throws(() => peer.receive(Buffer.concat([ack, reply(sent.at(-1))]), true), /raw 4.0 chunk batch ACK/);
    assert.throws(() => peer.observeClose(1000), /before the expected exchange finished/);
    peer.receive(ack, true);
    assert.throws(() => peer.receive(ack, true), /unsolicited chunk batch ACK/);
    const badHeartbeat = reply(sent.at(-1));
    badHeartbeat[8] ^= 1;
    assert.throws(() => peer.receive(badHeartbeat, true), /full signed heartbeat/);
    peer.receive(reply(sent.at(-1)), true);
    const wallCrossing = Buffer.from(move);
    wallCrossing.writeDoubleBE(7, 17);
    assert.throws(() => peer.receive(wallCrossing, true), /bypassed fixture terrain/);
    assert.throws(() => peer.receive(move, false), /one binary/);
    assert.throws(() => peer.observeClose(1006), /normal WebSocket closing handshake/);
  });
}
