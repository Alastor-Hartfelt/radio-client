// Controlled stationary jump fixture for loopback direct EaglerX v5 / Java 776.
// This checks transmitted movement, not vanilla jump timing or live-server parity.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';
import { terrainSpawn } from './network-terrain-peer.mjs';

export const jumpTerrainUsername = directInteractiveUsername;
const floorY = terrainSpawn[1];
const bodyHeight = 1.8;
const ceilingY = 3;
const minimumRise = 0.08;
const groundEpsilon = 0.0125;
const sampleCap = 512;

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

/** A grass floor with an optional dry 2x2 stone ceiling over the spawn footprint.
 * Return a raw Level Chunk With Light body and pair with fixtureRegistries(). */
export function fixtureJumpChunk({ ceiling = false } = {}) {
  // Paletted index 1 = grass (registry 9), index 2 = stone (registry 1).
  const packed = Buffer.alloc(2048);
  const grassRow = 0x1111111111111111n;
  for (let z = 0; z < 16; ++z) packed.writeBigUInt64BE(grassRow, z * 8);
  if (ceiling) {
    const [spawnX, , spawnZ] = terrainSpawn;
    const ceilingRow = (2n << BigInt((spawnX - 1) * 4)) | (2n << BigInt(spawnX * 4));
    for (const z of [spawnZ - 1, spawnZ]) {
      packed.writeBigUInt64BE(ceilingRow, (ceilingY * 16 + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(ceiling ? 260 : 256);
  const section = Buffer.concat([counts, Buffer.from([4, 3, 0, 9, 1]), packed, Buffer.from([0, 0])]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7),
  ]);
}

export function createJumpTerrainPeer({ send, ceiling = false }) {
  const samples = [];
  let state = 'idle';
  let peak = floorY;
  let riseAt = null;
  let descentAt = null;
  let landingAt = null;
  let count = 0;
  const maxY = ceiling ? ceilingY - bodyHeight + 0.05 : floorY + 2.5;
  const peer = createDirectInteractivePeer({
    send,
    column: () => fixtureJumpChunk({ ceiling }),
    validateMovement(sample) {
      const { x, y, z, collided, onGround } = sample;
      assert.ok(Math.abs(x - terrainSpawn[0]) < 0.01 && Math.abs(z - terrainSpawn[2]) < 0.01,
        'a stationary jump must preserve signed X/Z coordinates');
      assert.ok(!collided, 'stationary vertical motion must not report horizontal collision');
      assert.ok(y >= floorY - groundEpsilon && y <= maxY,
        'jump exceeded the controlled floor/ceiling height range');
      const atFloor = Math.abs(y - floorY) <= groundEpsilon;
      assert.ok(!onGround || atFloor, 'on-ground flag asserted above the fixture floor');
      if (state === 'idle' || state === 'landed') {
        assert.ok(atFloor, 'fixture jumped without a newly armed Space press');
        return true;
      }

      const sampleIndex = count++;
      if (state === 'waiting' && y >= floorY + minimumRise) {
        assert.equal(onGround, false, 'ascending above floor must be airborne');
        riseAt = sampleIndex;
        state = 'airborne';
      }
      if (state === 'airborne') {
        if (y < peak - groundEpsilon && descentAt === null) descentAt = sampleIndex;
        if (atFloor && onGround) {
          assert.notEqual(descentAt, null, 'contact must follow a descent');
          landingAt = sampleIndex;
          state = 'landed';
        }
      }
      peak = Math.max(peak, y);
      if (samples.length === sampleCap) samples.shift();
      samples.push({ ...sample });
      return true;
    },
  });
  return Object.defineProperties(Object.assign(peer, {
    beginJump() {
      assert.ok(peer.complete && peer.chunkAcks >= 1 && !peer.closed &&
        (state === 'idle' || state === 'landed'), 'arm only one jump at a time after terrain acknowledgement');
      state = 'waiting';
      peak = floorY;
      riseAt = null;
      descentAt = null;
      landingAt = null;
      count = 0;
      samples.length = 0;
    },
  }), {
    jumpState: { enumerable: true, get: () => state },
    peakY: { enumerable: true, get: () => peak },
    jumpSamples: { enumerable: true, get: () => samples.map(sample => ({ ...sample })) },
    jumpOrder: { enumerable: true, get: () => ({ riseAt, descentAt, landingAt }) },
  });
}
