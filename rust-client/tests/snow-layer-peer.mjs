// Direct, synthetic Java 26.2/776 snow fixture. Raw IDs: pinned v0.262.2 blocks.json.
// Layer 1 targets at 2/16 but supplies no support; layer 8 targets at 16/16 but supports at 14/16.
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { createDirectInteractivePeer, directInteractiveUsername } from './direct-interactive-peer.mjs';

export const snowRayPath = '/snow-layer-ray';
export const snowFloorPath = '/snow-layer-floor';
export const snowUsername = directInteractiveUsername;
const one = 6919;
const eight = 6926;
const bands = { one: 8, eight: 10 };
const eye = 1.62;
const wallY = 3; // Keep even the lowest beam's player body above the underlying grass.
const fractions = [1 / 16, 3 / 16, 15.5 / 16];

function varint(value) {
  const bytes = [];
  do { bytes.push((value & 127) | (value > 127 ? 128 : 0)); value >>>= 7; } while (value);
  return Buffer.from(bytes);
}

function hitPosition(x, y, z) {
  const field = Buffer.alloc(8);
  field.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y));
  return field;
}

function depthUpdate() {
  return Buffer.concat([Buffer.from([8]), hitPosition(8, wallY, 7), varint(eight)]);
}

export function snowPose(lane, heightIndex) {
  assert.ok(Object.hasOwn(bands, lane) && Object.hasOwn(fractions, heightIndex));
  return { position: [bands[lane] + 0.5, wallY + fractions[heightIndex] - eye, 11.5], yaw: 180, pitch: 0 };
}

export function fixtureSnowColumn() {
  const palette = [0, 9, 1, one, eight];
  const storage = Buffer.alloc(2048);
  let occupied = 0;
  for (let y = 0; y < 16; ++y) {
    for (let z = 0; z < 16; ++z) {
      let word = 0n;
      for (let x = 0; x < 16; ++x) {
        let index = y === 0 ? 1 : 0;
        if (y === 1 && (z === 11 || z === 12)) {
          index = x === 7 || x === 8 ? 3 : x === 10 || x === 11 ? 4 : x === 4 ? 2 : 0;
        }
        if (y === wallY && (z === 6 || z === 7) && (x === 8 || x === 10)) {
          index = z === 6 ? 2 : x === 8 ? 3 : 4;
        }
        if (index) ++occupied;
        word |= BigInt(index) << BigInt(x * 4);
      }
      storage.writeBigUInt64BE(word, (16 * y + z) * 8);
    }
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(occupied);
  const section = Buffer.concat([
    counts, Buffer.from([4, palette.length]), ...palette.map(varint), storage, Buffer.from([0, 0]),
  ]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), varint(section.length), section, Buffer.alloc(7)]);
}

export function createSnowLayerPeer({ send, gravity = false }) {
  let pending;
  let deepened = false;
  const results = [];
  const peer = createDirectInteractivePeer({
    send, column: fixtureSnowColumn,
    validateMovement({ x, y, z, onGround }) {
      if (!gravity) return x >= 8.4 && x <= 10.6 && y >= 1.4 && y <= 2.5 && z > 8.5 && z <= 11.6;
      const support = x >= 10.3 ? 1.875 : x < 5 ? 2 : 1;
      return z >= 11.35 && z <= 12.65 && y >= 0.997 && y <= 3 &&
        (!onGround || Math.abs(y - support) < 0.003);
    },
    onPlayMessage(message) {
      if (message[0] === 0x42) {
        assert.ok(pending && !pending.hit, 'one use-on-block per armed snow ray');
        const { lane, height } = pending;
        const z = lane === 'eight' || deepened || height === 0 ? 7 : 6;
        assert.equal(message.length, 26);
        assert.equal(message[1], 0);
        assert.deepEqual(message.subarray(2, 10), hitPosition(bands[lane], wallY, z),
          'snow target height must choose front layer or stone backing exactly');
        assert.equal(message[10], 3, 'south face');
        assert.ok([11, 15, 19].every((offset, i) =>
          Math.abs(message.readFloatBE(offset) - [0.5, fractions[height], 1][i]) < 0.003));
        assert.deepEqual(message.subarray(23), Buffer.from([0, 0, results.length + 1]));
        pending.hit = [bands[lane], wallY, z];
        return true;
      }
      if (message[0] === 0x3f) {
        assert.ok(pending?.hit, 'ray must finish with exactly one following swing');
        assert.deepEqual(message, Buffer.from([0x3f, 0]));
        results.push(pending.hit);
        pending = undefined;
        peer.sendPlay(Buffer.from([4, results.length]));
        return true;
      }
      return false;
    },
  });
  return Object.defineProperties(Object.assign(peer, {
    armRay(lane, height) {
      assert.ok(peer.complete && peer.chunkAcks === 1 && !gravity && !pending && results.length < 8);
      const pose = snowPose(lane, height);
      pending = { lane, height };
      return pose;
    },
    deepenSnow() {
      assert.ok(peer.complete && peer.chunkAcks === 1 && !gravity && !pending && !deepened);
      peer.sendPlay(depthUpdate());
      deepened = true;
    },
  }), { rays: { enumerable: true, get: () => results.map(hit => [...hit]) } });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  test('raw 776 snow layers and signed registry update preserve exact section locations', () => {
    const body = fixtureSnowColumn();
    const start = body.length - 7 - 2 - 2048;
    assert.deepEqual([...body.subarray(start - 7, start)], [0, 9, 1, 0x87, 0x36, 0x8e, 0x36]);
    assert.equal(body.readInt16BE(start - 13), 270);
    const index = (x, y, z) => Number((body.readBigUInt64BE(start + (16 * y + z) * 8) >> BigInt(x * 4)) & 15n);
    assert.deepEqual([index(8, 3, 7), index(10, 3, 7), index(8, 3, 6)], [3, 4, 2]);
    assert.deepEqual([index(8, 1, 12), index(10, 1, 12), index(4, 1, 12), index(8, 0, 12)], [3, 4, 2, 1]);
    assert.deepEqual(depthUpdate(), Buffer.from('0800000200000070038e36', 'hex'));
  });
}
