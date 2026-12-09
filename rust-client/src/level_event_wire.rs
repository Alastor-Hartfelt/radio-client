//! Receipt-only Java 26.2 (776) Play Level Event 0x2e.
//! Layout/ID: mc26-data v0.262.2 packets.json and packet_schema.json.
//! Stock event IDs cross-checked in LevelEvent and both LevelEventHandler
//! switches in the exact Mojang 26.2 client (SHA-1
//! 2dc72797acbc1b63fc16a11c4ac393605f453754). In the same artifact,
//! Block.spawnDestroyParticles calls Level.levelEvent with 2001, and
//! ServerLevel.levelEvent/globalLevelEvent send this clientbound packet.
//! No sounds, particles, travel, position, projectile or world changes.

pub const LEVEL_EVENT_ID: i32 = 0x2e;
const BODY_BYTES: usize = 4 + 8 + 4 + 1;

#[derive(Debug, PartialEq, Eq)]
pub enum LevelEventWireError {
    Truncated,
    TrailingBytes,
    UnknownEvent,
}

/// Validates one exact payload after its ID. The caller enforces Play.
/// Packed position and the event-specific signed data field are consumed
/// but not applied. The trailing wire BOOL follows vanilla zero/nonzero.
/// Global IDs can legally arrive via a local send (server game-rule fallback),
/// so the stock event ID whitelist applies to both flag values.
pub fn discard_level_event(body: &[u8]) -> Result<(), LevelEventWireError> {
    use LevelEventWireError::*;
    if body.len() != BODY_BYTES {
        return Err(if body.len() < BODY_BYTES {
            Truncated
        } else {
            TrailingBytes
        });
    }
    let id = i32::from_be_bytes([body[0], body[1], body[2], body[3]]);
    if !is_stock_level_event(id) {
        return Err(UnknownEvent);
    }
    Ok(())
}

fn is_stock_level_event(id: i32) -> bool {
    // Exact sparse union of the local and global handler switches, not a
    // reserved range acceptance. Gaps remain unsupported.
    matches!(
        id,
        1000..=1002
            | 1004
            | 1009..=1011
            | 1015..=1035
            | 1038..=1052
            | 1500..=1505
            | 2000..=2004
            | 2006..=2013
            | 3000..=3009
            | 3011..=3021
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ordinary Block.spawnDestroyParticles ID 2001, position (-1, -64, -2),
    // stock stone BlockState ID 1, local event.
    const BREAK: [u8; BODY_BYTES] = [
        0, 0, 7, 0xd1, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xef, 0xc0, 0, 0, 0, 1, 0,
    ];

    #[test]
    fn exact_break_event_requires_every_fixed_width_byte() {
        assert_eq!(LEVEL_EVENT_ID, 0x2e);
        assert_eq!(discard_level_event(&BREAK), Ok(()));
        for cut in 0..BREAK.len() {
            assert_eq!(
                discard_level_event(&BREAK[..cut]),
                Err(LevelEventWireError::Truncated)
            );
        }
        let mut extra = BREAK.to_vec();
        extra.push(0);
        assert_eq!(
            discard_level_event(&extra),
            Err(LevelEventWireError::TrailingBytes)
        );
    }

    #[test]
    fn nonzero_global_boolean_and_local_fallback_are_valid_receipts() {
        let mut body = BREAK;
        body[..4].copy_from_slice(&1038i32.to_be_bytes()); // End portal spawn sound
        body[12..16].copy_from_slice(&i32::MIN.to_be_bytes()); // signed, opaque
        for flag in [0, 1, 255] {
            body[16] = flag;
            assert_eq!(discard_level_event(&body), Ok(()));
        }
    }

    #[test]
    fn whitelist_is_sparse_and_matches_the_stock_event_count() {
        assert_eq!(
            (0..=4000).filter(|id| is_stock_level_event(*id)).count(),
            83
        );
        let mut body = BREAK;
        for unknown in [
            -1i32, 1003, 1008, 1012, 1036, 1037, 1053, 1506, 2005, 2014, 3010, 3022,
        ] {
            body[..4].copy_from_slice(&unknown.to_be_bytes());
            assert_eq!(
                discard_level_event(&body),
                Err(LevelEventWireError::UnknownEvent)
            );
        }
    }
}
