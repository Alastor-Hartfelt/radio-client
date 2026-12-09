// Dry slab test column for an isolated Java 26.2 (776) synthetic peer.
// State IDs checked against mc26-data v0.262.2's Mojang-derived blocks.json.
// No server connection, texture extraction, water animation, or old engine.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

const air = 0;
const floor = 9;
const witness = 1;
const bottom = 13399;
const top = 13397;
const double = 13401;
const palette = [air, floor, witness, bottom, top, double];

function pose(x) {
  return Object.freeze({
    position: Object.freeze([x, 1, 12]),
    yaw: 180,
    pitch: 15,
  });
}

function lane(name, state, x, occupiedY) {
  return Object.freeze({
    name,
    state,
    specimen: Object.freeze([x, 1, 7]),
    neighbor: Object.freeze([x, 1, 6]),
    occupiedY: Object.freeze(occupiedY),
    approach: pose(x + 0.5),
  });
}

export const slabFixture = Object.freeze({
  column: Object.freeze([0, 0]),
  // Test horizontal rays at x+0.5 from z=10 in the -Z direction.
  sightLow: 1.25,
  sightHigh: 1.75,
  sightStartZ: 10,
  obstructionFrontZ: 8,
  lanes: Object.freeze([
    lane('bottom', bottom, 4, [1, 1.5]),
    lane('top', top, 8, [1.5, 2]),
    lane('double', double, 12, [1, 2]),
  ]),
});

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

/** Complete raw clientbound Level Chunk With Light packet body at (0,0).
 * Pair with fixtureRegistries() from network-terrain-peer.mjs. */
export function fixtureSlabChunk() {
  // One 16-block-high section: grass floor, two blocks across per dry slab
  // lane, and solid stone behind each lane as a ray witness.
  const packed = Buffer.alloc(256 * 8);
  let nonEmpty = 0;
  for (let y = 0; y < 16; ++y) {
    for (let z = 0; z < 16; ++z) {
      let word = 0n;
      for (let x = 0; x < 16; ++x) {
        let state = y === 0 ? floor : air;
        if (y === 1 && (z === 6 || z === 7)) {
          const sample = slabFixture.lanes.find(({ specimen }) => x === specimen[0] || x === specimen[0] - 1);
          if (sample) state = z === 6 ? witness : sample.state;
        }
        const index = palette.indexOf(state);
        word |= BigInt(index) << BigInt(x * 4);
        if (state !== air) ++nonEmpty;
      }
      packed.writeBigUInt64BE(word, (y * 16 + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeInt16BE(nonEmpty);
  const section = Buffer.concat([
    counts, Buffer.from([4]), varint(palette.length), ...palette.map(varint),
    packed, Buffer.from([0, 0]), // Singleton biome, no data-long count in 26.2.
  ]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(8), Buffer.from([0]), // Origin, no heightmaps.
    varint(section.length), section, Buffer.from([0]), // No block entities.
    Buffer.alloc(6), // Four empty light masks and two empty lists.
  ]);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');

  function decodeWire(raw) {
    let cursor = 10;
    function readInteger() {
      let value = 0;
      for (let bits = 0; bits <= 28; bits += 7) {
        const byte = raw.readUInt8(cursor++);
        value += (byte % 128) * (2 ** bits);
        if (byte < 128) return value;
      }
      assert.fail('invalid wire integer');
    }
    const size = readInteger();
    const start = cursor;
    const count = raw.readInt16BE(cursor);
    const fluids = raw.readInt16BE(cursor + 2);
    cursor += 4;
    assert.equal(raw.readUInt8(cursor++), 4);
    const idCount = readInteger();
    const ids = Array.from({ length: idCount }, () => readInteger());
    const storage = cursor;
    cursor += 2048;
    assert.equal(raw.readUInt8(cursor++), 0); // Single biome palette.
    assert.equal(readInteger(), 0); // Biome ID.
    assert.equal(cursor - start, size);
    assert.deepEqual(raw.subarray(cursor), Buffer.alloc(7));
    function block(x, y, z) {
      const linear = (y * 16 + z) * 16 + x;
      const byte = raw.readUInt8(storage + Math.floor(linear / 16) * 8 + 7 - Math.floor((linear % 16) / 2));
      return ids[linear % 2 ? byte >>> 4 : byte & 15];
    }
    return { count, fluids, ids, block };
  }

  test('independent 776 slab column wire counts and dry registry values', () => {
    const raw = fixtureSlabChunk();
    assert.deepEqual(raw.subarray(0, 10), Buffer.from([0x2d, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    const { count, fluids, ids, block } = decodeWire(raw);
    assert.deepEqual(ids, [0, 9, 1, 13399, 13397, 13401]);
    assert.equal(count, 268);
    assert.equal(fluids, 0);
    assert.equal(block(0, 0, 0), 9);
    assert.equal(block(15, 0, 15), 9);
    assert.equal(block(4, 1, 7), 13399);
    assert.equal(block(7, 1, 7), 13397);
    assert.equal(block(12, 1, 7), 13401);
    assert.equal(block(4, 1, 6), 1);
    assert.equal(block(8, 1, 6), 1);
    assert.equal(block(12, 1, 6), 1);
    assert.equal(block(5, 1, 7), 0);
    assert.equal(block(8, 2, 7), 0);
  });

  test('wire-preserved specimen positions distinguish both sight heights from solid neighbors', () => {
    const { block } = decodeWire(fixtureSlabChunk());
    const shape = new Map([[1, [1, 2]], [13399, [1, 1.5]], [13397, [1.5, 2]], [13401, [1, 2]]]);
    const rays = [slabFixture.sightLow, slabFixture.sightHigh];
    const got = slabFixture.lanes.map(({ specimen: [x], occupiedY }) => {
      assert.deepEqual(shape.get(block(x, 1, 7)), occupiedY);
      return rays.map(height => {
        for (let z = slabFixture.sightStartZ; z >= 6; --z) {
          const range = shape.get(block(x, 1, z));
          if (range && height >= range[0] && height < range[1]) return [x, 1, z];
        }
        assert.fail('fixture ray lacked a slab or stone witness');
      });
    });
    assert.deepEqual(got, [
      [[4, 1, 7], [4, 1, 6]],
      [[8, 1, 6], [8, 1, 7]],
      [[12, 1, 7], [12, 1, 7]],
    ]);
  });
}
