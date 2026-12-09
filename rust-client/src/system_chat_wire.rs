//! Receipt-only Java 26.2 (776) System Chat packet. Pinned 0x79 and
//! TEXT/BOOL layout: mc26-data v0.262.2 packets.json and packet_schema.json.
//! Deliberately never interprets, renders or returns a chat component.

use crate::network_nbt;

pub const SYSTEM_CHAT_ID: i32 = 0x79;
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, Eq, PartialEq)]
pub enum SystemChatError {
    TooLarge,
    Truncated,
    InvalidText,
    InvalidOverlay,
    TrailingBytes,
}

/// Validate one bounded anonymous network NBT component structurally
/// and discard it along with its overlay flag. This does not implement
/// Mojang's semantic component codec, signed player chat, or a chat UI.
pub fn discard_system_chat(body: &[u8]) -> Result<(), SystemChatError> {
    use SystemChatError::*;
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    match body.first() {
        None => return Err(Truncated),
        // Text component roots: literal string, list, or structured compound.
        Some(8..=10) => {}
        _ => return Err(InvalidText),
    }
    let (_, consumed) = network_nbt::decode_prefix(body).map_err(|error| match error {
        network_nbt::NbtError::Incomplete => Truncated,
        _ => InvalidText,
    })?;
    match &body[consumed..] {
        [0 | 1] => Ok(()),
        [_] => Err(InvalidOverlay),
        [] => Err(Truncated),
        _ => Err(TrailingBytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structurally_valid_components_are_discarded() {
        assert_eq!(SYSTEM_CHAT_ID, 0x79);
        assert_eq!(discard_system_chat(b"\x08\x00\x07Welcome\x00"), Ok(()));
        assert_eq!(
            discard_system_chat(b"\x09\x08\x00\x00\x00\x01\x00\x02Hi\x00"),
            Ok(())
        );
        assert_eq!(
            discard_system_chat(b"\x0a\x08\x00\x04text\x00\x02Hi\x00\x01"),
            Ok(())
        );
    }

    #[test]
    fn rejects_malformed_payloads_without_exposing_chat() {
        use SystemChatError::*;
        assert_eq!(
            discard_system_chat(&vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(discard_system_chat(b"\x00\x00"), Err(InvalidText));
        assert_eq!(discard_system_chat(b"\x03\0\0\0\0\0"), Err(InvalidText));
        assert_eq!(
            discard_system_chat(b"\x08\x00\x01\xff\x00"),
            Err(InvalidText)
        );
        assert_eq!(discard_system_chat(b"\x08\x00\x03ab"), Err(Truncated));
        assert_eq!(discard_system_chat(b"\x08\x00\x02Hi"), Err(Truncated));
        assert_eq!(
            discard_system_chat(b"\x08\x00\x02Hi\x02"),
            Err(InvalidOverlay)
        );
        assert_eq!(
            discard_system_chat(b"\x08\x00\x02Hi\x01\x00"),
            Err(TrailingBytes)
        );
    }
}
