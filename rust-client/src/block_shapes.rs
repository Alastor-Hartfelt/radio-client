//! Small, explicitly verified solid geometry for Java 26.2 (protocol 776).
//!
//! Slab registry properties come from the pinned extracted game report:
//! <https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/blocks.json>.
//! SHA-256: dec22eb9547b0bbea396cbf35569f7ec81b7be662775ce03dc2236227473af7b.
//! Farmland/path collision and outline independently confirmed in official-JAR extraction
//! <https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/block_behaviour.json>,
//! zero-based shape index 194. Visual height verified separately from the
//! official 26.2 client models (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754):
//! dirt_path and template_farmland (inherited by dry and moist farmland)
//! each have one full-footprint element of height 15/16. Snow 6919..=6926:
//! outline and baseline collision are separately recorded in the same pinned
//! behaviour report. Visual geometry verified independently in the same
//! checksummed 26.2 client: layers 1 through 7 use full-footprint elements
//! of heights 2 through 14 in steps of two; layer 8 uses the full-cube model.
//! Wool carpets (12896..=12911) have full-footprint 1/16 outline and
//! collision (behavior index 79). Visual bounds independently verified for
//! all dye defaults in the 26.2 client-derived carpet model at mcmeta
//! a4151022c4c3870ac75e8d3a90e5c28e81137b60.
//! Soul sand (6998) has a full outline (index 1), but its separate collision
//! (index 193) is 14/16 tall. The pinned 26.2 client-derived soul_sand model
//! independently inherits a full unit cube. Speed modifiers are not modeled.
//! No assets copied; no context-dependent collision or weather simulated.

use crate::block_registry::{
    glass_kind, leaf_state, oak_door_state, plant_kind, preview_block, water_state, wool_carpet_color, CarpetColor, FullTerrainMaterial, GlassKind, LeafKind, PlantKind, PreviewBlock, WaterState,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    min: [f64; 3],
    max: [f64; 3],
}

impl Aabb {
    /// Construct a finite positive-volume box. Degenerate boxes are not solids.
    pub fn new(min: [f64; 3], max: [f64; 3]) -> Option<Self> {
        (0..3)
            .all(|axis| min[axis].is_finite() && max[axis].is_finite() && min[axis] < max[axis])
            .then_some(Self { min, max })
    }

    pub fn min(self) -> [f64; 3] {
        self.min
    }

    pub fn max(self) -> [f64; 3] {
        self.max
    }

    /// Strict overlap: touching along only a face, edge, or corner is not
    /// penetration. Callers may apply their own movement tolerance separately.
    pub fn overlaps(self, other: Self) -> bool {
        (0..3).all(|axis| self.min[axis] < other.max[axis] && other.min[axis] < self.max[axis])
    }

    /// Reject translations that overflow or lose an axis' width to rounding.
    pub fn translated(self, delta: [f64; 3]) -> Option<Self> {
        Self::new(
            std::array::from_fn(|axis| self.min[axis] + delta[axis]),
            std::array::from_fn(|axis| self.max[axis] + delta[axis]),
        )
    }
}

/// Strict preview of dry, straight Java 26.2 oak stairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StraightOakStair {
    facing: StairFacing,
    top: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StairFacing {
    North,
    South,
    West,
    East,
}

impl StraightOakStair {
    /// Full-footprint half slab, then the extra half tread, in local space.
    /// The two positive-volume boxes touch but do not overlap.
    pub(crate) fn boxes(self) -> [Aabb; 2] {
        let (base_min, base_max, tread_min, tread_max) = if self.top {
            (0.5, 1.0, 0.0, 0.5)
        } else {
            (0.0, 0.5, 0.5, 1.0)
        };
        let mut min = [0.0, tread_min, 0.0];
        let mut max = [1.0, tread_max, 1.0];
        match self.facing {
            StairFacing::North => max[2] = 0.5,
            StairFacing::South => min[2] = 0.5,
            StairFacing::West => max[0] = 0.5,
            StairFacing::East => min[0] = 0.5,
        }
        [
            Aabb { min: [0.0, base_min, 0.0], max: [1.0, base_max, 1.0] },
            Aabb { min, max },
        ]
    }
}

/// Fixed 26.2 block states from the checksummed Mojang reports pinned to
/// mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58. Wet and corner
/// stair forms are deliberately not admitted.
pub(crate) fn dry_straight_oak_stair(state: u32) -> Option<StraightOakStair> {
    use StairFacing::*;
    let (facing, top) = match state {
        3908 => (North, true),
        3918 => (North, false),
        3928 => (South, true),
        3938 => (South, false),
        3948 => (West, true),
        3958 => (West, false),
        3968 => (East, true),
        3978 => (East, false),
        _ => return None,
    };
    Some(StraightOakStair { facing, top })
}

#[cfg(test)]
mod straight_oak_stair_tests {
    use super::*;

    #[test]
    fn exact_dry_straight_states_have_two_disjoint_boxes() {
        for (top, bottom, min, max) in [
            (3908, 3918, [0.0, 0.0], [1.0, 0.5]),
            (3928, 3938, [0.0, 0.5], [1.0, 1.0]),
            (3948, 3958, [0.0, 0.0], [0.5, 1.0]),
            (3968, 3978, [0.5, 0.0], [1.0, 1.0]),
        ] {
            for (raw, base_y, tread_y) in [
                (top, [0.5, 1.0], [0.0, 0.5]),
                (bottom, [0.0, 0.5], [0.5, 1.0]),
            ] {
                let [base, tread] = dry_straight_oak_stair(raw).unwrap().boxes();
                assert_eq!(base.min(), [0.0, base_y[0], 0.0]);
                assert_eq!(base.max(), [1.0, base_y[1], 1.0]);
                assert_eq!(tread.min(), [min[0], tread_y[0], min[1]]);
                assert_eq!(tread.max(), [max[0], tread_y[1], max[1]]);
                assert!(!base.overlaps(tread));
            }
        }
        let accepted: Vec<_> = (3906..=3987)
            .filter(|&raw| dry_straight_oak_stair(raw).is_some())
            .collect();
        assert_eq!(accepted, [3908, 3918, 3928, 3938, 3948, 3958, 3968, 3978]);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeMaterial {
    Stone,
    Grass,
    Dirt,
    FullTerrain(FullTerrainMaterial),
    Farmland,
    DirtPath,
    SnowLayer,
    WoolCarpet(CarpetColor),
    Glass(GlassKind),
    Leaves(LeafKind),
    Plant(PlantKind),
    SoulSand,
    OakDoor,
    OakSlab,
    StoneSlab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolidOcclusion {
    /// Visually occupies and occludes the whole cell in this opaque preview.
    FullBlock,
    /// Opaque solid part, but the entire cell must not be treated as occluded.
    PartialBlock,
    /// Full physical cell, but it must not hide geometry behind the proxy.
    NonOpaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlabHalf {
    Bottom,
    Top,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlabState {
    pub half: SlabHalf,
    /// Exact registry property. Fluid rendering and physics are not modeled.
    pub waterlogged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockShape {
    /// Selection outline local to the block origin, in unit-block coordinates.
    pub bounds: Aabb,
    collision: Option<Aabb>,
    visual: Aabb,
    pub material: ShapeMaterial,
    pub occlusion: SolidOcclusion,
    pub slab: Option<SlabState>,
}

impl BlockShape {
    /// Raw states with verified geometry are stored unchanged in the World;
    /// the separate palette handles material-only full cubes.
    pub fn preserves_raw_state(self) -> bool {
        self.slab.is_some()
            || matches!(
                self.material,
                ShapeMaterial::Farmland
                    | ShapeMaterial::DirtPath
                    | ShapeMaterial::SnowLayer
                    | ShapeMaterial::WoolCarpet(_)
                    | ShapeMaterial::Glass(_)
                    | ShapeMaterial::Leaves(_)
                    | ShapeMaterial::Plant(_)
                    | ShapeMaterial::SoulSand
                    | ShapeMaterial::OakDoor
            )
    }

    /// Physical bounds for the independently verified baseline. An empty
    /// collision volume is a known result, not an unknown block shape.
    pub fn collision_bounds(self) -> Option<Aabb> {
        self.collision
    }

    pub fn visual_bounds(self) -> Aabb {
        self.visual
    }

    /// Flowers move their selection outline horizontally with the visual
    /// hash. Grass/fern keep the centered target despite visual offsets.
    pub fn outline_at(self, block: [i32; 3]) -> Option<Aabb> {
        let mut shift = block.map(f64::from);
        if let ShapeMaterial::Plant(plant) = self.material {
            if plant.is_flower() {
                let offset = plant.visual_offset(block);
                shift[0] += offset[0];
                shift[2] += offset[2];
            }
        }
        self.bounds.translated(shift)
    }

    pub fn overlaps_world(self, block_pos: [i32; 3], query: Aabb) -> Option<bool> {
        self.collision.map_or(Some(false), |local| {
            Some(local.translated(block_pos.map(f64::from))?.overlaps(query))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShapeLookup {
    InvalidState,
    /// In-registry, but no supported shape or transparency classification.
    Unverified,
    Empty,
    /// Recognized fluid data with no solid collision or ordinary block outline.
    Water(WaterState),
    /// Known visible/selectable geometry; check collision independently.
    Solid(BlockShape),
}

const FULL: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0; 3],
};
const LOWER: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0, 0.5, 1.0],
};
const UPPER: Aabb = Aabb {
    min: [0.0, 0.5, 0.0],
    max: [1.0; 3],
};

// Equal in this narrow group; each is verified against its own source.
const LOW_SURFACE_OUTLINE: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0, 15.0 / 16.0, 1.0],
};
const LOW_SURFACE_COLLISION: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0, 15.0 / 16.0, 1.0],
};
const LOW_SURFACE_VISUAL: Aabb = Aabb {
    min: [0.0; 3],
    max: [1.0, 15.0 / 16.0, 1.0],
};

// Visual, outline, baseline collision in sixteenths. Each column has
// separately verified provenance. Raw state 6919 has a truly empty collision.
const SNOW_HEIGHTS: [(u8, u8, u8); 8] = [
    (2, 2, 0),
    (4, 4, 2),
    (6, 6, 4),
    (8, 8, 6),
    (10, 10, 8),
    (12, 12, 10),
    (14, 14, 12),
    (16, 16, 14),
];

fn full_width_height(height: u8) -> Aabb {
    Aabb {
        min: [0.0; 3],
        max: [1.0, f64::from(height) / 16.0, 1.0],
    }
}

/// Resolve a raw Java 26.2 state ID, not the renderer's local material IDs.
pub fn lookup_block_shape(state: u32) -> ShapeLookup {
    // Pinned 26.2 behavior gives collision/ordinary outline index 0 for
    // all pure-water states; not a statement about fluid-focused queries.
    if let Some(water) = water_state(state) {
        return ShapeLookup::Water(water);
    }
    if let Some(kind) = plant_kind(state) {
        // Pinned 26.2 collision index 0 (empty), static outline index 20.
        // Grass/fern model randomization does not move this hit outline.
        let (margin, height) = if kind.is_flower() { (5.0 / 16.0, 10) } else { (2.0 / 16.0, 13) };
        return ShapeLookup::Solid(BlockShape {
            bounds: Aabb { min: [margin, 0.0, margin], max: [1.0 - margin, f64::from(height) / 16.0, 1.0 - margin] },
            collision: None,
            visual: full_width_height(height),
            material: ShapeMaterial::Plant(kind),
            occlusion: SolidOcclusion::NonOpaque,
            slab: None,
        });
    }
    if let Some(leaf) = leaf_state(state).filter(|leaf| !leaf.waterlogged) {
        return ShapeLookup::Solid(BlockShape {
            bounds: FULL,
            collision: Some(FULL),
            visual: FULL,
            material: ShapeMaterial::Leaves(leaf.kind),
            occlusion: SolidOcclusion::NonOpaque,
            slab: None,
        });
    }
    if let Some(kind) = glass_kind(state) {
        // Pinned 26.2 behavior rows 1013, 1212–1227, 1938 verify full
        // outline and collision; client models independently inherit cube_all.
        // Physical solidity does not imply optical opacity or light behavior.
        return ShapeLookup::Solid(BlockShape {
            bounds: FULL,
            collision: Some(FULL),
            visual: FULL,
            material: ShapeMaterial::Glass(kind),
            occlusion: SolidOcclusion::NonOpaque,
            slab: None,
        });
    }
    if let Some(door) = oak_door_state(state) {
        // 26.2 block_behaviour.json verifies independent full-height outline
        // and collision: west 3/16 (shape 196) when open, south 3/16 (197)
        // when closed, for both halves. The proxy draws these same boards.
        let bounds = if door.open {
            Aabb { min: [0.0, 0.0, 0.0], max: [3.0 / 16.0, 1.0, 1.0] }
        } else {
            Aabb { min: [0.0, 0.0, 13.0 / 16.0], max: [1.0, 1.0, 1.0] }
        };
        return ShapeLookup::Solid(BlockShape {
            bounds,
            collision: Some(bounds),
            visual: bounds,
            material: ShapeMaterial::OakDoor,
            occlusion: SolidOcclusion::PartialBlock,
            slab: None,
        });
    }
    if state == 6_998 {
        return ShapeLookup::Solid(BlockShape {
            bounds: FULL,
            collision: Some(full_width_height(14)),
            visual: FULL,
            material: ShapeMaterial::SoulSand,
            occlusion: SolidOcclusion::FullBlock,
            slab: None,
        });
    }
    if let Some(color) = wool_carpet_color(state) {
        let thin = full_width_height(1);
        return ShapeLookup::Solid(BlockShape {
            bounds: thin,
            collision: Some(thin),
            visual: thin,
            material: ShapeMaterial::WoolCarpet(color),
            occlusion: SolidOcclusion::PartialBlock,
            slab: None,
        });
    }
    if let 6_919..=6_926 = state {
        let (visual, outline, collision) = SNOW_HEIGHTS[(state - 6_919) as usize];
        return ShapeLookup::Solid(BlockShape {
            bounds: full_width_height(outline),
            collision: (collision != 0).then(|| full_width_height(collision)),
            visual: full_width_height(visual),
            material: ShapeMaterial::SnowLayer,
            occlusion: if visual == 16 {
                SolidOcclusion::FullBlock
            } else {
                SolidOcclusion::PartialBlock
            },
            slab: None,
        });
    }
    let low_surface = match state {
        5_319..=5_326 => Some(ShapeMaterial::Farmland),
        14_815 => Some(ShapeMaterial::DirtPath),
        _ => None,
    };
    if let Some(material) = low_surface {
        return ShapeLookup::Solid(BlockShape {
            bounds: LOW_SURFACE_OUTLINE,
            collision: Some(LOW_SURFACE_COLLISION),
            visual: LOW_SURFACE_VISUAL,
            material,
            occlusion: SolidOcclusion::PartialBlock,
            slab: None,
        });
    }
    let (material, half, waterlogged) = match state {
        13_330 => (ShapeMaterial::OakSlab, SlabHalf::Top, true),
        13_331 => (ShapeMaterial::OakSlab, SlabHalf::Top, false),
        13_332 => (ShapeMaterial::OakSlab, SlabHalf::Bottom, true),
        13_333 => (ShapeMaterial::OakSlab, SlabHalf::Bottom, false),
        13_334 => (ShapeMaterial::OakSlab, SlabHalf::Double, true),
        13_335 => (ShapeMaterial::OakSlab, SlabHalf::Double, false),
        13_396 => (ShapeMaterial::StoneSlab, SlabHalf::Top, true),
        13_397 => (ShapeMaterial::StoneSlab, SlabHalf::Top, false),
        13_398 => (ShapeMaterial::StoneSlab, SlabHalf::Bottom, true),
        13_399 => (ShapeMaterial::StoneSlab, SlabHalf::Bottom, false),
        13_400 => (ShapeMaterial::StoneSlab, SlabHalf::Double, true),
        13_401 => (ShapeMaterial::StoneSlab, SlabHalf::Double, false),
        _ => {
            let material = match preview_block(state) {
                Some(PreviewBlock::Air) => return ShapeLookup::Empty,
                Some(PreviewBlock::Stone) => ShapeMaterial::Stone,
                Some(PreviewBlock::Grass { .. }) => ShapeMaterial::Grass,
                Some(PreviewBlock::Dirt) => ShapeMaterial::Dirt,
                Some(PreviewBlock::FullTerrain(material)) => ShapeMaterial::FullTerrain(material),
                Some(PreviewBlock::Other) => return ShapeLookup::Unverified,
                None => return ShapeLookup::InvalidState,
            };
            return ShapeLookup::Solid(BlockShape {
                bounds: FULL,
                collision: Some(FULL),
                visual: FULL,
                material,
                occlusion: SolidOcclusion::FullBlock,
                slab: None,
            });
        }
    };
    let (bounds, occlusion) = match half {
        SlabHalf::Bottom => (LOWER, SolidOcclusion::PartialBlock),
        SlabHalf::Top => (UPPER, SolidOcclusion::PartialBlock),
        SlabHalf::Double => (FULL, SolidOcclusion::FullBlock),
    };
    ShapeLookup::Solid(BlockShape {
        bounds,
        collision: Some(bounds),
        visual: bounds,
        material,
        occlusion,
        slab: Some(SlabState { half, waterlogged }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oak_door_cuboids_match_verified_raw_outline_collision_and_projection() {
        use crate::terrain_view::{
            network_preview_voxel, unverified_raw_state, UNVERIFIED_STATE_TAG,
        };
        let open = Aabb::new([0., 0., 0.], [0.1875, 1., 1.]).unwrap();
        let closed = Aabb::new([0., 0., 0.8125], [1., 1., 1.]).unwrap();
        for (raw, expected) in [(5656, open), (5658, closed), (5664, open), (5666, closed)] {
            let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("known oak door"); };
            assert_eq!(shape.material, ShapeMaterial::OakDoor);
            assert_eq!(shape.occlusion, SolidOcclusion::PartialBlock);
            assert_eq!(shape.bounds, expected);
            assert_eq!(shape.collision_bounds(), Some(expected));
            assert_eq!(shape.visual_bounds(), expected);
            assert!(shape.preserves_raw_state());
            assert_eq!(network_preview_voxel(raw).unwrap().world_state(), raw);
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), None);
        }
        for raw in [5655, 5657, 5659, 5663, 5665, 5667, 5668, 5718] {
            assert_eq!(lookup_block_shape(raw), ShapeLookup::Unverified);
            assert_eq!(network_preview_voxel(raw), None);
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), Some(raw));
        }
    }


    #[test]
    fn static_plant_outline_does_not_turn_non_colliding_growth_into_a_solid() {
        use crate::terrain_view::{network_preview_voxel, projected_state_blocks_motion};
        for raw in [2_248, 2_249, 2_250] {
            let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("plant {raw}"); };
            assert_eq!(shape.bounds.min(), [0.125, 0.0, 0.125]);
            assert_eq!(shape.bounds.max(), [0.875, 0.8125, 0.875]);
            assert_eq!(shape.collision_bounds(), None);
            assert_eq!(shape.occlusion, SolidOcclusion::NonOpaque);
            assert_eq!(network_preview_voxel(raw).unwrap().world_state(), raw);
            assert!(!projected_state_blocks_motion(raw));
        }
        for raw in [2_247, 2_251, 2_320, 2_322, 2_326, 2_334, 102] {
            assert_eq!(plant_kind(raw), None);
            assert_eq!(network_preview_voxel(raw), None);
        }
    }

    #[test]
    fn flower_targets_move_but_grass_target_and_all_collisions_stay_distinct() {
        for raw in [2_321, 2_324, 2_325, 2_333] {
            let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("flower {raw}"); };
            assert_eq!(shape.collision_bounds(), None);
            assert_eq!(shape.outline_at([0, 0, 0]).unwrap().min(), [1.0 / 16.0, 0.0, 1.0 / 16.0]);
            assert_eq!(shape.outline_at([0, 0, 0]).unwrap().max(), [7.0 / 16.0, 10.0 / 16.0, 7.0 / 16.0]);
            for [x, y, z] in [[-30000000, -64, 29999999], [-23, 301, -11], [31, 0, 18]] {
                let shifted = shape.outline_at([x, y, z]).unwrap();
                for axis in [0, 2] {
                    assert!(shifted.min()[axis] >= f64::from([x, y, z][axis]));
                    assert!(shifted.max()[axis] <= f64::from([x, y, z][axis]) + 1.0);
                }
            }
        }
        let ShapeLookup::Solid(grass) = lookup_block_shape(2_248) else { panic!("grass"); };
        assert_eq!(grass.outline_at([0, 0, 0]), Some(grass.bounds));
    }

    #[test]
    fn dry_ordinary_leaves_keep_full_collision_with_non_opaque_coverage() {
        use crate::terrain_view::{network_preview_voxel, projected_state_blocks_motion};
        for raw in 252..=503 {
            let leaf = leaf_state(raw).unwrap();
            if leaf.waterlogged {
                assert_eq!(lookup_block_shape(raw), ShapeLookup::Unverified);
                assert_eq!(network_preview_voxel(raw), None);
            } else {
                let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("missing {raw}"); };
                assert_eq!(shape.material, ShapeMaterial::Leaves(leaf.kind));
                assert_eq!((shape.bounds, shape.visual_bounds()), (FULL, FULL));
                assert_eq!(shape.collision_bounds(), Some(FULL));
                assert_eq!(shape.occlusion, SolidOcclusion::NonOpaque);
                assert_eq!(network_preview_voxel(raw).unwrap().world_state(), raw);
                assert!(projected_state_blocks_motion(raw));
            }
        }
        for raw in [251, 505, 533, 102, 32_366] {
            assert_eq!(network_preview_voxel(raw), None);
        }
    }

    #[test]
    fn all_glass_singletons_are_full_for_collision_and_target_but_non_opaque() {
        use crate::terrain_view::network_preview_voxel;
        assert_eq!(glass_kind(562), Some(GlassKind::Clear));
        assert_eq!(glass_kind(27_161), Some(GlassKind::Tinted));
        assert_eq!(glass_kind(7_109), Some(GlassKind::Stained(CarpetColor::Blue)));
        assert_eq!(glass_kind(7_112), Some(GlassKind::Stained(CarpetColor::Red)));
        for raw in [562, 27_161].into_iter().chain(7_098..=7_113) {
            let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("missing {raw}") };
            assert_eq!(shape.bounds, FULL);
            assert_eq!(shape.collision_bounds(), Some(FULL));
            assert_eq!(shape.visual_bounds(), FULL);
            assert_eq!(shape.occlusion, SolidOcclusion::NonOpaque);
            assert_eq!(network_preview_voxel(raw).unwrap().world_state(), raw);
        }
        for raw in [102, 117, 8_300, 8_331, 11_460, 11_971, 7_097, 7_114] {
            assert!(glass_kind(raw).is_none());
            assert_eq!(network_preview_voxel(raw), None);
        }
    }

    #[test]
    fn all_wool_carpets_keep_exact_thin_bounds_without_claiming_neighbors() {
        let expected = Aabb::new([0.0; 3], [1.0, 0.0625, 1.0]).unwrap();
        for (offset, raw) in (12_896..=12_911).enumerate() {
            let ShapeLookup::Solid(carpet) = lookup_block_shape(raw) else { panic!("carpet {raw}") };
            let ShapeMaterial::WoolCarpet(color) = carpet.material else { panic!("carpet {raw} material") };
            assert_eq!(color as usize, offset);
            assert_eq!(carpet.bounds, expected);
            assert_eq!(carpet.visual_bounds(), expected);
            assert_eq!(carpet.collision_bounds(), Some(expected));
            assert_eq!(carpet.occlusion, SolidOcclusion::PartialBlock);
            assert!(carpet.preserves_raw_state());
            assert_eq!(carpet.slab, None);
        }
        for raw in [12_895, 12_912, 30_306] {
            assert_eq!(lookup_block_shape(raw), ShapeLookup::Unverified);
        }
    }

    fn shape(id: u32) -> BlockShape {
        let ShapeLookup::Solid(shape) = lookup_block_shape(id) else {
            panic!("expected a known solid state, got {id}");
        };
        shape
    }

    #[test]
    fn all_twelve_registry_rows_keep_material_half_and_waterlogging() {
        for (ids, material) in [
            (
                [13_330, 13_331, 13_332, 13_333, 13_334, 13_335],
                ShapeMaterial::OakSlab,
            ),
            (
                [13_396, 13_397, 13_398, 13_399, 13_400, 13_401],
                ShapeMaterial::StoneSlab,
            ),
        ] {
            for (idx, id) in ids.into_iter().enumerate() {
                let shape = shape(id);
                let (half, bounds, occlusion) = match idx / 2 {
                    0 => (SlabHalf::Top, UPPER, SolidOcclusion::PartialBlock),
                    1 => (SlabHalf::Bottom, LOWER, SolidOcclusion::PartialBlock),
                    _ => (SlabHalf::Double, FULL, SolidOcclusion::FullBlock),
                };
                assert_eq!(shape.material, material);
                assert_eq!(shape.bounds, bounds);
                assert_eq!(shape.occlusion, occlusion);
                assert_eq!(
                    shape.slab,
                    Some(SlabState {
                        half,
                        waterlogged: idx % 2 == 0
                    })
                );
            }
        }
    }

    #[test]
    fn known_air_and_solid_are_distinct_from_unverified_or_invalid() {
        for id in [0, 15_292, 15_293] {
            assert_eq!(lookup_block_shape(id), ShapeLookup::Empty);
        }
        for (id, material) in [
            (1, ShapeMaterial::Stone),
            (8, ShapeMaterial::Grass),
            (9, ShapeMaterial::Grass),
            (10, ShapeMaterial::Dirt),
        ] {
            let solid = shape(id);
            assert_eq!(solid.material, material);
            assert_eq!(solid.occlusion, SolidOcclusion::FullBlock);
            assert_eq!(solid.slab, None);
        }
        for id in [7, 13_329, 13_336, 13_395, 13_402] {
            assert_eq!(lookup_block_shape(id), ShapeLookup::Unverified);
        }
        for id in [32_366, u32::MAX] {
            assert_eq!(lookup_block_shape(id), ShapeLookup::InvalidState);
        }
    }

    #[test]
    fn lower_and_upper_collide_only_in_occupied_half_at_negative_blocks() {
        let pos = [-8, -16, -4];
        let upper_half = Aabb::new([-7.9, -15.5, -3.9], [-7.1, -14.9, -3.1]).unwrap();
        let lower_half = Aabb::new([-7.9, -16.2, -3.9], [-7.1, -15.5, -3.1]).unwrap();
        for (query, bottom, top) in [(upper_half, false, true), (lower_half, true, false)] {
            assert_eq!(shape(13_333).overlaps_world(pos, query), Some(bottom));
            assert_eq!(shape(13_331).overlaps_world(pos, query), Some(top));
            assert_eq!(shape(13_401).overlaps_world(pos, query), Some(true));
        }
        let just_above = Aabb::new([-7.9, -15.499, -3.9], [-7.1, -15.4, -3.1]).unwrap();
        assert_eq!(shape(13_399).overlaps_world(pos, just_above), Some(false));
        let enters_slightly = Aabb::new([-7.9, -15.501, -3.9], [-7.1, -15.4, -3.1]).unwrap();
        assert_eq!(
            shape(13_399).overlaps_world(pos, enters_slightly),
            Some(true)
        );
    }

    #[test]
    fn touching_edges_are_open_and_non_finite_or_collapsed_bounds_are_rejected() {
        let outside_x = Aabb::new([1.0, 0.1, 0.1], [1.2, 0.9, 0.9]).unwrap();
        let corner = Aabb::new([1.0; 3], [2.0; 3]).unwrap();
        assert!(!FULL.overlaps(outside_x));
        assert!(!corner.overlaps(FULL));
        assert!(!LOWER.overlaps(UPPER));
        assert!(Aabb::new([0.0; 3], [1.0, 0.0, 1.0]).is_none());
        assert!(Aabb::new([f64::NAN, 0.0, 0.0], [1.0; 3]).is_none());
        assert!(FULL.translated([f64::MAX, 0.0, 0.0]).is_none());
        let translated = UPPER
            .translated([i32::MAX as f64, i32::MIN as f64, 0.0])
            .unwrap();
        assert_eq!(
            translated.min(),
            [i32::MAX as f64, i32::MIN as f64 + 0.5, 0.0]
        );
        assert_eq!(
            translated.max(),
            [i32::MAX as f64 + 1.0, i32::MIN as f64 + 1.0, 1.0]
        );
    }

    #[test]
    fn verified_natural_blocks_are_full_solid_without_falling_simulation() {
        for id in [
            2, 4, 6, 11, 85, 118, 123, 124, 6_946, 23_452, 27_160, 30_416, 30_417, 30_418, 30_419,
        ] {
            let Some(PreviewBlock::FullTerrain(material)) = preview_block(id) else {
                panic!("missing verified raw state {id}");
            };
            let full = shape(id);
            assert_eq!(full.material, ShapeMaterial::FullTerrain(material));
            assert_eq!(full.bounds, FULL);
            assert_eq!(full.occlusion, SolidOcclusion::FullBlock);
            assert!(full.slab.is_none());
            assert_eq!(
                lookup_block_shape(material.world_state()),
                ShapeLookup::InvalidState
            );
        }
    }
    #[test]
    fn all_farmland_moistures_and_dirt_path_have_exact_verified_boxes() {
        for state in (5_319..=5_326).chain([14_815]) {
            let surface = shape(state);
            let material = if state == 14_815 {
                ShapeMaterial::DirtPath
            } else {
                ShapeMaterial::Farmland
            };
            assert_eq!(surface.material, material);
            assert_eq!(surface.bounds.max(), [1.0, 0.9375, 1.0]);
            assert_eq!(surface.visual_bounds().max(), [1.0, 0.9375, 1.0]);
            assert_eq!(
                surface.collision_bounds().unwrap().max(),
                [1.0, 0.9375, 1.0]
            );
            assert_eq!(surface.occlusion, SolidOcclusion::PartialBlock);
            assert!(surface.preserves_raw_state());
        }
        for unsupported in [5_318, 5_327, 14_814, 14_816] {
            assert_eq!(lookup_block_shape(unsupported), ShapeLookup::Unverified);
        }
    }
    #[test]
    fn all_snow_layers_keep_three_distinct_boundary_queries() {
        let visual = [2, 4, 6, 8, 10, 12, 14, 16];
        let physical = [
            None,
            Some(2),
            Some(4),
            Some(6),
            Some(8),
            Some(10),
            Some(12),
            Some(14),
        ];
        for (index, state) in (6_919..=6_926).enumerate() {
            let model = shape(state);
            let h = f64::from(visual[index]) / 16.0;
            assert_eq!(model.material, ShapeMaterial::SnowLayer);
            assert!(model.preserves_raw_state());
            assert_eq!(model.bounds.max(), [1.0, h, 1.0]);
            assert_eq!(model.visual_bounds().max(), [1.0, h, 1.0]);
            assert_eq!(
                model.collision_bounds().map(Aabb::max),
                physical[index].map(|units| [1.0, f64::from(units) / 16.0, 1.0]),
            );
            assert_eq!(
                model.occlusion,
                if h == 1.0 {
                    SolidOcclusion::FullBlock
                } else {
                    SolidOcclusion::PartialBlock
                }
            );
        }
        let probe = Aabb::new([0.1, 0.01, 0.1], [0.2, 0.02, 0.2]).unwrap();
        assert_eq!(shape(6_919).overlaps_world([0, 0, 0], probe), Some(false));
        assert_eq!(shape(6_920).overlaps_world([0, 0, 0], probe), Some(true));
        assert_eq!(lookup_block_shape(6_927), ShapeLookup::Unverified);
        let compact = shape(6_928);
        assert_eq!(compact.bounds, FULL);
        assert_eq!(compact.collision_bounds(), Some(FULL));
        assert_eq!(compact.visual_bounds(), FULL);
        assert_eq!(compact.occlusion, SolidOcclusion::FullBlock);
        assert_eq!(
            compact.material,
            ShapeMaterial::FullTerrain(FullTerrainMaterial::CompactSnow)
        );
    }

    #[test]
    fn basic_nether_full_cubes_do_not_alias_soul_sands_short_collision() {
        use FullTerrainMaterial::*;
        for (raw, expected) in [
            (6_997, Netherrack), (6_999, SoulSoil), (7_000, Basalt), (7_001, Basalt),
            (7_002, Basalt), (32_069, SmoothBasalt),
        ] {
            let model = shape(raw);
            assert_eq!(model.bounds, FULL);
            assert_eq!(model.visual_bounds(), FULL);
            assert_eq!(model.collision_bounds(), Some(FULL));
            assert_eq!(model.occlusion, SolidOcclusion::FullBlock);
            assert_eq!(model.material, ShapeMaterial::FullTerrain(expected));
            let projected = crate::terrain_view::network_preview_voxel(raw).unwrap().world_state();
            assert_eq!(projected, expected.world_state());
        }
        let sand = shape(6_998);
        assert_eq!(sand.material, ShapeMaterial::SoulSand);
        assert_eq!(sand.bounds, FULL);
        assert_eq!(sand.visual_bounds(), FULL);
        assert_eq!(sand.collision_bounds(), Aabb::new([0.0; 3], [1.0, 0.875, 1.0]));
        assert_eq!(sand.occlusion, SolidOcclusion::FullBlock);
        assert!(sand.preserves_raw_state());
        assert_eq!(sand.slab, None);
        let upper = Aabb::new([0.2, 0.9, 0.2], [0.8, 0.99, 0.8]).unwrap();
        assert_eq!(sand.overlaps_world([0, 0, 0], upper), Some(false));
        assert_eq!(shape(6_999).overlaps_world([0, 0, 0], upper), Some(true));
        assert_eq!(crate::terrain_view::network_preview_voxel(6_998).unwrap().world_state(), 6_998);
    }

    #[test]
    fn verified_ore_projection_keeps_full_collision_outline_and_occlusion() {
        use FullTerrainMaterial::*;
        let pairs = [
            (133, 134, CoalOre, DeepslateCoalOre),
            (131, 132, IronOre, DeepslateIronOre),
            (27_790, 27_791, CopperOre, DeepslateCopperOre),
            (129, 130, GoldOre, DeepslateGoldOre),
            (563, 564, LapisOre, DeepslateLapisOre),
            (9_573, 9_574, EmeraldOre, DeepslateEmeraldOre),
            (5_307, 5_308, DiamondOre, DeepslateDiamondOre),
            (6_881, 6_883, RedstoneOre, DeepslateRedstoneOre),
            (6_882, 6_884, RedstoneOre, DeepslateRedstoneOre),
        ];
        for (a, b, host, deep) in pairs {
            assert_ne!(host.world_state(), deep.world_state());
            for (raw, material) in [(a, host), (b, deep)] {
                let projected = crate::terrain_view::network_preview_voxel(raw).unwrap().world_state();
                assert_eq!(projected, material.world_state());
                assert_eq!(crate::terrain_view::network_preview_voxel(projected), None);
                let model = shape(raw);
                assert_eq!(model.bounds, FULL);
                assert_eq!(model.visual_bounds(), FULL);
                assert_eq!(model.collision_bounds(), Some(FULL));
                assert_eq!(model.occlusion, SolidOcclusion::FullBlock);
                assert_eq!(model.material, ShapeMaterial::FullTerrain(material));
                assert_eq!(lookup_block_shape(projected), ShapeLookup::InvalidState);
                assert!(crate::terrain_view::projected_state_blocks_motion(projected));
            }
        }
    }
}
