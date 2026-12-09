//! Bounded projection of decoded chunk palettes into the opaque voxel preview.
//! Preview volume may retain verified raw geometry states alongside local opaque colors.

use crate::{
    block_registry::{preview_block, PreviewBlock},
    block_shapes::{lookup_block_shape, ShapeLookup},
    chunk_sections::ChunkSections,
    dimension::DimensionLayout,
    world::{BlockState, World, AIR},
};

const SECTION_EDGE: i32 = 16;
const BLOCKS_PER_SECTION: usize = 4096;
/// Supports the typical 384-block dimension but caps conversion/staging work.
pub const MAX_PREVIEW_SECTIONS_PER_COLUMN: usize = 32;
// Geometry casts integer coordinates to f32 and may add an upper face edge.
// Reject coordinates where adjacent integer vertices would collapse.
const EXACT_VERTEX_LIMIT: i32 = 1 << 24;

/// Local IDs match the existing synthetic renderer color fixture. These are
/// opaque placeholders, not registry state IDs, textures, or block models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PreviewMaterial {
    Empty = AIR as u8,
    Grass = 1,
    Soil = 2,
    Wood = 3,
    Foliage = 4,
    Stone = 5,
}

/// Bounded preview storage: enough for the local material palette and preserved
/// Java 26.2 states, without making the staged whole-column buffer 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewVoxel(u16);

impl From<PreviewMaterial> for PreviewVoxel {
    fn from(material: PreviewMaterial) -> Self {
        Self(material as u16)
    }
}

impl PreviewVoxel {
    pub(crate) fn from_raw_state(state: u32) -> Option<Self> {
        u16::try_from(state).ok().map(Self)
    }

    pub fn world_state(self) -> BlockState {
        u32::from(self.0)
    }
}

/// Local legacy colors for full fixture cubes, exact raw 26.2 IDs for the
/// explicitly verified slab shapes. Other real blocks stay unsupported.
pub fn network_preview_voxel(state: u32) -> Option<PreviewVoxel> {
    let material = match preview_block(state)? {
        PreviewBlock::Air => PreviewMaterial::Empty,
        PreviewBlock::Stone => PreviewMaterial::Stone,
        PreviewBlock::Grass { .. } => PreviewMaterial::Grass,
        PreviewBlock::Dirt => PreviewMaterial::Soil,
        PreviewBlock::Other => {
            return match lookup_block_shape(state) {
                ShapeLookup::Solid(shape) if shape.slab.is_some() => {
                    PreviewVoxel::from_raw_state(state)
                }
                _ => None,
            };
        }
    };
    Some(material.into())
}

/// Resolve only the test-fixture namespace. Do not use for a live registry.
#[cfg(test)]
fn fixture_material(source_id: u32) -> Option<PreviewMaterial> {
    Some(match source_id {
        0 => PreviewMaterial::Empty,
        14 => PreviewMaterial::Grass,
        22 => PreviewMaterial::Soil,
        29 => PreviewMaterial::Wood,
        30 => PreviewMaterial::Foliage,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainViewError {
    ChunkCoordinatesOutOfBounds { x: i32, z: i32 },
    TooManySections { count: usize },
    LayoutMismatch,
    UnknownState { state: u32, position: [i32; 3] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectedColumn {
    pub first_section_y: i32,
    pub section_count: usize,
    pub solid_blocks: usize,
}

/// Replace one whole column with an opaque preview of a decoded chunk. The
/// caller supplies the original decoding layout and an explicit material
/// resolver. Unknown source IDs or invalid coordinates leave World unchanged.
/// Repeated callers should enforce their own total resident-column budget.
pub fn project_column<M: Into<PreviewVoxel>>(
    world: &mut World,
    chunk: [i32; 2],
    layout: DimensionLayout,
    sections: &ChunkSections<'_>,
    material: impl Fn(u32) -> Option<M>,
) -> Result<ProjectedColumn, TerrainViewError> {
    let [chunk_x, chunk_z] = chunk;
    let coord_error = TerrainViewError::ChunkCoordinatesOutOfBounds {
        x: chunk_x,
        z: chunk_z,
    };
    let base_x = origin(chunk_x).ok_or(coord_error)?;
    let base_z = origin(chunk_z).ok_or(coord_error)?;
    let section_count = layout.section_count();
    if section_count > MAX_PREVIEW_SECTIONS_PER_COLUMN {
        return Err(TerrainViewError::TooManySections {
            count: section_count,
        });
    }
    let first_y = layout.min_y();
    let end_y = first_y + section_count as i32 * SECTION_EDGE;
    // Public block_state access is sufficient to catch a mismatching vertical
    // range without reaching through the decoded column's private layout.
    if sections.block_state(0, first_y - 1, 0).is_some()
        || sections.block_state(0, end_y, 0).is_some()
        || sections.block_state(0, first_y, 0).is_none()
        || sections.block_state(0, end_y - 1, 0).is_none()
    {
        return Err(TerrainViewError::LayoutMismatch);
    }

    // Stage two bytes per position (at most 256 KiB), validating
    // all source states before replacing the old column.
    let mut mapped = Vec::with_capacity(section_count * BLOCKS_PER_SECTION);
    let mut solid_blocks = 0;
    for y in first_y..end_y {
        for z in 0..SECTION_EDGE {
            for x in 0..SECTION_EDGE {
                let state = sections
                    .block_state(x as usize, y, z as usize)
                    .ok_or(TerrainViewError::LayoutMismatch)?;
                let preview = material(state)
                    .ok_or(TerrainViewError::UnknownState {
                        state,
                        position: [base_x + x, y, base_z + z],
                    })?
                    .into();
                solid_blocks += usize::from(preview.world_state() != AIR);
                mapped.push(preview);
            }
        }
    }

    world.unload_column(chunk_x, chunk_z);
    let mut blocks = mapped.into_iter();
    for y in first_y..end_y {
        for z in 0..SECTION_EDGE {
            for x in 0..SECTION_EDGE {
                let block = blocks
                    .next()
                    .expect("staged one material for every position")
                    .world_state();
                // Skip allocation for sections consisting entirely of air.
                if block != AIR {
                    world.set_block(base_x + x, y, base_z + z, block);
                }
            }
        }
    }
    Ok(ProjectedColumn {
        first_section_y: first_y.div_euclid(SECTION_EDGE),
        section_count,
        solid_blocks,
    })
}

fn origin(chunk: i32) -> Option<i32> {
    let base = chunk.checked_mul(SECTION_EDGE)?;
    let end = base.checked_add(SECTION_EDGE)?;
    (base >= -EXACT_VERTEX_LIMIT && end <= EXACT_VERTEX_LIMIT).then_some(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chunk_palette::RegistryLimits, geometry::triangles, mesh::mesh_section,
        network_nbt::decode_prefix,
    };

    #[test]
    fn network_palette_preserves_verified_shape_and_wet_bit_without_aliasing_colors() {
        for id in (13_330..=13_335).chain(13_396..=13_401) {
            assert_eq!(network_preview_voxel(id).unwrap().world_state(), id);
        }
        assert_eq!(network_preview_voxel(1).unwrap().world_state(), 5);
        assert_eq!(network_preview_voxel(9).unwrap().world_state(), 1);
        assert_eq!(network_preview_voxel(15_293).unwrap().world_state(), AIR);
        assert_eq!(network_preview_voxel(13_336), None);
        assert_eq!(network_preview_voxel(32_366), None);
    }

    const REGISTRIES: RegistryLimits = RegistryLimits {
        block_states: 64,
        biomes: 16,
    };

    fn dimension(min_y: i32, height: i32) -> DimensionLayout {
        let mut wire = b"\x0a\x03\x00\x05min_y".to_vec();
        wire.extend(min_y.to_be_bytes());
        wire.extend(b"\x03\x00\x06height");
        wire.extend(height.to_be_bytes());
        wire.extend(b"\x01\x00\x0chas_skylight\x01\x00");
        DimensionLayout::decode(decode_prefix(&wire).unwrap().0).unwrap()
    }

    fn one_block(x: usize, y: usize, z: usize, id: u8) -> Vec<u8> {
        let mut wire = vec![0, 1, 0, 0, 4, 2, 0, id];
        let index = 256 * y + 16 * z + x;
        for word in 0..256 {
            let data = if word == index / 16 {
                1_u64 << (4 * (index % 16))
            } else {
                0
            };
            wire.extend(data.to_be_bytes());
        }
        wire.extend([0, 0]); // Singleton biome palette.
        wire
    }

    #[test]
    fn decoded_negative_coordinates_mesh_and_cull_across_column_boundaries() {
        let layout = dimension(-16, 16);
        let a = one_block(15, 0, 0, 14);
        let b = one_block(0, 0, 0, 22);
        let left = ChunkSections::decode(&a, layout, REGISTRIES).unwrap();
        let right = ChunkSections::decode(&b, layout, REGISTRIES).unwrap();
        let mut world = World::default();
        assert_eq!(
            project_column(&mut world, [-1, -1], layout, &left, fixture_material),
            Ok(ProjectedColumn {
                first_section_y: -1,
                section_count: 1,
                solid_blocks: 1
            }),
        );
        assert_eq!(world.block(-1, -16, -16), PreviewMaterial::Grass as u32);
        assert_eq!(mesh_section(&world, [-1, -1, -1]).len(), 6);
        project_column(&mut world, [0, -1], layout, &right, fixture_material).unwrap();
        assert_eq!(world.block(0, -16, -16), PreviewMaterial::Soil as u32);
        for (sx, material) in [(-1, PreviewMaterial::Grass), (0, PreviewMaterial::Soil)] {
            let faces = mesh_section(&world, [sx, -1, -1]);
            assert_eq!(faces.len(), 5, "the shared face must be culled");
            let vertices = triangles(&faces);
            assert_eq!(vertices.len(), 30);
            assert!(vertices.iter().all(|v| v.state == material as u32));
            assert!(!vertices.iter().any(|v| v.normal
                == if sx == -1 {
                    [1.0, 0.0, 0.0]
                } else {
                    [-1.0, 0.0, 0.0]
                }));
        }
    }

    #[test]
    fn rejects_unknown_state_without_partial_mutation_then_replaces_stale_blocks() {
        let layout = dimension(-16, 16);
        // Unknown state occurs at the last position, exercising full validation
        // before clearing the old column.
        let unknown = one_block(15, 15, 15, 31);
        let unknown = ChunkSections::decode(&unknown, layout, REGISTRIES).unwrap();
        let mut world = World::default();
        world.set_block(0, -16, 0, PreviewMaterial::Wood as u32);
        world.set_block(0, 0, 0, PreviewMaterial::Foliage as u32); // stale above replacement.
        world.set_block(-1, -16, 0, PreviewMaterial::Wood as u32);
        assert_eq!(
            project_column(&mut world, [0, 0], layout, &unknown, fixture_material),
            Err(TerrainViewError::UnknownState {
                state: 31,
                position: [15, -1, 15]
            }),
        );
        assert_eq!(world.block(0, -16, 0), PreviewMaterial::Wood as u32);
        let air = [0; 8];
        let air = ChunkSections::decode(&air, layout, REGISTRIES).unwrap();
        assert_eq!(
            project_column(&mut world, [0, 0], layout, &air, fixture_material)
                .unwrap()
                .solid_blocks,
            0,
        );
        assert_eq!(world.block(0, -16, 0), AIR);
        assert_eq!(world.block(0, 0, 0), AIR);
        assert_eq!(world.block(-1, -16, 0), PreviewMaterial::Wood as u32);
    }

    #[test]
    fn refuses_out_of_bounds_coordinates_mismatched_layout_and_excess_height() {
        let layout = dimension(0, 16);
        let bytes = [0; 8];
        let sections = ChunkSections::decode(&bytes, layout, REGISTRIES).unwrap();
        let mut world = World::default();
        for x in [
            i32::MIN,
            i32::MAX,
            EXACT_VERTEX_LIMIT / SECTION_EDGE,
            -EXACT_VERTEX_LIMIT / SECTION_EDGE - 1,
        ] {
            assert_eq!(
                project_column(&mut world, [x, 0], layout, &sections, fixture_material),
                Err(TerrainViewError::ChunkCoordinatesOutOfBounds { x, z: 0 }),
            );
        }
        assert_eq!(
            project_column(
                &mut world,
                [0, 0],
                dimension(-16, 16),
                &sections,
                fixture_material
            ),
            Err(TerrainViewError::LayoutMismatch),
        );
        let tall = dimension(0, 528);
        assert_eq!(
            project_column(&mut world, [0, 0], tall, &sections, fixture_material),
            Err(TerrainViewError::TooManySections { count: 33 }),
        );
    }
}
