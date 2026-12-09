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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewBlock {
    Air,
    Stone,
    Grass { snowy: bool },
    Dirt,
    /// In the vanilla ID range, but no appearance is verified for this state.
    Other,
}

/// Resolve the small verified preview palette without claiming to know other
/// valid blocks. Returns None when an ID is outside the vanilla registry.
pub const fn preview_block(id: u32) -> Option<PreviewBlock> {
    match id {
        AIR | VOID_AIR | CAVE_AIR => Some(PreviewBlock::Air),
        STONE => Some(PreviewBlock::Stone),
        GRASS_BLOCK_SNOWY => Some(PreviewBlock::Grass { snowy: true }),
        GRASS_BLOCK => Some(PreviewBlock::Grass { snowy: false }),
        DIRT => Some(PreviewBlock::Dirt),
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
        let air = (0..BLOCK_STATE_ID_LIMIT).filter(|&id| is_air(id)).collect::<Vec<_>>();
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
}
