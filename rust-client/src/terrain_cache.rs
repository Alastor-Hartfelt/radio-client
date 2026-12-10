//! Resident opaque voxel columns for the bounded network-chunk preview.
use std::collections::VecDeque;

use crate::{
    block_registry::is_valid_state_id,
    network_chunk::NetworkChunk,
    terrain_view::{
        is_verified_projected_state, network_preview_voxel_with_policy,
        projected_state_blocks_motion, unverified_raw_state, ProjectedColumn, ProjectionPolicy,
        MAX_PREVIEW_SECTIONS_PER_COLUMN,
    },
    world::{World, AIR},
};

pub const MAX_RESIDENT_COLUMNS: usize = 16;
/// A section contains at most this many block positions.
pub const MAX_BLOCK_UPDATES_PER_BATCH: usize = 4096;
const SECTION_EDGE: i32 = 16;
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
    InvalidProjectedBlockState { section: [i32; 3], state: u32 },
    UnverifiedProjectionDisabled { section: [i32; 3], state: u32 },
    SolidBlockCountMismatch { declared: usize, actual: usize },
    TooManyBlockUpdates { count: usize },
    BlockCoordinatesOutOfBounds { position: [i32; 3] },
    BlockOutsideLoadedHeight { position: [i32; 3] },
    InvalidBlockState { position: [i32; 3], state: u32 },
    UnmappedBlockState { position: [i32; 3], state: u32 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlockBatchReport {
    /// Operations that changed the projected material, including ordered repeats.
    pub changed: usize,
    /// Valid operations skipped because their horizontal column was not loaded.
    pub ignored_unloaded: usize,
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
        self.insert_with_policy(chunk, ProjectionPolicy::VerifiedOnly)
    }

    /// Accept canonical unverified markers only when this fixture explicitly
    /// opts in. A malformed column never evicts or modifies loaded data.
    pub fn insert_with_policy(
        &mut self,
        chunk: NetworkChunk,
        policy: ProjectionPolicy,
    ) -> Result<Option<[i32; 2]>, TerrainCacheError> {
        validate(&chunk, policy)?;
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

    /// Apply a validated batch of Java 26.2 wire state IDs, not local material IDs.
    /// Invalid coordinates and unknown states fail the whole batch, even for
    /// unloaded columns. Valid updates for unloaded columns are ignored.
    /// Duplicate positions apply in packet order. Updates do not alter eviction order.
    pub fn apply_blocks(
        &mut self,
        updates: &[([i32; 3], u32)],
    ) -> Result<BlockBatchReport, TerrainCacheError> {
        self.apply_blocks_with_policy(updates, ProjectionPolicy::VerifiedOnly)
    }

    /// Use the same raw-state projection policy selected for full columns.
    /// Wire updates always carry raw IDs, never pre-tagged World values.
    pub fn apply_blocks_with_policy(
        &mut self,
        updates: &[([i32; 3], u32)],
        policy: ProjectionPolicy,
    ) -> Result<BlockBatchReport, TerrainCacheError> {
        if updates.len() > MAX_BLOCK_UPDATES_PER_BATCH {
            return Err(TerrainCacheError::TooManyBlockUpdates {
                count: updates.len(),
            });
        }
        let mut report = BlockBatchReport::default();
        let mut staged = Vec::with_capacity(updates.len());
        for &(position @ [x, y, z], state) in updates {
            let column = [x.div_euclid(SECTION_EDGE), z.div_euclid(SECTION_EDGE)];
            let section = y.div_euclid(SECTION_EDGE);
            if !valid_column(column) || !(MIN_SECTION_Y..MAX_SECTION_Y_EXCLUSIVE).contains(&section)
            {
                return Err(TerrainCacheError::BlockCoordinatesOutOfBounds { position });
            }
            // Match NetworkChunk's projection for all supported raw IDs.
            if !is_valid_state_id(state) {
                return Err(TerrainCacheError::InvalidBlockState { position, state });
            }
            let material = network_preview_voxel_with_policy(state, policy)
                .ok_or(TerrainCacheError::UnmappedBlockState { position, state })?;
            let Some(index) = self.columns.iter().position(|entry| entry.0 == column) else {
                report.ignored_unloaded += 1;
                continue;
            };
            let projected = self.columns[index].1;
            let first = projected.first_section_y;
            if !(first..first + projected.section_count as i32).contains(&section) {
                return Err(TerrainCacheError::BlockOutsideLoadedHeight { position });
            }
            staged.push((index, position, material.world_state()));
        }

        // No fallible parsing or coordinate checks below this point. Read
        // each old voxel during application to account for repeated positions.
        for (index, [x, y, z], material) in staged {
            let old = self.world.block(x, y, z);
            if old == material {
                continue;
            }
            self.world.set_block(x, y, z, material);
            match (
                projected_state_blocks_motion(old),
                projected_state_blocks_motion(material),
            ) {
                (false, true) => self.columns[index].1.solid_blocks += 1,
                (true, false) => self.columns[index].1.solid_blocks -= 1,
                _ => {}
            }
            report.changed += 1;
        }
        Ok(report)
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

fn valid_column(column: [i32; 2]) -> bool {
    column
        .into_iter()
        .all(|coord| (-HORIZONTAL_COLUMN_LIMIT..HORIZONTAL_COLUMN_LIMIT).contains(&coord))
}

fn validate(chunk: &NetworkChunk, policy: ProjectionPolicy) -> Result<(), TerrainCacheError> {
    if !valid_column(chunk.column) {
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
        for &state in blocks.iter().filter(|&&block| block != AIR) {
            if !is_verified_projected_state(state) {
                if unverified_raw_state(state).is_none() {
                    return Err(TerrainCacheError::InvalidProjectedBlockState { section, state });
                }
                if policy != ProjectionPolicy::IncludeUnverified {
                    return Err(TerrainCacheError::UnverifiedProjectionDisabled { section, state });
                }
            }
            actual += usize::from(projected_state_blocks_motion(state));
        }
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
    use crate::terrain_view::PreviewMaterial;
    use crate::{dimension::DimensionLayout, mesh::mesh_section, network_nbt::decode_prefix};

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
    fn deferred_column_requires_its_full_load_and_survives_old_view_forget() {
        let mut cache = TerrainCache::new(4).unwrap();
        for z in 0..3 {
            assert_eq!(cache.insert(decoded([0, z], 1)), Ok(None));
        }
        let late = [0, 3];
        let cell = [8, -16, 48];
        assert_eq!(cache.column(late), None);
        assert_eq!(cache.apply_blocks(&[(cell, 9)]), Ok(BlockBatchReport {
            changed: 0, ignored_unloaded: 1,
        }));
        assert_eq!(cache.world().block(cell[0], cell[1], cell[2]), AIR);

        assert_eq!(cache.insert(decoded(late, 10)), Ok(None));
        assert_eq!(cache.columns().len(), 4);
        assert_eq!(cache.world().block(cell[0], cell[1], cell[2]), PreviewMaterial::Soil as u32);
        assert_eq!(mesh_section(cache.world(), [0, -1, 2]).len(), 4 * 256);
        assert!(cache.unload([0, 0]));
        assert!(cache.column([0, 0]).is_none());
        assert!(cache.column(late).is_some());
        assert_eq!(mesh_section(cache.world(), [0, -1, 1]).len(), 5 * 256);

        // A stock server may legitimately send the dropped column on return.
        assert_eq!(cache.insert(decoded([0, 0], 1)), Ok(None));
        assert_eq!(mesh_section(cache.world(), [0, -1, 1]).len(), 4 * 256);
        assert_eq!(cache.world().block(cell[0], cell[1], cell[2]), PreviewMaterial::Soil as u32);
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

    #[test]
    fn forged_world_tags_and_untagged_unknowns_cannot_evict_resident_data() {
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(decoded([0, 0], 1)).unwrap();
        for state in [
            13_336,
            0x8000,
            0x8000 | 9,
            0x8000 | 13_398,
            0xffff,
            0x1_8007,
        ] {
            let mut foreign = decoded([1, 0], 1);
            foreign.world.set_block(16, -16, 0, state);
            assert_eq!(
                cache.insert_with_policy(foreign, ProjectionPolicy::IncludeUnverified),
                Err(TerrainCacheError::InvalidProjectedBlockState {
                    section: [1, -1, 0],
                    state,
                })
            );
            assert_eq!(cache.columns().len(), 1);
            assert_eq!(
                cache.world().block(0, -16, 0),
                PreviewMaterial::Stone as u32
            );
        }
    }

    #[test]
    fn block_batch_updates_both_sides_of_negative_column_boundary_and_metadata() {
        use crate::block_registry::{CAVE_AIR, DIRT, GRASS_BLOCK_SNOWY, STONE};
        let mut cache = TerrainCache::new(2).unwrap();
        cache.insert(decoded([-1, 0], 0)).unwrap();
        cache.insert(decoded([0, 0], 0)).unwrap();
        let left = [-1, -16, 0];
        let right = [0, -16, 0];
        assert_eq!(
            cache.apply_blocks(&[
                (left, STONE),
                (left, GRASS_BLOCK_SNOWY), // zero solid-count delta
                (right, DIRT),
                ([16, -16, 0], STONE), // valid but absent column
            ]),
            Ok(BlockBatchReport {
                changed: 3,
                ignored_unloaded: 1
            }),
        );
        assert_eq!(
            cache.world().block(left[0], left[1], left[2]),
            PreviewMaterial::Grass as u32
        );
        assert_eq!(
            cache.world().block(right[0], right[1], right[2]),
            PreviewMaterial::Soil as u32
        );
        assert_eq!(cache.column([-1, 0]).unwrap().solid_blocks, 1);
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 1);
        assert_eq!(cache.world().block(16, -16, 0), AIR);
        assert_eq!(mesh_section(cache.world(), [-1, -1, 0]).len(), 5);
        assert_eq!(mesh_section(cache.world(), [0, -1, 0]).len(), 5);

        assert_eq!(
            cache.apply_blocks(&[(right, CAVE_AIR), (right, CAVE_AIR)]),
            Ok(BlockBatchReport {
                changed: 1,
                ignored_unloaded: 0
            }),
        );
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 0);
        assert_eq!(mesh_section(cache.world(), [-1, -1, 0]).len(), 6);
        assert_eq!(mesh_section(cache.world(), [0, -1, 0]).len(), 0);
    }

    #[test]
    fn late_invalid_updates_do_not_change_any_cells_or_metadata() {
        use crate::block_registry::{BLOCK_STATE_ID_LIMIT, STONE};
        // Verified registry identity, deliberately not in the preview mapper.
        const UNSUPPORTED: u32 = 7; // Polished andesite in Java 26.2.
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(decoded([0, 0], 0)).unwrap();
        let original = cache.column([0, 0]);
        let first = ([0, -1, 0], STONE);
        let other = [15, -16, 15];
        for (second, expected) in [
            (
                (other, UNSUPPORTED),
                TerrainCacheError::UnmappedBlockState {
                    position: other,
                    state: UNSUPPORTED,
                },
            ),
            (
                (other, BLOCK_STATE_ID_LIMIT),
                TerrainCacheError::InvalidBlockState {
                    position: other,
                    state: BLOCK_STATE_ID_LIMIT,
                },
            ),
            (
                ([0, 0, 0], STONE),
                TerrainCacheError::BlockOutsideLoadedHeight {
                    position: [0, 0, 0],
                },
            ),
            (
                ([i32::MIN, -16, 0], STONE),
                TerrainCacheError::BlockCoordinatesOutOfBounds {
                    position: [i32::MIN, -16, 0],
                },
            ),
            (
                ([0, 2048, 0], STONE),
                TerrainCacheError::BlockCoordinatesOutOfBounds {
                    position: [0, 2048, 0],
                },
            ),
            (
                ([16, -16, 0], UNSUPPORTED),
                TerrainCacheError::UnmappedBlockState {
                    position: [16, -16, 0],
                    state: UNSUPPORTED,
                },
            ),
        ] {
            assert_eq!(cache.apply_blocks(&[first, second]), Err(expected));
            assert_eq!(cache.world().block(0, -1, 0), AIR);
            assert_eq!(cache.column([0, 0]), original);
        }
        assert_eq!(
            cache.apply_blocks(&vec![first; MAX_BLOCK_UPDATES_PER_BATCH + 1]),
            Err(TerrainCacheError::TooManyBlockUpdates {
                count: MAX_BLOCK_UPDATES_PER_BATCH + 1
            }),
        );
        assert_eq!(cache.world().block(0, -1, 0), AIR);
        assert_eq!(cache.column([0, 0]), original);
        assert_eq!(
            cache.apply_blocks(&vec![first; MAX_BLOCK_UPDATES_PER_BATCH]),
            Ok(BlockBatchReport {
                changed: 1,
                ignored_unloaded: 0
            }),
        );
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 1);
    }

    #[test]
    fn exact_outer_horizontal_vertex_and_signed_minimum_height_are_supported() {
        let mut cache = TerrainCache::new(1).unwrap();
        let column = [-HORIZONTAL_COLUMN_LIMIT, HORIZONTAL_COLUMN_LIMIT - 1];
        cache
            .insert(NetworkChunk {
                column,
                world: World::default(),
                projected: ProjectedColumn {
                    first_section_y: MIN_SECTION_Y,
                    section_count: 1,
                    solid_blocks: 0,
                },
            })
            .unwrap();
        let minimum = -HORIZONTAL_COLUMN_LIMIT * SECTION_EDGE;
        let maximum = HORIZONTAL_COLUMN_LIMIT * SECTION_EDGE - 1;
        let edge = [minimum, -2048, maximum];
        assert_eq!(cache.apply_blocks(&[(edge, 1)]).unwrap().changed, 1);
        assert_eq!(
            cache.world().block(edge[0], edge[1], edge[2]),
            PreviewMaterial::Stone as u32
        );
        for outside in [
            [minimum - 1, -2048, maximum],
            [minimum, -2048, maximum + 1],
            [minimum, -2049, maximum],
        ] {
            assert_eq!(
                cache.apply_blocks(&[(outside, 1)]),
                Err(TerrainCacheError::BlockCoordinatesOutOfBounds { position: outside }),
            );
        }
        assert_eq!(cache.column(column).unwrap().solid_blocks, 1);
    }
}
