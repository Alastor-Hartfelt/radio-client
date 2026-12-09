//! Minecraft Java 26.2 (protocol 776) sky and block light payload decoding.
//! Wire layout: mc26-data v0.262.2 `ClientboundLightUpdatePacketData` in
//! <https://github.com/mj41/mc26-data/blob/v0.262.2/packet_schema.json>.
//! It uses VarInt-counted big-endian long bitsets, not 26.3 byte bitsets.

use crate::protocol::{decode_varint, DecodeError};

pub const LIGHT_BYTES_PER_SECTION: usize = 2048;
// Decoder safety ceiling, not a claim that every height below it is a valid dimension.
const MAX_TERRAIN_SECTIONS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightLayer {
    Sky,
    Block,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LightError {
    InvalidSectionCount(usize),
    Truncated,
    InvalidVarInt,
    InvalidMaskWordCount(i32),
    MaskOutsideDimension,
    OverlappingMasks {
        layer: LightLayer,
        index: usize,
    },
    UpdateCountMismatch {
        layer: LightLayer,
        expected: usize,
        actual: i32,
    },
    InvalidArrayLength {
        layer: LightLayer,
        index: usize,
        actual: i32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightSection<'a> {
    /// No update for this section. It is not equivalent to explicitly zero light.
    Unchanged,
    Empty,
    Data(&'a [u8; LIGHT_BYTES_PER_SECTION]),
}

impl LightSection<'_> {
    /// Decode a local x, y, z light level (0–15) without expanding the nibble array.
    pub fn level(&self, x: usize, y: usize, z: usize) -> Option<u8> {
        if x >= 16 || y >= 16 || z >= 16 {
            return None;
        }
        match self {
            Self::Unchanged => None,
            Self::Empty => Some(0),
            Self::Data(bytes) => {
                let index = (y * 16 + z) * 16 + x;
                Some((bytes[index / 2] >> (4 * (index % 2))) & 15)
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ChunkLighting<'a> {
    /// At index 0 is the light-only section below the dimension's minimum terrain
    /// section. Ordinary sections follow, then the light-only section above them.
    pub sky: Vec<LightSection<'a>>,
    /// Same section indexing as `sky`.
    pub block: Vec<LightSection<'a>>,
}

/// Decode one light payload prefix, adding the lower/upper light padding
/// indexes to the dimension's ordinary terrain section count. The outer packet
/// decoder owns coordinate fields and checking for any unexpected remainder.
pub fn decode_chunk_lighting(
    input: &[u8],
    section_count: usize,
) -> Result<(ChunkLighting<'_>, usize), LightError> {
    if section_count == 0 || section_count > MAX_TERRAIN_SECTIONS {
        return Err(LightError::InvalidSectionCount(section_count));
    }
    let len = section_count + 2;
    let mut reader = Reader(input);
    let sky_data = reader.mask(len)?;
    let block_data = reader.mask(len)?;
    let sky_empty = reader.mask(len)?;
    let block_empty = reader.mask(len)?;
    validate_disjoint(LightLayer::Sky, sky_data, sky_empty, len)?;
    validate_disjoint(LightLayer::Block, block_data, block_empty, len)?;
    let sky = reader.updates(LightLayer::Sky, sky_data, sky_empty, len)?;
    let block = reader.updates(LightLayer::Block, block_data, block_empty, len)?;
    Ok((ChunkLighting { sky, block }, input.len() - reader.0.len()))
}

fn validate_disjoint(
    layer: LightLayer,
    data: Mask<'_>,
    empty: Mask<'_>,
    len: usize,
) -> Result<(), LightError> {
    if let Some(index) = (0..len).find(|&index| data.has(index) && empty.has(index)) {
        Err(LightError::OverlappingMasks { layer, index })
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Mask<'a>(&'a [u8]);

impl Mask<'_> {
    fn has(self, index: usize) -> bool {
        let offset = index / 64 * 8;
        // The bitset's first bit is the lowest bit of its first numeric word,
        // so it is in the eighth byte of that big-endian word.
        let byte = offset + (7 - index % 64 / 8);
        self.0
            .get(byte)
            .is_some_and(|value| value & (1 << (index % 8)) != 0)
    }

    fn count(self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], LightError> {
        let Some(bytes) = self.0.get(..len) else {
            return Err(LightError::Truncated);
        };
        self.0 = &self.0[len..];
        Ok(bytes)
    }

    fn varint(&mut self) -> Result<i32, LightError> {
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => LightError::Truncated,
            DecodeError::Overflow => LightError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn mask(&mut self, len: usize) -> Result<Mask<'a>, LightError> {
        let words = self.varint()?;
        if words < 0 || words as usize > len.div_ceil(64) {
            return Err(LightError::InvalidMaskWordCount(words));
        }
        let mask = Mask(self.take(words as usize * 8)?);
        if (len..words as usize * 64).any(|index| mask.has(index)) {
            return Err(LightError::MaskOutsideDimension);
        }
        Ok(mask)
    }

    fn updates(
        &mut self,
        layer: LightLayer,
        data: Mask<'_>,
        empty: Mask<'_>,
        len: usize,
    ) -> Result<Vec<LightSection<'a>>, LightError> {
        let expected = data.count();
        let actual = self.varint()?;
        if actual != expected as i32 {
            return Err(LightError::UpdateCountMismatch {
                layer,
                expected,
                actual,
            });
        }

        let mut updates = Vec::with_capacity(len);
        for index in 0..len {
            if data.has(index) {
                let actual = self.varint()?;
                if actual != LIGHT_BYTES_PER_SECTION as i32 {
                    return Err(LightError::InvalidArrayLength {
                        layer,
                        index,
                        actual,
                    });
                }
                let bytes = self.take(LIGHT_BYTES_PER_SECTION)?;
                updates.push(LightSection::Data(bytes.try_into().unwrap()));
            } else if empty.has(index) {
                updates.push(LightSection::Empty);
            } else {
                updates.push(LightSection::Unchanged);
            }
        }
        Ok(updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitset(wire: &mut Vec<u8>, words: &[u64]) {
        assert!(words.len() < 128);
        wire.push(words.len() as u8);
        for word in words {
            wire.extend_from_slice(&word.to_be_bytes());
        }
    }

    fn layer(wire: &mut Vec<u8>, fill: u8) {
        wire.extend_from_slice(&[0x80, 0x10]); // VarInt 2048.
        wire.resize(wire.len() + LIGHT_BYTES_PER_SECTION, fill);
    }

    #[test]
    fn decodes_ordered_updates_and_distinguishes_empty_from_unchanged() {
        let mut wire = Vec::new();
        bitset(&mut wire, &[0b0101]); // Sky update below terrain and ordinary section 1.
        bitset(&mut wire, &[0b0010]); // Block update for ordinary section 0.
        bitset(&mut wire, &[0b1000]); // Empty sky at the upper boundary.
        bitset(&mut wire, &[]);
        wire.push(2);
        layer(&mut wire, 0x21);
        layer(&mut wire, 0x43);
        wire.push(1);
        layer(&mut wire, 0x65);
        let size = wire.len();
        wire.extend_from_slice(&[0, 1]); // Belongs to the enclosing caller, not this payload.

        let (light, consumed) = decode_chunk_lighting(&wire, 2).unwrap();
        assert_eq!(consumed, size);
        assert_eq!(light.sky.len(), 4);
        assert_eq!(light.sky[0].level(0, 0, 0), Some(1));
        assert_eq!(light.sky[0].level(1, 0, 0), Some(2));
        assert_eq!(light.sky[1], LightSection::Unchanged);
        assert_eq!(light.sky[2].level(15, 15, 15), Some(4));
        assert_eq!(light.sky[3], LightSection::Empty);
        assert_eq!(light.sky[3].level(0, 0, 0), Some(0));
        assert_eq!(light.block[1].level(1, 0, 0), Some(6));
        assert_eq!(light.block[1].level(16, 0, 0), None);
        assert_eq!(light.block[0].level(0, 0, 0), None);
    }

    #[test]
    fn handles_masks_spanning_two_big_endian_longs() {
        let mut wire = vec![0, 0]; // No data updates, only empty masks.
        bitset(&mut wire, &[1u64 << 63, 1]);
        bitset(&mut wire, &[1u64 << 8]);
        wire.extend_from_slice(&[0, 0]);
        let (light, consumed) = decode_chunk_lighting(&wire, 63).unwrap();
        assert_eq!(consumed, wire.len());
        assert_eq!(light.sky[62], LightSection::Unchanged);
        assert_eq!(light.sky[63], LightSection::Empty);
        assert_eq!(light.sky[64], LightSection::Empty); // Final padding section.
        assert_eq!(light.block[8], LightSection::Empty);
        assert_eq!(
            decode_chunk_lighting(&wire, 62),
            Err(LightError::InvalidMaskWordCount(2))
        );
        wire[18] = 2; // Low byte of the second big-endian word raises bit 65, outside 0..65.
        assert_eq!(
            decode_chunk_lighting(&wire, 63),
            Err(LightError::MaskOutsideDimension)
        );
    }

    #[test]
    fn bounds_lengths_counts_and_malformed_varints() {
        for (wire, error) in [
            (&[128][..], LightError::Truncated),
            (&[128, 128, 128, 128, 128], LightError::InvalidVarInt),
            (
                &[255, 255, 255, 255, 15],
                LightError::InvalidMaskWordCount(-1),
            ),
            (&[2], LightError::InvalidMaskWordCount(2)),
            (&[1, 0], LightError::Truncated),
            (
                &[0, 0, 0, 0, 1],
                LightError::UpdateCountMismatch {
                    layer: LightLayer::Sky,
                    expected: 0,
                    actual: 1,
                },
            ),
            (
                &[0, 0, 0, 0, 0, 255, 255, 255, 255, 15],
                LightError::UpdateCountMismatch {
                    layer: LightLayer::Block,
                    expected: 0,
                    actual: -1,
                },
            ),
        ] {
            assert_eq!(decode_chunk_lighting(wire, 24), Err(error));
        }
        assert_eq!(
            decode_chunk_lighting(&[0; 6], 0),
            Err(LightError::InvalidSectionCount(0))
        );
        assert_eq!(
            decode_chunk_lighting(&[0; 6], usize::MAX),
            Err(LightError::InvalidSectionCount(usize::MAX))
        );
        assert_eq!(
            decode_chunk_lighting(&[0; 6], 24).unwrap().0.sky,
            vec![LightSection::Unchanged; 26]
        );
    }

    #[test]
    fn rejects_overlapping_and_out_of_domain_bits() {
        let mut wire = vec![0]; // No sky data mask.
        bitset(&mut wire, &[1u64 << 25]);
        bitset(&mut wire, &[]);
        bitset(&mut wire, &[1u64 << 25]); // Conflicting block masks at the upper boundary.
        assert_eq!(
            decode_chunk_lighting(&wire, 24),
            Err(LightError::OverlappingMasks {
                layer: LightLayer::Block,
                index: 25
            })
        );
        assert_eq!(
            decode_chunk_lighting(&wire, 23),
            Err(LightError::MaskOutsideDimension)
        );
    }

    #[test]
    fn each_present_update_requires_exactly_2048_nibble_bytes() {
        let mut wire = vec![0];
        bitset(&mut wire, &[4]);
        wire.extend_from_slice(&[0, 0, 0, 1]); // Empty masks, zero sky updates, one block update.
        for (header, actual) in [(&[0][..], 0), (&[0xff, 0x0f], 2047), (&[0x81, 0x10], 2049)] {
            let mut malformed = wire.clone();
            malformed.extend_from_slice(header);
            assert_eq!(
                decode_chunk_lighting(&malformed, 2),
                Err(LightError::InvalidArrayLength {
                    layer: LightLayer::Block,
                    index: 2,
                    actual
                })
            );
        }
        let start = wire.len();
        layer(&mut wire, 0);
        wire[start + 2 + 128] = 0x87;
        wire[start + 2 + 8] = 0x54;
        for end in [start, start + 1, start + 2, wire.len() - 1] {
            assert_eq!(
                decode_chunk_lighting(&wire[..end], 2),
                Err(LightError::Truncated)
            );
        }
        let section = decode_chunk_lighting(&wire, 2).unwrap().0.block[2];
        assert_eq!(section.level(0, 1, 0), Some(7)); // y stride: 256 nibbles.
        assert_eq!(section.level(1, 0, 1), Some(5)); // z stride: 16 nibbles.
    }
}
