//! Tiny vanilla Minecraft Java 26.2 (protocol 776) sound-event lookup.
//!
//! Pinned source: mc26-data v0.262.2, commit e8fe67509133c2999aaf40fa810f3b6a4a8c2a58.
//! The vanilla extracted `registries.json` `minecraft:sound_event` report
//! contains 1,968 unique, dense `entries[].protocol_id` values. Version and
//! protocol are from its `version.json`.
//! <https://github.com/mj41/mc26-data/tree/e8fe67509133c2999aaf40fa810f3b6a4a8c2a58>
//!
//! These are unshifted registry IDs, not sound holder discriminants on the
//! wire (zero is inline; positive values represent registry ID plus one).
//! No audio recordings, assets, or event-to-asset associations are provided.

pub const SOUND_EVENT_ID_LIMIT: i32 = 1_968;

pub const STONE_BREAK: i32 = 1_596;
pub const STONE_STEP: i32 = 1_604;
pub const PIG_AMBIENT: i32 = 1_268;
pub const PLAYER_LEVEL_UP: i32 = 1_317;
pub const NOTE_PLING: i32 = 1_169;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    StoneBreak,
    StoneStep,
    PigAmbient,
    PlayerLevelUp,
    NotePling,
    /// Valid vanilla registry ID outside the supported fixture subset.
    Other,
}

pub const fn is_valid_sound_event_id(id: i32) -> bool {
    id >= 0 && id < SOUND_EVENT_ID_LIMIT
}

pub const fn sound_event(id: i32) -> Option<SoundKind> {
    match id {
        STONE_BREAK => Some(SoundKind::StoneBreak),
        STONE_STEP => Some(SoundKind::StoneStep),
        PIG_AMBIENT => Some(SoundKind::PigAmbient),
        PLAYER_LEVEL_UP => Some(SoundKind::PlayerLevelUp),
        NOTE_PLING => Some(SoundKind::NotePling),
        id if is_valid_sound_event_id(id) => Some(SoundKind::Other),
        _ => None,
    }
}

/// Unmapped inline names have no fixture sound. An omitted namespace uses
/// Minecraft's default namespace; another namespace is never treated as vanilla.
pub fn sound_event_by_identifier(identifier: &str) -> Option<SoundKind> {
    let path = match identifier.split_once(':') {
        Some(("" | "minecraft", path)) => path,
        Some(_) => return None,
        None => identifier,
    };
    match path {
        "block.stone.break" => Some(SoundKind::StoneBreak),
        "block.stone.step" => Some(SoundKind::StoneStep),
        "entity.pig.ambient" => Some(SoundKind::PigAmbient),
        "entity.player.levelup" => Some(SoundKind::PlayerLevelUp),
        "block.note_block.pling" => Some(SoundKind::NotePling),
        _ => None,
    }
}

impl SoundKind {
    pub const fn identifier(self) -> Option<&'static str> {
        match self {
            Self::StoneBreak => Some("minecraft:block.stone.break"),
            Self::StoneStep => Some("minecraft:block.stone.step"),
            Self::PigAmbient => Some("minecraft:entity.pig.ambient"),
            Self::PlayerLevelUp => Some("minecraft:entity.player.levelup"),
            Self::NotePling => Some("minecraft:block.note_block.pling"),
            Self::Other => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_vanilla_ids_and_names_round_trip() {
        for (id, kind, name) in [
            (1_596, SoundKind::StoneBreak, "block.stone.break"),
            (1_604, SoundKind::StoneStep, "block.stone.step"),
            (1_268, SoundKind::PigAmbient, "entity.pig.ambient"),
            (1_317, SoundKind::PlayerLevelUp, "entity.player.levelup"),
            (1_169, SoundKind::NotePling, "block.note_block.pling"),
        ] {
            let vanilla = format!("minecraft:{name}");
            assert_eq!(sound_event(id), Some(kind));
            assert_eq!(kind.identifier(), Some(vanilla.as_str()));
            assert_eq!(sound_event_by_identifier(&vanilla), Some(kind));
            assert_eq!(sound_event_by_identifier(name), Some(kind));
            assert_eq!(sound_event_by_identifier(&format!(":{name}")), Some(kind));
            assert_eq!(sound_event_by_identifier(&format!("other:{name}")), None);
        }
    }

    #[test]
    fn valid_unmapped_and_one_based_holder_values_are_not_aliased() {
        assert_eq!(sound_event(0), Some(SoundKind::Other));
        assert_eq!(sound_event(1_967), Some(SoundKind::Other));
        for id in [i32::MIN, -1, 1_968, i32::MAX] {
            assert_eq!(sound_event(id), None);
        }
        assert_eq!(sound_event(STONE_BREAK + 1), Some(SoundKind::Other));
        assert_eq!(SoundKind::Other.identifier(), None);
        assert_eq!(sound_event_by_identifier("minecraft:entity.small_sulfur_cube.eat"), None);
    }
}
