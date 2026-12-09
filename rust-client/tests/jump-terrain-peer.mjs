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

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  const open = [
    '0102000100050001030805526164696f04746573740005526164696f',
    '0405526164696f000000000000', '08', '0005656e5f75730800017f01000000',
    '0700', '0580000025', '03', '00ac02',
    '1f40200000000000003ff00000000000004028000000000000433400000000000000',
  ].map(value => Buffer.from(value, 'hex'));

  function start(ceiling = false) {
    const sent = [];
    const peer = createJumpTerrainPeer({ send: message => sent.push(message), ceiling });
    assert.throws(() => peer.beginJump(), /after terrain acknowledgement/);
    for (const body of open) peer.receive(body, true);
    assert.deepEqual(sent.at(-3), fixtureJumpChunk({ ceiling }));
    peer.receive(Buffer.from([0x0b, 0x40, 0x80, 0, 0]), true);
    const heartbeat = sent.at(-1);
    assert.ok(heartbeat.readBigInt64BE(1) < 0n);
    peer.receive(Buffer.concat([Buffer.from([0x1c]), heartbeat.subarray(1)]), true);
    return peer;
  }

  function movement(y, flags, x = 8, z = 12) {
    const body = Buffer.alloc(34);
    body[0] = 0x1f;
    body.writeDoubleBE(x, 1);
    body.writeDoubleBE(y, 9);
    body.writeDoubleBE(z, 17);
    body.writeFloatBE(180, 25);
    body[33] = flags;
    return body;
  }

  test('flat jump peer requires airborne rise, downward motion, and an authoritative grounded landing report', () => {
    const peer = start();
    peer.beginJump();
    assert.equal(peer.jumpState, 'waiting');
    assert.throws(() => peer.beginJump(), /one jump at a time/);
    for (const [y, flags] of [[1, 1], [1.2, 0], [2.1, 0], [1.8, 0], [1, 0], [1, 1]]) {
      peer.receive(movement(y, flags), true);
    }
    assert.equal(peer.jumpState, 'landed');
    assert.equal(peer.peakY, 2.1);
    assert.deepEqual(peer.jumpOrder, { riseAt: 1, descentAt: 3, landingAt: 5 });
    assert.deepEqual(peer.jumpSamples.map(({ y, onGround }) => [y, onGround]),
      [[1, true], [1.2, false], [2.1, false], [1.8, false], [1, false], [1, true]]);
    assert.throws(() => peer.receive(movement(1.2, 0), true), /without a newly armed/);
    peer.observeClose(1000);
  });

  test('floor and optional solid four-block ceiling differ on the wire; capped jump still lands', () => {
    const flat = fixtureJumpChunk();
    const cap = fixtureJumpChunk({ ceiling: true });
    assert.equal(flat.length, cap.length);
    const storage = cap.length - 7 - 2 - 2048;
    assert.equal(flat.readUInt16BE(storage - 9), 256);
    assert.equal(cap.readUInt16BE(storage - 9), 260);
    assert.equal(cap.readBigUInt64BE(storage + 12 * 8), 0x1111111111111111n);
    for (const z of [11, 12]) {
      assert.equal(cap.readBigUInt64BE(storage + (3 * 16 + z) * 8), 0x220000000n);
      assert.equal(flat.readBigUInt64BE(storage + (3 * 16 + z) * 8), 0n);
    }

    const peer = start(true);
    peer.beginJump();
    assert.throws(() => peer.receive(movement(1.26, 0), true), /floor\/ceiling height range/);
    for (const [y, flags] of [[1.1, 0], [1.2, 0], [1.12, 0], [1, 1]]) peer.receive(movement(y, flags), true);
    assert.equal(peer.peakY, 1.2);
    assert.equal(peer.jumpState, 'landed');
  });

  test('invalid signed position or flags never count as a jump', () => {
    const peer = start();
    peer.beginJump();
    assert.throws(() => peer.receive(movement(1.2, 1), true), /on-ground flag/);
    assert.throws(() => peer.receive(movement(1.2, 2), true), /horizontal collision/);
    assert.throws(() => peer.receive(movement(-1, 0), true), /floor\/ceiling height range/);
    assert.throws(() => peer.receive(movement(1.2, 0, -8), true), /signed X\/Z/);
    assert.throws(() => peer.receive(movement(1.2, 4), true), /movement flags/);
    assert.equal(peer.jumpState, 'waiting');
    assert.deepEqual(peer.jumpSamples, []);
  });
}
