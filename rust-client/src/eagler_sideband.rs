//! Envelope-only parsing for EaglerX v5 injected addon messages.
//!
//! Wire source: lax1dude/eaglerxserver@3822c777a960a15e519372399ccfda9190ad73ae,
//! `core/src/main/java/net/lax1dude/eaglercraft/backend/server/base/`
//! `pipeline/EaglerInjectedMessageHandler.java` and
//! `message/InjectedMessageController.java` (`readPacket`, `writePacket`, `writeMultiPacket`).
//! This module does not decode, execute, answer, or persist any addon payload.
//! Use only after v5 negotiation and on a complete binary WebSocket message.

use crate::protocol::{decode_varint, DecodeError};

pub const INJECTED_MARKER: u8 = 0xee;
pub const BATCH_MARKER: u8 = 0xff;
// Match the upstream bundle cap, counting bytes after 0xee; apply the same
// local fixture ceiling to single messages as a conservative resource bound.
pub const MAX_SIDEBAND_BODY_BYTES: usize = 32_768;
// Upstream incoming count is configurable (default 64); bound local parsing.
pub const MAX_BATCH_MEMBERS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddonMessage<'a> {
    pub id: u8,
    pub payload: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub enum SidebandMessage<'a> {
    Single(AddonMessage<'a>),
    Batch(Vec<AddonMessage<'a>>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SidebandError {
    NotSideband,
    Truncated,
    TooLarge,
    InvalidVarInt,
    InvalidCount(i32),
    TooManyMembers(usize),
    InvalidMemberLength(i32),
    NestedBatch,
    TrailingBytes,
}

/// Classifies only by marker. Malformed sideband must not fall back to Java Play.
pub fn is_sideband(message: &[u8]) -> bool {
    message.first() == Some(&INJECTED_MARKER)
}

fn read_varint(input: &mut &[u8]) -> Result<i32, SidebandError> {
    let (value, len) = decode_varint(input).map_err(|error| match error {
        DecodeError::Incomplete => SidebandError::Truncated,
        DecodeError::Overflow => SidebandError::InvalidVarInt,
    })?;
    *input = &input[len..];
    Ok(value)
}

/// Returns borrowed member boundaries, leaving all member payloads opaque.
pub fn decode(message: &[u8]) -> Result<SidebandMessage<'_>, SidebandError> {
    if !is_sideband(message) {
        return Err(SidebandError::NotSideband);
    }
    let mut body = &message[1..];
    if body.len() > MAX_SIDEBAND_BODY_BYTES {
        return Err(SidebandError::TooLarge);
    }
    let (&marker, rest) = body.split_first().ok_or(SidebandError::Truncated)?;
    if marker == INJECTED_MARKER {
        return Err(SidebandError::NestedBatch);
    }
    if marker != BATCH_MARKER {
        return Ok(SidebandMessage::Single(AddonMessage { id: marker, payload: rest }));
    }

    body = rest;
    let count = read_varint(&mut body)?;
    let count = usize::try_from(count).map_err(|_| SidebandError::InvalidCount(count))?;
    if count > MAX_BATCH_MEMBERS {
        return Err(SidebandError::TooManyMembers(count));
    }
    // Count zero with no trailing bytes is accepted by the pinned reader.
    let mut members = Vec::with_capacity(count);
    for _ in 0..count {
        let length = read_varint(&mut body)?;
        if length <= 0 {
            return Err(SidebandError::InvalidMemberLength(length));
        }
        let length = length as usize;
        let fragment = body.get(..length).ok_or(SidebandError::Truncated)?;
        body = &body[length..];
        let id = fragment[0];
        // Neither envelope marker is an addon ID for pinned v5. In particular
        // do not recognize FF or an entire EE FF envelope as a nested batch.
        if matches!(id, INJECTED_MARKER | BATCH_MARKER) {
            return Err(SidebandError::NestedBatch);
        }
        members.push(AddonMessage { id, payload: &fragment[1..] });
    }
    if !body.is_empty() {
        return Err(SidebandError::TrailingBytes);
    }
    Ok(SidebandMessage::Batch(members))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    #[test]
    fn single_is_borrowed_and_never_dispatches_payload_bytes() {
        let bytes = [0xee, 0x1a, 0xee, 0xff, 7];
        assert!(is_sideband(&bytes));
        assert_eq!(
            decode(&bytes),
            Ok(SidebandMessage::Single(AddonMessage { id: 0x1a, payload: &bytes[2..] }))
        );
        assert_eq!(decode(&[0xee]), Err(SidebandError::Truncated));
        assert!(!is_sideband(&[0x20, 0xee, 0xff]));
        assert_eq!(decode(&[0x20, 0xee, 0xff]), Err(SidebandError::NotSideband));
        assert_eq!(decode(&[]), Err(SidebandError::NotSideband));
    }

    #[test]
    fn batch_uses_inclusive_lengths_and_allows_opaque_marker_bytes() {
        let bytes = [0xee, 0xff, 2, 3, 0x1b, 0xee, 0xff, 1, 0x21];
        assert_eq!(
            decode(&bytes),
            Ok(SidebandMessage::Batch(vec![
                AddonMessage { id: 0x1b, payload: &bytes[5..7] },
                AddonMessage { id: 0x21, payload: &[] },
            ]))
        );
        assert_eq!(decode(&[0xee, 0xff, 0]), Ok(SidebandMessage::Batch(vec![])));
        for prefix in 2..bytes.len() {
            assert_eq!(decode(&bytes[..prefix]), Err(SidebandError::Truncated));
        }
    }

    #[test]
    fn multibyte_member_lengths_and_message_caps_are_bounded() {
        let mut bytes = vec![0xee, 0xff, 1];
        encode_varint(129, &mut bytes);
        bytes.push(0x19);
        bytes.extend_from_slice(&[0; 128]);
        assert_eq!(
            decode(&bytes),
            Ok(SidebandMessage::Batch(vec![AddonMessage { id: 0x19, payload: &[0; 128] }]))
        );
        assert_eq!(
            decode(&[0xee, 0xff, (MAX_BATCH_MEMBERS + 1) as u8]),
            Err(SidebandError::TooManyMembers(MAX_BATCH_MEMBERS + 1))
        );
        let mut single = vec![0xee; MAX_SIDEBAND_BODY_BYTES + 1];
        single[1] = 0x19;
        assert!(decode(&single).is_ok());
        single.push(0);
        assert_eq!(decode(&single), Err(SidebandError::TooLarge));
    }

    #[test]
    fn negative_overflow_nested_and_trailing_bytes_are_rejected() {
        for (bytes, expected) in [
            (&[0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0x0f][..], SidebandError::InvalidCount(-1)),
            (&[0xee, 0xff, 1, 0xff, 0xff, 0xff, 0xff, 0x0f][..], SidebandError::InvalidMemberLength(-1)),
            (&[0xee, 0xff, 1, 0][..], SidebandError::InvalidMemberLength(0)),
            (&[0xee, 0xff, 1, 0x80, 0x80, 0x80, 0x80, 0x80][..], SidebandError::InvalidVarInt),
            (&[0xee, 0xff, 1, 3, 0xee, 0xff, 0][..], SidebandError::NestedBatch),
            (&[0xee, 0xff, 1, 2, 0xff, 0][..], SidebandError::NestedBatch),
            (&[0xee, 0xee, 0xff, 0][..], SidebandError::NestedBatch),
            (&[0xee, 0xff, 0, 0][..], SidebandError::TrailingBytes),
        ] {
            assert_eq!(decode(bytes), Err(expected));
        }
    }
}
