// Strict raw Java 26.2 (776) terrain, using mc26-data v0.262.2 blocks.json.
// Synthetic loopback only: no assets, falling-block simulation, or live server.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const naturalTerrainPath = '/natural-terrain';
export const naturalTerrainUsername = directInteractiveUsername;
export const naturalCamera = Object.freeze({ position: Object.freeze([8.5, 1, 12.5]), yaw: 180, pitch: 0 });
// Air, grass, sand, gravel, clay, diorite. Original registry IDs, not renderer colors.
const palette = [0, 9, 118, 124, 6946, 4];

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

export function fixtureNaturalColumn() {
  const longs = Buffer.alloc(2048);
  let occupied = 0;
  for (let y = 0; y < 16; y++) {
    for (let z = 0; z < 16; z++) {
      let word = 0n;
      for (let x = 0; x < 16; x++) {
        const index = y === 0 ? 1 : y <= 3 && z === 7 && x >= 4 && x < 12 ? 2 + ((x - 4) >> 1) : 0;
        if (index) ++occupied;
        word |= BigInt(index) << BigInt(x * 4);
      }
      longs.writeBigUInt64BE(word, (16 * y + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeInt16BE(occupied);
  const section = Buffer.concat([
    counts, Buffer.from([4, palette.length]), ...palette.map(varint), longs, Buffer.from([0, 0]),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}

function removeCenter() {
  const body = Buffer.alloc(10);
  body[0] = 0x08;
  body.writeBigUInt64BE((8n << 38n) | (7n << 12n) | 2n, 1);
  return body; // Block Update to Air [8,2,7].
}

function removeRemaining() {
  // Section Block Update for origin section, two state-0 changes at x/z/y offsets.
  return Buffer.concat([Buffer.from([0x54]), Buffer.alloc(8), varint(2), varint(0x871), varint(0x873)]);
}

export function createNaturalTerrainPeer({ send }) {
  let stage = 'wall';
  const peer = createDirectInteractivePeer({
    send, column: fixtureNaturalColumn,
    validateMovement({ x, y, z, onGround, collided }) {
      const passage = stage === 'passage';
      return onGround && Math.abs(x - 8.5) < 0.01 && Math.abs(y - 1) < 0.01 &&
        z <= 12.51 && z >= (passage ? 6 : 8.29) && (passage || !collided || z < 8.65);
    },
  });
  return Object.assign(peer, {
    clearCenter() {
      assert.ok(peer.complete && peer.chunkAcks === 1 && stage === 'wall');
      peer.sendPlay(removeCenter());
      stage = 'hole';
    },
    clearPassage() {
      assert.equal(stage, 'hole');
      peer.sendPlay(removeRemaining());
      stage = 'passage';
    },
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  test('natural palette retains raw IDs, distinct wall bands, and exact air updates', () => {
    const packet = fixtureNaturalColumn();
    const at = packet.length - 7 - 2 - 2048;
    assert.deepEqual(packet.subarray(0, 10), Buffer.from([0x2d, ...Array(9).fill(0)]));
    assert.deepEqual([...packet.subarray(at - 7, at)], [0, 9, 118, 124, 0xa2, 0x36, 4]);
    assert.equal(packet.readInt16BE(at - 13), 280);
    assert.equal(packet.readInt16BE(at - 11), 0);
    const word = packet.readBigUInt64BE(at + (2 * 16 + 7) * 8);
    assert.deepEqual([4, 6, 8, 10].map(x => Number((word >> BigInt(4 * x)) & 15n)), [2, 3, 4, 5]);
    assert.deepEqual(removeCenter(), Buffer.from('08000002000000700200', 'hex'));
    assert.deepEqual(removeRemaining(), Buffer.from('54000000000000000002f110f310', 'hex'));
  });
}
