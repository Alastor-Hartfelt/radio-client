//! Receipt-only Java 26.2 (776) Play Item Cooldown.
//! Opcode and layout: mc26-data v0.262.2 packets.json and packet_schema.json.
//! Mojang 26.2 client (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754)
//! confirms ServerItemCooldowns.onCooldownStarted/onCooldownEnded construct
//! this packet with the supplied ticks or zero, respectively.
//! Never retains a group, schedules a cooldown, or changes game state.

use crate::protocol::{decode_varint, DecodeError};

pub const ITEM_COOLDOWN_ID: i32 = 0x16;
// FriendlyByteBuf's ordinary Identifier string limit. Valid names are ASCII.
const MAX_IDENTIFIER_BYTES: usize = 32_767;

#[derive(Debug, PartialEq, Eq)]
pub enum ItemCooldownWireError {
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidIdentifierLength,
    InvalidIdentifier,
    NegativeTicks,
}

/// Checks the exact body after its ID. Zero duration is valid and no timer
/// is created even for large nonnegative durations. Caller enforces Play.
pub fn discard_item_cooldown(mut payload: &[u8]) -> Result<(), ItemCooldownWireError> {
    use ItemCooldownWireError::*;
    let len = usize::try_from(varint(&mut payload)?)
        .ok()
        .filter(|len| (1..=MAX_IDENTIFIER_BYTES).contains(len))
        .ok_or(InvalidIdentifierLength)?;
    let (identifier, mut tail) = payload.split_at_checked(len).ok_or(Truncated)?;
    let (namespace, path) = identifier
        .iter()
        .position(|b| *b == b':')
        .map_or((&[][..], identifier), |i| {
            (&identifier[..i], &identifier[i + 1..])
        });
    let common =
        |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(*b, b'-' | b'_' | b'.');
    if path.is_empty()
        || !namespace.iter().all(common)
        || !path.iter().all(|b| common(b) || *b == b'/')
    {
        return Err(InvalidIdentifier);
    }
    if varint(&mut tail)? < 0 {
        return Err(NegativeTicks);
    }
    if !tail.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

fn varint(payload: &mut &[u8]) -> Result<i32, ItemCooldownWireError> {
    use ItemCooldownWireError::*;
    let (value, used) = decode_varint(payload).map_err(|error| match error {
        DecodeError::Incomplete => Truncated,
        DecodeError::Overflow => InvalidVarInt,
    })?;
    *payload = &payload[used..];
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    #[test]
    fn validates_exact_multipart_duration_and_zero_clear() {
        assert_eq!(ITEM_COOLDOWN_ID, 0x16);
        let positive = b"\x15minecraft:ender_pearl\xac\x02"; // 300 ticks
        let clear = b"\x15minecraft:ender_pearl\x00";
        for body in [positive.as_slice(), clear.as_slice()] {
            assert_eq!(discard_item_cooldown(body), Ok(()));
            for cut in 0..body.len() {
                assert_eq!(
                    discard_item_cooldown(&body[..cut]),
                    Err(ItemCooldownWireError::Truncated)
                );
            }
            let mut extra = body.to_vec();
            extra.push(0);
            assert_eq!(
                discard_item_cooldown(&extra),
                Err(ItemCooldownWireError::TrailingBytes)
            );
        }
        assert_eq!(discard_item_cooldown(b"\x04a/b2\x00"), Ok(()));
        assert_eq!(discard_item_cooldown(b"\x03:ok\x00"), Ok(()));
        assert_eq!(discard_item_cooldown(b"\x01x\xff\xff\xff\xff\x07"), Ok(()));
    }

    #[test]
    fn rejects_malformed_identifier_and_duration_without_returning_values() {
        use ItemCooldownWireError::*;
        assert_eq!(
            discard_item_cooldown(b"\x00\x00"),
            Err(InvalidIdentifierLength)
        );
        assert_eq!(discard_item_cooldown(b"\x02x:\x00"), Err(InvalidIdentifier));
        assert_eq!(
            discard_item_cooldown(b"\x03X:y\x00"),
            Err(InvalidIdentifier)
        );
        assert_eq!(
            discard_item_cooldown(b"\x04x:a:\x00"),
            Err(InvalidIdentifier)
        );
        assert_eq!(
            discard_item_cooldown(b"\x01\xff\x00"),
            Err(InvalidIdentifier)
        );
        assert_eq!(
            discard_item_cooldown(b"\x01x\xff\xff\xff\xff\x0f"),
            Err(NegativeTicks)
        );
        assert_eq!(
            discard_item_cooldown(b"\x01x\xff\xff\xff\xff\x1f"),
            Err(InvalidVarInt)
        );
    }

    #[test]
    fn bounds_identifier_work_before_consuming_the_body() {
        let mut exact = Vec::new();
        encode_varint(MAX_IDENTIFIER_BYTES as i32, &mut exact);
        exact.resize(exact.len() + MAX_IDENTIFIER_BYTES, b'a');
        exact.push(0);
        assert_eq!(discard_item_cooldown(&exact), Ok(()));
        let mut over = Vec::new();
        encode_varint((MAX_IDENTIFIER_BYTES + 1) as i32, &mut over);
        assert_eq!(
            discard_item_cooldown(&over),
            Err(ItemCooldownWireError::InvalidIdentifierLength)
        );
    }
}
