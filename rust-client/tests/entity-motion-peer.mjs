// Loopback-only, asset-free direct EaglerX v5 / Java 26.2 (776) motion peer.
// Packet fields and pig ID verified against mc26-data v0.262.2 packets.json,
// packet_schema.json and registries.json. A peer event is not a render claim.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const entityMotionUsername = directInteractiveUsername;
export const entityMotionPath = '/entity-motion';
export const entityMotionFixture = Object.freeze({
  entityId: 42,
  pigKind: 100,
  spawn: Object.freeze([8.5, 1, 10.75]),
  delta: Object.freeze([2048, 0, -1024]), // Three signed i16 values in units of 1/4096.
  moved: Object.freeze([9, 1, 10.5]),
  teleported: Object.freeze([5.5, 1, 8.5]),
  teleportYaw: 90,
  terrainBlock: Object.freeze([10, 1, 9]),
  terrainState: 1,
});
const f = entityMotionFixture;

function spawnPacket() {
  const position = Buffer.alloc(24);
  f.spawn.forEach((value, axis) => position.writeDoubleBE(value, 8 * axis));
  return Buffer.concat([
    Buffer.from([0x01, f.entityId]), Buffer.alloc(16, 0x44), Buffer.from([f.pigKind]), position,
    Buffer.from([0, 0, 0, 0, 0]), // LP_VEC3 zero, pitch, yaw, head yaw, data.
  ]);
}

function movePacket() {
  const message = Buffer.alloc(9);
  message.set([0x35, f.entityId]);
  f.delta.forEach((value, axis) => message.writeInt16BE(value, 2 + 2 * axis));
  message[8] = 1;
  return message;
}

function teleportPacket() {
  const message = Buffer.alloc(63);
  message.set([0x7d, f.entityId]);
  f.teleported.forEach((value, axis) => message.writeDoubleBE(value, 2 + 8 * axis));
  // Remaining velocity vector doubles and relative mask are zero.
  message.writeFloatBE(f.teleportYaw, 50);
  message[62] = 1; // On ground; entity teleports do not request a player teleport ACK.
  return message;
}

function terrainPacket() {
  const [x, y, z] = f.terrainBlock.map(BigInt);
  const message = Buffer.alloc(10);
  message[0] = 0x08;
  message.writeBigUInt64BE((x << 38n) | (z << 12n) | y, 1);
  message[9] = f.terrainState;
  return message;
}

export function createEntityMotionPeer({ send }) {
  const peer = createDirectInteractivePeer({ send });
  let state = 'ready';
  let mutated = false;
  const events = [];

  function issue(event, message) {
    assert.ok(peer.complete && peer.chunkAcks >= 1 && !peer.closed,
      'fixture events require acknowledged terrain on an open Play session');
    peer.sendPlay(message);
    events.push(event);
  }

  return Object.defineProperties(Object.assign(peer, {
    spawnEntity() {
      assert.equal(state, 'ready', 'spawn the fixture entity once');
      issue('spawn', spawnPacket());
      state = 'spawned';
    },
    moveEntity() {
      assert.equal(state, 'spawned', 'apply one small movement after spawning');
      issue('move', movePacket());
      state = 'moved';
    },
    teleportEntity() {
      assert.equal(state, 'moved', 'apply the absolute teleport after the small movement');
      issue('teleport', teleportPacket());
      state = 'teleported';
    },
    mutateTerrain() {
      assert.ok(state !== 'ready' && state !== 'removed' && !mutated,
        'independent terrain mutation needs one active fixture entity');
      issue('terrain', terrainPacket());
      mutated = true;
    },
    removeEntity() {
      assert.equal(state, 'teleported', 'remove the fixture entity after the absolute teleport');
      issue('remove', Buffer.from([0x4d, 1, f.entityId]));
      state = 'removed';
    },
  }), {
    entityState: { enumerable: true, get: () => state },
    entityEvents: { enumerable: true, get: () => events.slice() },
    terrainMutated: { enumerable: true, get: () => mutated },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const hex = value => Buffer.from(value.replaceAll(' ', ''), 'hex');
  const open = [
    '0102000100050001030805526164696f04746573740005526164696f', '0405526164696f000000000000', '08',
    '0005656e5f75730800017f01000000', '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(hex);

  function start() {
    const sent = [];
    const peer = createEntityMotionPeer({ send: body => sent.push(body) });
    assert.throws(() => peer.spawnEntity(), /acknowledged terrain/);
    for (const body of open) peer.receive(body, true);
    const column = sent.at(-3);
    const storage = column.length - 7 - 2 - 2048;
    const terrainRow = column.readBigUInt64BE(storage + (16 + 9) * 8);
    assert.equal(Number((terrainRow >> 40n) & 15n), 0, 'target of terrain update starts as resident air');
    assert.throws(() => peer.spawnEntity(), /acknowledged terrain/);
    peer.receive(hex('0b 40800000'), true);
    const heartbeat = sent.at(-1);
    assert.equal(heartbeat[0], 0x2c);
    peer.receive(Buffer.concat([hex('1c'), heartbeat.subarray(1)]), true);
    return { peer, sent };
  }

  test('ordered pig spawn, signed relative displacement, unrelated terrain update, absolute teleport, removal', () => {
    const { peer, sent } = start();
    const startIndex = sent.length;
    peer.spawnEntity();
    peer.moveEntity();
    assert.equal(peer.entityState, 'moved');
    peer.mutateTerrain();
    assert.equal(peer.entityState, 'moved', 'terrain update must not rewrite fixture entity phase');
    peer.teleportEntity();
    peer.removeEntity();
    assert.equal(peer.entityState, 'removed');
    assert.ok(peer.terrainMutated);
    assert.deepEqual(peer.entityEvents, ['spawn', 'move', 'terrain', 'teleport', 'remove']);
    const [spawn, move, terrain, teleport, remove] = sent.slice(startIndex);
    assert.deepEqual(sent.slice(startIndex).map(body => body[0]), [1, 0x35, 8, 0x7d, 0x4d]);
    assert.equal(spawn.length, 48);
    assert.deepEqual(spawn.subarray(0, 2), hex('01 2a'));
    assert.equal(spawn[18], 100);
    assert.deepEqual([19, 27, 35].map(offset => spawn.readDoubleBE(offset)), [8.5, 1, 10.75]);
    assert.deepEqual(spawn.subarray(43), Buffer.alloc(5));
    assert.deepEqual(move, hex('35 2a 0800 0000 fc00 01'));
    const deltas = [2, 4, 6].map(offset => move.readInt16BE(offset));
    const moved = [8.5, 1, 10.75].map((value, axis) => value + deltas[axis] / 4096);
    assert.deepEqual(moved, f.moved);
    assert.deepEqual(terrain, hex('08 0000028000009001 01'));
    assert.equal(teleport.length, 63);
    const absolute = [2, 10, 18].map(offset => teleport.readDoubleBE(offset));
    assert.deepEqual(absolute, [5.5, 1, 8.5]);
    assert.ok(Math.hypot(...absolute.map((value, index) => value - moved[index])) > 4);
    assert.deepEqual(teleport.subarray(26, 50), Buffer.alloc(24));
    assert.equal(teleport.readFloatBE(50), 90);
    assert.deepEqual(teleport.subarray(54), hex('0000 0000 0000 0000 01'));
    assert.deepEqual(remove, hex('4d 01 2a'));
    peer.observeClose(1000);
  });

  test('out-of-order and duplicate commands emit no wire packets', () => {
    const { peer, sent } = start();
    const count = sent.length;
    for (const command of [peer.moveEntity, peer.teleportEntity, peer.mutateTerrain, peer.removeEntity]) {
      assert.throws(command, /fixture entity|small movement|spawning/);
    }
    assert.equal(sent.length, count);
    peer.spawnEntity();
    assert.throws(peer.spawnEntity, /once/);
    peer.mutateTerrain();
    assert.throws(peer.mutateTerrain, /active fixture entity/);
    assert.throws(() => peer.receive(hex('00 2a'), true), /unsolicited teleport ACK/);
    assert.deepEqual(peer.entityEvents, ['spawn', 'terrain']);
  });
}
