//! Bounded projection of decoded chunk palettes into the opaque voxel preview.
//! Preview volume may retain verified raw geometry states alongside local opaque colors.
//! An explicit fixture policy can preserve otherwise unverified states as tags.

use crate::{
    block_registry::{
        full_terrain_material, is_valid_state_id, preview_block, PreviewBlock, BLOCK_STATE_ID_LIMIT,
    },
    block_shapes::{dry_straight_oak_stair, lookup_block_shape, ShapeLookup},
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
pub const UNVERIFIED_STATE_TAG: BlockState = 0x8000;
const _: () = assert!(BLOCK_STATE_ID_LIMIT <= UNVERIFIED_STATE_TAG);

/// Inclusion is only for controlled fixtures. It preserves identity without
/// asserting appearance, collision, transparency, or any other block behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProjectionPolicy {
    #[default]
    VerifiedOnly,
    IncludeUnverified,
}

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
    fn from_world_state(state: u32) -> Option<Self> {
        u16::try_from(state).ok().map(Self)
    }

    pub fn world_state(self) -> BlockState {
        u32::from(self.0)
    }
}

/// Legacy fixture colors, reserved local tokens for verified natural full
/// cubes, and exact raw IDs for explicitly verified slabs and thin states. No
/// claim about item behavior, textures, or physics is made by this mapping.
pub fn network_preview_voxel(state: u32) -> Option<PreviewVoxel> {
    if dry_straight_oak_stair(state).is_some() {
        return PreviewVoxel::from_world_state(state);
    }
    let material = match preview_block(state)? {
        PreviewBlock::Air => PreviewMaterial::Empty,
        PreviewBlock::Stone => PreviewMaterial::Stone,
        PreviewBlock::Grass { .. } => PreviewMaterial::Grass,
        PreviewBlock::Dirt => PreviewMaterial::Soil,
        PreviewBlock::FullTerrain(material) => {
            return PreviewVoxel::from_world_state(material.world_state());
        }
        PreviewBlock::Other => {
            return match lookup_block_shape(state) {
                ShapeLookup::Solid(shape) if shape.preserves_raw_state() => {
                    PreviewVoxel::from_world_state(state)
                }
                ShapeLookup::Water(_) => PreviewVoxel::from_world_state(state),
                _ => None,
            };
        }
    };
    Some(material.into())
}

/// Resolve raw Java 26.2 IDs; other namespaces, including tagged World
/// states, are never valid input here.
pub fn network_preview_voxel_with_policy(
    state: u32,
    policy: ProjectionPolicy,
) -> Option<PreviewVoxel> {
    network_preview_voxel(state).or_else(|| {
        (policy == ProjectionPolicy::IncludeUnverified && is_valid_state_id(state))
            .then(|| PreviewVoxel((UNVERIFIED_STATE_TAG | state) as u16))
    })
}

/// Recover the original ID from a canonical unverified World marker only.
/// Forged tags on mapped states and larger values do not decode.
pub fn unverified_raw_state(world_state: BlockState) -> Option<u32> {
    if !(UNVERIFIED_STATE_TAG..=u32::from(u16::MAX)).contains(&world_state) {
        return None;
    }
    let raw = world_state ^ UNVERIFIED_STATE_TAG;
    (is_valid_state_id(raw) && network_preview_voxel(raw).is_none()).then_some(raw)
}

pub(crate) fn is_verified_projected_state(world_state: BlockState) -> bool {
    world_state <= PreviewMaterial::Stone as u32
        || full_terrain_material(world_state).is_some()
        || network_preview_voxel(world_state)
            .is_some_and(|voxel| voxel.world_state() == world_state)
}

/// Physical blockers in projected storage, not visibility or retention.
/// Unverified fallback cubes remain conservative blockers as before.
pub(crate) fn projected_state_blocks_motion(state: BlockState) -> bool {
    if state <= PreviewMaterial::Stone as u32 {
        return state != AIR;
    }
    // This cell contains stair collision; the geometry is not a full cube.
    if dry_straight_oak_stair(state).is_some() {
        return true;
    }
    match lookup_block_shape(state) {
        ShapeLookup::Empty | ShapeLookup::Water(_) => false,
        ShapeLookup::Solid(shape) => shape.collision_bounds().is_some(),
        ShapeLookup::Unverified | ShapeLookup::InvalidState => true,
    }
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
    /// Number of cells with blocking bounds, including conservative fallback
    /// cubes. Zero does not mean the column is invisible or empty.
    pub solid_blocks: usize,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl ProjectedColumn {
    /// Range processed by the column mesher, including sections that project to
    /// implicit air. This is metadata, not evidence that meshing has run.
    pub(crate) fn contains_section_y(&self, section_y: i32) -> bool {
        let offset = i64::from(section_y) - i64::from(self.first_section_y);
        usize::try_from(offset).is_ok_and(|offset| offset < self.section_count)
    }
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
                solid_blocks += usize::from(projected_state_blocks_motion(preview.world_state()));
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

    #[test]
    fn exact_cave_substrates_project_to_distinct_solid_tokens() {
        use crate::block_registry::FullTerrainMaterial::{DripstoneBlock, MossBlock, RootedDirt};
        let mut tokens = std::collections::BTreeSet::new();
        for (raw, material) in [(30_355, MossBlock), (30_414, RootedDirt), (30_208, DripstoneBlock)] {
            let token = network_preview_voxel(raw).unwrap().world_state();
            assert!(tokens.insert(token));
            assert_eq!(token, material.world_state());
            assert_eq!(full_terrain_material(token), Some(material));
            assert_eq!(full_terrain_material(raw), None);
            assert!(projected_state_blocks_motion(token));
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), None);
        }
    }

    #[test]
    fn cave_cube_support_does_not_admit_pointed_dripstone_or_mud() {
        for raw in [30_209, 30_415] {
            assert_eq!(network_preview_voxel(raw), None);
            let tagged = network_preview_voxel_with_policy(raw, ProjectionPolicy::IncludeUnverified)
                .unwrap().world_state();
            assert_eq!(unverified_raw_state(tagged), Some(raw));
            assert_eq!(full_terrain_material(tagged), None);
        }
        let carpet = network_preview_voxel(12_896).unwrap().world_state();
        assert_eq!(carpet, 12_896);
        assert_eq!(full_terrain_material(carpet), None);
    }
    use crate::{
        chunk_palette::RegistryLimits, geometry::triangles, mesh::mesh_section,
        network_nbt::decode_prefix,
    };

    #[test]
    fn compiled_range_metadata_includes_implicit_air_not_adjacent_sections() {
        let empty = ProjectedColumn {
            first_section_y: -4,
            section_count: 24,
            solid_blocks: 0,
        };
        assert!(empty.contains_section_y(-4));
        assert!(empty.contains_section_y(-1));
        assert!(empty.contains_section_y(19));
        for y in [i32::MIN, -5, 20, i32::MAX] {
            assert!(!empty.contains_section_y(y));
        }
        let malformed = ProjectedColumn { section_count: 0, ..empty };
        assert!(!malformed.contains_section_y(-4));
    }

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

    #[test]
    fn thin_terrain_keeps_exact_raw_values_and_never_accepts_forged_tags() {
        for state in (5_319..=5_326).chain([14_815]) {
            for policy in [
                ProjectionPolicy::VerifiedOnly,
                ProjectionPolicy::IncludeUnverified,
            ] {
                assert_eq!(
                    network_preview_voxel_with_policy(state, policy).map(PreviewVoxel::world_state),
                    Some(state)
                );
                assert_eq!(
                    network_preview_voxel_with_policy(UNVERIFIED_STATE_TAG | state, policy),
                    None
                );
            }
            assert!(is_verified_projected_state(state));
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | state), None);
        }
        // Panes, unsupported fluids, ice and neighboring non-shapes remain outside the
        // framed cubic glass and verified thin-state slice.
        for state in [102, 5_318, 5_327, 6_927, 8_300, 11_460, 14_814, 14_816] {
            assert_eq!(network_preview_voxel(state), None);
            assert!(!is_verified_projected_state(state));
            let tagged =
                network_preview_voxel_with_policy(state, ProjectionPolicy::IncludeUnverified)
                    .unwrap()
                    .world_state();
            assert_eq!(unverified_raw_state(tagged), Some(state));
        }
    }

    #[test]
    fn unverified_tags_are_canonical_and_do_not_alias_known_world_states() {
        let policy = ProjectionPolicy::IncludeUnverified;
        // Raw 7 is polished andesite, outside the supported terrain subset.
        for raw in [7, 13_336, BLOCK_STATE_ID_LIMIT - 1] {
            assert_eq!(network_preview_voxel(raw), None);
            let projected = network_preview_voxel_with_policy(raw, policy)
                .unwrap()
                .world_state();
            assert_eq!(projected, 0x8000 | raw);
            assert_eq!(unverified_raw_state(projected), Some(raw));
            assert_eq!(network_preview_voxel_with_policy(projected, policy), None);
        }
        for raw in [0, 1, 8, 9, 10, 562, 13_398, 15_292, 15_293, 27_161].into_iter().chain(7_098..=7_113) {
            let projected = network_preview_voxel_with_policy(raw, policy).unwrap();
            assert_eq!(Some(projected), network_preview_voxel(raw));
            assert_eq!(unverified_raw_state(projected.world_state()), None);
            assert_eq!(unverified_raw_state(0x8000 | raw), None);
        }
        for state in [
            BLOCK_STATE_ID_LIMIT,
            0x8000 | BLOCK_STATE_ID_LIMIT,
            0x1_8007,
            u32::MAX,
        ] {
            assert_eq!(network_preview_voxel_with_policy(state, policy), None);
            assert_eq!(unverified_raw_state(state), None);
        }
        assert_eq!(ProjectionPolicy::default(), ProjectionPolicy::VerifiedOnly);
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

#[cfg(test)]
mod straight_oak_stair_projection_tests {
    use super::*;

    #[test]
    fn projection_preserves_only_verified_stair_states() {
        for raw in [3908, 3918, 3928, 3938, 3948, 3958, 3968, 3978] {
            assert_eq!(network_preview_voxel(raw).unwrap().world_state(), raw);
            assert!(is_verified_projected_state(raw));
            assert!(projected_state_blocks_motion(raw));
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), None);
        }
        for raw in [3907, 3909, 3910, 3917, 3919, 3977, 3979] {
            assert_eq!(network_preview_voxel(raw), None);
            let fallback = network_preview_voxel_with_policy(raw, ProjectionPolicy::IncludeUnverified)
                .unwrap()
                .world_state();
            assert_eq!(unverified_raw_state(fallback), Some(raw));
        }
    }
}
