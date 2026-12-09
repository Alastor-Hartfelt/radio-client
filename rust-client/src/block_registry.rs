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

/// Selected stock 26.2 oak door states: north-facing, left-hinged, unpowered.
/// Remaining facings, hinges and powered states are intentionally unsupported.
pub const OAK_DOOR_LOWER_CLOSED: u32 = 5_666;
pub const OAK_DOOR_UPPER_CLOSED: u32 = 5_658;
pub const OAK_DOOR_LOWER_OPEN: u32 = 5_664;
pub const OAK_DOOR_UPPER_OPEN: u32 = 5_656;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OakDoorHalf {
    Lower,
    Upper,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OakDoorState {
    pub half: OakDoorHalf,
    pub open: bool,
}

impl OakDoorState {
    /// Identify the counterpart without assuming it has arrived. Projection
    /// never creates, moves, or changes the other half on its own.
    pub const fn paired_raw_id(self) -> u32 {
        match (self.half, self.open) {
            (OakDoorHalf::Lower, false) => OAK_DOOR_UPPER_CLOSED,
            (OakDoorHalf::Upper, false) => OAK_DOOR_LOWER_CLOSED,
            (OakDoorHalf::Lower, true) => OAK_DOOR_UPPER_OPEN,
            (OakDoorHalf::Upper, true) => OAK_DOOR_LOWER_OPEN,
        }
    }
}

pub const fn oak_door_state(raw_id: u32) -> Option<OakDoorState> {
    use OakDoorHalf::{Lower, Upper};
    let (half, open) = match raw_id {
        OAK_DOOR_LOWER_CLOSED => (Lower, false),
        OAK_DOOR_UPPER_CLOSED => (Upper, false),
        OAK_DOOR_LOWER_OPEN => (Lower, true),
        OAK_DOOR_UPPER_OPEN => (Upper, true),
        _ => return None,
    };
    Some(OakDoorState { half, open })
}

/// Exact pair of resident closed halves as observed before acting. The
/// clicked half is preserved separately from its normalized lower anchor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ClosedOakDoorPair {
    lower: [i32; 3],
    upper: [i32; 3],
    clicked_half: OakDoorHalf,
}

impl ClosedOakDoorPair {
    pub(crate) fn lower(self) -> [i32; 3] {
        self.lower
    }

    pub(crate) fn upper(self) -> [i32; 3] {
        self.upper
    }

    pub(crate) fn clicked(self) -> [i32; 3] {
        match self.clicked_half {
            OakDoorHalf::Lower => self.lower,
            OakDoorHalf::Upper => self.upper,
        }
    }

    pub(crate) fn clicked_raw_id(self) -> u32 {
        match self.clicked_half {
            OakDoorHalf::Lower => OAK_DOOR_LOWER_CLOSED,
            OakDoorHalf::Upper => OAK_DOOR_UPPER_CLOSED,
        }
    }

    /// Only matching currently resident authority for BOTH open halves.
    /// This predicate does not tie a block update to an action or generation;
    /// the caller must discard this proof when the world is replaced.
    pub(crate) fn is_authoritatively_open(
        self,
        mut resident_raw: impl FnMut([i32; 3]) -> Option<u32>,
    ) -> bool {
        resident_raw(self.lower) == Some(OAK_DOOR_LOWER_OPEN)
            && resident_raw(self.upper) == Some(OAK_DOOR_UPPER_OPEN)
    }
}

/// Accept only a fitted pair of the four verified raw states. The reader
/// must return None for unloaded cells or outside the current world layout,
/// and must not translate placeholders or otherwise infer states.
pub(crate) fn closed_oak_door_pair(
    clicked: [i32; 3],
    mut resident_raw: impl FnMut([i32; 3]) -> Option<u32>,
) -> Option<ClosedOakDoorPair> {
    let [x, y, z] = clicked;
    let (lower, upper, clicked_half) = match resident_raw(clicked)? {
        OAK_DOOR_LOWER_CLOSED => {
            let upper = [x, y.checked_add(1)?, z];
            (resident_raw(upper)? == OAK_DOOR_UPPER_CLOSED)
                .then_some((clicked, upper, OakDoorHalf::Lower))?
        }
        OAK_DOOR_UPPER_CLOSED => {
            let lower = [x, y.checked_sub(1)?, z];
            (resident_raw(lower)? == OAK_DOOR_LOWER_CLOSED)
                .then_some((lower, clicked, OakDoorHalf::Upper))?
        }
        _ => return None,
    };
    Some(ClosedOakDoorPair { lower, upper, clicked_half })
}

/// Ordinary wool-carpet singleton states, not moss or multipart carpets.
/// Pin: official-JAR-derived v0.262.2 block_behaviour.json, entries at
/// lines 1450–1465 and shape 79. No glass, fluid, or fabric texture assets.
pub const WOOL_CARPET_FIRST: u32 = 12_896;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CarpetColor {
    White,
    Orange,
    Magenta,
    LightBlue,
    Yellow,
    Lime,
    Pink,
    Gray,
    LightGray,
    Cyan,
    Purple,
    Blue,
    Brown,
    Green,
    Red,
    Black,
}

const WOOL_CARPET_COLORS: [CarpetColor; 16] = [
    CarpetColor::White,
    CarpetColor::Orange,
    CarpetColor::Magenta,
    CarpetColor::LightBlue,
    CarpetColor::Yellow,
    CarpetColor::Lime,
    CarpetColor::Pink,
    CarpetColor::Gray,
    CarpetColor::LightGray,
    CarpetColor::Cyan,
    CarpetColor::Purple,
    CarpetColor::Blue,
    CarpetColor::Brown,
    CarpetColor::Green,
    CarpetColor::Red,
    CarpetColor::Black,
];

/// Decode a raw 26.2 carpet state without translating it into a local cube.
pub const fn wool_carpet_color(id: u32) -> Option<CarpetColor> {
    match id.checked_sub(WOOL_CARPET_FIRST) {
        Some(index) if index < WOOL_CARPET_COLORS.len() as u32 => {
            Some(WOOL_CARPET_COLORS[index as usize])
        }
        _ => None,
    }
}

/// Verified singleton cube glasses. Connected panes and waterlogged states
/// do not share this shape. Color names match the ordinary dye order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassKind {
    Clear,
    Tinted,
    Stained(CarpetColor),
}

pub const fn glass_kind(raw: u32) -> Option<GlassKind> {
    match raw {
        562 => Some(GlassKind::Clear),
        27_161 => Some(GlassKind::Tinted),
        // Official 26.2 behavior rows 1212–1227 (distinct from carpets).
        7_098..=7_113 => Some(GlassKind::Stained(WOOL_CARPET_COLORS[(raw - 7_098) as usize])),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafKind {
    Oak, Spruce, Birch, Jungle, Acacia, Cherry, DarkOak, PaleOak, Mangrove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeafState {
    pub kind: LeafKind,
    pub distance: u8,
    pub persistent: bool,
    pub waterlogged: bool,
}

/// Exact ordinary tree leaf ranges and property enumeration from
/// mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58 blocks.json.
/// Behavior rows 1000–1008 establish unit-cube bounds, not liquid behavior.
pub const fn leaf_state(raw: u32) -> Option<LeafState> {
    use LeafKind::*;
    const FIRST: u32 = 252;
    const PER_KIND: u32 = 28;
    const KINDS: [LeafKind; 9] = [Oak, Spruce, Birch, Jungle, Acacia, Cherry, DarkOak, PaleOak, Mangrove];
    if raw < FIRST || raw >= FIRST + PER_KIND * KINDS.len() as u32 {
        return None;
    }
    let index = raw - FIRST;
    let offset = index % PER_KIND;
    Some(LeafState {
        kind: KINDS[(index / PER_KIND) as usize],
        distance: (offset / 4) as u8 + 1,
        persistent: offset & 2 == 0,
        waterlogged: offset & 1 == 0,
    })
}

/// Dry singletons with verified empty collision and a static target outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlantKind {
    ShortGrass,
    Fern,
    DeadBush,
    Dandelion,
    Poppy,
    BlueOrchid,
    Cornflower,
}

impl PlantKind {
    pub const fn is_flower(self) -> bool {
        matches!(self, Self::Dandelion | Self::Poppy | Self::BlueOrchid | Self::Cornflower)
    }

    /// Pinned Mojang 26.2 Mth.getSeed / plant offset; y is deliberately zero.
    /// Promotion order matters for negative positions and large coordinates:
    /// Java x first wraps as signed i32, z as signed i64, then the hash wraps i64.
    pub fn visual_offset(self, [x, _, z]: [i32; 3]) -> [f64; 3] {
        if self == Self::DeadBush { return [0.0; 3]; }
        let mix = i64::from(x.wrapping_mul(3_129_871)) ^ i64::from(z).wrapping_mul(116_129_781);
        let seed = mix.wrapping_mul(mix).wrapping_mul(42_317_861)
            .wrapping_add(mix.wrapping_mul(11)) >> 16;
        let unit = |bit: u32| f64::from(((seed >> bit) & 15) as f32 / 15.0_f32);
        let horizontal = |bit| ((unit(bit) - 0.5) * 0.5).clamp(-0.25, 0.25);
        let y = if self.is_flower() { 0.0 } else { (unit(4) - 1.0) * f64::from(0.2_f32) };
        [horizontal(0), y, horizontal(8)]
    }
}

pub const fn plant_kind(raw: u32) -> Option<PlantKind> {
    // Pinned Java 26.2 block_behaviour.json rows 1042–1044 and 1069–1083.
    match raw {
        2_248 => Some(PlantKind::ShortGrass),
        2_249 => Some(PlantKind::Fern),
        2_250 => Some(PlantKind::DeadBush),
        2_321 => Some(PlantKind::Dandelion),
        2_324 => Some(PlantKind::Poppy),
        2_325 => Some(PlantKind::BlueOrchid),
        2_333 => Some(PlantKind::Cornflower),
        _ => None,
    }
}

/// Exact pure-water wire state. Waterlogging, lava, flow dynamics and
/// fluid-aware tool targeting are separate mechanics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaterState {
    pub level: u8,
}

impl WaterState {
    pub const fn is_source(self) -> bool { self.level == 0 }
    pub const fn is_falling(self) -> bool { self.level >= 8 }

    /// Mojang FlowingFluid amount/9 in isolation. Corner averaging and
    /// texture flow are not described by this local scalar.
    pub const fn amount(self) -> u8 {
        if self.is_falling() { 8 } else { 8 - self.level }
    }
}

pub const fn water_state(raw: u32) -> Option<WaterState> {
    match raw {
        86..=101 => Some(WaterState { level: (raw - 86) as u8 }),
        _ => None,
    }
}

impl CarpetColor {
    /// Original untextured proxy swatch, not the game's texture.
    pub const fn preview_rgb(self) -> [f32; 3] {
        match self {
            Self::White => [0.91, 0.91, 0.90],
            Self::Orange => [0.86, 0.38, 0.12],
            Self::Magenta => [0.75, 0.25, 0.67],
            Self::LightBlue => [0.35, 0.67, 0.84],
            Self::Yellow => [0.90, 0.76, 0.18],
            Self::Lime => [0.52, 0.75, 0.20],
            Self::Pink => [0.90, 0.48, 0.62],
            Self::Gray => [0.32, 0.34, 0.36],
            Self::LightGray => [0.60, 0.61, 0.59],
            Self::Cyan => [0.13, 0.54, 0.64],
            Self::Purple => [0.46, 0.23, 0.69],
            Self::Blue => [0.18, 0.33, 0.76],
            Self::Brown => [0.46, 0.28, 0.17],
            Self::Green => [0.28, 0.50, 0.19],
            Self::Red => [0.72, 0.12, 0.15],
            Self::Black => [0.14, 0.15, 0.16],
        }
    }
}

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
/// Pinned 26.2 block report: the crafting table has one state, no properties.
pub const CRAFTING_TABLE_STATE: u32 = 5_310;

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
    Netherrack,
    SoulSoil,
    Basalt,
    SmoothBasalt,
    Cobblestone,
    MossyCobblestone,
    StoneBricks,
    MossyStoneBricks,
    CrackedStoneBricks,
    ChiseledStoneBricks,
    SmoothStone,
    JunglePlanks,
    AcaciaPlanks,
    CherryPlanks,
    DarkOakPlanks,
    PaleOakPlanks,
    MangrovePlanks,
    JungleBark,
    AcaciaBark,
    CherryBark,
    DarkOakBark,
    PaleOakBark,
    MangroveBark,
    CraftingTable,
    MossBlock,
    RootedDirt,
    DripstoneBlock,
}

impl FullTerrainMaterial {
    pub const fn world_state(self) -> u32 {
        FULL_TERRAIN_LOCAL_BASE + self as u32
    }
}

const FULL_TERRAIN_MATERIALS: [FullTerrainMaterial; 65] = [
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
    FullTerrainMaterial::Netherrack,
    FullTerrainMaterial::SoulSoil,
    FullTerrainMaterial::Basalt,
    FullTerrainMaterial::SmoothBasalt,
    FullTerrainMaterial::Cobblestone,
    FullTerrainMaterial::MossyCobblestone,
    FullTerrainMaterial::StoneBricks,
    FullTerrainMaterial::MossyStoneBricks,
    FullTerrainMaterial::CrackedStoneBricks,
    FullTerrainMaterial::ChiseledStoneBricks,
    FullTerrainMaterial::SmoothStone,
    FullTerrainMaterial::JunglePlanks,
    FullTerrainMaterial::AcaciaPlanks,
    FullTerrainMaterial::CherryPlanks,
    FullTerrainMaterial::DarkOakPlanks,
    FullTerrainMaterial::PaleOakPlanks,
    FullTerrainMaterial::MangrovePlanks,
    FullTerrainMaterial::JungleBark,
    FullTerrainMaterial::AcaciaBark,
    FullTerrainMaterial::CherryBark,
    FullTerrainMaterial::DarkOakBark,
    FullTerrainMaterial::PaleOakBark,
    FullTerrainMaterial::MangroveBark,
    FullTerrainMaterial::CraftingTable,
    FullTerrainMaterial::MossBlock,
    FullTerrainMaterial::RootedDirt,
    FullTerrainMaterial::DripstoneBlock,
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
        // Pinned standard solid, non-translucent plank states from rows 928–934.
        18 => Some(PreviewBlock::FullTerrain(JunglePlanks)),
        19 => Some(PreviewBlock::FullTerrain(AcaciaPlanks)),
        20 => Some(PreviewBlock::FullTerrain(CherryPlanks)),
        21 => Some(PreviewBlock::FullTerrain(DarkOakPlanks)),
        25 => Some(PreviewBlock::FullTerrain(PaleOakPlanks)),
        26 => Some(PreviewBlock::FullTerrain(MangrovePlanks)),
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
        // Exact 26.2 behavior/model pins: unit cube on each X/Y/Z axis.
        145..=147 | 210..=212 => Some(PreviewBlock::FullTerrain(JungleBark)),
        148..=150 | 213..=215 => Some(PreviewBlock::FullTerrain(AcaciaBark)),
        151..=153 | 216..=218 => Some(PreviewBlock::FullTerrain(CherryBark)),
        154..=156 | 219..=221 => Some(PreviewBlock::FullTerrain(DarkOakBark)),
        157..=159 | 22..=24 => Some(PreviewBlock::FullTerrain(PaleOakBark)),
        160..=162 | 222..=224 => Some(PreviewBlock::FullTerrain(MangroveBark)),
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
        // JAR-derived v0.262.2 behavior rows 1197–1200 and 2084
        // verify full collision/outline and ordinary baseline speed.
        // Soul sand 6998 has a distinct reduced collision and is not mapped.
        6_997 => Some(PreviewBlock::FullTerrain(Netherrack)),
        6_999 => Some(PreviewBlock::FullTerrain(SoulSoil)),
        7_000..=7_002 => Some(PreviewBlock::FullTerrain(Basalt)),
        32_069 => Some(PreviewBlock::FullTerrain(SmoothBasalt)),
        // Pinned 26.2 block_behaviour.json rows 924, 1104, 1238–1241,
        // 1536: solid, full unit-cube outline and baseline collision (shape 1).
        14 => Some(PreviewBlock::FullTerrain(Cobblestone)),
        3_368 => Some(PreviewBlock::FullTerrain(MossyCobblestone)),
        7_754 => Some(PreviewBlock::FullTerrain(StoneBricks)),
        7_755 => Some(PreviewBlock::FullTerrain(MossyStoneBricks)),
        7_756 => Some(PreviewBlock::FullTerrain(CrackedStoneBricks)),
        7_757 => Some(PreviewBlock::FullTerrain(ChiseledStoneBricks)),
        13_480 => Some(PreviewBlock::FullTerrain(SmoothStone)),
        CRAFTING_TABLE_STATE => Some(PreviewBlock::FullTerrain(CraftingTable)),
        // Pinned Mojang 26.2 reports: each singleton has unit-cube collision
        // and selection with no position offset; the client uses cube_all.
        30_355 => Some(PreviewBlock::FullTerrain(MossBlock)),
        30_414 => Some(PreviewBlock::FullTerrain(RootedDirt)),
        30_208 => Some(PreviewBlock::FullTerrain(DripstoneBlock)),
        id if is_valid_state_id(id) => Some(PreviewBlock::Other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_oak_door_four_state_identity_and_pairing() {
        use OakDoorHalf::{Lower, Upper};
        let expected = [
            (5656, Upper, true, 5664),
            (5658, Upper, false, 5666),
            (5664, Lower, true, 5656),
            (5666, Lower, false, 5658),
        ];
        assert_eq!(
            (0..BLOCK_STATE_ID_LIMIT).filter(|&raw| oak_door_state(raw).is_some()).collect::<Vec<_>>(),
            expected.map(|(raw, ..)| raw),
        );
        for (raw, half, open, pair) in expected {
            let state = oak_door_state(raw).unwrap();
            assert_eq!(state, OakDoorState { half, open });
            assert_eq!(state.paired_raw_id(), pair);
            assert_eq!(oak_door_state(pair).unwrap().paired_raw_id(), raw);
            assert_eq!(oak_door_state(raw | 0x8000), None);
        }
    }

    #[test]
    fn fitted_door_pair_requires_both_authoritative_halves_and_retains_the_clicked_half() {
        let lower = [-3, 15, 8];
        let upper = [-3, 16, 8]; // valid across a vertical section boundary
        let read = |lower_state, upper_state| move |at| {
            if at == lower { lower_state }
            else if at == upper { upper_state }
            else { None }
        };
        for (clicked, raw) in [(lower, 5666), (upper, 5658)] {
            let pair = closed_oak_door_pair(clicked, read(Some(5666), Some(5658))).unwrap();
            assert_eq!(pair.lower(), lower);
            assert_eq!(pair.upper(), upper);
            assert_eq!(pair.clicked(), clicked);
            assert_eq!(pair.clicked_raw_id(), raw);
            assert!(pair.is_authoritatively_open(read(Some(5664), Some(5656))));
            for updates in [
                (Some(5666), Some(5658)), (Some(5664), Some(5658)),
                (Some(5666), Some(5656)), (Some(5656), Some(5664)),
                (None, Some(5656)), (Some(5664), None),
                (Some(0x8000 | 5664), Some(5656)), (Some(5664), Some(5657)),
            ] {
                assert!(!pair.is_authoritatively_open(read(updates.0, updates.1)));
            }
        }

        for bad in [
            (Some(5658), Some(5666)), (Some(5666), Some(5666)),
            (Some(5658), Some(5658)), (Some(5666), Some(5656)),
            (Some(5664), Some(5658)), (Some(5664), Some(5656)),
            (None, Some(5658)), (Some(5666), None),
            (Some(5666 | 0x8000), Some(5658)), (Some(5667), Some(5658)),
        ] {
            assert_eq!(closed_oak_door_pair(lower, read(bad.0, bad.1)), None);
            assert_eq!(closed_oak_door_pair(upper, read(bad.0, bad.1)), None);
        }

        // Neither an adjacent column nor a height gap supplies the counterpart.
        for misplaced_upper in [[-2, 16, 8], [-3, 17, 8], [-3, 16, 9]] {
            assert_eq!(closed_oak_door_pair(lower, |at| {
                if at == lower { Some(5666) }
                else if at == misplaced_upper { Some(5658) }
                else { None }
            }), None);
        }
        for (at, raw) in [([0, i32::MAX, 0], 5666), ([0, i32::MIN, 0], 5658)] {
            assert_eq!(closed_oak_door_pair(at, |queried| {
                assert_eq!(queried, at, "must reject overflow before reading another cell");
                Some(raw)
            }), None);
        }
    }

    #[test]
    fn pure_water_levels_keep_source_and_falling_identity() {
        for raw in 86..=101 {
            let water = water_state(raw).unwrap();
            assert_eq!(u32::from(water.level), raw - 86);
            assert_eq!(water.is_source(), raw == 86);
            assert_eq!(water.is_falling(), raw >= 94);
            assert_eq!(water.amount(), if raw >= 94 { 8 } else { (94 - raw) as u8 });
        }
        for raw in [0, 85, 102, 117, 13_332, 32_366] {
            assert_eq!(water_state(raw), None);
        }
    }

    #[test]
    fn vegetation_hash_matches_signed_and_wrapped_java_vectors() {
        use PlantKind::*;
        for ([x, z], offset) in [
            ([0, 0], [-0.25, -0.20000000298023224, -0.25]),
            ([1, 0], [0.11666667461395264, -0.1333333333333333, -0.01666666567325592]),
            ([-123, -456], [-0.21666666492819786, -0.053333330949147495, 0.18333333730697632]),
            ([29999, -29999], [-0.25, -0.12000000059604643, 0.016666680574417114]),
        ] {
            assert_eq!(ShortGrass.visual_offset([x, 301, z]), offset);
            assert_eq!(Fern.visual_offset([x, -64, z]), offset);
            assert_eq!(Poppy.visual_offset([x, -33, z]), [offset[0], 0.0, offset[2]]);
            assert_eq!(DeadBush.visual_offset([x, 319, z]), [0.0; 3]);
        }
    }

    #[test]
    fn leaf_state_order_is_exact_and_excludes_neighboring_types() {
        use LeafKind::*;
        for (first, kind) in [
            (252, Oak), (280, Spruce), (308, Birch), (336, Jungle),
            (364, Acacia), (392, Cherry), (420, DarkOak), (448, PaleOak), (476, Mangrove),
        ] {
            for distance in 1..=7 {
                for persistent in [true, false] {
                    for waterlogged in [true, false] {
                        let raw = first + (distance as u32 - 1) * 4
                            + 2 * u32::from(!persistent) + u32::from(!waterlogged);
                        assert_eq!(leaf_state(raw), Some(LeafState { kind, distance, persistent, waterlogged }));
                    }
                }
            }
            assert_eq!(leaf_state(first + 27), Some(LeafState {
                kind, distance: 7, persistent: false, waterlogged: false,
            }));
        }
        for raw in [86, 251, 504, 505, 532, 533, 559, 562, u32::MAX] {
            assert_eq!(leaf_state(raw), None);
        }
    }

    #[test]
    fn bark_keeps_axis_state_on_the_wire_and_excludes_stripped_and_leaf_neighbors() {
        use FullTerrainMaterial::*;
        use crate::{block_shapes::{lookup_block_shape, ShapeLookup}, terrain_view::network_preview_voxel};
        for (logs, woods, material) in [
            (145..=147, 210..=212, JungleBark), (148..=150, 213..=215, AcaciaBark),
            (151..=153, 216..=218, CherryBark), (154..=156, 219..=221, DarkOakBark),
            (157..=159, 22..=24, PaleOakBark), (160..=162, 222..=224, MangroveBark),
        ] {
            for raw in logs.chain(woods) {
                let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("missing bark {raw}") };
                assert_eq!(shape.bounds.min(), [0.0; 3]);
                assert_eq!(shape.bounds.max(), [1.0; 3]);
                assert_eq!(shape.collision_bounds(), Some(shape.bounds));
                assert_eq!(network_preview_voxel(raw).unwrap().world_state(), material.world_state());
            }
        }
        for raw in [163, 177, 194, 225, 252, 280, 308] {
            assert_eq!(preview_block(raw), Some(PreviewBlock::Other));
        }
    }

    #[test]
    fn added_planks_have_distinct_exact_registry_and_projected_identities() {
        use FullTerrainMaterial::*;
        use crate::terrain_view::network_preview_voxel;
        let rows = [(18, JunglePlanks), (19, AcaciaPlanks), (20, CherryPlanks),
            (21, DarkOakPlanks), (25, PaleOakPlanks), (26, MangrovePlanks)];
        for (raw, material) in rows {
            assert_eq!(preview_block(raw), Some(PreviewBlock::FullTerrain(material)));
            assert_eq!(network_preview_voxel(raw).unwrap().world_state(), material.world_state());
            assert_eq!(full_terrain_material(material.world_state()), Some(material));
        }
        assert_eq!(preview_block(27), Some(PreviewBlock::Other)); // bamboo, not claimed here
    }

    #[test]
    fn masonry_resolves_only_the_verified_exact_states() {
        use FullTerrainMaterial::*;
        use crate::{block_shapes::{lookup_block_shape, ShapeLookup, SolidOcclusion}, terrain_view::network_preview_voxel};
        for (raw, material) in [
            (14, Cobblestone), (3_368, MossyCobblestone), (7_754, StoneBricks),
            (7_755, MossyStoneBricks), (7_756, CrackedStoneBricks),
            (7_757, ChiseledStoneBricks), (13_480, SmoothStone),
        ] {
            assert_eq!(preview_block(raw), Some(PreviewBlock::FullTerrain(material)));
            let token = network_preview_voxel(raw).unwrap().world_state();
            assert_eq!(token, material.world_state());
            assert_eq!(full_terrain_material(token), Some(material));
            assert_eq!(network_preview_voxel(token), None);
            let ShapeLookup::Solid(shape) = lookup_block_shape(raw) else { panic!("unknown masonry {raw}") };
            assert_eq!((shape.bounds.min(), shape.bounds.max()), ([0.0; 3], [1.0; 3]));
            assert_eq!(shape.collision_bounds(), Some(shape.bounds));
            assert_eq!(shape.visual_bounds(), shape.bounds);
            assert_eq!(shape.occlusion, SolidOcclusion::FullBlock);
        }
        for raw in [3_367, 3_369, 7_753, 7_758] {
            assert_eq!(preview_block(raw), Some(PreviewBlock::Other));
        }
    }

    #[test]
    fn raw_wool_carpet_range_is_exact_and_keeps_the_dye_order() {
        for (index, color) in WOOL_CARPET_COLORS.into_iter().enumerate() {
            let raw = WOOL_CARPET_FIRST + index as u32;
            assert_eq!(color as usize, index);
            assert_eq!(wool_carpet_color(raw), Some(color));
            assert_eq!(preview_block(raw), Some(PreviewBlock::Other));
        }
        assert_eq!(wool_carpet_color(12_907), Some(CarpetColor::Blue));
        assert_eq!(wool_carpet_color(12_910), Some(CarpetColor::Red));
        for raw in [12_895, 12_912, 30_306, FULL_TERRAIN_LOCAL_BASE, u32::MAX] {
            assert_eq!(wool_carpet_color(raw), None);
        }
    }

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
    fn crafting_table_has_exactly_one_raw_state_and_one_distinct_world_token() {
        let table = FullTerrainMaterial::CraftingTable;
        let typed = Some(PreviewBlock::FullTerrain(table));
        assert_eq!(CRAFTING_TABLE_STATE, 5310);
        assert_eq!(
            (0..BLOCK_STATE_ID_LIMIT).filter(|&raw| preview_block(raw) == typed).collect::<Vec<_>>(),
            [5310],
        );
        assert_eq!(full_terrain_material(table.world_state()), Some(table));
        assert_eq!(full_terrain_material(CRAFTING_TABLE_STATE), None);
        assert_eq!(preview_block(table.world_state()), None);
        assert_eq!(full_terrain_material(0x8000 | CRAFTING_TABLE_STATE), None);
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
            86, 192, 225, 252, 280, 308, 505, 533, 581, 6_927, 13_250, 13_482, 13_484,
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
