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
    '0102000100050001030805526164696f04746573740000',
    '0405526164696f000000000000', '08', '0005656e5f75730800017f01000000',
    '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(value => Buffer.from(value, 'hex'));

  const ack = Buffer.from([0x0b, 0x40, 0x80, 0, 0]);
  const reply = packet => Buffer.concat([Buffer.from([0x1c]), packet.subarray(1)]);
  const move = Buffer.from('1f40200000000000003ff00000000000004021000000000000433400000000000003', 'hex');

  function start() {
    const sent = [];
    const peer = createDirectInteractivePeer({ send: message => sent.push(message) });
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
