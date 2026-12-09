// Strict, synthetic direct Java 776 fixture. Raw IDs from pinned v0.262.2
// blocks.json; outline/landing heights are tested by the actual browser runner.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const thinTerrainRayPath = '/thin-terrain-ray';
export const thinTerrainFloorPath = '/thin-terrain-floor';
export const thinTerrainUsername = directInteractiveUsername;
export const thinStates = Object.freeze({ dry: 5319, wet: 5326, path: 14815 });
export const thinTop = 15 / 16;
export const thinLanes = Object.freeze({ farmland: 8, path: 10 });
const eye = 1.62;
const wallY = 2;
const wallZ = 7;
const levels = { below: 14.5 / 16, above: 15.5 / 16 };

export function thinRayPose(lane, level) {
  assert.ok(Object.hasOwn(thinLanes, lane) && Object.hasOwn(levels, level));
  return { position: [thinLanes[lane] + 0.5, wallY + levels[level] - eye, 11.5], yaw: 180, pitch: 0 };
}

function varint(value) {
  const bytes = [];
  do { bytes.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}

function blockPosition(x, y, z) {
  const field = Buffer.alloc(8);
  field.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return field;
}

function moistureUpdate() {
  return Buffer.concat([Buffer.from([8]), blockPosition(thinLanes.farmland, wallY, wallZ), varint(thinStates.wet)]);
}

export function fixtureThinColumn() {
  const palette = [0, 9, 1, thinStates.dry, thinStates.path]; // air, grass, stone, and exact thin state IDs
  const words = Buffer.alloc(2048);
  let count = 0;
  for (let y = 0; y < 16; y++) {
    for (let z = 0; z < 16; z++) {
      let data = 0n;
      for (let x = 0; x < 16; x++) {
        let value = 0;
        if (y === 0) {
          value = z >= 11 && z <= 12 && (x === 7 || x === 8) ? 3 :
            z >= 11 && z <= 12 && (x === 10 || x === 11) ? 4 : 1;
        }
        if (y === wallY && (z === wallZ || z === wallZ - 1) && (x === 8 || x === 10)) {
          value = z === wallZ - 1 ? 2 : x === 8 ? 3 : 4;
        }
        if (value) count++;
        data |= BigInt(value) << BigInt(4 * x);
      }
      words.writeBigUInt64BE(data, (16 * y + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(count);
  const section = Buffer.concat([
    counts, Buffer.from([4, palette.length]), ...palette.map(varint), words, Buffer.from([0, 0]),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}

export function createThinTerrainPeer({ send, floor = false }) {
  let pending = null;
  let wet = false;
  const rays = [];
  const peer = createDirectInteractivePeer({
    send, column: fixtureThinColumn,
    validateMovement({ x, y, z, onGround }) {
      if (floor) {
        const expectedFloor = (x >= 7.3 && x <= 8.7) || (x >= 10.3 && x <= 11.7) ? thinTop : 1;
        return z >= 11.35 && z <= 12.65 && y >= thinTop - 0.003 && y <= 3 &&
          (!onGround || Math.abs(y - expectedFloor) < 0.003);
      }
      return x >= 8.4 && x <= 10.6 && z > 8.5 && z <= 11.6 && y >= 1.2 && y <= 1.5;
    },
    onPlayMessage(message) {
      if (message[0] === 0x42) {
        assert.ok(pending && !pending.hit, 'arm one thin terrain ray before each Use Item On');
        const z = pending.level === 'below' ? wallZ : wallZ - 1;
        assert.equal(message.length, 26);
        assert.equal(message[1], 0, 'main hand');
        assert.deepEqual(message.subarray(2, 10), blockPosition(thinLanes[pending.lane], wallY, z),
          'below thin top must hit the thin block, above it must hit backing stone');
        assert.equal(message[10], 3, 'south face');
        const cursor = [11, 15, 19].map(offset => message.readFloatBE(offset));
        assert.ok(cursor.every((value, index) => Math.abs(value - [0.5, levels[pending.level], 1][index]) < 0.003),
          'the hit must preserve exact horizontal-ray height');
        assert.deepEqual(message.subarray(23), Buffer.from([0, 0, rays.length + 1]));
        pending.hit = [thinLanes[pending.lane], wallY, z];
        return true;
      }
      if (message[0] === 0x3f) {
        assert.ok(pending?.hit, 'one main-hand swing follows each ray');
        assert.deepEqual(message, Buffer.from([0x3f, 0]));
        rays.push(pending);
        pending = null;
        peer.sendPlay(Buffer.from([4, rays.length]));
        return true;
      }
      return false;
    },
  });
  return Object.defineProperties(Object.assign(peer, {
    armRay(lane, level) {
      assert.ok(peer.complete && peer.chunkAcks === 1 && !floor && !pending && rays.length < 8);
      const pose = thinRayPose(lane, level);
      pending = { lane, level, hit: null };
      return pose;
    },
    wetFarmland() {
      assert.ok(peer.complete && peer.chunkAcks === 1 && !floor && !pending && !wet);
      peer.sendPlay(moistureUpdate());
      wet = true;
    },
  }), { rays: { enumerable: true, get: () => rays.map(ray => ({ ...ray, hit: [...ray.hit] })) } });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  test('fixture holds exact dry farmland and path states, backing stone, and one wet farmland update', () => {
    const packet = fixtureThinColumn();
    const storage = packet.length - 7 - 2 - 2048;
    assert.deepEqual([...packet.subarray(storage - 7, storage)], [0, 9, 1, 0xc7, 0x29, 0xdf, 0x73]);
    assert.equal(packet.readInt16BE(storage - 13), 260);
    const index = (x, y, z) => Number((packet.readBigUInt64BE(storage + 8 * (y * 16 + z)) >> BigInt(x * 4)) & 15n);
    assert.deepEqual([index(8, 2, 7), index(10, 2, 7), index(8, 2, 6)], [3, 4, 2]);
    assert.deepEqual([index(8, 0, 12), index(10, 0, 12), index(4, 0, 12)], [3, 4, 1]);
    assert.deepEqual(moistureUpdate(), Buffer.from('080000020000007002ce29', 'hex'));
    assert.ok(thinRayPose('farmland', 'below').position[1] + eye < wallY + thinTop);
    assert.ok(thinRayPose('farmland', 'above').position[1] + eye > wallY + thinTop);
  });
}
