//! Receipt-only validation for two Java 26.2 (776) Play notices.
//! IDs and layout: pinned mc26-data v0.262.2 packets.json and packet_schema.json.
//! Animation action constants independently checked in ClientboundAnimatePacket
//! from Mojang's 26.2 client artifact (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754).
//! No animation, damage, pickup confirmation, inventory, or entity updates.

use crate::protocol::{decode_varint, DecodeError};

pub const ANIMATE_ID: i32 = 0x02;
pub const TAKE_ITEM_ENTITY_ID: i32 = 0x7c;

#[derive(Debug, PartialEq, Eq)]
pub enum GameplayNoticeError {
    UnsupportedPacket,
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidEntity,
    UnknownAnimation,
    InvalidAmount,
}

/// Checks the payload after packet ID; the caller must enforce the Play phase.
/// In particular, this does not remove an item entity even for a valid notice.
pub fn discard_gameplay_notice(id: i32, mut body: &[u8]) -> Result<(), GameplayNoticeError> {
    use GameplayNoticeError::*;
    match id {
        ANIMATE_ID => {
            entity_id(&mut body)?;
            let (&action, rest) = body.split_first().ok_or(Truncated)?;
            // Main hand, wake, off hand, critical, magic critical. Action 1
            // is not defined here in 26.2; hurt has a separate packet.
            if !matches!(action, 0 | 2..=5) {
                return Err(UnknownAnimation);
            }
            body = rest;
        }
        TAKE_ITEM_ENTITY_ID => {
            entity_id(&mut body)?;
            entity_id(&mut body)?; // Collector may be any living entity.
                                   // The wire uses one signed 32-bit VarInt, and we don't allocate or
                                   // consume anything based on its value. Reject negatives, but don't
                                   // infer a stack-count limit or inventory mutation from this field.
            if varint(&mut body)? < 0 {
                return Err(InvalidAmount);
            }
        }
        _ => return Err(UnsupportedPacket),
    }
    if body.is_empty() {
        Ok(())
    } else {
        Err(TrailingBytes)
    }
}

fn entity_id(body: &mut &[u8]) -> Result<(), GameplayNoticeError> {
    if varint(body)? < 0 {
        return Err(GameplayNoticeError::InvalidEntity);
    }
    Ok(())
}

fn varint(body: &mut &[u8]) -> Result<i32, GameplayNoticeError> {
    let (value, used) = decode_varint(body).map_err(|err| match err {
        DecodeError::Incomplete => GameplayNoticeError::Truncated,
        DecodeError::Overflow => GameplayNoticeError::InvalidVarInt,
    })?;
    *body = &body[used..];
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_positive_vectors_require_all_fields() {
        for (id, body) in [
            (0x02, [42, 0].as_slice()),
            (0x7c, &[42, 23, 3]),
            (0x7c, &[0xac, 2, 0x81, 1, 0x80, 1]), // IDs 300, 129; amount 128
        ] {
            assert_eq!(discard_gameplay_notice(id, body), Ok(()));
            for end in 0..body.len() {
                assert_eq!(
                    discard_gameplay_notice(id, &body[..end]),
                    Err(GameplayNoticeError::Truncated)
                );
            }
            let mut trailing = body.to_vec();
            trailing.push(0);
            assert_eq!(
                discard_gameplay_notice(id, &trailing),
                Err(GameplayNoticeError::TrailingBytes)
            );
        }
    }

    #[test]
    fn only_verified_animation_values_are_receipted() {
        for action in [0, 2, 3, 4, 5] {
            assert_eq!(discard_gameplay_notice(0x02, &[42, action]), Ok(()));
        }
        for action in [1, 6, 255] {
            assert_eq!(
                discard_gameplay_notice(0x02, &[42, action]),
                Err(GameplayNoticeError::UnknownAnimation)
            );
        }
        assert_eq!(
            discard_gameplay_notice(0x2a, &[42, 0]),
            Err(GameplayNoticeError::UnsupportedPacket)
        );
    }

    #[test]
    fn integer_ranges_and_overflow_are_checked_without_world_lookup() {
        use GameplayNoticeError::*;
        assert_eq!(
            discard_gameplay_notice(0x02, &[255, 255, 255, 255, 15, 0]),
            Err(InvalidEntity)
        );
        assert_eq!(
            discard_gameplay_notice(0x7c, &[42, 255, 255, 255, 255, 15, 3]),
            Err(InvalidEntity)
        );
        assert_eq!(
            discard_gameplay_notice(0x7c, &[42, 23, 255, 255, 255, 255, 15]),
            Err(InvalidAmount)
        );
        assert_eq!(
            discard_gameplay_notice(0x7c, &[42, 23, 255, 255, 255, 255, 16]),
            Err(InvalidVarInt)
        );
        assert_eq!(
            discard_gameplay_notice(0x7c, &[42, 23, 255, 255, 255, 255, 7]),
            Ok(())
        );
        assert_eq!(discard_gameplay_notice(0x7c, &[42, 23, 0]), Ok(()));
    }
}
