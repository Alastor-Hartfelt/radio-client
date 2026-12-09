//! Bounded clientbound Java 26.2 (protocol 776) Play metadata decoding.
//!
//! Packet IDs and field order: mc26-data v0.262.2, commit
//! e8fe67509133c2999aaf40fa810f3b6a4a8c2a58, `packets.json` and `packet_schema.json`.
//! Cross-checked the corresponding packet classes and Difficulty codec in
//! Mojang 26.2's client jar (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754).
//! This module only decodes metadata. It does not apply game rules or payloads.

use crate::config_extras::{self, ClientboundConfigExtra, ConfigExtraError};
use crate::protocol::decode_varint;

pub const DIFFICULTY_ID: i32 = 0x0a;
pub const CUSTOM_PAYLOAD_ID: i32 = 0x18;
pub const GAME_EVENT_ID: i32 = 0x26;
pub const INITIALIZE_BORDER_ID: i32 = 0x2b;
pub const PLAYER_ABILITIES_ID: i32 = 0x40;

pub const LEVEL_CHUNKS_LOAD_START: u8 = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difficulty {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerAbilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub can_fly: bool,
    pub instant_build: bool,
    pub flying_speed: f32,
    pub walking_speed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderInit {
    pub center_x: f64,
    pub center_z: f64,
    pub old_size: f64,
    pub new_size: f64,
    pub lerp_time_millis: u64,
    pub absolute_max_size: u32,
    pub warning_blocks: u32,
    pub warning_time: u32,
}

#[derive(Debug, PartialEq)]
pub enum PlayMetadata<'a> {
    Difficulty {
        difficulty: Difficulty,
        locked: bool,
    },
    CustomPayload {
        channel: &'a str,
        data: &'a [u8],
    },
    Abilities(PlayerAbilities),
    InitializeBorder(BorderInit),
    GameEvent {
        event: u8,
        param: f32,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum PlayMetadataError {
    UnsupportedPacket(i32),
    InvalidVarInt,
    InvalidVarLong,
    Truncated,
    TrailingBytes,
    InvalidDifficulty(i32),
    InvalidBoolean(u8),
    InvalidAbilityFlags(u8),
    UnknownGameEvent(u8),
    NonFiniteNumber,
    InvalidBorder,
    CustomPayload(ConfigExtraError),
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], PlayMetadataError> {
        let value = self.0.get(..N).ok_or(PlayMetadataError::Truncated)?;
        self.0 = &self.0[N..];
        let mut out = [0; N];
        out.copy_from_slice(value);
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8, PlayMetadataError> {
        Ok(self.bytes::<1>()?[0])
    }

    fn boolean(&mut self) -> Result<bool, PlayMetadataError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            byte => Err(PlayMetadataError::InvalidBoolean(byte)),
        }
    }

    fn varint(&mut self) -> Result<i32, PlayMetadataError> {
        let (value, used) = decode_varint(self.0).map_err(|_| PlayMetadataError::InvalidVarInt)?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn varlong(&mut self) -> Result<i64, PlayMetadataError> {
        let mut value = 0u64;
        for i in 0..10 {
            let byte = self.byte()?;
            if i == 9 && byte > 1 {
                return Err(PlayMetadataError::InvalidVarLong);
            }
            value |= u64::from(byte & 0x7f) << (i * 7);
            if byte & 0x80 == 0 {
                return Ok(value as i64);
            }
        }
        Err(PlayMetadataError::InvalidVarLong)
    }

    fn f32(&mut self) -> Result<f32, PlayMetadataError> {
        let value = f32::from_be_bytes(self.bytes()?);
        value
            .is_finite()
            .then_some(value)
            .ok_or(PlayMetadataError::NonFiniteNumber)
    }

    fn f64(&mut self) -> Result<f64, PlayMetadataError> {
        let value = f64::from_be_bytes(self.bytes()?);
        value
            .is_finite()
            .then_some(value)
            .ok_or(PlayMetadataError::NonFiniteNumber)
    }
}

/// Decode one already framed packet. Unknown IDs and trailing fixed fields
/// are errors; bytes in a Custom Payload are deliberately left opaque.
pub fn decode_clientbound(id: i32, payload: &[u8]) -> Result<PlayMetadata<'_>, PlayMetadataError> {
    let mut reader = Reader(payload);
    let packet = match id {
        DIFFICULTY_ID => {
            let difficulty = match reader.varint()? {
                0 => Difficulty::Peaceful,
                1 => Difficulty::Easy,
                2 => Difficulty::Normal,
                3 => Difficulty::Hard,
                value => return Err(PlayMetadataError::InvalidDifficulty(value)),
            };
            PlayMetadata::Difficulty {
                difficulty,
                locked: reader.boolean()?,
            }
        }
        CUSTOM_PAYLOAD_ID => {
            return match config_extras::decode_clientbound(
                config_extras::CUSTOM_PAYLOAD_ID,
                payload,
            )
            .map_err(PlayMetadataError::CustomPayload)?
            {
                ClientboundConfigExtra::CustomPayload { channel, data } => {
                    Ok(PlayMetadata::CustomPayload { channel, data })
                }
                _ => Err(PlayMetadataError::UnsupportedPacket(id)),
            };
        }
        GAME_EVENT_ID => {
            let event = reader.byte()?;
            if event > LEVEL_CHUNKS_LOAD_START {
                return Err(PlayMetadataError::UnknownGameEvent(event));
            }
            PlayMetadata::GameEvent {
                event,
                param: reader.f32()?,
            }
        }
        PLAYER_ABILITIES_ID => {
            let flags = reader.byte()?;
            if flags & !0x0f != 0 {
                return Err(PlayMetadataError::InvalidAbilityFlags(flags));
            }
            PlayMetadata::Abilities(PlayerAbilities {
                invulnerable: flags & 0x01 != 0,
                flying: flags & 0x02 != 0,
                can_fly: flags & 0x04 != 0,
                instant_build: flags & 0x08 != 0,
                flying_speed: reader.f32()?,
                walking_speed: reader.f32()?,
            })
        }
        INITIALIZE_BORDER_ID => {
            let center_x = reader.f64()?;
            let center_z = reader.f64()?;
            let old_size = reader.f64()?;
            let new_size = reader.f64()?;
            let lerp_time_millis =
                u64::try_from(reader.varlong()?).map_err(|_| PlayMetadataError::InvalidBorder)?;
            let absolute_max_size =
                u32::try_from(reader.varint()?).map_err(|_| PlayMetadataError::InvalidBorder)?;
            let warning_blocks =
                u32::try_from(reader.varint()?).map_err(|_| PlayMetadataError::InvalidBorder)?;
            let warning_time =
                u32::try_from(reader.varint()?).map_err(|_| PlayMetadataError::InvalidBorder)?;
            if old_size < 0.0 || new_size < 0.0 || absolute_max_size == 0 {
                return Err(PlayMetadataError::InvalidBorder);
            }
            PlayMetadata::InitializeBorder(BorderInit {
                center_x,
                center_z,
                old_size,
                new_size,
                lerp_time_millis,
                absolute_max_size,
                warning_blocks,
                warning_time,
            })
        }
        _ => return Err(PlayMetadataError::UnsupportedPacket(id)),
    };
    if !reader.0.is_empty() {
        return Err(PlayMetadataError::TrailingBytes);
    }
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difficulty_and_plugin_brand_are_typed_and_bounded() {
        assert_eq!(
            decode_clientbound(0x0a, &[2, 1]),
            Ok(PlayMetadata::Difficulty {
                difficulty: Difficulty::Normal,
                locked: true
            })
        );
        assert_eq!(
            decode_clientbound(0x0a, &[4, 0]),
            Err(PlayMetadataError::InvalidDifficulty(4))
        );
        assert_eq!(
            decode_clientbound(0x0a, &[2, 2]),
            Err(PlayMetadataError::InvalidBoolean(2))
        );
        assert_eq!(
            decode_clientbound(0x0a, &[2, 0, 0]),
            Err(PlayMetadataError::TrailingBytes)
        );
        assert_eq!(
            decode_clientbound(0x18, b"\x0fminecraft:brand\x07vanilla"),
            Ok(PlayMetadata::CustomPayload {
                channel: "minecraft:brand",
                data: b"\x07vanilla"
            })
        );
        assert_eq!(
            decode_clientbound(0x18, b"\x03a:B"),
            Err(PlayMetadataError::CustomPayload(
                ConfigExtraError::InvalidIdentifier
            ))
        );
    }

    #[test]
    fn event_and_abilities_preserve_fixed_width_and_reject_nonfinite_values() {
        assert_eq!(
            decode_clientbound(0x26, &[13, 0, 0, 0, 0]),
            Ok(PlayMetadata::GameEvent {
                event: LEVEL_CHUNKS_LOAD_START,
                param: 0.0
            })
        );
        assert_eq!(
            decode_clientbound(0x26, &[14, 0, 0, 0, 0]),
            Err(PlayMetadataError::UnknownGameEvent(14))
        );
        assert_eq!(
            decode_clientbound(0x26, &[13, 0x7f, 0x80, 0, 0]),
            Err(PlayMetadataError::NonFiniteNumber)
        );
        assert_eq!(
            decode_clientbound(0x26, &[13, 0]),
            Err(PlayMetadataError::Truncated)
        );
        assert_eq!(
            decode_clientbound(0x40, &[0b1101, 0x3f, 0, 0, 0, 0x3e, 0x80, 0, 0]),
            Ok(PlayMetadata::Abilities(PlayerAbilities {
                invulnerable: true,
                flying: false,
                can_fly: true,
                instant_build: true,
                flying_speed: 0.5,
                walking_speed: 0.25,
            }))
        );
        assert_eq!(
            decode_clientbound(0x40, &[0x10, 0, 0, 0, 0, 0, 0, 0, 0]),
            Err(PlayMetadataError::InvalidAbilityFlags(0x10))
        );
    }

    #[test]
    fn border_decodes_big_endian_doubles_and_varlong_above_int_range() {
        let mut body = Vec::new();
        for val in [-10.5f64, 12.0, 100.0, 150.5] {
            body.extend_from_slice(&val.to_be_bytes());
        }
        // 2^35 lerp milliseconds, absolute max 300, five blocks, 15 seconds.
        body.extend_from_slice(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x01, 0xac, 0x02, 5, 15]);
        assert_eq!(
            decode_clientbound(0x2b, &body),
            Ok(PlayMetadata::InitializeBorder(BorderInit {
                center_x: -10.5,
                center_z: 12.0,
                old_size: 100.0,
                new_size: 150.5,
                lerp_time_millis: 1 << 35,
                absolute_max_size: 300,
                warning_blocks: 5,
                warning_time: 15,
            }))
        );
        body.pop();
        assert_eq!(
            decode_clientbound(0x2b, &body),
            Err(PlayMetadataError::InvalidVarInt)
        );
        body.truncate(32);
        body.extend_from_slice(&[0xff; 9]);
        body.push(2);
        assert_eq!(
            decode_clientbound(0x2b, &body),
            Err(PlayMetadataError::InvalidVarLong)
        );
        *body.last_mut().unwrap() = 1;
        assert_eq!(
            decode_clientbound(0x2b, &body),
            Err(PlayMetadataError::InvalidBorder)
        );
    }
}
