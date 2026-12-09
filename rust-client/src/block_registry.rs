//! Vanilla Minecraft Java 26.2 (protocol 776) block-state IDs for chunk palettes.
//!
//! Verified against the official game's extracted block report in mc26-data
//! v0.262.2: <https://github.com/mj41/mc26-data/blob/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58/blocks.json>.
//! Collecting every `states[].id` yields exactly 32,366 unique dense IDs
//! (0..=32,365), not the 1,196 block types. The maximum is firefly_bush.
//! File SHA-256: dec22eb9547b0bbea396cbf35569f7ec81b7be662775ce03dc2236227473af7b.
//!
//! This is not a general registry or asset mapping. Biome and other dynamic
//! registry limits come from the server's synchronized registry, not this file.

pub const BLOCK_STATE_ID_LIMIT: u32 = 32_366;
pub const DIRECT_PALETTE_BITS: u8 = (u32::BITS - (BLOCK_STATE_ID_LIMIT - 1).leading_zeros()) as u8;

pub const AIR: u32 = 0;
pub const STONE: u32 = 1;
pub const GRASS_BLOCK_SNOWY: u32 = 8;
pub const GRASS_BLOCK: u32 = 9;
pub const DIRT: u32 = 10;
pub const VOID_AIR: u32 = 15_292;
pub const CAVE_AIR: u32 = 15_293;

pub const fn is_valid_state_id(id: u32) -> bool {
    id < BLOCK_STATE_ID_LIMIT
}

/// True only for the three air states; does not classify other transparency.
pub const fn is_air(id: u32) -> bool {
    matches!(id, AIR | VOID_AIR | CAVE_AIR)
}

/// Verified full-block preview tokens. This range is above the raw 26.2
/// registry and below the unverified marker, so even raw granite ID 2
/// cannot alias the preview's local soil material.
pub const FULL_TERRAIN_LOCAL_BASE: u32 = 0x7f00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FullTerrainMaterial {
    Granite,
    Diorite,
    Andesite,
    CoarseDirt,
    Bedrock,
    Sand,
    RedSand,
    Gravel,
    Clay,
    Tuff,
    Calcite,
    Deepslate,
    CobbledDeepslate,
    Sandstone,
    RedSandstone,
    CompactSnow,
    OakPlanks,
    SprucePlanks,
    BirchPlanks,
    OakBark,
    SpruceBark,
    BirchBark,
    CoalOre,
    DeepslateCoalOre,
    IronOre,
    DeepslateIronOre,
    CopperOre,
    DeepslateCopperOre,
    GoldOre,
    DeepslateGoldOre,
    LapisOre,
    DeepslateLapisOre,
    EmeraldOre,
    DeepslateEmeraldOre,
    DiamondOre,
    DeepslateDiamondOre,
    RedstoneOre,
    DeepslateRedstoneOre,
}

impl FullTerrainMaterial {
    pub const fn world_state(self) -> u32 {
        FULL_TERRAIN_LOCAL_BASE + self as u32
    }
}

const FULL_TERRAIN_MATERIALS: [FullTerrainMaterial; 38] = [
    FullTerrainMaterial::Granite,
    FullTerrainMaterial::Diorite,
    FullTerrainMaterial::Andesite,
    FullTerrainMaterial::CoarseDirt,
    FullTerrainMaterial::Bedrock,
    FullTerrainMaterial::Sand,
    FullTerrainMaterial::RedSand,
    FullTerrainMaterial::Gravel,
    FullTerrainMaterial::Clay,
    FullTerrainMaterial::Tuff,
    FullTerrainMaterial::Calcite,
    FullTerrainMaterial::Deepslate,
    FullTerrainMaterial::CobbledDeepslate,
    FullTerrainMaterial::Sandstone,
    FullTerrainMaterial::RedSandstone,
    FullTerrainMaterial::CompactSnow,
    FullTerrainMaterial::OakPlanks,
    FullTerrainMaterial::SprucePlanks,
    FullTerrainMaterial::BirchPlanks,
    FullTerrainMaterial::OakBark,
    FullTerrainMaterial::SpruceBark,
    FullTerrainMaterial::BirchBark,
    FullTerrainMaterial::CoalOre,
    FullTerrainMaterial::DeepslateCoalOre,
    FullTerrainMaterial::IronOre,
    FullTerrainMaterial::DeepslateIronOre,
    FullTerrainMaterial::CopperOre,
    FullTerrainMaterial::DeepslateCopperOre,
    FullTerrainMaterial::GoldOre,
    FullTerrainMaterial::DeepslateGoldOre,
    FullTerrainMaterial::LapisOre,
    FullTerrainMaterial::DeepslateLapisOre,
    FullTerrainMaterial::EmeraldOre,
    FullTerrainMaterial::DeepslateEmeraldOre,
    FullTerrainMaterial::DiamondOre,
    FullTerrainMaterial::DeepslateDiamondOre,
    FullTerrainMaterial::RedstoneOre,
    FullTerrainMaterial::DeepslateRedstoneOre,
];

const _: () = {
    assert!(FULL_TERRAIN_LOCAL_BASE >= BLOCK_STATE_ID_LIMIT);
    assert!(FULL_TERRAIN_LOCAL_BASE + FULL_TERRAIN_MATERIALS.len() as u32 <= 0x8000);
};

/// Decode only these explicit World tokens, not raw IDs or unverified tags.
pub const fn full_terrain_material(world_state: u32) -> Option<FullTerrainMaterial> {
    match world_state.checked_sub(FULL_TERRAIN_LOCAL_BASE) {
        Some(index) if index < FULL_TERRAIN_MATERIALS.len() as u32 => {
            Some(FULL_TERRAIN_MATERIALS[index as usize])
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewBlock {
    Air,
    Stone,
    Grass {
        snowy: bool,
    },
    Dirt,
    FullTerrain(FullTerrainMaterial),
    /// In the vanilla ID range, but no appearance is verified for this state.
    Other,
}

/// Resolve the small verified preview palette without claiming to know other
/// valid blocks. Returns None when an ID is outside the vanilla registry.
pub const fn preview_block(id: u32) -> Option<PreviewBlock> {
    use FullTerrainMaterial::*;
    match id {
        AIR | VOID_AIR | CAVE_AIR => Some(PreviewBlock::Air),
        STONE => Some(PreviewBlock::Stone),
        GRASS_BLOCK_SNOWY => Some(PreviewBlock::Grass { snowy: true }),
        GRASS_BLOCK => Some(PreviewBlock::Grass { snowy: false }),
        DIRT => Some(PreviewBlock::Dirt),
        2 => Some(PreviewBlock::FullTerrain(Granite)),
        4 => Some(PreviewBlock::FullTerrain(Diorite)),
        6 => Some(PreviewBlock::FullTerrain(Andesite)),
        11 => Some(PreviewBlock::FullTerrain(CoarseDirt)),
        15 => Some(PreviewBlock::FullTerrain(OakPlanks)),
        16 => Some(PreviewBlock::FullTerrain(SprucePlanks)),
        17 => Some(PreviewBlock::FullTerrain(BirchPlanks)),
        85 => Some(PreviewBlock::FullTerrain(Bedrock)),
        118 => Some(PreviewBlock::FullTerrain(Sand)),
        123 => Some(PreviewBlock::FullTerrain(RedSand)),
        124 => Some(PreviewBlock::FullTerrain(Gravel)),
        // The 26.2 behavior report and separate client models confirm unit
        // cubes for all three axes. Wire IDs retain species and axes, but
        // projection shares a flat bark token for a species' log and wood.
        // Never serialize that local token as an authoritative Java state.
        136..=138 | 201..=203 => Some(PreviewBlock::FullTerrain(OakBark)),
        139..=141 | 204..=206 => Some(PreviewBlock::FullTerrain(SpruceBark)),
        142..=144 | 207..=209 => Some(PreviewBlock::FullTerrain(BirchBark)),
        // 26.2 block behavior uses unit-cube collision/outline index 1.
        // Client models at mcmeta a4151022c4c3870ac75e8d3a90e5c28e81137b60
        // independently inherit the six-faced 16x16x16 block/cube model.
        578..=580 | 13_481 => Some(PreviewBlock::FullTerrain(Sandstone)),
        13_247..=13_249 | 13_483 => Some(PreviewBlock::FullTerrain(RedSandstone)),
        6_928 => Some(PreviewBlock::FullTerrain(CompactSnow)),
        6_946 => Some(PreviewBlock::FullTerrain(Clay)),
        23_452 => Some(PreviewBlock::FullTerrain(Tuff)),
        27_160 => Some(PreviewBlock::FullTerrain(Calcite)),
        // Axis has no effect on the solid shape or this neutral proxy color.
        30_416..=30_418 => Some(PreviewBlock::FullTerrain(Deepslate)),
        30_419 => Some(PreviewBlock::FullTerrain(CobbledDeepslate)),
        // Pinned v0.262.2 block_behaviour.json verifies one opaque unit cube
        // for collision and outline for all eighteen ore states. Redstone's
        // raw lit IDs remain distinct in the wire cache; this flat preview
        // does not simulate emission or relight neighboring blocks.
        133 => Some(PreviewBlock::FullTerrain(CoalOre)),
        134 => Some(PreviewBlock::FullTerrain(DeepslateCoalOre)),
        131 => Some(PreviewBlock::FullTerrain(IronOre)),
        132 => Some(PreviewBlock::FullTerrain(DeepslateIronOre)),
        27_790 => Some(PreviewBlock::FullTerrain(CopperOre)),
        27_791 => Some(PreviewBlock::FullTerrain(DeepslateCopperOre)),
        129 => Some(PreviewBlock::FullTerrain(GoldOre)),
        130 => Some(PreviewBlock::FullTerrain(DeepslateGoldOre)),
        563 => Some(PreviewBlock::FullTerrain(LapisOre)),
        564 => Some(PreviewBlock::FullTerrain(DeepslateLapisOre)),
        9_573 => Some(PreviewBlock::FullTerrain(EmeraldOre)),
        9_574 => Some(PreviewBlock::FullTerrain(DeepslateEmeraldOre)),
        5_307 => Some(PreviewBlock::FullTerrain(DiamondOre)),
        5_308 => Some(PreviewBlock::FullTerrain(DeepslateDiamondOre)),
        6_881..=6_882 => Some(PreviewBlock::FullTerrain(RedstoneOre)),
        6_883..=6_884 => Some(PreviewBlock::FullTerrain(DeepslateRedstoneOre)),
        id if is_valid_state_id(id) => Some(PreviewBlock::Other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_palette_uses_fifteen_bits_but_the_top_ids_are_invalid() {
        assert_eq!(DIRECT_PALETTE_BITS, 15);
        assert!(is_valid_state_id(32_365));
        assert!(!is_valid_state_id(32_366));
        assert!(!is_valid_state_id((1 << DIRECT_PALETTE_BITS) - 1));
        assert!(!is_valid_state_id(u32::MAX));
    }

    #[test]
    fn recognizes_exactly_the_three_air_ids() {
        let air = (0..BLOCK_STATE_ID_LIMIT)
            .filter(|&id| is_air(id))
            .collect::<Vec<_>>();
        assert_eq!(air, [0, 15_292, 15_293]);
        for id in air {
            assert_eq!(preview_block(id), Some(PreviewBlock::Air));
        }
    }

    #[test]
    fn preview_preserves_snowy_grass_and_distinguishes_unknown_from_invalid() {
        for (id, appearance) in [
            (1, PreviewBlock::Stone),
            (8, PreviewBlock::Grass { snowy: true }),
            (9, PreviewBlock::Grass { snowy: false }),
            (10, PreviewBlock::Dirt),
            (32_365, PreviewBlock::Other),
        ] {
            assert_eq!(preview_block(id), Some(appearance));
        }
        assert_eq!(preview_block(32_366), None);
    }

    #[test]
    fn verified_terrain_states_and_local_tokens_have_disjoint_namespaces() {
        use FullTerrainMaterial::*;
        let raw = [
            (2, Granite),
            (4, Diorite),
            (6, Andesite),
            (11, CoarseDirt),
            (85, Bedrock),
            (118, Sand),
            (123, RedSand),
            (124, Gravel),
            (15, OakPlanks),
            (16, SprucePlanks),
            (17, BirchPlanks),
            (136, OakBark),
            (137, OakBark),
            (138, OakBark),
            (201, OakBark),
            (202, OakBark),
            (203, OakBark),
            (139, SpruceBark),
            (140, SpruceBark),
            (141, SpruceBark),
            (204, SpruceBark),
            (205, SpruceBark),
            (206, SpruceBark),
            (142, BirchBark),
            (143, BirchBark),
            (144, BirchBark),
            (207, BirchBark),
            (208, BirchBark),
            (209, BirchBark),
            (578, Sandstone),
            (579, Sandstone),
            (580, Sandstone),
            (6_928, CompactSnow),
            (13_247, RedSandstone),
            (13_248, RedSandstone),
            (13_249, RedSandstone),
            (13_481, Sandstone),
            (13_483, RedSandstone),
            (6_946, Clay),
            (23_452, Tuff),
            (27_160, Calcite),
            (30_416, Deepslate),
            (30_417, Deepslate),
            (30_418, Deepslate),
            (30_419, CobbledDeepslate),
        ];
        for (id, material) in raw {
            let world_state = material.world_state();
            assert_eq!(preview_block(id), Some(PreviewBlock::FullTerrain(material)));
            assert_eq!(full_terrain_material(world_state), Some(material));
            assert_eq!(full_terrain_material(id), None);
            assert_eq!(preview_block(world_state), None);
            assert_eq!(full_terrain_material(0x8000 | id), None);
        }
        for (index, material) in FULL_TERRAIN_MATERIALS.into_iter().enumerate() {
            assert_eq!(
                material.world_state(),
                FULL_TERRAIN_LOCAL_BASE + index as u32
            );
        }
        assert_eq!(preview_block(7), Some(PreviewBlock::Other)); // polished andesite, not claimed
        // Other species, stripped logs, water, and leaves are not claimed.
        for raw in [
            18, 86, 145, 192, 210, 252, 280, 308, 581, 6_927, 13_250, 13_480, 13_482, 13_484,
        ] {
            assert_eq!(preview_block(raw), Some(PreviewBlock::Other));
        }
        assert_eq!(BirchBark.world_state(), FULL_TERRAIN_LOCAL_BASE + 21);
        assert_eq!(CoalOre.world_state(), FULL_TERRAIN_LOCAL_BASE + 22);
        let first_unused = FULL_TERRAIN_LOCAL_BASE + FULL_TERRAIN_MATERIALS.len() as u32;
        assert_eq!(full_terrain_material(first_unused), None);
        assert_eq!(full_terrain_material(0x8000 | 7), None);
        assert_eq!(full_terrain_material(0x1_7f00), None);
    }
}
