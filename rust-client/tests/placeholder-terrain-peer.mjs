import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';
import { fixtureSlabChunk, slabFixture } from './slab-terrain-peer.mjs';

const center = slabFixture.lanes[1];
// Valid 776 registered state but not in the client's verified shape table.
export const unverifiedState = 13402;
export const placeholderBlock = center.specimen;
export const placeholderNeighbor = [center.specimen[0] - 1, ...center.specimen.slice(1)];

function encodeState(state) {
  return [128 | (state & 127), state >>> 7];
}

// Replace the center lane's top slab palette entry, without changing the
// column's coordinates, heightmap, packed indices, or declared length.
export function fixturePlaceholderChunk() {
  const raw = Buffer.from(fixtureSlabChunk());
  let pos = 10; // packet ID, column coords and zero heightmap entries.
  function varint() {
    let value = 0;
    for (let shift = 0; shift < 28; shift += 7) {
      const next = raw.readUInt8(pos++);
      value += (next & 127) * (2 ** shift);
      if (next < 128) return value;
    }
    assert.fail('invalid fixture VarInt');
  }
  assert.ok(varint() > 2048);
  pos += 4; // nonempty and fluid counts
  assert.equal(raw[pos++], 4, 'indirect block palette');
  const count = varint();
  for (let i = 0; i < count; ++i) {
    const start = pos;
    if (varint() !== center.state) continue;
    assert.equal(pos - start, 2);
    raw.set(encodeState(unverifiedState), start);
    return raw;
  }
  assert.fail('missing center slab palette entry');
}

export function replacePlaceholderWithAir([x, y, z]) {
  const bytes = Buffer.alloc(10);
  bytes[0] = 0x08;
  bytes.writeBigUInt64BE((BigInt(x) << 38n) | (BigInt(z) << 12n) | BigInt(y), 1);
  return bytes;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { test } = await import('node:test');
  test('unknown palette fixture keeps lengths, and removes a specific block with exact wire bytes', () => {
    const original = fixtureSlabChunk();
    const changed = fixturePlaceholderChunk();
    assert.equal(changed.length, original.length);
    const differing = [...original.keys()].filter(i => original[i] !== changed[i]);
    assert.equal(differing.length, 1);
    assert.deepEqual([...changed.subarray(differing[0], differing[0] + 2)], encodeState(unverifiedState));
    assert.deepEqual(replacePlaceholderWithAir(placeholderBlock), Buffer.from([8, 0, 0, 2, 0, 0, 0, 0x70, 1, 0]));
  });
}
