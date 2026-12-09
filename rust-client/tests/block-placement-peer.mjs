// Synthetic no-auth direct EaglerX v5 / Java 26.2 (776) placement peer.
// Reuses the raw terrain fixture; no assets, account, or third-party server.
// Wire fields checked against mc26-data v0.262.2 packets.json and packet_schema.json.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';
import { terrainSpawn, terrainYaw } from './network-terrain-peer.mjs';

export const blockPlacementUsername = directInteractiveUsername;
export const blockPlacementPath = '/block-placement';
export const blockPlacementFixture = Object.freeze({
  spawn: Object.freeze([...terrainSpawn]),
  yaw: terrainYaw,
  wall: Object.freeze([8, 2, 7]),
  placed: Object.freeze([8, 2, 8]),
  rejected: Object.freeze([8, 2, 9]),
  face: 3, // South, toward the player's eye.
  cursor: Object.freeze([0, 0.62, 1]),
  heldItemId: 1,
  placedStateId: 1,
  initialHeldCount: 2,
});

const fixture = blockPlacementFixture;

function packedBlock([x, y, z]) {
  const body = Buffer.alloc(8);
  body.writeBigUInt64BE(
    ((BigInt(x) & 0x3ffffffn) << 38n) |
    ((BigInt(z) & 0x3ffffffn) << 12n) |
    (BigInt(y) & 0xfffn),
  );
  return body;
}

function initialInventory() {
  const slots = Array.from({ length: 46 }, (_, i) =>
    i === 36 ? Buffer.from([fixture.initialHeldCount, fixture.heldItemId, 0, 0]) : Buffer.from([0]));
  return Buffer.concat([Buffer.from([0x12, 0, 1, slots.length]), ...slots, Buffer.from([0])]);
}

export function createBlockPlacementPeer({ send }) {
  const placements = [];
  let swings = 0;
  let offered = false;
  let pending = null;
  let heldCount = fixture.initialHeldCount;
  let revision = 1;
  let accepted = false;
  let acknowledged = 0;
  const peer = createDirectInteractivePeer({
    send,
    onPlayMessage(message) {
      if (message[0] === 0x42) {
        assert.ok(offered && heldCount > 0, 'offer an authoritative held item before placement');
        assert.ok(!pending && placements.length < 2, 'duplicate or unexpected fixture placement');
        const target = accepted ? fixture.placed : fixture.wall;
        const destination = accepted ? fixture.rejected : fixture.placed;
        const sequence = placements.length + 1;
        assert.equal(message.length, 26, 'Use Item On must be one unframed direct WebSocket message');
        assert.equal(message[1], 0, 'main hand');
        assert.deepEqual(message.subarray(2, 10), packedBlock(target), 'exact clicked block');
        assert.equal(message[10], fixture.face, 'hit the south face of the wall');
        const cursor = [11, 15, 19].map(offset => message.readFloatBE(offset));
        assert.ok(cursor.every((value, index) => Number.isFinite(value) && value >= 0 && value <= 1 &&
          Math.abs(value - fixture.cursor[index]) < 0.015), 'expected normalized wall hit coordinates');
        assert.deepEqual(message.subarray(23), Buffer.from([0, 0, sequence]),
          'outside both block and border with one consecutive sequence');
        pending = { target: [...target], destination: [...destination], cursor, sequence, swing: false };
        placements.push(pending);
        return true;
      }
      if (message[0] === 0x3f) {
        assert.ok(pending && !pending.swing, 'each placement has one following swing');
        assert.deepEqual(message, Buffer.from([0x3f, 0]), 'one main-hand swing message');
        pending.swing = true;
        ++swings;
        return true;
      }
      return false;
    },
  });

  function ack(sequence) {
    peer.sendPlay(Buffer.from([0x04, sequence]));
    acknowledged = sequence;
    pending = null;
  }

  return Object.defineProperties(Object.assign(peer, {
    offerHeldItem() {
      assert.ok(peer.complete && peer.chunkAcks >= 1 && !offered,
        'offer the held item once after terrain is acknowledged');
      peer.sendPlay(initialInventory());
      offered = true;
    },
    acceptPlacement() {
      assert.ok(pending?.swing && pending.sequence === 1 && !accepted,
        'accept only the first complete fixture placement');
      // Ordered authority only: new block, reduced held stack, and interaction ACK.
      peer.sendPlay(Buffer.concat([
        Buffer.from([0x08]), packedBlock(pending.destination), Buffer.from([fixture.placedStateId]),
      ]));
      --heldCount;
      ++revision;
      peer.sendPlay(Buffer.from([0x14, 0, revision, 0, 36, heldCount, fixture.heldItemId, 0, 0]));
      accepted = true;
      ack(pending.sequence);
    },
    rejectPlacement() {
      assert.ok(pending?.swing, 'reject only a complete fixture placement');
      // No terrain or inventory packet on rejection.
      ack(pending.sequence);
    },
  }), {
    placements: {
      enumerable: true,
      get: () => placements.map(entry => ({
        ...entry, target: [...entry.target], destination: [...entry.destination], cursor: [...entry.cursor],
      })),
    },
    swings: { enumerable: true, get: () => swings },
    pendingPlacement: { enumerable: true, get: () => pending?.sequence ?? null },
    authority: {
      enumerable: true,
      get: () => offered ? { heldCount, revision, placed: accepted ? [...fixture.placed] : null, acknowledged } : null,
    },
  });
}
