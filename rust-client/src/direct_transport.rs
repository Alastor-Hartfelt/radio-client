//! Transport boundary for direct EaglerX WebSockets after the v5 handshake.
//! A binary WebSocket message carries one Minecraft packet ID and payload,
//! without Java TCP length or compression fields. Reference:
//! lax1dude/eaglerxserver@3822c777a960a15e519372399ccfda9190ad73ae,
//! WebSocketEaglerFrameCodec and handshake pipeline. No code copied.
//! This module has no network I/O and does not route reserved Eagler sideband.
use crate::{
    framing::Packet,
    protocol::{
        decode_uncompressed_frame, decode_varint, DecodeError, StatusError, MAX_FRAME_BYTES,
    },
};

/// Local cap, matching the largest packet this client's plain FrameCodec can encode.
pub const MAX_MESSAGE_BYTES: usize = MAX_FRAME_BYTES;
/// Local per-dispatch reply limits; not constraints on the lifetime of a connection.
pub const MAX_REPLIES: usize = 64;
pub const MAX_REPLY_BATCH_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum DirectTransportError {
    EmptyMessage,
    MessageTooLarge,
    TruncatedPacketId,
    InvalidPacketId,
    NegativePacketId(i32),
    TooManyReplies,
    ReplyBatchTooLarge,
    InvalidReplyFrame,
    TruncatedReplyFrame,
}

/// Decode one complete binary WebSocket message. Only the packet ID is
/// interpreted; packet-specific payload length is for the Play/Configuration
/// codec to check. Unknown positive and reserved IDs remain opaque.
pub fn decode_message(message: &[u8]) -> Result<Packet, DirectTransportError> {
    let (id, width) = validate_message(message)?;
    Ok(Packet { id, payload: message[width..].to_vec() })
}

/// Convert this client's already complete, uncompressed Java replies into
/// individual raw WebSocket messages. An empty batch is a valid no-reply result.
/// Input must come from the plain (compression-off) FrameCodec: an arbitrary
/// compressed body cannot always be distinguished from a Minecraft packet ID.
/// Errors discard the entire batch rather than returning a partially sendable list.
pub fn split_plain_replies(mut framed: &[u8]) -> Result<Vec<Vec<u8>>, DirectTransportError> {
    if framed.len() > MAX_REPLY_BATCH_BYTES {
        return Err(DirectTransportError::ReplyBatchTooLarge);
    }
    // Borrow first, so a malformed final frame does not require copying any body.
    let mut messages = Vec::new();
    while !framed.is_empty() {
        if messages.len() >= MAX_REPLIES {
            return Err(DirectTransportError::TooManyReplies);
        }
        let (body, consumed) = decode_uncompressed_frame(framed).map_err(|error| match error {
            StatusError::Incomplete => DirectTransportError::TruncatedReplyFrame,
            _ => DirectTransportError::InvalidReplyFrame,
        })?;
        validate_message(body)?;
        messages.push(body);
        framed = &framed[consumed..];
    }
    Ok(messages.into_iter().map(|message| message.to_vec()).collect())
}

fn validate_message(message: &[u8]) -> Result<(i32, usize), DirectTransportError> {
    if message.is_empty() {
        return Err(DirectTransportError::EmptyMessage);
    }
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(DirectTransportError::MessageTooLarge);
    }
    let (id, width) = decode_varint(message).map_err(|error| match error {
        DecodeError::Incomplete => DirectTransportError::TruncatedPacketId,
        DecodeError::Overflow => DirectTransportError::InvalidPacketId,
    })?;
    if id < 0 {
        return Err(DirectTransportError::NegativePacketId(id));
    }
    Ok((id, width))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::FrameCodec;

    #[test]
    fn message_begins_with_the_packet_id_not_a_length() {
        assert_eq!(decode_message(&[0, 1, 2]), Ok(Packet { id: 0, payload: vec![1, 2] }));
        assert_eq!(decode_message(&[0xac, 2, 9]), Ok(Packet { id: 300, payload: vec![9] }));
        // 0xee is meaningful to the Eagler sideband router; this layer leaves it opaque.
        assert_eq!(decode_message(&[0xee, 1, 7]), Ok(Packet { id: 238, payload: vec![7] }));
    }

    #[test]
    fn rejects_empty_oversized_invalid_truncated_and_negative_ids() {
        assert_eq!(decode_message(&[]), Err(DirectTransportError::EmptyMessage));
        assert_eq!(decode_message(&[0x80]), Err(DirectTransportError::TruncatedPacketId));
        assert_eq!(decode_message(&[0xff, 0xff, 0xff, 0xff, 0x1f]), Err(DirectTransportError::InvalidPacketId));
        assert_eq!(decode_message(&[0xff, 0xff, 0xff, 0xff, 0x0f]), Err(DirectTransportError::NegativePacketId(-1)));
        let limit = vec![0; MAX_MESSAGE_BYTES];
        assert_eq!(decode_message(&limit).unwrap().payload.len(), MAX_MESSAGE_BYTES - 1);
        assert_eq!(decode_message(&vec![0; MAX_MESSAGE_BYTES + 1]), Err(DirectTransportError::MessageTooLarge));
    }

    #[test]
    fn frame_codec_replies_split_without_transport_length_prefixes() {
        let codec = FrameCodec::new();
        let mut frames = codec.encode(0, &[]).unwrap();
        frames.extend(codec.encode(300, &[8, 9]).unwrap());
        assert_eq!(frames, [1, 0, 4, 0xac, 2, 8, 9]);
        assert_eq!(split_plain_replies(&frames), Ok(vec![vec![0], vec![0xac, 2, 8, 9]]));
        assert_eq!(split_plain_replies(&[]), Ok(Vec::new()));
    }

    #[test]
    fn malformed_batch_produces_no_partial_replies() {
        assert_eq!(split_plain_replies(&[1, 0, 2, 0]), Err(DirectTransportError::TruncatedReplyFrame));
        assert_eq!(split_plain_replies(&[1, 0, 0]), Err(DirectTransportError::InvalidReplyFrame));
        assert_eq!(split_plain_replies(&[1, 0, 1, 0x80]), Err(DirectTransportError::TruncatedPacketId));
        assert_eq!(split_plain_replies(&[1, 0, 5, 0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(DirectTransportError::NegativePacketId(-1)));
        assert_eq!(split_plain_replies(&[0x80, 0x80, 0x80]), Err(DirectTransportError::InvalidReplyFrame));
    }

    #[test]
    fn batch_limits_allow_boundary_and_reject_excess() {
        let sixty_four = [1, 0].repeat(MAX_REPLIES);
        assert_eq!(split_plain_replies(&sixty_four).unwrap().len(), MAX_REPLIES);
        let sixty_five = [1, 0].repeat(MAX_REPLIES + 1);
        assert_eq!(split_plain_replies(&sixty_five), Err(DirectTransportError::TooManyReplies));
        assert_eq!(split_plain_replies(&vec![0; MAX_REPLY_BATCH_BYTES + 1]),
            Err(DirectTransportError::ReplyBatchTooLarge));
    }
}
