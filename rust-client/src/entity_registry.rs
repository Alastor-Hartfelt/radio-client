//! Tiny lookup for vanilla Minecraft Java 26.2 (protocol 776) entity type IDs.
//!
//! Pinned to mc26-data v0.262.2 source tree e8fe67509133c2999aaf40fa810f3b6a4a8c2a58:
//! `registries.json`, minecraft:entity_type (official extracted registry report),
//! cross-checked against `entities.json` for IDs and default dimensions and
//! `version.json` for protocol. All 158 IDs are unique and dense, with
//! fishing_bobber as the maximum valid ID (157).
//! <https://github.com/mj41/mc26-data/tree/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58>
//!
//! Limited preview metadata only. Not entity instance IDs, collision shapes,
//! posing, scaling, or a registry for modded/other protocol versions.

pub const ENTITY_TYPE_ID_LIMIT: i32 = 158;

pub const COW: i32 = 30;
pub const ITEM: i32 = 71;
pub const PIG: i32 = 100;
pub const ZOMBIE: i32 = 151;
pub const PLAYER: i32 = 156;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Player,
    Pig,
    Item,
    Zombie,
    Cow,
    /// Legal vanilla ID but no preview metadata yet.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityDimensions {
    pub width: f32,
    pub height: f32,
}

pub const fn is_valid_entity_type_id(id: i32) -> bool {
    id >= 0 && id < ENTITY_TYPE_ID_LIMIT
}

pub const fn entity_type(id: i32) -> Option<EntityKind> {
    match id {
        PLAYER => Some(EntityKind::Player),
        PIG => Some(EntityKind::Pig),
        ITEM => Some(EntityKind::Item),
        ZOMBIE => Some(EntityKind::Zombie),
        COW => Some(EntityKind::Cow),
        id if is_valid_entity_type_id(id) => Some(EntityKind::Other),
        _ => None,
    }
}

impl EntityKind {
    pub const fn identifier(self) -> Option<&'static str> {
        match self {
            Self::Player => Some("minecraft:player"),
            Self::Pig => Some("minecraft:pig"),
            Self::Item => Some("minecraft:item"),
            Self::Zombie => Some("minecraft:zombie"),
            Self::Cow => Some("minecraft:cow"),
            Self::Other => None,
        }
    }

    /// Default entity-type dimensions in blocks; pose/age/scale can differ.
    pub const fn default_dimensions(self) -> Option<EntityDimensions> {
        let (width, height) = match self {
            Self::Player => (0.6, 1.8),
            Self::Pig => (0.9, 0.9),
            Self::Item => (0.25, 0.25),
            Self::Zombie => (0.6, 1.95),
            Self::Cow => (0.9, 1.4),
            Self::Other => return None,
        };
        Some(EntityDimensions { width, height })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_entity_ids_and_default_dimensions_match() {
        for (id, test_kind, identifier, width, height) in [
            (156, EntityKind::Player, "minecraft:player", 0.6, 1.8),
            (100, EntityKind::Pig, "minecraft:pig", 0.9, 0.9),
            (71, EntityKind::Item, "minecraft:item", 0.25, 0.25),
            (151, EntityKind::Zombie, "minecraft:zombie", 0.6, 1.95),
            (30, EntityKind::Cow, "minecraft:cow", 0.9, 1.4),
        ] {
            let kind = entity_type(id).unwrap();
            assert_eq!(kind, test_kind);
            assert_eq!(kind.identifier(), Some(identifier));
            assert_eq!(kind.default_dimensions(), Some(EntityDimensions { width, height }));
        }
    }

    #[test]
    fn legal_unmapped_types_are_distinct_from_invalid_wire_ids() {
        for id in [0, 1, 150, 157] {
            assert!(is_valid_entity_type_id(id));
            let kind = entity_type(id).unwrap();
            assert_eq!(kind, EntityKind::Other);
            assert_eq!(kind.identifier(), None);
            assert_eq!(kind.default_dimensions(), None);
        }
        for id in [i32::MIN, -1, 158, i32::MAX] {
            assert!(!is_valid_entity_type_id(id));
            assert_eq!(entity_type(id), None);
        }
    }
}
