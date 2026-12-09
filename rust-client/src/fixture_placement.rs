//! Opt-in placement preflight for the synthetic protocol-776 fixture.
//! No packet is sent and neither terrain nor inventory is changed. A candidate
//! is not a prediction, an acknowledgement, or proof of vanilla placement rules.
use crate::{
    block_registry::{DIRT, STONE},
    block_shapes::{lookup_block_shape, Aabb, ShapeLookup},
    dimension::DimensionLayout,
    interactions::{BlockFace, BlockHit, BlockPosition},
    inventory_wire::{ItemStack, MAX_STACK_COUNT},
    terrain_cache::TerrainCache,
    terrain_view::PreviewMaterial,
    voxel_collision::EYE_HEIGHT,
    world::AIR,
};

/// Item IDs from minecraft:item in mc26-data v0.262.2 registries.json, not
/// block-state IDs or projected display values.
pub const STONE_ITEM_ID: u32 = 1;
pub const DIRT_ITEM_ID: u32 = 55;
/// minecraft:stone_slab in mc26-data v0.262.2 registries.json and blocks.json.
pub const STONE_SLAB_ITEM_ID: u32 = 311;
pub const DRY_BOTTOM_STONE_SLAB_STATE: u32 = 13_399;
const CURSOR_TOLERANCE: f32 = 0.0001;
const PLAYER_RADIUS: f64 = 0.30;
const HEAD_ABOVE_EYES: f64 = 0.18;
const SAFE_COORDINATE: f32 = 1_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementCandidate {
    pub target: BlockPosition,
    pub item_id: u32,
    /// Expected Java 26.2 registry state for this restricted candidate. The server remains authoritative.
    pub state_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementBlocked {
    NoHeldItem,
    UnsupportedHeldItem,
    InvalidHeldCount,
    InvalidPosition,
    InvalidPlayerBounds,
    InvalidHit,
    OutsideBuildHeight,
    Unloaded,
    UnverifiedHit,
    TargetNotVerifiedAir,
    PlayerOverlap,
}

/// Check one exact face-adjacent cell against resident terrain in the active
/// dimension. Only verified hit geometry and explicit projected AIR qualify.
pub fn preflight_placement(
    cache: &TerrainCache,
    layout: DimensionLayout,
    hit: BlockHit,
    held: Option<ItemStack>,
    player_eye: [f32; 3],
) -> Result<PlacementCandidate, PlacementBlocked> {
    let held = held.ok_or(PlacementBlocked::NoHeldItem)?;
    if !(1..=MAX_STACK_COUNT).contains(&held.count) {
        return Err(PlacementBlocked::InvalidHeldCount);
    }
    let state_id = match held.item_id {
        STONE_ITEM_ID => STONE,
        DIRT_ITEM_ID => DIRT,
        STONE_SLAB_ITEM_ID => DRY_BOTTOM_STONE_SLAB_STATE,
        _ => return Err(PlacementBlocked::UnsupportedHeldItem),
    };
    if hit.inside_block || hit.world_border || hit.cursor.iter().any(|v| !(0.0..=1.0).contains(v)) {
        return Err(PlacementBlocked::InvalidHit);
    }
    let player = player_bounds(player_eye)?;

    let source = hit.position;
    check_wire_position(source)?;
    let (axis, offset) = face_axis(hit.face);
    let mut target_pos = [source.x, source.y, source.z];
    target_pos[axis] = target_pos[axis].checked_add(offset).ok_or(PlacementBlocked::InvalidPosition)?;
    let [x, y, z] = target_pos;
    let target = BlockPosition { x, y, z };
    check_wire_position(target)?;
    check_residency(cache, layout, source)?;
    check_residency(cache, layout, target)?;

    let source_state = cache.world().block(source.x, source.y, source.z);
    let shape = verified_hit_shape(source_state).ok_or(PlacementBlocked::UnverifiedHit)?;
    // Deliberately cover only a click on a verified full cube's upper face.
    // Neither the face of an existing slab (including a double slab) nor any
    // side/underside starts this path. No merging or waterlogging.
    if held.item_id == STONE_SLAB_ITEM_ID
        && (hit.face != BlockFace::Up || !verified_supporting_cube(source_state))
    {
        return Err(PlacementBlocked::InvalidHit);
    }
    if !cursor_on_face(hit.cursor, shape, axis, offset) {
        return Err(PlacementBlocked::InvalidHit);
    }
    // World::block returns AIR for absent cells. This is safe only after
    // checking resident column metadata and Y coverage above.
    if cache.world().block(target.x, target.y, target.z) != AIR {
        return Err(PlacementBlocked::TargetNotVerifiedAir);
    }
    // Use the whole cell as a conservative player exclusion even for the slab.
    let target_cube = Aabb::new([0.0; 3], [1.0; 3])
        .and_then(|cube| cube.translated(target_pos.map(f64::from)))
        .ok_or(PlacementBlocked::InvalidPosition)?;
    if player.overlaps(target_cube) {
        return Err(PlacementBlocked::PlayerOverlap);
    }

    Ok(PlacementCandidate { target, item_id: held.item_id, state_id })
}

fn face_axis(face: BlockFace) -> (usize, i32) {
    match face {
        BlockFace::Down => (1, -1),
        BlockFace::Up => (1, 1),
        BlockFace::North => (2, -1),
        BlockFace::South => (2, 1),
        BlockFace::West => (0, -1),
        BlockFace::East => (0, 1),
    }
}

fn check_wire_position(position: BlockPosition) -> Result<(), PlacementBlocked> {
    const XZ: std::ops::RangeInclusive<i32> = -(1 << 25)..=(1 << 25) - 1;
    const Y: std::ops::RangeInclusive<i32> = -(1 << 11)..=(1 << 11) - 1;
    if !XZ.contains(&position.x) || !XZ.contains(&position.z) || !Y.contains(&position.y) {
        return Err(PlacementBlocked::InvalidPosition);
    }
    Ok(())
}

fn check_residency(
    cache: &TerrainCache,
    layout: DimensionLayout,
    pos: BlockPosition,
) -> Result<(), PlacementBlocked> {
    if layout.section_index(pos.y).is_none() {
        return Err(PlacementBlocked::OutsideBuildHeight);
    }
    let column = cache.column([pos.x.div_euclid(16), pos.z.div_euclid(16)])
        .ok_or(PlacementBlocked::Unloaded)?;
    if column.first_section_y != layout.min_y().div_euclid(16) || column.section_count != layout.section_count() {
        return Err(PlacementBlocked::Unloaded);
    }
    Ok(())
}

fn verified_supporting_cube(state: u32) -> bool {
    // Resident network cubes have projected values, not raw state IDs.
    // Restrict them explicitly; never infer a solid from default colors, raw
    // registry range, legacy wood/foliage, or unverified storage tags.
    [PreviewMaterial::Grass, PreviewMaterial::Soil, PreviewMaterial::Stone]
        .iter()
        .any(|material| *material as u32 == state)
}

fn verified_hit_shape(state: u32) -> Option<Aabb> {
    if verified_supporting_cube(state) {
        return Aabb::new([0.0; 3], [1.0; 3]);
    }
    match lookup_block_shape(state) {
        ShapeLookup::Solid(shape) if shape.slab.is_some() => Some(shape.bounds),
        _ => None,
    }
}

fn cursor_on_face(cursor: [f32; 3], shape: Aabb, axis: usize, offset: i32) -> bool {
    let min = shape.min();
    let max = shape.max();
    let epsilon = f64::from(CURSOR_TOLERANCE);
    let position = cursor.map(f64::from);
    let plane = if offset < 0 { min[axis] } else { max[axis] };
    (position[axis] - plane).abs() <= epsilon
        && (0..3).all(|i| position[i] >= min[i] - epsilon && position[i] <= max[i] + epsilon)
}

fn player_bounds(eye: [f32; 3]) -> Result<Aabb, PlacementBlocked> {
    if eye.into_iter().any(|coordinate| !coordinate.is_finite() || coordinate.abs() > SAFE_COORDINATE) {
        return Err(PlacementBlocked::InvalidPlayerBounds);
    }
    let [x, y, z] = eye.map(f64::from);
    Aabb::new(
        [x - PLAYER_RADIUS, y - f64::from(EYE_HEIGHT), z - PLAYER_RADIUS],
        [x + PLAYER_RADIUS, y + HEAD_ABOVE_EYES, z + PLAYER_RADIUS],
    )
    .ok_or(PlacementBlocked::InvalidPlayerBounds)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        network_chunk::NetworkChunk,
        network_nbt::decode_prefix,
        terrain_view::{ProjectedColumn, ProjectionPolicy, UNVERIFIED_STATE_TAG},
        world::World,
    };

    const STONE_STACK: Option<ItemStack> = Some(ItemStack { item_id: 1, count: 2 });
    const DIRT_STACK: Option<ItemStack> = Some(ItemStack { item_id: 55, count: 1 });
    const CLEAR_EYE: [f32; 3] = [3.0, 1.62, 3.0];

    fn layout() -> DimensionLayout {
        let data = b"\x0a\x03\0\x05min_y\xff\xff\xff\xf0\x03\0\x06height\0\0\0\x20\x01\0\x0chas_skylight\x01\x00";
        DimensionLayout::decode(decode_prefix(data).unwrap().0).unwrap()
    }

    fn add_column(cache: &mut TerrainCache, column: [i32; 2], cells: &[([i32; 3], u32)]) {
        let mut world = World::default();
        for &([x, y, z], state) in cells {
            world.set_block(x, y, z, state);
        }
        cache.insert_with_policy(NetworkChunk {
            column, world, projected: ProjectedColumn {
                first_section_y: -1, section_count: 2, solid_blocks: cells.iter().filter(|(_, state)| crate::block_registry::water_state(*state).is_none()).count(),
            },
        }, ProjectionPolicy::IncludeUnverified).unwrap();
    }

    fn block(x: i32, y: i32, z: i32) -> BlockPosition {
        BlockPosition { x, y, z }
    }

    fn hit(position: BlockPosition, face: BlockFace, cursor: [f32; 3]) -> BlockHit {
        BlockHit { position, face, cursor, inside_block: false, world_border: false }
    }

    #[test]
    fn all_hit_faces_choose_one_exact_adjacent_cell_across_negative_positions() {
        let mut cache = TerrainCache::new(2).unwrap();
        add_column(&mut cache, [-1, -1], &[([-2, -1, -2], PreviewMaterial::Stone as u32)]);
        for (face, cursor, expected) in [
            (BlockFace::Down, [0.5, 0.0, 0.5], block(-2, -2, -2)),
            (BlockFace::Up, [0.5, 1.0, 0.5], block(-2, 0, -2)),
            (BlockFace::North, [0.5, 0.5, 0.0], block(-2, -1, -3)),
            (BlockFace::South, [0.5, 0.5, 1.0], block(-2, -1, -1)),
            (BlockFace::West, [0.0, 0.5, 0.5], block(-3, -1, -2)),
            (BlockFace::East, [1.0, 0.5, 0.5], block(-1, -1, -2)),
        ] {
            let hit = hit(block(-2, -1, -2), face, cursor);
            assert_eq!(preflight_placement(&cache, layout(), hit, STONE_STACK, CLEAR_EYE),
                Ok(PlacementCandidate { target: expected, item_id: 1, state_id: STONE }));
            assert_eq!(preflight_placement(&cache, layout(), hit, DIRT_STACK, CLEAR_EYE),
                Ok(PlacementCandidate { target: expected, item_id: 55, state_id: DIRT }));
            assert_eq!(cache.world().block(expected.x, expected.y, expected.z), AIR);
        }
    }

    #[test]
    fn requires_residency_and_air_not_unloaded_empty_or_unknown_material() {
        let mut cache = TerrainCache::new(2).unwrap();
        add_column(&mut cache, [0, 0], &[([15, 0, 1], PreviewMaterial::Soil as u32)]);
        let side = hit(block(15, 0, 1), BlockFace::East, [1.0, 0.5, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), side, DIRT_STACK, CLEAR_EYE), Err(PlacementBlocked::Unloaded));
        add_column(&mut cache, [1, 0], &[]);
        assert!(preflight_placement(&cache, layout(), side, DIRT_STACK, CLEAR_EYE).is_ok());
        for solid in [PreviewMaterial::Stone as u32, UNVERIFIED_STATE_TAG | 200] {
            add_column(&mut cache, [1, 0], &[([16, 0, 1], solid)]);
            assert_eq!(preflight_placement(&cache, layout(), side, DIRT_STACK, CLEAR_EYE),
                Err(PlacementBlocked::TargetNotVerifiedAir));
        }
        add_column(&mut cache, [1, 0], &[]);
        for source in [UNVERIFIED_STATE_TAG | 200, PreviewMaterial::Wood as u32] {
            add_column(&mut cache, [0, 0], &[([15, 0, 1], source)]);
            assert_eq!(preflight_placement(&cache, layout(), side, DIRT_STACK, CLEAR_EYE), Err(PlacementBlocked::UnverifiedHit));
        }
    }

    #[test]
    fn verifies_surface_player_volume_and_build_height() {
        let mut cache = TerrainCache::new(2).unwrap();
        add_column(&mut cache, [0, 0], &[([1, 0, 1], 13_333), ([2, 15, 2], PreviewMaterial::Stone as u32)]);
        let slab_up = hit(block(1, 0, 1), BlockFace::Up, [0.5, 0.5, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), slab_up, STONE_STACK, CLEAR_EYE).unwrap().target, block(1, 1, 1));
        assert_eq!(preflight_placement(&cache, layout(), slab_up, STONE_STACK, [1.5, 2.9, 1.5]), Err(PlacementBlocked::PlayerOverlap));
        let pretend_cube = hit(block(1, 0, 1), BlockFace::Up, [0.5, 1.0, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), pretend_cube, STONE_STACK, CLEAR_EYE), Err(PlacementBlocked::InvalidHit));
        let empty_half = hit(block(1, 0, 1), BlockFace::West, [0.0, 0.75, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), empty_half, STONE_STACK, CLEAR_EYE), Err(PlacementBlocked::InvalidHit));
        let above_limit = hit(block(2, 15, 2), BlockFace::Up, [0.5, 1.0, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), above_limit, STONE_STACK, CLEAR_EYE), Err(PlacementBlocked::OutsideBuildHeight));
    }

    #[test]
    fn stone_slab_requires_a_verified_cube_top_and_returns_only_a_dry_bottom_candidate() {
        let mut cache = TerrainCache::new(2).unwrap();
        let held = Some(ItemStack { item_id: STONE_SLAB_ITEM_ID, count: 8 });
        let support = block(1, 0, 1);
        let top = hit(support, BlockFace::Up, [0.5, 1.0, 0.5]);
        let cube = ([1, 0, 1], PreviewMaterial::Stone as u32);
        assert_eq!(preflight_placement(&cache, layout(), top, held, CLEAR_EYE), Err(PlacementBlocked::Unloaded));
        add_column(&mut cache, [0, 0], &[cube]);
        assert_eq!(
            preflight_placement(&cache, layout(), top, held, CLEAR_EYE),
            Ok(PlacementCandidate { target: block(1, 1, 1), item_id: 311, state_id: 13_399 }),
        );
        assert_eq!(cache.world().block(1, 1, 1), AIR);
        assert_eq!(held.unwrap().count, 8);
        let side = hit(support, BlockFace::East, [1.0, 0.75, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), side, held, CLEAR_EYE), Err(PlacementBlocked::InvalidHit));
        let wrong_top = hit(support, BlockFace::Up, [0.5, 0.5, 0.5]);
        assert_eq!(preflight_placement(&cache, layout(), wrong_top, held, CLEAR_EYE), Err(PlacementBlocked::InvalidHit));
        assert_eq!(preflight_placement(&cache, layout(), top, held, [1.5, 2.65, 1.5]), Err(PlacementBlocked::PlayerOverlap));

        for target in [13_397, 13_399, 13_400, 86, UNVERIFIED_STATE_TAG | 82] {
            add_column(&mut cache, [0, 0], &[cube, ([1, 1, 1], target)]);
            assert_eq!(preflight_placement(&cache, layout(), top, held, CLEAR_EYE), Err(PlacementBlocked::TargetNotVerifiedAir));
        }
        for source in [13_397, 13_399, 13_401] {
            add_column(&mut cache, [0, 0], &[([1, 0, 1], source)]);
            assert_eq!(preflight_placement(&cache, layout(), top, held, CLEAR_EYE), Err(PlacementBlocked::InvalidHit));
        }
    }

    #[test]
    fn rejects_invalid_inputs_and_never_guesses_from_other_ids() {
        let cache = TerrainCache::new(1).unwrap();
        let valid = hit(block(0, 0, 0), BlockFace::East, [1.0, 0.5, 0.5]);
        for unsupported in [2, 5, 10, 54, 56] {
            let held = Some(ItemStack { item_id: unsupported, count: 1 });
            assert_eq!(preflight_placement(&cache, layout(), valid, held, CLEAR_EYE), Err(PlacementBlocked::UnsupportedHeldItem));
        }
        assert_eq!(preflight_placement(&cache, layout(), valid, Some(ItemStack { item_id: 1, count: 0 }), CLEAR_EYE),
            Err(PlacementBlocked::InvalidHeldCount));
        assert_eq!(preflight_placement(&cache, layout(), valid, None, CLEAR_EYE), Err(PlacementBlocked::NoHeldItem));
        assert_eq!(preflight_placement(&cache, layout(), BlockHit { cursor: [1.0, f32::NAN, 0.5], ..valid }, STONE_STACK, CLEAR_EYE),
            Err(PlacementBlocked::InvalidHit));
        assert_eq!(preflight_placement(&cache, layout(), valid, STONE_STACK, [f32::INFINITY, 0.0, 0.0]), Err(PlacementBlocked::InvalidPlayerBounds));
        assert_eq!(preflight_placement(&cache, layout(), BlockHit { position: block((1 << 25) - 1, 1, 0), ..valid }, STONE_STACK, CLEAR_EYE),
            Err(PlacementBlocked::InvalidPosition));
        assert_eq!(preflight_placement(&cache, layout(), BlockHit { position: block(0, -2049, 0), ..valid }, STONE_STACK, CLEAR_EYE),
            Err(PlacementBlocked::InvalidPosition));
    }
}
