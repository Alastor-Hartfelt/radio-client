//! Bounded Minecraft 26.2 (protocol 776) Play status packet decoding.
//!
//! Packet IDs and field order checked against the server-jar extraction in
//! `mj41/mc26-data@e8fe67509133c2999aaf40fa810f3b6a4a8c2a58`.
//! Game-event type and game mode constants independently checked in the
//! official 26.2 jar (SHA-1 823e2250d24b3ddac457a60c92a6a941943fcd6a).
//! The caller owns packet framing and applies the resulting state.

use crate::protocol::{decode_varint, DecodeError};

pub const CLIENTBOUND_GAME_EVENT: i32 = 0x26;
pub const CLIENTBOUND_EXPERIENCE: i32 = 0x67;
pub const CLIENTBOUND_HEALTH: i32 = 0x68;
pub const GAME_EVENT_CHANGE_MODE: u8 = 3;

// Local vanilla-oriented bounds; the wire itself only encodes numbers.
pub const MAX_HEALTH: f32 = 1024.0;
pub const MAX_FOOD: u8 = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HealthStatus {
    pub health: f32,
    pub food: u8,
    pub saturation: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExperienceStatus {
    pub progress: f32,
    pub level: u32,
    pub total: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerStatusUpdate {
    Health(HealthStatus),
    Experience(ExperienceStatus),
    GameMode(GameMode),
    /// Preserved wire values only; no non-mode event effects are applied.
    OtherGameEvent {
        event: u8,
        parameter: f32,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerStatusError {
    UnsupportedPacket(i32),
    Incomplete,
    InvalidVarInt,
    TrailingBytes,
    InvalidHealth,
    InvalidFood,
    InvalidSaturation,
    InvalidExperienceProgress,
    InvalidExperienceLevel,
    InvalidTotalExperience,
    InvalidGameEventParameter,
    InvalidGameMode,
}

/// Decode a complete field slice following the Play packet ID.
pub fn decode_clientbound(id: i32, fields: &[u8]) -> Result<PlayerStatusUpdate, PlayerStatusError> {
    let mut input = Input(fields);
    let update = match id {
        CLIENTBOUND_HEALTH => {
            let health = input.float()?;
            let food = input.varint()?;
            let saturation = input.float()?;
            if !(0.0..=MAX_HEALTH).contains(&health) {
                return Err(PlayerStatusError::InvalidHealth);
            }
            if !(0..=i32::from(MAX_FOOD)).contains(&food) {
                return Err(PlayerStatusError::InvalidFood);
            }
            if !(0.0..=f32::from(MAX_FOOD)).contains(&saturation) {
                return Err(PlayerStatusError::InvalidSaturation);
            }

            PlayerStatusUpdate::Health(HealthStatus {
                health,
                food: food as u8,
                saturation,
            })
        }
        CLIENTBOUND_EXPERIENCE => {
            let progress = input.float()?;
            let level = input.varint()?;
            let total = input.varint()?;
            if !(0.0..=1.0).contains(&progress) {
                return Err(PlayerStatusError::InvalidExperienceProgress);
            }
            let level =
                u32::try_from(level).map_err(|_| PlayerStatusError::InvalidExperienceLevel)?;
            let total =
                u32::try_from(total).map_err(|_| PlayerStatusError::InvalidTotalExperience)?;
            PlayerStatusUpdate::Experience(ExperienceStatus {
                progress,
                level,
                total,
            })
        }
        CLIENTBOUND_GAME_EVENT => {
            let [event] = input.take()?;
            let parameter = input.float()?;
            if !parameter.is_finite() {
                return Err(PlayerStatusError::InvalidGameEventParameter);
            }
            if event != GAME_EVENT_CHANGE_MODE {
                PlayerStatusUpdate::OtherGameEvent { event, parameter }
            } else {
                let mode = match parameter {
                    0.0 => GameMode::Survival,
                    1.0 => GameMode::Creative,
                    2.0 => GameMode::Adventure,
                    3.0 => GameMode::Spectator,
                    _ => return Err(PlayerStatusError::InvalidGameMode),
                };
                PlayerStatusUpdate::GameMode(mode)
            }
        }
        _ => return Err(PlayerStatusError::UnsupportedPacket(id)),
    };
    if !input.0.is_empty() {
        return Err(PlayerStatusError::TrailingBytes);
    }
    Ok(update)
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], PlayerStatusError> {
        let (bytes, rest) = self
            .0
            .split_at_checked(N)
            .ok_or(PlayerStatusError::Incomplete)?;
        self.0 = rest;
        bytes.try_into().map_err(|_| PlayerStatusError::Incomplete)
    }

    fn float(&mut self) -> Result<f32, PlayerStatusError> {
        Ok(f32::from_be_bytes(self.take()?))
    }

    fn varint(&mut self) -> Result<i32, PlayerStatusError> {
        let (value, len) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => PlayerStatusError::Incomplete,
            DecodeError::Overflow => PlayerStatusError::InvalidVarInt,
        })?;
        self.0 = &self.0[len..];
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEALTH: &[u8] = &[0x41, 0x94, 0, 0, 17, 0x40, 0xd0, 0, 0];
    const XP: &[u8] = &[0x3f, 0x40, 0, 0, 0x82, 1, 0xac, 2];

    #[test]
    fn independent_health_and_experience_wire_vectors() {
        assert_eq!(
            decode_clientbound(0x68, HEALTH),
            Ok(PlayerStatusUpdate::Health(HealthStatus {
                health: 18.5,
                food: 17,
                saturation: 6.5,
            }))
        );
        assert_eq!(
            decode_clientbound(0x67, XP),
            Ok(PlayerStatusUpdate::Experience(ExperienceStatus {
                progress: 0.75,
                level: 130,
                total: 300,
            }))
        );
        assert_eq!(
            decode_clientbound(0x68, &[0; 9]),
            Ok(PlayerStatusUpdate::Health(HealthStatus {
                health: 0.0,
                food: 0,
                saturation: 0.0,
            }))
        );
    }

    #[test]
    fn exact_game_mode_events_and_opaque_non_mode_events() {
        for (bytes, expected) in [
            ([3, 0, 0, 0, 0], GameMode::Survival),
            ([3, 0x3f, 0x80, 0, 0], GameMode::Creative),
            ([3, 0x40, 0, 0, 0], GameMode::Adventure),
            ([3, 0x40, 0x40, 0, 0], GameMode::Spectator),
        ] {
            assert_eq!(
                decode_clientbound(0x26, &bytes),
                Ok(PlayerStatusUpdate::GameMode(expected))
            );
        }
        assert_eq!(
            decode_clientbound(0x26, &[7, 0x3f, 0x40, 0, 0]),
            Ok(PlayerStatusUpdate::OtherGameEvent {
                event: 7,
                parameter: 0.75
            })
        );
    }

    #[test]
    fn rejects_negatives_nonfinite_and_out_of_bounds_fields() {
        for (id, base, start, value, error) in [
            (0x68, HEALTH, 0, f32::NAN, PlayerStatusError::InvalidHealth),
            (0x68, HEALTH, 0, 1024.01, PlayerStatusError::InvalidHealth),
            (
                0x68,
                HEALTH,
                5,
                f32::INFINITY,
                PlayerStatusError::InvalidSaturation,
            ),
            (0x68, HEALTH, 5, -1.0, PlayerStatusError::InvalidSaturation),
            (
                0x67,
                XP,
                0,
                f32::NEG_INFINITY,
                PlayerStatusError::InvalidExperienceProgress,
            ),
            (
                0x67,
                XP,
                0,
                1.25,
                PlayerStatusError::InvalidExperienceProgress,
            ),
        ] {
            let mut packet = base.to_vec();
            packet[start..start + 4].copy_from_slice(&value.to_be_bytes());
            assert_eq!(decode_clientbound(id, &packet), Err(error));
        }
        let mut excessive_food = HEALTH.to_vec();
        excessive_food[4] = 21;
        assert_eq!(
            decode_clientbound(0x68, &excessive_food),
            Err(PlayerStatusError::InvalidFood)
        );
        assert_eq!(
            decode_clientbound(0x67, &[0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0x0f, 1]),
            Err(PlayerStatusError::InvalidExperienceLevel)
        );
        assert_eq!(
            decode_clientbound(0x67, &[0, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(PlayerStatusError::InvalidTotalExperience)
        );
        assert_eq!(
            decode_clientbound(0x26, &[3, 0x3f, 0, 0, 0]),
            Err(PlayerStatusError::InvalidGameMode)
        );
        assert_eq!(
            decode_clientbound(0x26, &[3, 0x40, 0x80, 0, 0]),
            Err(PlayerStatusError::InvalidGameMode)
        );
        assert_eq!(
            decode_clientbound(0x26, &[7, 0x7f, 0xc0, 0, 0]),
            Err(PlayerStatusError::InvalidGameEventParameter)
        );
    }

    #[test]
    fn rejects_all_prefixes_trailing_bytes_bad_varints_and_unrelated_ids() {
        let event = [3, 0x3f, 0x80, 0, 0];
        for (id, packet) in [(0x68, HEALTH), (0x67, XP), (0x26, event.as_slice())] {
            for length in 0..packet.len() {
                assert_eq!(
                    decode_clientbound(id, &packet[..length]),
                    Err(PlayerStatusError::Incomplete)
                );
            }
            let mut trailing = packet.to_vec();
            trailing.push(0);
            assert_eq!(
                decode_clientbound(id, &trailing),
                Err(PlayerStatusError::TrailingBytes)
            );
        }
        assert_eq!(
            decode_clientbound(0x68, &[0, 0, 0, 0, 0x80, 0x80, 0x80, 0x80, 0x80]),
            Err(PlayerStatusError::InvalidVarInt)
        );
        assert_eq!(
            decode_clientbound(0x25, &event),
            Err(PlayerStatusError::UnsupportedPacket(0x25))
        );
    }
}
