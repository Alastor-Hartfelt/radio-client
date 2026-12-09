//! Bounded owned light deltas for the resident voxel preview.
//! This does not propagate light or invent values for unknown sections.

use crate::{
    chunk_lighting::{ChunkLighting, LightLayer, LightSection, LIGHT_BYTES_PER_SECTION},
    dimension::DimensionLayout,
};

const EDGE: i32 = 16;
const HORIZONTAL_COLUMN_LIMIT: i32 = (1 << 24) / EDGE;
pub const MAX_LIGHT_COLUMNS: usize = 16;
pub const MAX_LIGHT_TERRAIN_SECTIONS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightCacheError {
    InvalidCapacity {
        capacity: usize,
    },
    TooManySections {
        terrain_sections: usize,
    },
    InvalidColumn {
        column: [i32; 2],
    },
    InvalidLayerLength {
        layer: LightLayer,
        expected: usize,
        actual: usize,
    },
    Full {
        capacity: usize,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LightSample {
    /// None means no known update, not darkness.
    pub sky: Option<u8>,
    pub block: Option<u8>,
}

enum StoredLight {
    Unknown,
    Empty,
    Data(Box<[u8; LIGHT_BYTES_PER_SECTION]>),
}

impl StoredLight {
    fn view(&self) -> LightSection<'_> {
        match self {
            Self::Unknown => LightSection::Unchanged,
            Self::Empty => LightSection::Empty,
            Self::Data(bytes) => LightSection::Data(bytes),
        }
    }

    fn apply(&mut self, incoming: LightSection<'_>) -> usize {
        if incoming == LightSection::Unchanged || self.view() == incoming {
            return 0;
        }
        *self = match incoming {
            LightSection::Empty => Self::Empty,
            LightSection::Data(bytes) => Self::Data(Box::new(*bytes)),
            LightSection::Unchanged => unreachable!(),
        };
        1
    }
}

struct StoredColumn {
    position: [i32; 2],
    sky: Vec<StoredLight>,
    block: Vec<StoredLight>,
}

/// Scope to one dimension; reset on dimension changes. At maximum capacity,
/// only roughly 2.13 MiB of packed light data is resident. The caller owns
/// synchronizing unloads with terrain eviction; nothing is evicted silently.
pub struct LightCache {
    first_section_y: i32,
    section_count: usize,
    capacity: usize,
    columns: Vec<StoredColumn>,
}

impl LightCache {
    pub fn new(layout: DimensionLayout, capacity: usize) -> Result<Self, LightCacheError> {
        if !(1..=MAX_LIGHT_COLUMNS).contains(&capacity) {
            return Err(LightCacheError::InvalidCapacity { capacity });
        }
        let terrain_sections = layout.section_count();
        if terrain_sections > MAX_LIGHT_TERRAIN_SECTIONS {
            return Err(LightCacheError::TooManySections { terrain_sections });
        }
        Ok(Self {
            first_section_y: layout.min_y().div_euclid(EDGE) - 1,
            section_count: terrain_sections + 2,
            capacity,
            columns: Vec::with_capacity(capacity),
        })
    }

    /// Apply independent sky and block deltas and return the number of changed
    /// layer-sections. Both array lengths are checked before any changes. All
    /// Unchanged for an absent column is a no-op, even when the cache is full.
    pub fn apply(
        &mut self,
        column: [i32; 2],
        lighting: &ChunkLighting<'_>,
    ) -> Result<usize, LightCacheError> {
        if !column
            .into_iter()
            .all(|coord| (-HORIZONTAL_COLUMN_LIMIT..HORIZONTAL_COLUMN_LIMIT).contains(&coord))
        {
            return Err(LightCacheError::InvalidColumn { column });
        }
        for (layer, updates) in [
            (LightLayer::Sky, &lighting.sky),
            (LightLayer::Block, &lighting.block),
        ] {
            if updates.len() != self.section_count {
                return Err(LightCacheError::InvalidLayerLength {
                    layer,
                    expected: self.section_count,
                    actual: updates.len(),
                });
            }
        }
        if lighting
            .sky
            .iter()
            .chain(&lighting.block)
            .all(|&s| s == LightSection::Unchanged)
        {
            return Ok(0);
        }

        let index = if let Some(index) = self
            .columns
            .iter()
            .position(|stored| stored.position == column)
        {
            index
        } else {
            if self.columns.len() == self.capacity {
                return Err(LightCacheError::Full {
                    capacity: self.capacity,
                });
            }
            let unknown_layer = || {
                (0..self.section_count)
                    .map(|_| StoredLight::Unknown)
                    .collect()
            };
            let index = self.columns.len();
            self.columns.push(StoredColumn {
                position: column,
                sky: unknown_layer(),
                block: unknown_layer(),
            });
            index
        };
        let stored = &mut self.columns[index];
        Ok(stored
            .sky
            .iter_mut()
            .zip(&lighting.sky)
            .chain(stored.block.iter_mut().zip(&lighting.block))
            .map(|(current, &incoming)| current.apply(incoming))
            .sum())
    }

    pub fn unload(&mut self, column: [i32; 2]) -> bool {
        let Some(index) = self
            .columns
            .iter()
            .position(|stored| stored.position == column)
        else {
            return false;
        };
        self.columns.swap_remove(index);
        true
    }

    /// Lookup by absolute section Y, including the lower/upper light padding.
    /// Unchanged means no known data in the cache, including unloaded columns.
    pub fn section(&self, column: [i32; 2], section_y: i32, layer: LightLayer) -> LightSection<'_> {
        let Some((stored, index)) = self.stored(column, section_y) else {
            return LightSection::Unchanged;
        };
        match layer {
            LightLayer::Sky => stored.sky[index].view(),
            LightLayer::Block => stored.block[index].view(),
        }
    }

    fn stored(&self, column: [i32; 2], section_y: i32) -> Option<(&StoredColumn, usize)> {
        let index = usize::try_from(section_y.checked_sub(self.first_section_y)?).ok()?;
        if index >= self.section_count {
            return None;
        }
        let stored = self
            .columns
            .iter()
            .find(|stored| stored.position == column)?;
        Some((stored, index))
    }

    /// Sample exact stored values at a world block position, with no defaults.
    /// Consumers may disregard sky values in dimensions without skylight.
    pub fn light_at(&self, x: i32, y: i32, z: i32) -> LightSample {
        let column = [x.div_euclid(EDGE), z.div_euclid(EDGE)];
        let Some((stored, index)) = self.stored(column, y.div_euclid(EDGE)) else {
            return LightSample::default();
        };
        let [lx, ly, lz] = [x, y, z].map(|v| v.rem_euclid(EDGE) as usize);
        LightSample {
            sky: stored.sky[index].view().level(lx, ly, lz),
            block: stored.block[index].view().level(lx, ly, lz),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{chunk_lighting::decode_chunk_lighting, network_nbt::decode_prefix};

    const COLUMN: [i32; 2] = [-1, -1];
    const SECTIONS: usize = 4;

    fn layout(min_y: i32, height: i32) -> DimensionLayout {
        let mut wire = b"\x0a\x03\x00\x05min_y".to_vec();
        wire.extend(min_y.to_be_bytes());
        wire.extend(b"\x03\x00\x06height");
        wire.extend(height.to_be_bytes());
        wire.extend(b"\x01\x00\x0chas_skylight\x01\x00");
        DimensionLayout::decode(decode_prefix(&wire).unwrap().0).unwrap()
    }

    #[test]
    fn dimension_reset_discards_same_coordinate_old_columns_tessellation_and_baked_light() {
        use crate::{
            live_mesh_cache::MAX_LIVE_MESH_FLOATS,
            network_chunk::{NetworkChunk, NetworkLight},
            protocol::encode_varint,
            scene::{network_vertices, ColumnMeshCache},
            terrain_cache::TerrainCache,
            terrain_view::PreviewMaterial,
            world::AIR,
        };

        // Encode a real protocol-776 sparse palette column, with its sole
        // non-air block at local [3, 4, 5] of each nonempty section.
        fn column_bytes(column: [i32; 2], states: &[Option<u8>]) -> Vec<u8> {
            let mut sections = Vec::new();
            for state in states {
                if let Some(state) = state {
                    sections.extend([0, 1, 0, 0, 4, 2, 0, *state]);
                    let index = (4 * 16 + 5) * 16 + 3;
                    for word in 0..256 {
                        let value = if word == index / 16 {
                            1u64 << (4 * (index % 16))
                        } else {
                            0
                        };
                        sections.extend(value.to_be_bytes());
                    }
                    sections.extend([0, 0]); // singleton biome 0
                } else {
                    sections.extend([0; 8]); // empty fluids/blocks, singleton biome 0
                }
            }
            let mut out = column[0].to_be_bytes().to_vec();
            out.extend(column[1].to_be_bytes());
            out.push(0); // no heightmaps
            encode_varint(sections.len() as i32, &mut out);
            out.extend(sections);
            out.extend([0; 7]); // no block entities, lighting masks/lists empty
            out
        }

        fn light_packet(section_in_mask: u32, layer: LightLayer, level: u8) -> Vec<u8> {
            let mut out = vec![0, 0]; // VarInt chunk x/z, both 0
            for n in 0..4 {
                if (n == 0 && layer == LightLayer::Sky) || (n == 1 && layer == LightLayer::Block) {
                    out.push(1);
                    out.extend((1u64 << section_in_mask).to_be_bytes());
                } else {
                    out.push(0);
                }
            }
            if layer == LightLayer::Block {
                out.push(0); // empty sky array list
            }
            out.extend([1, 0x80, 0x10]); // one array, 2048 packed bytes
            out.resize(out.len() + LIGHT_BYTES_PER_SECTION, level | (level << 4));
            if layer == LightLayer::Sky {
                out.push(0); // empty block array list
            }
            out
        }

        let old_layout = layout(-16, 32);
        let new_nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x00\x00";
        let new_layout = DimensionLayout::decode(decode_prefix(new_nbt).unwrap().0).unwrap();
        assert!(old_layout.has_skylight());
        assert!(!new_layout.has_skylight());

        let origin = [0, 0];
        let neighbor = [1, 0];
        let mut terrain = TerrainCache::new(2).unwrap();
        let mut light = LightCache::new(old_layout, 2).unwrap();
        let mut mesh = ColumnMeshCache::default();
        terrain
            .insert(
                NetworkChunk::decode(&column_bytes(origin, &[Some(1), Some(1)]), old_layout, 1)
                    .unwrap(),
            )
            .unwrap();
        terrain
            .insert(
                NetworkChunk::decode(&column_bytes(neighbor, &[None, Some(1)]), old_layout, 1)
                    .unwrap(),
            )
            .unwrap();
        let old_light =
            NetworkLight::decode_standalone(&light_packet(2, LightLayer::Sky, 4), old_layout)
                .unwrap();
        light.apply(origin, &old_light.sections().unwrap()).unwrap();
        assert_eq!(
            light.light_at(3, 4, 5),
            LightSample {
                sky: Some(4),
                block: None
            }
        );
        let old_vertices = mesh
            .refresh(1, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_eq!(old_vertices.len(), 3 * 6 * 54);
        let old_overlap: Vec<_> = old_vertices
            .chunks_exact(9)
            .filter(|v| v[1] >= 4.0 && v[0] < 16.0)
            .collect();
        assert_eq!(old_overlap.len(), 36);

        // Match the renderer's dimension transition: replace terrain/light
        // owners, but keep the derived mesh cache across the next refresh.
        terrain = TerrainCache::new(2).unwrap();
        light = LightCache::new(new_layout, 2).unwrap();
        assert_eq!(terrain.columns().len(), 0);
        assert_eq!(light.light_at(3, 4, 5), LightSample::default());
        assert!(mesh
            .refresh(2, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap()
            .is_empty());

        terrain
            .insert(
                NetworkChunk::decode(&column_bytes(origin, &[Some(10)]), new_layout, 1).unwrap(),
            )
            .unwrap();
        let unlit = mesh
            .refresh(3, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_eq!(mesh.last_built(), [origin]);
        assert_eq!(terrain.columns().len(), 1);
        assert!(terrain.column(neighbor).is_none());
        assert_eq!(terrain.world().block(3, -12, 5), AIR);
        assert_eq!(terrain.world().block(3, 4, 5), PreviewMaterial::Soil as u32);
        assert_eq!(terrain.column(origin).unwrap().first_section_y, 0);
        assert_eq!(terrain.column(origin).unwrap().section_count, 1);
        assert_eq!(
            unlit,
            network_vertices(terrain.world(), None, origin, 0, 1).unwrap()
        );
        assert_eq!(unlit.len(), old_overlap.len() * 9);
        for (new, old) in unlit.chunks_exact(9).zip(old_overlap) {
            assert_eq!(
                &new[..6],
                &old[..6],
                "overlapping world coordinates and geometry"
            );
            assert_ne!(
                &new[6..],
                &old[6..],
                "old stone and sky bake must not reappear"
            );
        }

        let new_light =
            NetworkLight::decode_standalone(&light_packet(1, LightLayer::Block, 2), new_layout)
                .unwrap();
        light.apply(origin, &new_light.sections().unwrap()).unwrap();
        assert_eq!(
            light.light_at(3, 4, 5),
            LightSample {
                sky: None,
                block: Some(2)
            }
        );
        assert_eq!(light.light_at(3, -12, 5), LightSample::default());
        let relit = mesh
            .refresh(3, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_eq!(
            mesh.last_built(),
            [origin],
            "light-only update rebuilds the same new column"
        );
        assert_eq!(
            relit,
            network_vertices(terrain.world(), Some(&light), origin, 0, 1).unwrap()
        );
        assert_eq!(relit.len(), unlit.len());
        let shade = 0.32 + 0.68 * 2.0 / 15.0;
        for (new, plain) in relit.chunks_exact(9).zip(unlit.chunks_exact(9)) {
            assert_eq!(&new[..6], &plain[..6]);
            for i in 6..9 {
                assert!((new[i] - plain[i] * shade).abs() < 1e-6);
            }
        }
    }

    fn unchanged() -> ChunkLighting<'static> {
        ChunkLighting {
            sky: vec![LightSection::Unchanged; SECTIONS],
            block: vec![LightSection::Unchanged; SECTIONS],
        }
    }

    fn wire_update() -> Vec<u8> {
        let mut wire = Vec::new();
        for bits in [0b0101_u64, 0b1010, 0b0010, 0] {
            if bits == 0 {
                wire.push(0);
            } else {
                wire.push(1);
                wire.extend(bits.to_be_bytes());
            }
        }
        fn data(wire: &mut Vec<u8>, fill: u8, last: u8) {
            wire.extend([0x80, 0x10]); // One packed section: 2048 bytes.
            wire.resize(wire.len() + LIGHT_BYTES_PER_SECTION, fill);
            *wire.last_mut().unwrap() = last;
        }
        wire.push(2);
        data(&mut wire, 0x21, 0xfe);
        data(&mut wire, 0x43, 0x43);
        wire.push(2);
        data(&mut wire, 0x65, 0x65);
        data(&mut wire, 0x87, 0x87);
        wire
    }

    #[test]
    fn real_decoded_light_persists_exactly_at_negative_positions_and_both_pads() {
        let mut cache = LightCache::new(layout(-32, 32), 2).unwrap();
        {
            let wire = wire_update();
            let (lighting, used) = decode_chunk_lighting(&wire, 2).unwrap();
            assert_eq!(used, wire.len());
            assert_eq!(cache.apply(COLUMN, &lighting), Ok(5));
            assert_eq!(cache.apply(COLUMN, &lighting), Ok(0));
        } // Packet bytes are no longer available.

        assert_eq!(
            cache.light_at(-16, -48, -16),
            LightSample {
                sky: Some(1),
                block: None
            }
        );
        assert_eq!(
            cache.light_at(-15, -48, -16),
            LightSample {
                sky: Some(2),
                block: None
            }
        );
        assert_eq!(
            cache.light_at(-1, -33, -1),
            LightSample {
                sky: Some(15),
                block: None
            }
        );
        assert_eq!(
            cache.light_at(-16, -32, -16),
            LightSample {
                sky: Some(0),
                block: Some(5)
            }
        );
        assert_eq!(
            cache.light_at(-15, -16, -16),
            LightSample {
                sky: Some(4),
                block: None
            }
        );
        assert_eq!(
            cache.light_at(-15, 15, -16),
            LightSample {
                sky: None,
                block: Some(8)
            }
        );
        assert_eq!(cache.light_at(-15, -49, -16), LightSample::default());
        assert_eq!(cache.light_at(-15, 16, -16), LightSample::default());
        assert_eq!(cache.light_at(0, -32, -16), LightSample::default());
        assert_eq!(cache.light_at(-16, i32::MIN, -16), LightSample::default());
    }

    #[test]
    fn explicit_empty_clears_only_the_target_layer_and_zero_data_keeps_its_identity() {
        let mut cache = LightCache::new(layout(-32, 32), 2).unwrap();
        let wire = wire_update();
        let (initial, _) = decode_chunk_lighting(&wire, 2).unwrap();
        cache.apply(COLUMN, &initial).unwrap();

        let mut delta = unchanged();
        delta.block[3] = LightSection::Empty;
        assert_eq!(cache.apply(COLUMN, &delta), Ok(1));
        assert_eq!(
            cache.section(COLUMN, 0, LightLayer::Block),
            LightSection::Empty
        );
        assert_eq!(
            cache.section(COLUMN, 0, LightLayer::Sky),
            LightSection::Unchanged
        );
        assert_eq!(
            cache.light_at(-15, -32, -16),
            LightSample {
                sky: Some(0),
                block: Some(6)
            }
        );
        assert_eq!(
            cache.light_at(-15, 15, -16),
            LightSample {
                sky: None,
                block: Some(0)
            }
        );

        let zeros = [0; LIGHT_BYTES_PER_SECTION];
        let mut data = unchanged();
        data.block[3] = LightSection::Data(&zeros);
        assert_eq!(cache.apply(COLUMN, &data), Ok(1));
        assert_eq!(
            cache.section(COLUMN, 0, LightLayer::Block),
            LightSection::Data(&zeros)
        );
        assert_eq!(cache.light_at(-15, 15, -16).block, Some(0));
    }

    #[test]
    fn repeated_section_data_does_not_mask_a_neighboring_layer_change() {
        let mut cache = LightCache::new(layout(-32, 32), 2).unwrap();
        let sky = [0xff; LIGHT_BYTES_PER_SECTION];
        let lower_block = [0x33; LIGHT_BYTES_PER_SECTION];
        let brighter_block = [0x88; LIGHT_BYTES_PER_SECTION];
        let mut delta = unchanged();
        // First regular section with sky and block data. An explicit empty
        // padding section is a third change even if its sampled level is zero.
        delta.sky[1] = LightSection::Data(&sky);
        delta.block[1] = LightSection::Data(&lower_block);
        delta.block[0] = LightSection::Empty;
        assert_eq!(cache.apply(COLUMN, &delta), Ok(3));
        assert_eq!(cache.apply(COLUMN, &delta), Ok(0));
        assert_eq!(cache.apply(COLUMN, &unchanged()), Ok(0));

        delta.block[1] = LightSection::Data(&brighter_block);
        assert_eq!(cache.apply(COLUMN, &delta), Ok(1));
        assert_eq!(cache.light_at(-15, -32, -16), LightSample { sky: Some(15), block: Some(8) });
        assert_eq!(cache.section(COLUMN, -3, LightLayer::Block), LightSection::Empty);
        assert_eq!(cache.apply(COLUMN, &delta), Ok(0));
    }

    #[test]
    fn malformed_or_unadmitted_columns_leave_existing_light_unchanged() {
        assert!(matches!(
            LightCache::new(layout(-32, 32), 0),
            Err(LightCacheError::InvalidCapacity { capacity: 0 })
        ));
        assert!(matches!(
            LightCache::new(layout(0, 528), 1),
            Err(LightCacheError::TooManySections {
                terrain_sections: 33
            })
        ));

        let mut cache = LightCache::new(layout(-32, 32), 1).unwrap();
        let wire = wire_update();
        let (initial, _) = decode_chunk_lighting(&wire, 2).unwrap();
        cache.apply(COLUMN, &initial).unwrap();
        let mut malformed = unchanged();
        malformed.sky[0] = LightSection::Empty;
        malformed.block.pop();
        assert_eq!(
            cache.apply(COLUMN, &malformed),
            Err(LightCacheError::InvalidLayerLength {
                layer: LightLayer::Block,
                expected: 4,
                actual: 3
            })
        );
        assert_eq!(cache.light_at(-16, -48, -16).sky, Some(1));
        assert_eq!(cache.apply([0, 0], &unchanged()), Ok(0));
        assert_eq!(
            cache.apply([0, 0], &initial),
            Err(LightCacheError::Full { capacity: 1 })
        );
        assert_eq!(
            cache.apply([i32::MAX, 0], &initial),
            Err(LightCacheError::InvalidColumn {
                column: [i32::MAX, 0]
            })
        );
        assert!(cache.unload(COLUMN));
        assert!(!cache.unload(COLUMN));
        assert_eq!(cache.light_at(-16, -48, -16), LightSample::default());
        assert_eq!(cache.apply([0, 0], &initial), Ok(5));
    }
}
