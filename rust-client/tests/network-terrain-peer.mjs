// Independent protocol-776 fixture, not a public Wisp proxy or Minecraft server.
const string = text => Buffer.concat([varint(Buffer.byteLength(text)), Buffer.from(text)]);
export const terrainSpawn = [8, 1, 12];
export const terrainYaw = 180;

function varint(value) {
  const bytes = [];
  do {
    bytes.push((value & 127) | (value > 127 ? 128 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
}

function nbtField(tag, name, content) {
  return Buffer.concat([Buffer.from([tag, 0, name.length]), Buffer.from(name), Buffer.from(content)]);
}

export function fixtureRegistries() {
  const dimension = Buffer.concat([
    Buffer.from([7]), string('minecraft:dimension_type'), Buffer.from([1]),
    string('minecraft:overworld'), Buffer.from([1, 10]),
    nbtField(3, 'min_y', [0, 0, 0, 0]),
    nbtField(3, 'height', [0, 0, 0, 16]),
    nbtField(1, 'has_skylight', [1]), Buffer.from([0]),
  ]);
  const biome = Buffer.concat([
    Buffer.from([7]), string('minecraft:worldgen/biome'), Buffer.from([1]),
    string('minecraft:plains'), Buffer.from([0]),
  ]);
  return [dimension, biome];
}

export function fixtureChunk() {
  // A grass floor and a 3-high stone wall. Use actual protocol-776 block state
  // IDs and a 4-bit indirect palette; the first value occupies the low bits.
  const ids = [0, 9, 1];
  const packed = Buffer.alloc(256 * 8);
  let nonEmpty = 0;
  for (let word = 0; word < 256; ++word) {
    let bits = 0n;
    for (let slot = 0; slot < 16; ++slot) {
      const n = word * 16 + slot;
      const y = n >>> 8;
      const z = (n >>> 4) & 15;
      const state = y === 0 ? 1 : z === 7 && y <= 3 ? 2 : 0;
      bits |= BigInt(state) << BigInt(slot * 4);
      if (state !== 0) ++nonEmpty;
    }
    packed.writeBigUInt64BE(bits, word * 8);
  }
  const counts = Buffer.alloc(4);
  counts.writeUInt16BE(nonEmpty);
  const sections = Buffer.concat([counts, Buffer.from([4, ids.length, ...ids]), packed, Buffer.from([0, 0])]);
  return Buffer.concat([
    Buffer.from([0x2d]), Buffer.alloc(8), Buffer.from([0]), // column (0,0), zero heightmaps
    varint(sections.length), sections, Buffer.from([0]), // zero block entities
    Buffer.alloc(6), // four empty light masks and two empty lists
  ]);
}
