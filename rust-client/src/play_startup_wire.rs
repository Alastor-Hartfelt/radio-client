//! Receipt-only Java 26.2 (776) startup metadata. IDs and payloads are
//! pinned to mc26-data v0.262.2 `packets.json` and `packet_schema.json`.
//! Permission reason codes cross-checked against the `EntityEvent` constants
//! in Mojang's 26.2 client (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754).

use crate::protocol::{decode_varint, DecodeError};

pub const DEFAULT_SPAWN_POSITION_ID: i32 = 0x61;
pub const PERMISSION_ENTITY_EVENT_ID: i32 = 0x22;
pub const RECIPE_BOOK_SETTINGS_ID: i32 = 0x4c;

const MAX_IDENTIFIER_UNITS: usize = 32_767;

#[derive(Debug, PartialEq, Eq)]
pub enum PlayStartupError {
    UnsupportedPacket(i32),
    UnsupportedEntityEvent,
    InvalidVarInt,
    InvalidIdentifierLength,
    InvalidIdentifier,
    Truncated,
    TrailingBytes,
    NonFiniteRotation,
    InvalidBoolean,
}

/// Validates exactly one selected Play payload after the packet ID. The phase
/// must be checked by the caller. Does not return/store a spawn, permissions,
/// or recipe preferences, or turn any entity event into runtime behavior.
pub fn discard_startup_metadata(id: i32, body: &[u8]) -> Result<(), PlayStartupError> {
    use PlayStartupError::*;
    match id {
        DEFAULT_SPAWN_POSITION_ID => {
            // GlobalPos = dimension Identifier and fixed packed BlockPos.
            let (size, prefix) = decode_varint(body).map_err(|err| match err {
                DecodeError::Incomplete => Truncated,
                DecodeError::Overflow => InvalidVarInt,
            })?;
            // Identifiers are ASCII, so the UTF-16-unit maximum is also the
            // byte maximum of a valid identifier.
            let size = usize::try_from(size)
                .ok()
                .filter(|size| (1..=MAX_IDENTIFIER_UNITS).contains(size))
                .ok_or(InvalidIdentifierLength)?;
            let tail = &body[prefix..];
            let (dimension, fields) = tail.split_at_checked(size).ok_or(Truncated)?;
            let (namespace, path) = dimension
                .iter()
                .position(|b| *b == b':')
                .map_or((&[][..], dimension), |i| {
                    (&dimension[..i], &dimension[i + 1..])
                });
            let common = |b: &u8| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'_' | b'-' | b'.')
            };
            if path.is_empty()
                || !namespace.iter().all(common)
                || !path.iter().all(|b| common(b) || *b == b'/')
            {
                return Err(InvalidIdentifier);
            }
            // Signed 26-bit X and Z and 12-bit Y occupy the entire packed
            // 64-bit value. Every bit pattern is structurally valid.
            let tail = exact::<16>(fields)?;
            let yaw = f32::from_be_bytes([tail[8], tail[9], tail[10], tail[11]]);
            let pitch = f32::from_be_bytes([tail[12], tail[13], tail[14], tail[15]]);
            if !yaw.is_finite() || !pitch.is_finite() {
                return Err(NonFiniteRotation);
            }
        }
        PERMISSION_ENTITY_EVENT_ID => {
            let [_, _, _, _, reason] = exact::<5>(body)?;
            // Only the five permission announcements are allowlisted here.
            // Other entity event bytes represent unrelated behavior.
            if !(24..=28).contains(&reason) {
                return Err(UnsupportedEntityEvent);
            }
        }
        RECIPE_BOOK_SETTINGS_ID => {
            // Crafting, furnace, blast furnace, smoker: each open, filtering.
            if exact::<8>(body)?.iter().any(|byte| *byte > 1) {
                return Err(InvalidBoolean);
            }
        }
        _ => return Err(UnsupportedPacket(id)),
    }
    Ok(())
}

fn exact<const N: usize>(body: &[u8]) -> Result<[u8; N], PlayStartupError> {
    body.try_into().map_err(|_| {
        if body.len() < N {
            PlayStartupError::Truncated
        } else {
            PlayStartupError::TrailingBytes
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // java GlobalPos dimension minecraft:overworld, x=-1, y=-64, z=-2;
    // rotation yaw 90, pitch -15. Not used to change camera or dimension.
    const SPAWN: &[u8] =
        b"\x13minecraft:overworld\xff\xff\xff\xff\xff\xff\xef\xc0\x42\xb4\x00\x00\xc1\x70\x00\x00";

    #[test]
    fn documented_startup_vectors_are_only_receipts() {
        assert_eq!(discard_startup_metadata(0x61, SPAWN), Ok(()));
        for reason in 24..=28 {
            assert_eq!(
                discard_startup_metadata(0x22, &[0, 0, 0, 42, reason]),
                Ok(())
            );
        }
        assert_eq!(
            discard_startup_metadata(0x4c, &[1, 0, 0, 1, 0, 0, 0, 0]),
            Ok(())
        );
    }

    #[test]
    fn spawn_rejects_every_truncation_nonfinite_angles_and_trailing() {
        for end in 0..SPAWN.len() {
            assert_eq!(
                discard_startup_metadata(0x61, &SPAWN[..end]),
                Err(PlayStartupError::Truncated)
            );
        }
        let mut extra = SPAWN.to_vec();
        extra.push(0);
        assert_eq!(
            discard_startup_metadata(0x61, &extra),
            Err(PlayStartupError::TrailingBytes)
        );
        for (i, special) in [
            (SPAWN.len() - 8, f32::NAN),
            (SPAWN.len() - 4, f32::INFINITY),
        ] {
            let mut bad = SPAWN.to_vec();
            bad[i..i + 4].copy_from_slice(&special.to_be_bytes());
            assert_eq!(
                discard_startup_metadata(0x61, &bad),
                Err(PlayStartupError::NonFiniteRotation)
            );
        }
    }

    #[test]
    fn bounds_and_dimension_syntax_are_enforced() {
        use PlayStartupError::*;
        assert_eq!(
            discard_startup_metadata(0x61, &[0]),
            Err(InvalidIdentifierLength)
        );
        assert_eq!(
            discard_startup_metadata(0x61, &[0x80, 0x80, 2]),
            Err(InvalidIdentifierLength)
        );
        assert_eq!(
            discard_startup_metadata(0x61, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(InvalidIdentifierLength)
        );
        assert_eq!(
            discard_startup_metadata(0x61, &[0xff, 0xff, 0xff, 0xff, 0x1f]),
            Err(InvalidVarInt)
        );
        for value in [
            b"name:".as_slice(),
            b"Name:key",
            b"name:bad:key",
            b"name:\xff",
        ] {
            let mut packet = vec![value.len() as u8];
            packet.extend_from_slice(value);
            packet.extend_from_slice(&[0; 16]);
            assert_eq!(
                discard_startup_metadata(0x61, &packet),
                Err(InvalidIdentifier)
            );
        }
        for value in [
            b"overworld".as_slice(),
            b":overworld",
            b"mod-id:folder/world_2",
        ] {
            let mut packet = vec![value.len() as u8];
            packet.extend_from_slice(value);
            packet.extend_from_slice(&[0; 16]);
            assert_eq!(discard_startup_metadata(0x61, &packet), Ok(()));
        }
    }

    #[test]
    fn unknown_event_and_adjacent_opcode_are_not_accepted_as_startup_metadata() {
        use PlayStartupError::*;
        assert_eq!(
            discard_startup_metadata(0x22, &[0, 0, 0, 42, 23]),
            Err(UnsupportedEntityEvent)
        );
        assert_eq!(
            discard_startup_metadata(0x22, &[0, 0, 0, 42, 29]),
            Err(UnsupportedEntityEvent)
        );
        assert_eq!(discard_startup_metadata(0x22, &[0, 42, 24]), Err(Truncated));
        assert_eq!(
            discard_startup_metadata(0x22, &[0, 0, 0, 42, 24, 0]),
            Err(TrailingBytes)
        );
        assert_eq!(
            discard_startup_metadata(0x4d, &[0; 8]),
            Err(UnsupportedPacket(0x4d))
        );
        assert_eq!(discard_startup_metadata(0x4c, &[0; 7]), Err(Truncated));
        assert_eq!(discard_startup_metadata(0x4c, &[0; 9]), Err(TrailingBytes));
        assert_eq!(
            discard_startup_metadata(0x4c, &[0, 1, 0, 0, 0, 0, 0, 2]),
            Err(InvalidBoolean)
        );
    }
}
