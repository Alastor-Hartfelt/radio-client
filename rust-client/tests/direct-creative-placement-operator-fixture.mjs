// Synthetic-only witness for an explicitly scoped Direct v5/Java 26.2
// right-click placement. The peer is not Minestom or an official proxy.
// Expected private Wasm seam: probe_eagler_local_creative_place(proxyPort)
// accepts only the exact fixture page below and fixed RadioFixture profile.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';
import { test } from 'node:test';
import { createDirectInteractivePeer } from './direct-interactive-peer.mjs';

const HOST = '127.0.0.1';
const PAGE = '/local-direct-creative-place.html';
const JS = '/pkg/radio_rust_web.js';
const WASM = '/pkg/radio_rust_web_bg.wasm';
const BINDING = 'probe_eagler_local_creative_place';
const RESULT = 'Direct loopback one-shot creative placement completed';
const SUPPORT = Buffer.from('0000020000008000', 'hex'); // [8,0,8], face Up.
const PLACE = Buffer.from('08000002000000800101', 'hex'); // [8,1,8] → raw STONE 1.
const ACK = Buffer.from([4, 1]);
const SWING = Buffer.from([0x3f, 0]);
const fullName = Buffer.from('RadioFixture'), simpleName = Buffer.from('Radio');
const finiteNear = (a, b, tolerance) => Number.isFinite(a) && Math.abs(a - b) <= tolerance;

function assertPlacement(bytes) {
  assert.equal(bytes.length, 26, 'exact one unframed Use Item On packet');
  assert.deepEqual(bytes.subarray(0, 11),
    Buffer.concat([Buffer.from([0x42, 0]), SUPPORT, Buffer.from([1])]),
    'main hand, exact support position and Up face');
  const [x, y, z] = [11, 15, 19].map(at => bytes.readFloatBE(at));
  assert.ok(finiteNear(x, 0.5, 0.01) && y === 1 && finiteNear(z, 0.49, 0.04),
    'finite ray cursor on the expected area of the stone top');
  assert.deepEqual(bytes.subarray(23), Buffer.from([0, 0, 1]), 'outside block/border, sequence one');
}

function column() {
  // Floor y=0 is stone. Both blocks at x=8,z=8 are initially air, leaving
  // a real path between y=1/2 wall stacks that placement will obstruct.
  const packed = Buffer.alloc(2048);
  for (let z = 0; z < 16; z++) packed.writeBigUInt64BE(0x1111111111111111n, z * 8);
  for (const y of [1, 2]) packed.writeBigUInt64BE(0x110111n << 20n, (y * 16 + 8) * 8);
  const section = Buffer.concat([Buffer.from([1, 10, 0, 0, 4, 2, 0, 1]), packed, Buffer.alloc(2)]);
  const length = Buffer.from([0x80 | (section.length & 127), section.length >> 7]);
  return Buffer.concat([Buffer.from([0x2d]), Buffer.alloc(9), length, section, Buffer.alloc(7)]);
}
const inventory = Buffer.from([0x12, 0, 1, 46, ...Array(36).fill(0), 1, 1, 0, 0, ...Array(10).fill(0)]);
const selection = Buffer.from([0x69, 0]);

if (process.argv.includes('--wire-only')) {
  test('independent 776 placement grammar rejects unrelated or malformed actions', () => {
    const exact = Buffer.alloc(26);
    Buffer.concat([Buffer.from([0x42, 0]), SUPPORT, Buffer.from([1])]).copy(exact);
    [0.5, 1, 0.49].forEach((n, i) => exact.writeFloatBE(n, 11 + 4 * i));
    exact[25] = 1;
    assertPlacement(exact);
    for (const [at, replacement] of [[0, 0x29], [1, 1], [8, 0x81], [10, 3], [23, 1], [24, 1], [25, 2]]) {
      const wrong = Buffer.from(exact); wrong[at] = replacement;
      assert.throws(() => assertPlacement(wrong));
    }
    const nan = Buffer.from(exact); nan.writeFloatBE(NaN, 11);
    assert.throws(() => assertPlacement(nan));
    assert.throws(() => assertPlacement(exact.subarray(0, -1)));
    assert.deepEqual(PLACE, Buffer.concat([Buffer.from([8]), SUPPORT.subarray(0, 7), Buffer.from([1, 1])]));
    assert.equal(inventory[3], 46);
    assert.deepEqual(inventory.subarray(40, 44), Buffer.from([1, 1, 0, 0]));
    const wireColumn = column();
    const state = (x, y, z) => Number(
      wireColumn.readBigUInt64BE(20 + (y * 16 + z) * 8) >> BigInt(x * 4) & 15n);
    assert.equal(state(8, 0, 8), 1, 'exact support is resident stone');
    assert.equal(state(8, 1, 8), 0, 'destination begins as resident air');
    assert.equal(state(8, 2, 8), 0, 'headroom exists before placement');
    for (const x of [5, 6, 7, 9, 10]) {
      assert.equal(state(x, 1, 8), 1);
      assert.equal(state(x, 2, 8), 1);
    }
  });
}
