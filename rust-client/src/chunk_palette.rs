//! Minecraft Java 26.2 (protocol 776) network palettes, not disk NBT.
//! Layout verified against mc26-data v0.262.2 `packet_schema.json` and
//! `docs/protocol.md` (CHUNK_SECTIONS, PALETTED_BLOCK_STATES, PALETTED_BIOMES, packed).
//! <https://github.com/mj41/mc26-data/tree/v0.262.2>
use crate::protocol::{decode_varint, DecodeError};

const BLOCKS: usize = 16 * 16 * 16;
const BIOMES: usize = 4 * 4 * 4;

/// Exclusive upper bounds of the dense network ID spaces, not maximum IDs.
/// Biome IDs must come from the server's synchronized registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryLimits {
    pub block_states: u32,
    pub biomes: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PaletteError {
    Truncated,
    InvalidVarInt,
    InvalidRegistrySize,
    InvalidSectionCount(i16),
    InvalidSelector(u8),
    InvalidPaletteSize(i32),
    InvalidRegistryId { id: u32, limit: u32 },
    NegativeId(i32),
    InvalidPaletteIndex { index: u32, palette_len: usize },
}

#[derive(Debug, PartialEq, Eq)]
pub struct ChunkSection<'a> {
    pub non_empty_block_count: u16,
    pub fluid_count: u16,
    pub block_states: Palette<'a>,
    pub biomes: Palette<'a>,
}

/// One validated network palette. Packed longs borrow from the packet;
/// only indirect palettes allocate their (at most 256) table entries.
#[derive(Debug, PartialEq, Eq)]
pub struct Palette<'a> {
    len: usize,
    storage: Storage<'a>,
}

#[derive(Debug, PartialEq, Eq)]
enum Storage<'a> {
    Single(u32),
    Indirect { table: Vec<u32>, packed: Packed<'a> },
    Direct(Packed<'a>),
}

#[derive(Debug, PartialEq, Eq)]
struct Packed<'a> {
    bytes: &'a [u8],
    width: usize,
}

impl Packed<'_> {
    fn at(&self, index: usize) -> u32 {
        if self.width == 0 {
            return 0;
        }
        let per_long = 64 / self.width;
        let word = index / per_long * 8;
        let shift = index % per_long * self.width;
        let raw = u64::from_be_bytes(self.bytes[word..word + 8].try_into().unwrap());
        ((raw >> shift) & ((1u64 << self.width) - 1)) as u32
    }
}

impl Palette<'_> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The linear format is y-major, then z, with x varying fastest.
    pub fn get(&self, index: usize) -> Option<u32> {
        if index >= self.len {
            return None;
        }
        Some(match &self.storage {
            Storage::Single(id) => *id,
            Storage::Indirect { table, packed } => table[packed.at(index) as usize],
            Storage::Direct(packed) => packed.at(index),
        })
    }
}

impl ChunkSection<'_> {
    pub fn block_state(&self, x: usize, y: usize, z: usize) -> Option<u32> {
        (x < 16 && y < 16 && z < 16)
            .then(|| self.block_states.get((y * 16 + z) * 16 + x))
            .flatten()
    }

    /// Coordinates are local biome sample coordinates (0–3), not block coordinates.
    pub fn biome(&self, x: usize, y: usize, z: usize) -> Option<u32> {
        (x < 4 && y < 4 && z < 4)
            .then(|| self.biomes.get((y * 4 + z) * 4 + x))
            .flatten()
    }
}

/// Decode exactly one section prefix, leaving the following section untouched.
/// The caller owns section-count/dimension validation and the enclosing byte-array length.
pub fn decode_chunk_section(
    input: &[u8],
    registry: RegistryLimits,
) -> Result<(ChunkSection<'_>, usize), PaletteError> {
    let mut reader = Reader(input);
    let non_empty_block_count = reader.count()?;
    let fluid_count = reader.count()?;
    let block_states = reader.palette(BLOCKS, 4, 8, registry.block_states)?;
    let biomes = reader.palette(BIOMES, 1, 3, registry.biomes)?;
    Ok((
        ChunkSection {
            non_empty_block_count,
            fluid_count,
            block_states,
            biomes,
        },
        input.len() - reader.0.len(),
    ))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], PaletteError> {
        let Some(bytes) = self.0.get(..len) else {
            return Err(PaletteError::Truncated);
        };
        self.0 = &self.0[len..];
        Ok(bytes)
    }

    fn count(&mut self) -> Result<u16, PaletteError> {
        let value = i16::from_be_bytes(self.take(2)?.try_into().unwrap());
        if !(0..=BLOCKS as i16).contains(&value) {
            return Err(PaletteError::InvalidSectionCount(value));
        }
        Ok(value as u16)
    }

    fn varint(&mut self) -> Result<i32, PaletteError> {
        let (value, len) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => PaletteError::Truncated,
            DecodeError::Overflow => PaletteError::InvalidVarInt,
        })?;
        self.0 = &self.0[len..];
        Ok(value)
    }

    fn id(&mut self, limit: u32) -> Result<u32, PaletteError> {
        let value = self.varint()?;
        let id = u32::try_from(value).map_err(|_| PaletteError::NegativeId(value))?;
        validate_id(id, limit)?;
        Ok(id)
    }

    fn packed(&mut self, len: usize, width: usize) -> Result<Packed<'a>, PaletteError> {
        // Java derives the word count from this configuration; there is no count on the wire.
        let words = if width == 0 {
            0
        } else {
            len.div_ceil(64 / width)
        };
        Ok(Packed {
            bytes: self.take(words * 8)?,
            width,
        })
    }

    fn palette(
        &mut self,
        len: usize,
        min_indirect: u8,
        max_indirect: u8,
        limit: u32,
    ) -> Result<Palette<'a>, PaletteError> {
        if limit == 0 || limit > i32::MAX as u32 + 1 {
            return Err(PaletteError::InvalidRegistrySize);
        }
        let selector = self.take(1)?[0];
        let storage = match selector {
            0 => Storage::Single(self.id(limit)?),
            1..=127 if selector <= max_indirect => {
                let width = usize::from(selector.max(min_indirect));
                let count = self.varint()?;
                if count <= 0 || count as usize > 1 << width {
                    return Err(PaletteError::InvalidPaletteSize(count));
                }
                let mut table = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    table.push(self.id(limit)?);
                }
                let packed = self.packed(len, width)?;
                for index in 0..len {
                    let raw = packed.at(index);
                    if raw as usize >= table.len() {
                        return Err(PaletteError::InvalidPaletteIndex {
                            index: raw,
                            palette_len: table.len(),
                        });
                    }
                }
                Storage::Indirect { table, packed }
            }
            1..=127 => {
                // The selector chooses the global palette, not its bit width.
                let width = (u32::BITS - (limit - 1).leading_zeros()) as usize;
                let packed = self.packed(len, width)?;
                for index in 0..len {
                    validate_id(packed.at(index), limit)?;
                }
                Storage::Direct(packed)
            }
            _ => return Err(PaletteError::InvalidSelector(selector)),
        };
        Ok(Palette { len, storage })
    }
}

fn validate_id(id: u32, limit: u32) -> Result<(), PaletteError> {
    if id < limit {
        Ok(())
    } else {
        Err(PaletteError::InvalidRegistryId { id, limit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGISTRY: RegistryLimits = RegistryLimits {
        block_states: 32_700,
        biomes: 67,
    };

    #[test]
    fn singleton_containers_use_two_counts_and_no_word_count() {
        // 4096 occupied blocks; 258 fluids; one state ID (300) and one biome ID (65).
        let mut bytes = vec![0x10, 0, 1, 2, 0, 0xac, 2, 0, 65];
        let size = bytes.len();
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        let (section, used) = decode_chunk_section(&bytes, REGISTRY).unwrap();
        assert_eq!(used, size);
        assert_eq!(
            (section.non_empty_block_count, section.fluid_count),
            (4096, 258)
        );
        assert_eq!(section.block_states.len(), BLOCKS);
        assert_eq!(section.biomes.len(), BIOMES);
        assert_eq!(section.block_state(15, 15, 15), Some(300));
        assert_eq!(section.biome(3, 3, 3), Some(65));
        assert_eq!(section.block_state(16, 0, 0), None);
        assert_eq!(section.biome(usize::MAX, 0, 0), None);
        assert_eq!(section.block_states.get(BLOCKS), None);
        assert_eq!(
            decode_chunk_section(&bytes[used..], REGISTRY)
                .unwrap()
                .0
                .biomes
                .get(0),
            Some(1)
        );
        for end in 0..size {
            assert_eq!(
                decode_chunk_section(&bytes[..end], REGISTRY),
                Err(PaletteError::Truncated)
            );
        }
    }

    #[test]
    fn narrow_block_selectors_use_four_bits_and_x_varies_first() {
        let mut bytes = vec![0, 0, 0, 0, 1, 3, 0, 0xac, 2, 5];
        // First packed long: value[0]=2, value[1]=1, value[15]=1.
        bytes.extend_from_slice(&0x1000000000000012u64.to_be_bytes());
        // Second packed long: index 16 (z=1) gets value 2.
        bytes.extend_from_slice(&2u64.to_be_bytes());
        bytes.resize(10 + 256 * 8, 0);
        bytes.extend_from_slice(&[0, 0]);
        let (section, used) = decode_chunk_section(&bytes, REGISTRY).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(section.block_state(0, 0, 0), Some(5));
        assert_eq!(section.block_state(1, 0, 0), Some(300));
        assert_eq!(section.block_state(15, 0, 0), Some(300));
        assert_eq!(section.block_state(0, 0, 1), Some(5));
        assert_eq!(section.block_state(0, 1, 0), Some(0));
    }

    #[test]
    fn five_bit_blocks_and_three_bit_biomes_do_not_cross_longs() {
        let mut bytes = vec![0, 0, 0, 0, 5, 3, 0, 1, 2];
        let block_start = bytes.len();
        bytes.extend_from_slice(&(2u64 << 55).to_be_bytes()); // index 11
        bytes.extend_from_slice(&1u64.to_be_bytes()); // index 12
        bytes.resize(block_start + 342 * 8, 0);
        bytes.extend_from_slice(&[3, 3, 0, 1, 2]);
        bytes.extend_from_slice(&(2u64 << 60).to_be_bytes()); // index 20
        bytes.extend_from_slice(&1u64.to_be_bytes()); // index 21
        bytes.extend_from_slice(&0u64.to_be_bytes());
        bytes.extend_from_slice(&2u64.to_be_bytes()); // index 63
        let (section, used) = decode_chunk_section(&bytes, REGISTRY).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(section.block_states.get(11), Some(2));
        assert_eq!(section.block_states.get(12), Some(1));
        assert_eq!(section.biomes.get(20), Some(2));
        assert_eq!(section.biomes.get(21), Some(1));
        assert_eq!(section.biome(3, 3, 3), Some(2));
        assert_eq!(
            decode_chunk_section(&bytes[..bytes.len() - 1], REGISTRY),
            Err(PaletteError::Truncated)
        );
    }

    #[test]
    fn direct_values_take_width_from_registry_not_selector() {
        let mut bytes = vec![0, 0, 0, 0, 9];
        bytes.extend_from_slice(&(1 | (300 << 15) | (253 << 30) | (32600u64 << 45)).to_be_bytes());
        bytes.resize(5 + 1024 * 8, 0);
        let biome_start = bytes.len();
        bytes.push(4);
        bytes.extend_from_slice(&(66 | (65u64 << 7)).to_be_bytes());
        bytes.resize(biome_start + 1 + 8 * 8, 0);
        let (section, used) = decode_chunk_section(&bytes, REGISTRY).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(
            (section.block_states.get(0), section.block_states.get(3)),
            (Some(1), Some(32600))
        );
        assert_eq!(
            (section.biomes.get(0), section.biomes.get(1)),
            (Some(66), Some(65))
        );
        bytes[biome_start + 8] = 67 | 128;
        assert_eq!(
            decode_chunk_section(&bytes, REGISTRY),
            Err(PaletteError::InvalidRegistryId { id: 67, limit: 67 })
        );
    }

    #[test]
    fn rejects_invalid_counts_varints_selectors_and_palette_sizes() {
        for (data, error) in [
            (&[0xff, 0xff][..], PaletteError::InvalidSectionCount(-1)),
            (&[0, 0, 0x10, 1], PaletteError::InvalidSectionCount(4097)),
            (&[0, 0, 0, 0, 0xff], PaletteError::InvalidSelector(255)),
            (
                &[0, 0, 0, 0, 0, 255, 255, 255, 255, 15],
                PaletteError::NegativeId(-1),
            ),
            (
                &[0, 0, 0, 0, 0, 128, 128, 128, 128, 128],
                PaletteError::InvalidVarInt,
            ),
            (&[0, 0, 0, 0, 4, 17], PaletteError::InvalidPaletteSize(17)),
            (&[0, 0, 0, 0, 4, 0], PaletteError::InvalidPaletteSize(0)),
            (
                &[0, 0, 0, 0, 0, 0, 1, 3],
                PaletteError::InvalidPaletteSize(3),
            ),
            (
                &[0, 0, 0, 0, 0, 0, 0, 67],
                PaletteError::InvalidRegistryId { id: 67, limit: 67 },
            ),
        ] {
            assert_eq!(decode_chunk_section(data, REGISTRY), Err(error));
        }
        assert_eq!(
            decode_chunk_section(
                &[0; 8],
                RegistryLimits {
                    block_states: 1,
                    biomes: 0
                }
            ),
            Err(PaletteError::InvalidRegistrySize)
        );
    }

    #[test]
    fn prevalidates_indirect_index_in_last_word() {
        let mut bytes = vec![0, 0, 0, 0, 4, 1, 1];
        bytes.resize(7 + 255 * 8, 0);
        bytes.extend_from_slice(&(1u64 << 60).to_be_bytes());
        bytes.extend_from_slice(&[0, 0]);
        assert_eq!(
            decode_chunk_section(&bytes, REGISTRY),
            Err(PaletteError::InvalidPaletteIndex {
                index: 1,
                palette_len: 1
            })
        );
    }
}
