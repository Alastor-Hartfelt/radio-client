//! Java 26.2 / protocol 776 world and entity sound event payloads.
//! IDs and fields: mc26-data v0.262.2, cross-checked against the official
//! Mojang 26.2 client (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754).
//! This module does not resolve registries, load assets, or play audio.
use crate::protocol::{decode_varint, DecodeError};

pub const CLIENTBOUND_SOUND_ENTITY: i32 = 0x74;
pub const CLIENTBOUND_SOUND: i32 = 0x75;
const MAX_IDENTIFIER_BYTES: usize = 32_767;

#[derive(Debug, PartialEq, Eq)]
pub enum SoundError {
    UnsupportedPacket(i32),
    Truncated,
    InvalidVarInt,
    InvalidHolder(i32),
    InvalidSource(i32),
    InvalidIdentifier,
    InvalidLength,
    InvalidBoolean,
    InvalidEntityId(i32),
    NonFinite,
    InvalidFixedRange,
    TrailingBytes,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoundHolder<'a> {
    /// Zero-based numeric registry index. Reference wire IDs themselves are index + 1.
    Registry(u32),
    Direct { identifier: &'a str, fixed_range: Option<f32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSource {
    Master,
    Music,
    Records,
    Weather,
    Blocks,
    Hostile,
    Neutral,
    Players,
    Ambient,
    Voice,
    Ui,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEmitter {
    /// Signed positions in eighths of a block, without losing wire precision.
    Position { eighths: [i32; 3] },
    Entity { id: i32 },
}

impl SoundEmitter {
    pub fn world_position(self) -> Option<[f64; 3]> {
        match self {
            Self::Position { eighths } => Some(eighths.map(|coordinate| f64::from(coordinate) / 8.0)),
            Self::Entity { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundEvent<'a> {
    pub sound: SoundHolder<'a>,
    pub source: SoundSource,
    pub emitter: SoundEmitter,
    pub volume: f32,
    pub pitch: f32,
    pub seed: i64,
}

/// Decode one payload after framing and the packet ID have been removed.
pub fn decode_clientbound_packet(id: i32, payload: &[u8]) -> Result<SoundEvent<'_>, SoundError> {
    if id != CLIENTBOUND_SOUND && id != CLIENTBOUND_SOUND_ENTITY {
        return Err(SoundError::UnsupportedPacket(id));
    }
    let mut r = Reader(payload);
    let sound = r.holder()?;
    let source = r.source()?;
    let emitter = if id == CLIENTBOUND_SOUND {
        SoundEmitter::Position {
            eighths: [
                i32::from_be_bytes(r.array()?),
                i32::from_be_bytes(r.array()?),
                i32::from_be_bytes(r.array()?),
            ],
        }
    } else {
        let id = r.varint()?;
        if id < 0 {
            return Err(SoundError::InvalidEntityId(id));
        }
        SoundEmitter::Entity { id }
    };
    let event = SoundEvent {
        sound,
        source,
        emitter,
        volume: r.float()?,
        pitch: r.float()?,
        seed: i64::from_be_bytes(r.array()?),
    };
    if !r.0.is_empty() {
        return Err(SoundError::TrailingBytes);
    }
    Ok(event)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], SoundError> {
        if length > self.0.len() {
            return Err(SoundError::Truncated);
        }
        let (bytes, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], SoundError> {
        self.take(N)?.try_into().map_err(|_| SoundError::Truncated)
    }

    fn varint(&mut self) -> Result<i32, SoundError> {
        let (value, read) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => SoundError::Truncated,
            DecodeError::Overflow => SoundError::InvalidVarInt,
        })?;
        self.take(read)?;
        Ok(value)
    }

    fn boolean(&mut self) -> Result<bool, SoundError> {
        match self.array::<1>()?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(SoundError::InvalidBoolean),
        }
    }

    fn float(&mut self) -> Result<f32, SoundError> {
        let value = f32::from_be_bytes(self.array()?);
        if value.is_finite() {
            Ok(value)
        } else {
            Err(SoundError::NonFinite)
        }
    }

    fn identifier(&mut self) -> Result<&'a str, SoundError> {
        fn namespace(b: u8) -> bool {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        }
        let length = usize::try_from(self.varint()?)
            .ok()
            .filter(|length| *length != 0 && *length <= MAX_IDENTIFIER_BYTES)
            .ok_or(SoundError::InvalidLength)?;
        let value = std::str::from_utf8(self.take(length)?)
            .map_err(|_| SoundError::InvalidIdentifier)?;
        // No namespace is allowed and denotes the game's default namespace.
        let path = match value.split_once(':') {
            Some((prefix, path)) if prefix.bytes().all(namespace) => path,
            Some(_) => return Err(SoundError::InvalidIdentifier),
            None => value,
        };
        if path.is_empty() || !path.bytes().all(|b| namespace(b) || b == b'/') {
            return Err(SoundError::InvalidIdentifier);
        }
        Ok(value)
    }

    fn holder(&mut self) -> Result<SoundHolder<'a>, SoundError> {
        match self.varint()? {
            0 => {
                let identifier = self.identifier()?;
                let fixed_range = if self.boolean()? {
                    let value = self.float()?;
                    if value < 0.0 {
                        return Err(SoundError::InvalidFixedRange);
                    }
                    Some(value)
                } else {
                    None
                };
                Ok(SoundHolder::Direct { identifier, fixed_range })
            }
            wire_id if wire_id > 0 => Ok(SoundHolder::Registry((wire_id - 1) as u32)),
            wire_id => Err(SoundError::InvalidHolder(wire_id)),
        }
    }

    fn source(&mut self) -> Result<SoundSource, SoundError> {
        Ok(match self.varint()? {
            0 => SoundSource::Master,
            1 => SoundSource::Music,
            2 => SoundSource::Records,
            3 => SoundSource::Weather,
            4 => SoundSource::Blocks,
            5 => SoundSource::Hostile,
            6 => SoundSource::Neutral,
            7 => SoundSource::Players,
            8 => SoundSource::Ambient,
            9 => SoundSource::Voice,
            10 => SoundSource::Ui,
            other => return Err(SoundError::InvalidSource(other)),
        })
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: &[u8] = b"\x82\x01\x04\xff\xff\xff\xee\x00\x00\x02\x01\x00\x00\x00\x09\x3f\x80\x00\x00\x3f\x00\x00\x00\xff\xff\xff\xff\xff\xff\xff\xf7";
    const ENTITY: &[u8] = b"\x00\x0aexample:ui\x01\x41\x80\x00\x00\x0a\xac\x02\x3e\x80\x00\x00\x3f\xc0\x00\x00\x00\x00\x00\x00\x00\x00\x00\x07";

    #[test]
    fn level_sound_lowers_registry_reference_and_preserves_signed_coordinates() {
        let event = decode_clientbound_packet(0x75, LEVEL).unwrap();
        assert_eq!(event, SoundEvent {
            sound: SoundHolder::Registry(129),
            source: SoundSource::Blocks,
            emitter: SoundEmitter::Position { eighths: [-18, 513, 9] },
            volume: 1.0,
            pitch: 0.5,
            seed: -9,
        });
        assert_eq!(event.emitter.world_position(), Some([-2.25, 64.125, 1.125]));
        let mut first_id = LEVEL[1..].to_vec();
        first_id[0] = 1;
        assert_eq!(decode_clientbound_packet(0x75, &first_id).unwrap().sound, SoundHolder::Registry(0));
    }

    #[test]
    fn entity_sound_borrows_a_direct_identifier_and_checks_optional_range() {
        let event = decode_clientbound_packet(0x74, ENTITY).unwrap();
        assert_eq!(event, SoundEvent {
            sound: SoundHolder::Direct { identifier: "example:ui", fixed_range: Some(16.0) },
            source: SoundSource::Ui,
            emitter: SoundEmitter::Entity { id: 300 },
            volume: 0.25,
            pitch: 1.5,
            seed: 7,
        });
        let SoundHolder::Direct { identifier, .. } = event.sound else { panic!("expected direct holder") };
        assert_eq!(identifier.as_ptr(), ENTITY[2..].as_ptr());
        assert_eq!(event.emitter.world_position(), None);
        let mut variable_range = ENTITY[..12].to_vec();
        variable_range.push(0);
        variable_range.extend(&ENTITY[17..]);
        assert_eq!(decode_clientbound_packet(0x74, &variable_range).unwrap().sound,
            SoundHolder::Direct { identifier: "example:ui", fixed_range: None });
    }

    #[test]
    fn malformed_holders_categories_ranges_and_mix_values_fail() {
        assert_eq!(decode_clientbound_packet(0x75, b"\xff\xff\xff\xff\x0f"), Err(SoundError::InvalidHolder(-1)));
        assert_eq!(decode_clientbound_packet(0x75, b"\xff\xff\xff\xff\x1f"), Err(SoundError::InvalidVarInt));
        assert_eq!(decode_clientbound_packet(0x75, b"\x00\x80\x80\x02"), Err(SoundError::InvalidLength));
        assert_eq!(decode_clientbound_packet(0x75, b"\x00\x03a:b\x02"), Err(SoundError::InvalidBoolean));
        assert_eq!(decode_clientbound_packet(0x75, b"\x00\x03A:b\x00"), Err(SoundError::InvalidIdentifier));
        assert_eq!(decode_clientbound_packet(0x75, b"\x00\x03a:b\x01\xbf\x80\x00\x00"), Err(SoundError::InvalidFixedRange));
        assert_eq!(decode_clientbound_packet(0x75, b"\x01\x0b"), Err(SoundError::InvalidSource(11)));
        assert_eq!(decode_clientbound_packet(0x74, b"\x01\x00\xff\xff\xff\xff\x0f"), Err(SoundError::InvalidEntityId(-1)));
        let mut inf = LEVEL.to_vec();
        inf[15..19].copy_from_slice(&f32::INFINITY.to_be_bytes());
        assert_eq!(decode_clientbound_packet(0x75, &inf), Err(SoundError::NonFinite));
    }

    #[test]
    fn rejects_wrong_packet_id_and_extra_or_incomplete_payloads() {
        assert_eq!(decode_clientbound_packet(0x76, LEVEL), Err(SoundError::UnsupportedPacket(0x76)));
        assert_eq!(decode_clientbound_packet(0x74, &ENTITY[..ENTITY.len()-1]), Err(SoundError::Truncated));
        let mut extended = ENTITY.to_vec();
        extended.push(0);
        assert_eq!(decode_clientbound_packet(0x74, &extended), Err(SoundError::TrailingBytes));
    }
}
