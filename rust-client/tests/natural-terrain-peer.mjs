// Strict raw Java 26.2 (776) terrain, using mc26-data v0.262.2 blocks.json.
// Synthetic loopback only: no assets, falling-block simulation, or live server.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const naturalTerrainPath = '/natural-terrain';
export const oreTerrainPath = '/ore-terrain';
export const netherTerrainPath = '/nether-terrain';
export const masonryTerrainPath = '/masonry-terrain';
export const woodTerrainPath = '/wood-terrain';
export const glassTerrainPath = '/glass-terrain';
export const leavesTerrainPath = '/leaves-terrain';
export const plantsTerrainPath = '/plants-terrain';
export const waterTerrainPath = '/water-terrain';
export const naturalTerrainUsername = directInteractiveUsername;
export const naturalCamera = Object.freeze({ position: Object.freeze([8.5, 1, 12.5]), yaw: 180, pitch: 0 });
// Air, grass, sand, gravel, clay, diorite. Original registry IDs, not renderer colors.
const naturalPalette = [0, 9, 118, 124, 6946, 4];
const orePalette = [0, 9, 131, 132, 5307, 5308];
const netherPalette = [0, 9, 6997, 6999, 7001, 32069];
const masonryPalette = [0, 9, 14, 3368, 7754, 13480];
const woodPalette = [0, 9, 18, 151, 222, 25];
// Four verified frame colors plus a solid red-orange red-sandstone witness.
const glassPalette = [0, 9, 7_112, 7_109, 562, 27_161, 13_249];
// Native-style distance 1 dry spruce/cherry/oak; dry default pale oak.
const leavesPalette = [0, 9, 283, 395, 255, 475, 13_249];
const plantsPalette = [0, 9, 2248, 2249, 2250, 2324, 13_249];
const waterPalette = [0, 9, 93, 87, 86, 101, 13_249];

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

export function fixtureNaturalColumn(kind = "natural") {
  const palette = { natural: naturalPalette, ore: orePalette, nether: netherPalette, masonry: masonryPalette, wood: woodPalette, glass: glassPalette, leaves: leavesPalette, plants: plantsPalette, water: waterPalette }[kind];
  assert.ok(palette, "unknown terrain fixture palette");
  const withWitness = kind === 'glass' || kind === 'leaves';
  const longs = Buffer.alloc(2048);
  let occupied = 0;
  for (let y = 0; y < 16; y++) {
    for (let z = 0; z < 16; z++) {
      let word = 0n;
      for (let x = 0; x < 16; x++) {
        const index = y === 0 ? 1
          : (kind === 'plants' || kind === 'water')
            ? y !== 1 ? 0
              : x === 8 && z === 5 ? 6
              : z === 7 && x >= 4 && x < 12 ? 2 + ((x - 4) >> 1) : 0
          : withWitness && x === 8 && y === 2 && z === 6 ? 6
          : y <= 3 && z === 7 && x >= 4 && x < 12 ? 2 + ((x - 4) >> 1) : 0;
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

function removeCenter(plant = false) {
  const body = Buffer.alloc(10);
  body[0] = 0x08;
  body.writeBigUInt64BE((8n << 38n) | (7n << 12n) | (plant ? 1n : 2n), 1);
  return body;
}

function removeRemaining(withWitness = false) {
  // One authoritative section update; include the backdrop witness only for glass.
  const cells = withWitness ? [0x871, 0x873, 0x862] : [0x871, 0x873];
  return Buffer.concat([Buffer.from([0x54]), Buffer.alloc(8), varint(cells.length), ...cells.map(varint)]);
}

export function createNaturalTerrainPeer({ send, kind = 'natural' }) {
  let stage = 'wall';
  const hits = [];
  const plant = kind === 'plants';
  const water = kind === 'water';
  const nonblocking = plant || water;
  const withWitness = kind === 'glass' || kind === 'leaves';
  const peer = createDirectInteractivePeer({
    send, column: () => fixtureNaturalColumn(kind),
    onPlayMessage: (withWitness || nonblocking) ? message => {
      if (message[0] === 0x3f) {
        assert.deepEqual(message, Buffer.from([0x3f, 0]), 'one right-click main-hand swing');
        return true;
      }
      if (message[0] !== 0x42) return false;
      const expectedZ = water ? 5 : stage === 'wall' ? 7 : plant ? 5 : 6;
      assert.equal(message.length, 26);
      assert.equal(message[1], 0);
      assert.equal(message.readBigUInt64BE(2), (8n << 38n) | (BigInt(expectedZ) << 12n) | (nonblocking ? 1n : 2n));
      assert.equal(message[10], 3, 'a South face must be selected through the frame center');
      assert.ok(Math.abs(message.readFloatBE(11) - 0.5) < 0.001);
      if (nonblocking) {
        const cursorY = 1.62 - (plant && stage === 'wall' ? 2.875 : 4.75) * Math.tan(17.5 * Math.PI / 180);
        assert.ok(Math.abs(message.readFloatBE(15) - cursorY) < 0.001);
        assert.equal(message.readFloatBE(19), plant && stage === 'wall' ? 0.875 : 1);
      } else {
        assert.ok(Math.abs(message.readFloatBE(15) - 0.62) < 0.001);
        assert.equal(message.readFloatBE(19), 1);
      }
      const sequence = hits.length + 1;
      assert.equal(message[25], sequence);
      hits.push(expectedZ);
      send(Buffer.from([0x04, sequence]));
      return true;
    } : null,
    validateMovement({ x, y, z, onGround, collided }) {
      const passage = stage === 'passage';
      if (nonblocking) return onGround && Math.abs(x - 8.5) < 0.01 && Math.abs(y - 1) < 0.01
        && z >= 6.29 && z <= 10.76 && (!collided || z < 6.65);
      return onGround && Math.abs(x - 8.5) < 0.01 && Math.abs(y - 1) < 0.01 &&
        z <= 12.51 && z >= (passage ? 6 : 8.29) && (passage || !collided || z < 8.65);
    },
  });
  return Object.assign(peer, {
    hits,
    lowerWater() {
      assert.ok(water && peer.complete && peer.chunkAcks === 1 && stage === 'wall');
      const body = removeCenter(true);
      body[9] = 93; // source level 0 -> nonfalling level 7, not a local mutation.
      peer.sendPlay(body);
      stage = 'hole';
    },
    clearCenter() {
      assert.ok(peer.complete && peer.chunkAcks === 1 && stage === 'wall');
      peer.sendPlay(removeCenter(plant));
      stage = 'hole';
    },
    clearPassage() {
      assert.equal(stage, 'hole');
      peer.sendPlay(removeRemaining(withWitness));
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
  test('ore column carries raw iron and diamond on both host stones', () => {
    const packet = fixtureNaturalColumn('ore');
    const at = packet.length - 7 - 2 - 2048;
    assert.deepEqual([...packet.subarray(at - 10, at)], [0, 9, 0x83, 1, 0x84, 1, 0xbb, 0x29, 0xbc, 0x29]);
    const word = packet.readBigUInt64BE(at + (2 * 16 + 7) * 8);
    assert.deepEqual([4, 6, 8, 10].map(x => Number((word >> BigInt(4 * x)) & 15n)), [2, 3, 4, 5]);
  });
  test('Nether fixture uses exact netherrack, soul soil, basalt and smooth basalt states', () => {
    const packet = fixtureNaturalColumn('nether');
    const at = packet.length - 7 - 2 - 2048;
    assert.deepEqual([...packet.subarray(at - 11, at)], [0, 9, 0xd5, 0x36, 0xd7, 0x36, 0xd9, 0x36, 0xc5, 0xfa, 1]);
    assert.throws(() => fixtureNaturalColumn('unknown'), /unknown terrain fixture palette/);
  });
  test('stonework and wood fixture palettes use independent exact wire bytes', () => {
    for (const [kind, hex] of [
      ['masonry', '00090ea81aca3ca869'],
      ['wood', '0009129701de0119'],
    ]) {
      const packet = fixtureNaturalColumn(kind);
      const storage = packet.length - 7 - 2 - 2048;
      const palette = Buffer.from(hex, 'hex');
      assert.deepEqual(packet.subarray(storage - palette.length, storage), palette);
      assert.equal(packet.readInt16BE(storage - palette.length - 6), 280);
      const band = packet.readBigUInt64BE(storage + (2 * 16 + 7) * 8);
      assert.deepEqual([4, 6, 8, 10].map(x => Number((band >> BigInt(4*x)) & 15n)), [2, 3, 4, 5]);
    }
  });

  test('glass fixtures use exact framed cube IDs, one solid witness and one final update', () => {
    const packet = fixtureNaturalColumn('glass');
    const at = packet.length - 7 - 2 - 2048;
    const expected = Buffer.from('0009c837c537b20499d401c167', 'hex');
    assert.deepEqual(packet.subarray(at - expected.length, at), expected);
    assert.equal(packet.readUInt16BE(at - expected.length - 6), 281);
    const witness = packet.readBigUInt64BE(at + (2 * 16 + 6) * 8);
    assert.equal((witness >> 32n) & 15n, 6n);
    assert.deepEqual(removeRemaining(true), Buffer.from('54000000000000000003f110f310e210', 'hex'));
  });

  test('leaf fixture keeps exact natural dry state bytes instead of local materials', () => {
    const packet = fixtureNaturalColumn('leaves');
    const at = packet.length - 7 - 2 - 2048;
    const expected = Buffer.from('00099b028b03ff01db03c167', 'hex');
    assert.deepEqual(packet.subarray(at - expected.length, at), expected);
    assert.equal(packet.readUInt16BE(at - expected.length - 6), 281);
  });

  test('dry plant fixture uses exact registry IDs and removes the y=1 plant, not the ground', () => {
    const packet = fixtureNaturalColumn('plants');
    const at = packet.length - 7 - 2 - 2048;
    const expected = Buffer.from('0009c811c911ca119412c167', 'hex');
    assert.deepEqual(packet.subarray(at - expected.length, at), expected);
    assert.equal(packet.readUInt16BE(at - expected.length - 6), 265);
    assert.deepEqual(removeCenter(true), Buffer.from('08000002000000700100', 'hex'));
  });

  test('water fixture carries raw source, both flow heights and a falling state', () => {
    const packet = fixtureNaturalColumn('water');
    const at = packet.length - 7 - 2 - 2048;
    const expected = Buffer.from('00095d575665c167', 'hex');
    assert.deepEqual(packet.subarray(at - expected.length, at), expected);
    assert.equal(packet.readUInt16BE(at - expected.length - 6), 265);
  });

}
