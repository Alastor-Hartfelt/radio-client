//! Receipt-only validation of Update/Remove Mob Effect for Java 26.2 (776).
//! IDs, layouts and dense effect registry: mc26-data v0.262.2 packets.json,
//! packet_schema.json and registries.json. Holder codec, flags, amplifier and
//! infinite duration cross-checked in the official 26.2 client class files
//! (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754). In that artifact,
//! PlayerList.sendActiveEffects emits Update Mob Effect during startup.
//! No effect stats, timers, markers, HUD, visibility or other game behavior.

use crate::protocol::{decode_varint, DecodeError};

pub const UPDATE_MOB_EFFECT_ID: i32 = 0x84;
pub const REMOVE_MOB_EFFECT_ID: i32 = 0x4e;

/// MobEffect.STREAM_CODEC is a holderRegistry reference with a zero-based ID.
const MOB_EFFECT_COUNT: i32 = 40;
const MAX_AMPLIFIER: i32 = 255;
const INFINITE_DURATION: i32 = -1;
const KNOWN_FLAGS: u8 = 0x0f;

#[derive(Debug, PartialEq, Eq)]
pub enum MobEffectWireError {
    UnsupportedPacket,
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidEntity,
    UnknownEffect,
    InvalidAmplifier,
    InvalidDuration,
    InvalidFlags,
}

/// Validates one complete Play payload, excluding the packet ID. Phase must
/// be checked by the caller; zero-based effect IDs do not depend on a player.
pub fn discard_mob_effect(id: i32, mut body: &[u8]) -> Result<(), MobEffectWireError> {
    use MobEffectWireError::*;
    if !matches!(id, UPDATE_MOB_EFFECT_ID | REMOVE_MOB_EFFECT_ID) {
        return Err(UnsupportedPacket);
    }
    if varint(&mut body)? < 0 {
        return Err(InvalidEntity);
    }
    if !(0..MOB_EFFECT_COUNT).contains(&varint(&mut body)?) {
        return Err(UnknownEffect);
    }
    if id == UPDATE_MOB_EFFECT_ID {
        if !(0..=MAX_AMPLIFIER).contains(&varint(&mut body)?) {
            return Err(InvalidAmplifier);
        }
        if varint(&mut body)? < INFINITE_DURATION {
            return Err(InvalidDuration);
        }
        let (&flags, rest) = body.split_first().ok_or(Truncated)?;
        if flags & !KNOWN_FLAGS != 0 {
            return Err(InvalidFlags);
        }
        body = rest;
    }
    if !body.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

fn varint(body: &mut &[u8]) -> Result<i32, MobEffectWireError> {
    let (value, used) = decode_varint(body).map_err(|err| match err {
        DecodeError::Incomplete => MobEffectWireError::Truncated,
        DecodeError::Overflow => MobEffectWireError::InvalidVarInt,
    })?;
    *body = &body[used..];
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_exact_packets_and_every_truncation() {
        // Entity 300, speed effect ID zero, amplifier one, 600 ticks,
        // visible particle and icon bits. Remove a different max-ID effect.
        for (id, payload) in [
            (0x84, [0xac, 0x02, 0, 1, 0xd8, 0x04, 6].as_slice()),
            (0x4e, &[0xac, 0x02, 39]),
        ] {
            assert_eq!(discard_mob_effect(id, payload), Ok(()));
            for cut in 0..payload.len() {
                assert_eq!(
                    discard_mob_effect(id, &payload[..cut]),
                    Err(MobEffectWireError::Truncated)
                );
            }
            let mut extra = payload.to_vec();
            extra.push(0);
            assert_eq!(
                discard_mob_effect(id, &extra),
                Err(MobEffectWireError::TrailingBytes)
            );
        }
        assert_eq!(discard_mob_effect(0x4e, &[42, 0]), Ok(()));
    }

    #[test]
    fn accepts_many_flags_and_infinite_or_finite_duration() {
        let forever = [42, 39, 0xff, 1, 0xff, 0xff, 0xff, 0xff, 0x0f, 15];
        assert_eq!(discard_mob_effect(0x84, &forever), Ok(()));
        for flags in 0..=15 {
            assert_eq!(discard_mob_effect(0x84, &[42, 1, 0, 0, flags]), Ok(()));
        }
        let finite = [42, 7, 0, 0xff, 0xff, 0xff, 0xff, 0x07, 0];
        assert_eq!(discard_mob_effect(0x84, &finite), Ok(()));
    }

    #[test]
    fn rejects_invalid_ids_ranges_and_flags() {
        use MobEffectWireError::*;
        for (id, payload, error) in [
            (0x83, [42, 0].as_slice(), UnsupportedPacket),
            (0x4e, &[42, 40], UnknownEffect),
            (0x4e, &[42, 0xff, 0xff, 0xff, 0xff, 0x0f], UnknownEffect),
            (0x4e, &[0xff, 0xff, 0xff, 0xff, 0x0f, 0], InvalidEntity),
            (0x4e, &[0xff, 0xff, 0xff, 0xff, 0x1f, 0], InvalidVarInt),
            (0x84, &[42, 0, 0x80, 0x02, 10, 0], InvalidAmplifier),
            (
                0x84,
                &[42, 0, 0, 0xfe, 0xff, 0xff, 0xff, 0x0f, 1],
                InvalidDuration,
            ),
            (0x84, &[42, 0, 0, 10, 16], InvalidFlags),
        ] {
            assert_eq!(discard_mob_effect(id, payload), Err(error));
        }
    }
}
