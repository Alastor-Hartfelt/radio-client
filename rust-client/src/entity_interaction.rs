//! Minecraft Java 26.2 (776) client Play entity and use-in-air packet bodies.
//!
//! IDs and layouts checked against Mojang server-jar extraction
//! `mj41/mc26-data@e8fe67509133c2999aaf40fa810f3b6a4a8c2a58`
//! (`packets.json`, `packet_schema.json`, `docs/protocol.md`).
//! Encoders return the ID and unframed fields separately. A caller must
//! do target selection, reach and state checks, and session framing.

use crate::{
    interactions::{Hand, MAX_SEQUENCE},
    protocol::encode_varint,
};

pub const SERVERBOUND_ATTACK: i32 = 0x01;
pub const SERVERBOUND_INTERACT: i32 = 0x1a;
pub const SERVERBOUND_USE_ITEM: i32 = 0x43;
/// Local fixture guard: each relative hit component is at most 64 blocks.
/// This is not a wire limit for LP_VEC3 or a gameplay reach check.
pub const MAX_HIT_OFFSET: f64 = 64.0;
const QUANTIZED_MAX: f64 = 32_766.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntityInteractionError {
    InvalidEntityId,
    InvalidHit,
    InvalidSequence,
    InvalidRotation,
}

/// 26.2 Attack is a distinct packet and has neither a hand nor a sequence.
pub fn encode_attack(entity_id: i32) -> Result<(i32, Vec<u8>), EntityInteractionError> {
    let mut fields = Vec::with_capacity(5);
    append_entity(entity_id, &mut fields)?;
    Ok((SERVERBOUND_ATTACK, fields))
}

/// Hands, the hit relative to the entity, and the secondary-action flag are
/// all mandatory in 26.2. For an exact origin hit use `[0.0; 3]`.
pub fn encode_interact(
    entity_id: i32,
    hand: Hand,
    hit: [f64; 3],
    secondary_action: bool,
) -> Result<(i32, Vec<u8>), EntityInteractionError> {
    let mut fields = Vec::with_capacity(14);
    append_entity(entity_id, &mut fields)?;
    encode_varint(hand as i32, &mut fields);
    append_hit(hit, &mut fields)?;
    fields.push(u8::from(secondary_action));
    Ok((SERVERBOUND_INTERACT, fields))
}

/// Use an item in the air: hand, nonnegative block-prediction sequence,
/// then yaw and pitch in degrees. Swing is a separate packet.
pub fn encode_use_item(
    hand: Hand,
    sequence: u32,
    yaw: f32,
    pitch: f32,
) -> Result<(i32, Vec<u8>), EntityInteractionError> {
    if sequence > MAX_SEQUENCE {
        return Err(EntityInteractionError::InvalidSequence);
    }
    if !yaw.is_finite() || !pitch.is_finite() {
        return Err(EntityInteractionError::InvalidRotation);
    }
    let mut fields = Vec::with_capacity(14);
    encode_varint(hand as i32, &mut fields);
    encode_varint(sequence as i32, &mut fields);
    fields.extend_from_slice(&yaw.to_be_bytes());
    fields.extend_from_slice(&pitch.to_be_bytes());
    Ok((SERVERBOUND_USE_ITEM, fields))
}

fn append_entity(entity_id: i32, fields: &mut Vec<u8>) -> Result<(), EntityInteractionError> {
    if entity_id < 0 {
        return Err(EntityInteractionError::InvalidEntityId);
    }
    encode_varint(entity_id, fields);
    Ok(())
}

fn append_hit(hit: [f64; 3], fields: &mut Vec<u8>) -> Result<(), EntityInteractionError> {
    if hit
        .iter()
        .any(|v| !(-MAX_HIT_OFFSET..=MAX_HIT_OFFSET).contains(v))
    {
        return Err(EntityInteractionError::InvalidHit);
    }
    let longest = hit.into_iter().map(f64::abs).fold(0.0, f64::max);
    if longest < 1.0 / QUANTIZED_MAX {
        fields.push(0);
        return Ok(());
    }

    let scale = longest.ceil() as u64;
    let [x, y, z] = hit.map(|component| {
        let normalized = component / scale as f64;
        ((normalized * 0.5 + 0.5) * QUANTIZED_MAX).round() as u64
    });
    let has_high_scale = scale >= 4;
    let packed = (scale & 3) | (u64::from(has_high_scale) << 2) | (x << 3) | (y << 18) | (z << 33);
    fields.extend_from_slice(&(packed as u16).to_le_bytes());
    fields.extend_from_slice(&((packed >> 16) as u32).to_be_bytes());
    if has_high_scale {
        encode_varint((scale >> 2) as i32, fields);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attack_is_only_an_entity_varint() {
        assert_eq!(encode_attack(0), Ok((0x01, vec![0])));
        assert_eq!(encode_attack(300), Ok((0x01, vec![0xac, 2])));
        assert_eq!(
            encode_attack(i32::MAX),
            Ok((0x01, vec![0xff, 0xff, 0xff, 0xff, 7]))
        );
        assert_eq!(
            encode_attack(-1),
            Err(EntityInteractionError::InvalidEntityId)
        );
    }

    #[test]
    fn interact_has_hand_hit_and_secondary_action_in_that_order() {
        assert_eq!(
            encode_interact(300, Hand::Off, [0.0; 3], true),
            Ok((0x1a, vec![0xac, 2, 1, 0, 1]))
        );
        assert_eq!(
            encode_interact(0, Hand::Main, [1.0, 0.0, -1.0], false),
            Ok((0x1a, vec![0, 0, 0xf1, 0xff, 0x00, 0x00, 0xff, 0xff, 0]))
        );
        assert_eq!(
            encode_interact(5, Hand::Off, [10.0, 0.2, -5.0], true),
            Ok((
                0x1a,
                vec![5, 1, 0xf6, 0xff, 0x40, 0x01, 0x05, 0x1f, 0x02, 1]
            ))
        );
        assert_eq!(
            encode_interact(1, Hand::Main, [0.00001, 0.0, 0.0], false),
            Ok((0x1a, vec![1, 0, 0, 0]))
        );
    }

    #[test]
    fn air_use_has_hand_sequence_then_two_be_floats() {
        assert_eq!(
            encode_use_item(Hand::Off, 300, 90.0, -45.0),
            Ok((0x43, vec![1, 0xac, 2, 0x42, 0xb4, 0, 0, 0xc2, 0x34, 0, 0]))
        );
        assert_eq!(
            encode_use_item(Hand::Main, MAX_SEQUENCE, 0.0, 0.0),
            Ok((
                0x43,
                vec![0, 0xff, 0xff, 0xff, 0xff, 7, 0, 0, 0, 0, 0, 0, 0, 0]
            ))
        );
        assert_eq!(
            encode_use_item(Hand::Main, MAX_SEQUENCE + 1, 0.0, 0.0),
            Err(EntityInteractionError::InvalidSequence)
        );
    }

    #[test]
    fn rejects_invalid_entities_hits_and_angles_without_clamping() {
        assert_eq!(
            encode_interact(i32::MIN, Hand::Main, [0.0; 3], false),
            Err(EntityInteractionError::InvalidEntityId)
        );
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 64.01, -65.0] {
            assert_eq!(
                encode_interact(1, Hand::Off, [0.0, value, 0.0], false),
                Err(EntityInteractionError::InvalidHit)
            );
        }
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                encode_use_item(Hand::Off, 0, value, 0.0),
                Err(EntityInteractionError::InvalidRotation)
            );
            assert_eq!(
                encode_use_item(Hand::Off, 0, 0.0, value),
                Err(EntityInteractionError::InvalidRotation)
            );
        }
    }
}
