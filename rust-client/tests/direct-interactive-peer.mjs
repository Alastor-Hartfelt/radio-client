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

export function createDirectInteractivePeer({ send }) {
  assert.equal(typeof send, 'function');
  const movement = [];
  let chunkAcks = 0;
  let keepAliveReplies = 0;
  let loaded = false;
  let pendingBatch = false;
  let pendingHeartbeat = null;
  let closed = null;

  function sendMessage(message) {
    assert.ok(!closed && Buffer.isBuffer(message) && message.length > 0 && message.length <= cap,
      'invalid direct interactive outbound message');
    send(Buffer.from(message));
  }

  function sendColumn(column = fixtureChunk()) {
    assert.ok(!loaded && !pendingBatch, 'duplicate or outstanding fixture column');
    pendingBatch = true;
    loaded = true;
    sendMessage(Buffer.from([0x0c])); // Start a chunk batch.
    sendMessage(column);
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

  const bootstrap = createDirectPlayPeer({
    mode: '/terrain',
    send(message) {
      if (bootstrap.complete && message[0] === 0x2d) {
        sendColumn(message);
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
        const [spawnX, spawnY, spawnZ] = terrainSpawn;
        assert.ok(Math.abs(x - spawnX) < 0.01 && Math.abs(y - spawnY) < 0.001 &&
          z >= 8.29 && z < spawnZ + 0.01, 'position bypassed fixture terrain or left its walking lane');
        if (movement.length === movementLimit) movement.shift();
        movement.push({ x, y, z, yaw, pitch, onGround: Boolean(flags & 1), collided: Boolean(flags & 2) });
        break;
      }
      default:
        assert.fail(`unexpected direct Play message: 0x${message[0].toString(16)}`);
    }
  }

  return {
    receive,
    get trace() { return bootstrap.trace.slice(); },
    get complete() { return bootstrap.complete; },
    get movement() { return movement.slice(); },
    get keepAliveReplies() { return keepAliveReplies; },
    get chunkAcks() { return chunkAcks; },
    get closed() { return closed; },
    keepAlive,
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
      assert.ok(!closed && bootstrap.complete && !pendingBatch && pendingHeartbeat === null,
        'socket closed before the expected exchange finished');
      assert.equal(code, 1000, 'client should voluntarily send a normal WebSocket Close');
      closed = { code, reason: String(reason) };
    },
  };
}
