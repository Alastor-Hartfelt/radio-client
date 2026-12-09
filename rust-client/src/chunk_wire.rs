//! Java 26.2/776 outer chunk and lighting envelopes (mc26-data v0.262.2).
//! These parsers locate borrowed section and light data. They don't decode
//! palettes, interpret NBT, apply light values, or render geometry.
use crate::{
    framing::MAX_PACKET_BYTES,
    network_nbt::{self, NbtError, NetworkNbt},
    protocol::{decode_varint, DecodeError},
};

pub const CLIENTBOUND_CHUNK_WITH_LIGHT: i32 = 0x2d;
pub const CLIENTBOUND_LIGHT_UPDATE: i32 = 0x30;

const MIN_LIGHT_BYTES: usize = 6; // Four mask lengths and two array-list lengths.
const MAX_SECTION_BYTES: usize = 2 * 1024 * 1024;
const MAX_HEIGHTMAP_WORDS: usize = 256; // Local sanity cap, not a protocol height limit.
const MAX_BLOCK_ENTITIES: usize = 262_144; // Local resource cap.

#[derive(Debug, PartialEq, Eq)]
pub enum ChunkError {
    PacketTooLarge,
    Truncated,
    InvalidVarInt,
    InvalidLength,
    UnknownHeightmap(i32),
    DuplicateHeightmap(HeightmapKind),
    InvalidBlockEntityType(i32),
    InvalidBlockEntityTag(u8),
    BlockEntityNbt(NbtError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HeightmapKind {
    WorldSurfaceWorldgen = 0,
    WorldSurface = 1,
    OceanFloorWorldgen = 2,
    OceanFloor = 3,
    MotionBlocking = 4,
    MotionBlockingNoLeaves = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heightmap<'a> {
    pub kind: HeightmapKind,
    /// Exact bytes of the counted big-endian words, excluding the length VarInt.
    pub words_be: &'a [u8],
}

impl Heightmap<'_> {
    pub fn words(&self) -> impl ExactSizeIterator<Item = u64> + '_ {
        self.words_be.chunks_exact(8).map(|w| {
            u64::from_be_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]])
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockEntity<'a> {
    pub packed_xz: u8,
    pub y: i16,
    pub type_id: i32,
    pub tag: Option<NetworkNbt<'a>>,
}

impl BlockEntity<'_> {
    pub fn local_x(&self) -> u8 {
        self.packed_xz >> 4
    }

    pub fn local_z(&self) -> u8 {
        self.packed_xz & 0x0f
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ChunkWithLight<'a> {
    pub x: i32,
    pub z: i32,
    pub heightmaps: Vec<Heightmap<'a>>,
    pub section_payload: &'a [u8],
    pub block_entities: Vec<BlockEntity<'a>>,
    /// Remaining bytes; caller must validate with actual dimension section count.
    pub light_payload: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub struct LightUpdate<'a> {
    pub x: i32,
    pub z: i32,
    /// Remaining bytes; caller must validate with actual dimension section count.
    pub light_payload: &'a [u8],
}

/// Read an envelope after its packet ID and transport framing have been removed.
/// Success validates chunk metadata but does not validate sections or the full light data.
pub fn decode_chunk_with_light(payload: &[u8]) -> Result<ChunkWithLight<'_>, ChunkError> {
    let mut r = Reader::new(payload)?;
    let x = i32::from_be_bytes(r.array()?);
    let z = i32::from_be_bytes(r.array()?);

    let heightmap_count = r.length(6)?;
    let mut heightmaps = Vec::with_capacity(heightmap_count);
    let mut seen = 0u8;
    for _ in 0..heightmap_count {
        let kind = match r.varint()? {
            0 => HeightmapKind::WorldSurfaceWorldgen,
            1 => HeightmapKind::WorldSurface,
            2 => HeightmapKind::OceanFloorWorldgen,
            3 => HeightmapKind::OceanFloor,
            4 => HeightmapKind::MotionBlocking,
            5 => HeightmapKind::MotionBlockingNoLeaves,
            id => return Err(ChunkError::UnknownHeightmap(id)),
        };
        let bit = 1 << kind as u8;
        if seen & bit != 0 {
            return Err(ChunkError::DuplicateHeightmap(kind));
        }
        seen |= bit;
        let word_count = r.length(MAX_HEIGHTMAP_WORDS)?;
        let words_be = r.take(word_count * 8)?;
        heightmaps.push(Heightmap { kind, words_be });
    }

    let section_len = r.length(MAX_SECTION_BYTES)?;
    let section_payload = r.take(section_len)?;
    let entity_count = r.length(MAX_BLOCK_ENTITIES)?;
    // Minimum per record: packed X/Z, i16 Y, type VarInt, nullable NBT tag ID.
    let entity_bytes = r.0.len().checked_sub(MIN_LIGHT_BYTES).ok_or(ChunkError::Truncated)?;
    if entity_count > entity_bytes / 5 {
        return Err(ChunkError::Truncated);
    }
    // Don't allocate a large metadata vector before validating actual records.
    let mut block_entities = Vec::with_capacity(entity_count.min(1024));
    for _ in 0..entity_count {
        let packed_xz = r.array::<1>()?[0];
        let y = i16::from_be_bytes(r.array()?);
        let type_id = r.varint()?;
        if type_id < 0 {
            return Err(ChunkError::InvalidBlockEntityType(type_id));
        }
        let tag = match r.0.first().copied().ok_or(ChunkError::Truncated)? {
            0 => {
                r.take(1)?;
                None
            }
            10 => {
                // Keep the mandatory lighting prefix out of the NBT reader’s
                // budget; a missing compound terminator cannot consume it all.
                let available = r.0.len().checked_sub(MIN_LIGHT_BYTES).ok_or(ChunkError::Truncated)?;
                let (tag, read) = network_nbt::decode_prefix(&r.0[..available])
                    .map_err(ChunkError::BlockEntityNbt)?;
                r.take(read)?;
                Some(tag)
            }
            other => return Err(ChunkError::InvalidBlockEntityTag(other)),
        };
        block_entities.push(BlockEntity { packed_xz, y, type_id, tag });
    }

    Ok(ChunkWithLight { x, z, heightmaps, section_payload, block_entities, light_payload: r.light()? })
}

/// Standalone light updates use signed VarInt coordinates, unlike full chunks.
pub fn decode_light_update(payload: &[u8]) -> Result<LightUpdate<'_>, ChunkError> {
    let mut r = Reader::new(payload)?;
    let x = r.varint()?;
    let z = r.varint()?;
    Ok(LightUpdate { x, z, light_payload: r.light()? })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn new(input: &'a [u8]) -> Result<Self, ChunkError> {
        // Both supported IDs consume one byte of the decoded packet budget.
        if input.len() >= MAX_PACKET_BYTES {
            return Err(ChunkError::PacketTooLarge);
        }
        Ok(Self(input))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], ChunkError> {
        if n > self.0.len() {
            return Err(ChunkError::Truncated);
        }
        let (field, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(field)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], ChunkError> {
        self.take(N)?.try_into().map_err(|_| ChunkError::Truncated)
    }

    fn varint(&mut self) -> Result<i32, ChunkError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => ChunkError::Truncated,
            DecodeError::Overflow => ChunkError::InvalidVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn length(&mut self, max: usize) -> Result<usize, ChunkError> {
        let size = usize::try_from(self.varint()?).map_err(|_| ChunkError::InvalidLength)?;
        if size > max {
            return Err(ChunkError::InvalidLength);
        }
        Ok(size)
    }

    fn light(self) -> Result<&'a [u8], ChunkError> {
        if self.0.len() < MIN_LIGHT_BYTES {
            return Err(ChunkError::Truncated);
        }
        Ok(self.0)
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    const COORDS: &[u8] = b"\xff\xff\xff\xfe\x00\x00\x00\x05";
    const LIGHT: &[u8] = &[0; 6];

    #[test]
    fn borrowed_boundaries_and_nullable_block_entities_match_wire_layout() {
        let mut payload = COORDS.to_vec();
        payload.extend(b"\x02\x01\x01\x01\x23\x45\x67\x89\xab\xcd\xef\x04\x00");
        payload.extend(b"\x03\xaa\xbb\xcc"); // opaque section bytes
        payload.extend(b"\x02\xfe\xff\xc0\x81\x01\x00\x02\x00\x41\x03\x0a\x00");
        payload.extend(LIGHT);
        let chunk = decode_chunk_with_light(&payload).unwrap();
        assert_eq!((chunk.x, chunk.z), (-2, 5));
        assert_eq!(chunk.heightmaps[0].kind, HeightmapKind::WorldSurface);
        assert_eq!(chunk.heightmaps[0].words().collect::<Vec<_>>(), [0x0123456789abcdef]);
        assert_eq!(chunk.heightmaps[1].kind, HeightmapKind::MotionBlocking);
        assert_eq!(chunk.heightmaps[1].words().len(), 0);
        assert_eq!(chunk.section_payload, &[0xaa, 0xbb, 0xcc]);
        assert_eq!(chunk.section_payload.as_ptr(), payload[22..].as_ptr());
        assert_eq!(chunk.block_entities[0], BlockEntity { packed_xz: 0xfe, y: -64, type_id: 129, tag: None });
        assert_eq!(chunk.block_entities[0].local_x(), 15);
        assert_eq!(chunk.block_entities[0].local_z(), 14);
        assert_eq!(chunk.block_entities[1].tag.unwrap().as_bytes(), &[10, 0]);
        assert_eq!(chunk.light_payload, LIGHT);
        assert_eq!(chunk.light_payload.as_ptr(), payload[payload.len()-6..].as_ptr());
    }

    #[test]
    fn validates_counts_ids_and_embedded_nbt() {
        let decode = |tail: &[u8]| {
            let mut payload = COORDS.to_vec();
            payload.extend(tail);
            decode_chunk_with_light(&payload).unwrap_err()
        };
        assert_eq!(decode(b"\x07"), ChunkError::InvalidLength);
        assert_eq!(decode(b"\x01\x06"), ChunkError::UnknownHeightmap(6));
        assert_eq!(decode(b"\x02\x01\x00\x01"), ChunkError::DuplicateHeightmap(HeightmapKind::WorldSurface));
        assert_eq!(decode(b"\x01\x01\x81\x02"), ChunkError::InvalidLength);
        assert_eq!(decode(b"\x00\xff\xff\xff\xff\x0f"), ChunkError::InvalidLength);
        let mut section_overflow = vec![0];
        encode_varint((MAX_SECTION_BYTES + 1) as i32, &mut section_overflow);
        assert_eq!(decode(&section_overflow), ChunkError::InvalidLength);
        assert_eq!(decode(b"\x00\x00\x02\x00\x00\x00\x00\x00\x00"), ChunkError::Truncated);

        let mut tail = vec![0, 0, 1, 0, 0, 0, 0, 3];
        tail.extend(LIGHT);
        assert_eq!(decode(&tail), ChunkError::InvalidBlockEntityTag(3));
        tail[7] = 10;
        assert_eq!(decode(&tail), ChunkError::BlockEntityNbt(NbtError::Incomplete));
    }

    #[test]
    fn standalone_light_coordinates_are_signed_varints_and_preserve_payload() {
        let mut update = Vec::new();
        encode_varint(-2, &mut update);
        encode_varint(128, &mut update);
        let start = update.len();
        update.extend(LIGHT);
        let envelope = decode_light_update(&update).unwrap();
        assert_eq!((envelope.x, envelope.z), (-2, 128));
        assert_eq!(envelope.light_payload.as_ptr(), update[start..].as_ptr());
        assert_eq!(decode_light_update(&update[..update.len()-1]), Err(ChunkError::Truncated));
        assert_eq!(decode_light_update(&[0xff, 0xff, 0xff, 0xff, 0x1f]), Err(ChunkError::InvalidVarInt));
    }
}
