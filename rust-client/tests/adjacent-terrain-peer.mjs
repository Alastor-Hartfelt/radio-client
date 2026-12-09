// Independent synthetic direct 776 fixture with three adjacent, resident columns.
// No asset or live server is involved; browser assertions live in a separate runner.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const adjacentTerrainPath = '/adjacent-terrain';
export const adjacentTerrainUsername = directInteractiveUsername;
export const adjacentTerrain = Object.freeze({
  camera: Object.freeze({ position: Object.freeze([14.5, 1, 12.5]), yaw: 180, pitch: 0 }),
  interior: Object.freeze([13, 2, 7]),
  border: Object.freeze([15, 2, 7]),
  pigX: 14.25,
  movedPigX: 14.75,
});

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

export function adjacentColumn(x) {
  assert.ok([-1, 0, 1].includes(x));
  const packed = Buffer.alloc(2048);
  let occupied = 0;
  for (let y = 0; y < 16; ++y) {
    for (let z = 0; z < 16; ++z) {
      let word = 0n;
      for (let lx = 0; lx < 16; ++lx) {
        const wx = 16 * x + lx;
        const onWall = y >= 1 && y <= 3 && z === 7 && wx >= 11 && wx < 21;
        const index = y === 0 ? 1 : onWall ? 2 : 0;
        if (index) occupied++;
        word |= BigInt(index) << BigInt(4 * lx);
      }
      packed.writeBigUInt64BE(word, 8 * (16 * y + z));
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(occupied);
  const section = Buffer.concat([counts, Buffer.from([4, 3, 0, 9, 1]), packed, Buffer.from([0, 0])]);
  const header = Buffer.alloc(10);
  header[0] = 0x2d; // Level chunk with light.
  header.writeInt32BE(x, 1);
  return Buffer.concat([header, varint(section.length), section, Buffer.alloc(7)]);
}

function removeBlock([x, y, z]) {
  const raw = Buffer.alloc(10);
  raw[0] = 0x08;
  raw.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y), 1);
  return raw;
}

export function createAdjacentTerrainPeer({ send }) {
  const events = [];
  const peer = createDirectInteractivePeer({
    send,
    column: () => adjacentColumn(0),
    validateMovement: ({ x, y, z }) => Math.abs(x - 14.5) < 0.01 && Math.abs(y - 1) < 0.01 &&
      z >= 8.29 && z <= 12.51,
  });
  function sendNext(event, message) {
    assert.ok(peer.complete && peer.chunkAcks === 1 && !peer.closed, 'adjacent terrain requires active Play');
    peer.sendPlay(message);
    events.push(event);
  }

  return Object.defineProperties(Object.assign(peer, {
    loadWest() {
      assert.ok(!events.includes('west'));
      sendNext('west', adjacentColumn(-1));
    },
    loadEast() {
      assert.ok(events.includes('west') && !events.includes('east'));
      sendNext('east', adjacentColumn(1));
    },
    clearInterior() {
      assert.ok(events.includes('east') && !events.includes('interior'));
      sendNext('interior', removeBlock(adjacentTerrain.interior));
    },
    clearBorder() {
      assert.ok(events.includes('interior') && !events.includes('border'));
      sendNext('border', removeBlock(adjacentTerrain.border));
    },
    spawnPig() {
      assert.ok(events.includes('border') && !events.includes('pig-spawn'));
      const position = Buffer.alloc(24);
      position.writeDoubleBE(adjacentTerrain.pigX, 0);
      position.writeDoubleBE(1, 8);
      position.writeDoubleBE(10, 16);
      sendNext('pig-spawn', Buffer.concat([
        Buffer.from([1, 42]), Buffer.alloc(16, 0x44), Buffer.from([100]), position, Buffer.alloc(5),
      ]));
    },
    movePig() {
      assert.ok(events.includes('pig-spawn') && !events.includes('pig-move'));
      sendNext('pig-move', Buffer.from([0x35, 42, 8, 0, 0, 0, 0xfc, 0, 1]));
    },
    removePig() {
      assert.ok(events.includes('pig-move') && !events.includes('pig-remove'));
      sendNext('pig-remove', Buffer.from([0x4d, 1, 42]));
    },
    forgetEast() {
      assert.ok(events.includes('pig-remove') && !events.includes('forget-east'));
      // ChunkPos packs Z first, then X, unlike the LevelChunk packet.
      sendNext('forget-east', Buffer.from([0x25, 0, 0, 0, 0, 0, 0, 0, 1]));
    },
    reloadEast() {
      assert.ok(events.includes('forget-east') && !events.includes('reload-east'));
      sendNext('reload-east', adjacentColumn(1));
    },
  }), { fixtureEvents: { enumerable: true, get: () => events.slice() } });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');

  test('signed column headers and continuous wall across the origin/east seam', () => {
    function at(chunk, x, y, z) {
      const storage = chunk.length - 7 - 2 - 2048;
      const word = chunk.readBigUInt64BE(storage + 8 * (y * 16 + z));
      return Number((word >> BigInt(4 * x)) & 15n);
    }
    for (const x of [-1, 0, 1]) {
      const bytes = adjacentColumn(x);
      assert.equal(bytes[0], 0x2d);
      assert.equal(bytes.readInt32BE(1), x);
      assert.equal(bytes.readInt32BE(5), 0);
      assert.equal(at(bytes, 15, 0, 7), 1);
    }
    assert.equal(at(adjacentColumn(-1), 15, 2, 7), 0);
    assert.equal(at(adjacentColumn(0), 13, 2, 7), 2);
    assert.equal(at(adjacentColumn(0), 15, 2, 7), 2);
    assert.equal(at(adjacentColumn(1), 0, 2, 7), 2);
    assert.deepEqual(removeBlock([15, 2, 7]), Buffer.from('08000003c00000700200', 'hex'));
  });
}
