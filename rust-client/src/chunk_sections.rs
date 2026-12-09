//! Resolve a length-delimited stack of network palettes against a synced dimension.
use crate::{
    chunk_palette::{decode_chunk_section, ChunkSection, PaletteError, RegistryLimits},
    dimension::DimensionLayout,
};

#[derive(Debug, PartialEq, Eq)]
pub enum ChunkSectionsError {
    Section { index: usize, error: PaletteError },
    TrailingBytes,
}

#[derive(Debug)]
pub struct ChunkSections<'a> {
    layout: DimensionLayout,
    sections: Vec<ChunkSection<'a>>,
}

impl<'a> ChunkSections<'a> {
    pub fn decode(
        mut bytes: &'a [u8],
        layout: DimensionLayout,
        registries: RegistryLimits,
    ) -> Result<Self, ChunkSectionsError> {
        let mut sections = Vec::with_capacity(layout.section_count());
        for index in 0..layout.section_count() {
            let (section, count) = decode_chunk_section(bytes, registries)
                .map_err(|error| ChunkSectionsError::Section { index, error })?;
            bytes = &bytes[count..];
            sections.push(section);
        }
        if !bytes.is_empty() {
            return Err(ChunkSectionsError::TrailingBytes);
        }
        Ok(Self { layout, sections })
    }

    /// X and Z are local within the column; Y is absolute within the dimension.
    pub fn block_state(&self, x: usize, y: i32, z: usize) -> Option<u32> {
        let idx = self.layout.section_index(y)?;
        self.sections[idx].block_state(x, y.rem_euclid(16) as usize, z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network_nbt::decode_prefix;

    const IDS: RegistryLimits = RegistryLimits {
        block_states: 35_000,
        biomes: 70,
    };
    const LOWER: [u8; 8] = [0x10, 0, 0, 0, 0, 14, 0, 1];
    const UPPER: [u8; 8] = [0x10, 0, 0, 0, 0, 22, 0, 2];

    fn dimension() -> DimensionLayout {
        let wire = b"\x0a\x03\x00\x05min_y\xff\xff\xff\xf0\x03\x00\x06height\x00\x00\x00\x20\x01\x00\x0chas_skylight\x01\x00";
        DimensionLayout::decode(decode_prefix(wire).unwrap().0).unwrap()
    }

    #[test]
    fn decodes_stacked_sections_into_negative_world_coordinates() {
        let bytes = [LOWER, UPPER].concat();
        let column = ChunkSections::decode(&bytes, dimension(), IDS).unwrap();
        assert_eq!(column.block_state(15, -16, 15), Some(14));
        assert_eq!(column.block_state(0, -1, 0), Some(14));
        assert_eq!(column.block_state(0, 0, 0), Some(22));
        for (x, y) in [(0, -17), (0, 16), (16, 0)] {
            assert_eq!(column.block_state(x, y, 0), None);
        }
    }

    #[test]
    fn rejects_missing_or_surplus_sections() {
        assert!(matches!(
            ChunkSections::decode(&LOWER, dimension(), IDS),
            Err(ChunkSectionsError::Section { index: 1, .. })
        ));
        assert!(matches!(
            ChunkSections::decode(&[LOWER, UPPER, LOWER].concat(), dimension(), IDS),
            Err(ChunkSectionsError::TrailingBytes)
        ));
    }
}
