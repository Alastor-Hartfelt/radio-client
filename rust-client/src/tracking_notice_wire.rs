//! Receipt-only Java 26.2 (776) clientbound tracking notices.
//! IDs/layouts: mc26-data v0.262.2 packets.json and packet_schema.json.
//! Official 26.2 client artifact SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754:
//! ServerEntity.sendChanges emits Projectile Power for tracked hurting
//! projectiles; ServerPlayerGameMode calls ServerLevel.destroyBlockProgress,
//! which sends Block Destruction to nearby observing players.
//! No transform, particles, cracks, damage, block changes or outgoing action.

use crate::protocol::{decode_varint, DecodeError};

pub const BLOCK_DESTRUCTION_ID: i32 = 0x05;
pub const PROJECTILE_POWER_ID: i32 = 0x87;

#[derive(Debug, PartialEq, Eq)]
pub enum TrackingNoticeError {
    UnsupportedPacket,
    InvalidVarInt,
    NegativeEntity,
    Truncated,
    TrailingBytes,
    NonFinitePower,
}

/// Validates one complete payload after the ID. The caller enforces Play.
/// Receives these notices without reading or updating any tracked entity or block.
pub fn discard_tracking_notice(id: i32, body: &[u8]) -> Result<(), TrackingNoticeError> {
    use TrackingNoticeError::*;
    let expected = match id {
        BLOCK_DESTRUCTION_ID => 9,
        PROJECTILE_POWER_ID => 8,
        _ => return Err(UnsupportedPacket),
    };
    let (entity, used) = decode_varint(body).map_err(|error| match error {
        DecodeError::Incomplete => Truncated,
        DecodeError::Overflow => InvalidVarInt,
    })?;
    if entity < 0 {
        return Err(NegativeEntity);
    }
    let fields = &body[used..];
    if fields.len() != expected {
        return Err(if fields.len() < expected {
            Truncated
        } else {
            TrailingBytes
        });
    }

    // Block Destruction's packed BlockPos has no reserved bit patterns.
    // ClientLevel.destroyBlockProgress renders 0..9 and clears all other
    // unsigned values, including -1 from the server (wire ff).
    if id == PROJECTILE_POWER_ID {
        let bytes = fields.try_into().map_err(|_| Truncated)?;
        if !f64::from_be_bytes(bytes).is_finite() {
            return Err(NonFinitePower);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_exact_signed_world_position_and_clear_progress() {
        // Breaking entity 300, BlockPos (-1, -64, -2), visible stage 7.
        let mut body = [0xac, 2, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xef, 0xc0, 7];
        assert_eq!(BLOCK_DESTRUCTION_ID, 0x05);
        assert_eq!(discard_tracking_notice(0x05, &body), Ok(()));
        body[10] = 0xff;
        assert_eq!(discard_tracking_notice(0x05, &body), Ok(()));
        for stage in 0..=u8::MAX {
            body[10] = stage;
            assert_eq!(discard_tracking_notice(0x05, &body), Ok(()));
        }
        for cut in 0..body.len() {
            assert_eq!(
                discard_tracking_notice(0x05, &body[..cut]),
                Err(TrackingNoticeError::Truncated)
            );
        }
        let mut extra = body.to_vec();
        extra.push(0);
        assert_eq!(
            discard_tracking_notice(0x05, &extra),
            Err(TrackingNoticeError::TrailingBytes)
        );
    }

    #[test]
    fn verifies_exact_projectile_power_and_numeric_guards() {
        // Multi-byte entity ID 300, context-independent finite f64 value 0.125.
        assert_eq!(PROJECTILE_POWER_ID, 0x87);
        let body = [0xac, 2, 0x3f, 0xc0, 0, 0, 0, 0, 0, 0];
        assert_eq!(discard_tracking_notice(0x87, &body), Ok(()));
        for cut in 0..body.len() {
            assert_eq!(
                discard_tracking_notice(0x87, &body[..cut]),
                Err(TrackingNoticeError::Truncated)
            );
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut body = vec![0xac, 2];
            body.extend(value.to_be_bytes());
            assert_eq!(
                discard_tracking_notice(0x87, &body),
                Err(TrackingNoticeError::NonFinitePower)
            );
        }
        let mut extra = body.to_vec();
        extra.push(0);
        assert_eq!(
            discard_tracking_notice(0x87, &extra),
            Err(TrackingNoticeError::TrailingBytes)
        );
    }

    #[test]
    fn rejects_unknown_ids_negative_entities_or_varint_overflow() {
        use TrackingNoticeError::*;
        assert_eq!(discard_tracking_notice(0x65, &[]), Err(UnsupportedPacket));
        for id in [0x05, 0x87] {
            assert_eq!(
                discard_tracking_notice(id, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
                Err(NegativeEntity)
            );
            assert_eq!(
                discard_tracking_notice(id, &[0xff, 0xff, 0xff, 0xff, 0x1f]),
                Err(InvalidVarInt)
            );
        }
    }
}
