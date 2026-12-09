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
