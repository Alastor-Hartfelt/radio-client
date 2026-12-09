//! Resident opaque voxel columns for the bounded network-chunk preview.
use std::collections::VecDeque;

use crate::{
    network_chunk::NetworkChunk,
    terrain_view::{ProjectedColumn, MAX_PREVIEW_SECTIONS_PER_COLUMN},
    world::{World, AIR},
};

pub const MAX_RESIDENT_COLUMNS: usize = 16;
// Corresponds to terrain_view's exact f32 integer-vertex range.
const HORIZONTAL_COLUMN_LIMIT: i32 = (1 << 24) / 16;
// Java's signed 12-bit block Y range in section coordinates.
const MIN_SECTION_Y: i32 = -2048 / 16;
const MAX_SECTION_Y_EXCLUSIVE: i32 = 2048 / 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainCacheError {
    CapacityOutOfRange { requested: usize },
    InvalidColumnCoordinates { column: [i32; 2] },
    InvalidSectionRange { first: i32, count: usize },
    ForeignSection { section: [i32; 3] },
    SolidBlockCountMismatch { declared: usize, actual: usize },
}

/// The maximum resident section storage is 8 MiB of voxel data, plus small
/// indexing overhead. Insertion/replacement refreshes order; explicit reads
/// (like mesh-building passes) do not. Scope one cache to one dimension.
pub struct TerrainCache {
    world: World,
    capacity: usize,
    columns: VecDeque<([i32; 2], ProjectedColumn)>,
}

impl TerrainCache {
    pub fn new(max_columns: usize) -> Result<Self, TerrainCacheError> {
        if !(1..=MAX_RESIDENT_COLUMNS).contains(&max_columns) {
            return Err(TerrainCacheError::CapacityOutOfRange {
                requested: max_columns,
            });
        }
        Ok(Self {
            world: World::default(),
            capacity: max_columns,
            columns: VecDeque::with_capacity(max_columns),
        })
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    /// Oldest to newest insertion/replacement.
    pub fn columns(&self) -> impl ExactSizeIterator<Item = ([i32; 2], ProjectedColumn)> + '_ {
        self.columns.iter().copied()
    }

    pub fn column(&self, coords: [i32; 2]) -> Option<ProjectedColumn> {
        self.columns
            .iter()
            .find_map(|&(column, metadata)| (column == coords).then_some(metadata))
    }

    /// Move validated column storage into the resident World. The oldest
    /// written column is evicted only when inserting a new column at capacity.
    /// The return value identifies the evicted column for renderer invalidation.
    pub fn insert(&mut self, chunk: NetworkChunk) -> Result<Option<[i32; 2]>, TerrainCacheError> {
        validate(&chunk)?;
        let existing = self.unload(chunk.column);
        let evicted = if !existing && self.columns.len() == self.capacity {
            self.columns.pop_front().map(|(column, _)| {
                self.world.unload_column(column[0], column[1]);
                column
            })
        } else {
            None
        };
        self.world.append_sections(chunk.world);
        self.columns.push_back((chunk.column, chunk.projected));
        Ok(evicted)
    }

    pub fn unload(&mut self, column: [i32; 2]) -> bool {
        let Some(index) = self.columns.iter().position(|entry| entry.0 == column) else {
            return false;
        };
        self.columns.remove(index);
        self.world.unload_column(column[0], column[1]);
        true
    }
}

fn validate(chunk: &NetworkChunk) -> Result<(), TerrainCacheError> {
    if !chunk
        .column
        .into_iter()
        .all(|coord| (-HORIZONTAL_COLUMN_LIMIT..HORIZONTAL_COLUMN_LIMIT).contains(&coord))
    {
        return Err(TerrainCacheError::InvalidColumnCoordinates {
            column: chunk.column,
        });
    }

    let ProjectedColumn {
        first_section_y: first,
        section_count: count,
        solid_blocks,
    } = chunk.projected;
    let range_error = TerrainCacheError::InvalidSectionRange { first, count };
    if !(1..=MAX_PREVIEW_SECTIONS_PER_COLUMN).contains(&count) || first < MIN_SECTION_Y {
        return Err(range_error);
    }
    let end = first.checked_add(count as i32).ok_or(range_error)?;
    if end > MAX_SECTION_Y_EXCLUSIVE {
        return Err(range_error);
    }

    // Neither a forged World containing other columns nor incorrect public
    // metadata can make us evict data or silently overwrite other sections.
    let mut actual = 0;
    for (section @ [x, y, z], blocks) in chunk.world.section_blocks() {
        if [x, z] != chunk.column || !(first..end).contains(&y) {
            return Err(TerrainCacheError::ForeignSection { section });
        }
        actual += blocks.iter().filter(|&&block| block != AIR).count();
    }
    if solid_blocks != actual {
        return Err(TerrainCacheError::SolidBlockCountMismatch {
            declared: solid_blocks,
            actual,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dimension::DimensionLayout, mesh::mesh_section, network_nbt::decode_prefix,
        terrain_view::PreviewMaterial,
    };

    const BLOCKS_PER_SECTION: usize = 4096;

    fn decoded([x, z]: [i32; 2], state: u8) -> NetworkChunk {
        let layout = DimensionLayout::decode(decode_prefix(
            b"\x0a\x03\x00\x05min_y\xff\xff\xff\xf0\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00"
        ).unwrap().0).unwrap();
        let mut payload = x.to_be_bytes().to_vec();
        payload.extend(z.to_be_bytes());
        payload.extend([0, 8]); // no heightmaps, eight section bytes
        payload.extend(
            (if state == 0 {
                0_u16
            } else {
                BLOCKS_PER_SECTION as u16
            })
            .to_be_bytes(),
        );
        payload.extend([0, 0, 0, state, 0, 0]); // no fluids, block and biome singleton
        payload.extend([0; 7]); // no block entities, empty lighting arrays and masks
        NetworkChunk::decode(&payload, layout, 1).unwrap()
    }

    #[test]
    fn real_decoded_columns_cull_shared_faces_until_neighbor_unloads() {
        let mut cache = TerrainCache::new(2).unwrap();
        let a = [-1, 0];
        let b = [0, 0];
        cache.insert(decoded(a, 9)).unwrap(); // grass
        assert_eq!(
            cache.world().block(-1, -16, 0),
            PreviewMaterial::Grass as u32
        );
        assert_eq!(mesh_section(cache.world(), [-1, -1, 0]).len(), 6 * 256);
        cache.insert(decoded(b, 1)).unwrap(); // stone
        assert_eq!(
            cache.world().block(0, -16, 0),
            PreviewMaterial::Stone as u32
        );
        assert_eq!(mesh_section(cache.world(), [-1, -1, 0]).len(), 5 * 256);
        assert_eq!(mesh_section(cache.world(), [0, -1, 0]).len(), 5 * 256);
        assert!(cache.unload(b));
        assert!(!cache.unload(b));
        assert_eq!(mesh_section(cache.world(), [0, -1, 0]).len(), 0);
        assert_eq!(mesh_section(cache.world(), [-1, -1, 0]).len(), 6 * 256);
    }

    #[test]
    fn replacement_refreshes_order_and_retains_empty_column_metadata() {
        let mut cache = TerrainCache::new(2).unwrap();
        let a = [0, 0];
        let b = [1, 0];
        let c = [2, 0];
        assert_eq!(cache.insert(decoded(a, 1)), Ok(None));
        assert_eq!(cache.insert(decoded(b, 1)), Ok(None));
        assert_eq!(cache.insert(decoded(a, 0)), Ok(None));
        assert_eq!(cache.world().block(0, -16, 0), AIR);
        assert_eq!(cache.column(a).unwrap().solid_blocks, 0);
        assert_eq!(
            cache
                .columns()
                .map(|(column, _)| column)
                .collect::<Vec<_>>(),
            [b, a]
        );
        assert_eq!(cache.insert(decoded(c, 10)), Ok(Some(b)));
        assert_eq!(
            cache
                .columns()
                .map(|(column, _)| column)
                .collect::<Vec<_>>(),
            [a, c]
        );
        assert_eq!(cache.column(b), None);
        assert_eq!(cache.world().block(16, -16, 0), AIR);
        assert_eq!(
            cache.world().block(32, -16, 0),
            PreviewMaterial::Soil as u32
        );
    }

    #[test]
    fn bad_chunk_or_capacity_cannot_mutate_cache() {
        for cap in [0, MAX_RESIDENT_COLUMNS + 1] {
            assert!(
                matches!(TerrainCache::new(cap), Err(TerrainCacheError::CapacityOutOfRange { requested }) if requested == cap)
            );
        }
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(decoded([0, 0], 1)).unwrap();
        let metadata = cache.column([0, 0]).unwrap();

        let mut foreign = decoded([1, 0], 1);
        foreign
            .world
            .set_block(0, -16, 0, PreviewMaterial::Grass as u32);
        assert_eq!(
            cache.insert(foreign),
            Err(TerrainCacheError::ForeignSection {
                section: [0, -1, 0]
            })
        );

        let mut wrong_count = decoded([0, 0], 0);
        wrong_count.projected.solid_blocks = 1;
        assert_eq!(
            cache.insert(wrong_count),
            Err(TerrainCacheError::SolidBlockCountMismatch {
                declared: 1,
                actual: 0
            })
        );

        let mut wrong_range = decoded([0, 0], 0);
        wrong_range.projected.first_section_y = i32::MAX;
        assert!(matches!(
            cache.insert(wrong_range),
            Err(TerrainCacheError::InvalidSectionRange { .. })
        ));

        let mut wrong_coords = decoded([2, 0], 0);
        wrong_coords.column = [i32::MIN, 0];
        assert!(matches!(
            cache.insert(wrong_coords),
            Err(TerrainCacheError::InvalidColumnCoordinates { .. })
        ));

        assert_eq!(cache.columns().collect::<Vec<_>>(), [([0, 0], metadata)]);
        assert_eq!(
            cache.world().block(0, -16, 0),
            PreviewMaterial::Stone as u32
        );
    }
}
