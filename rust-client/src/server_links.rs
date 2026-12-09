//! Bounds-check and discard Java 26.2 (776) server-link metadata.
//! Wire source: mc26-data v0.262.2 packets.json and packet_schema.json.
//! No returned title/address, URL processing, display, navigation, or I/O.
use crate::{
    network_nbt::{self, NbtError},
    protocol::{decode_varint, DecodeError},
};

pub const CLIENTBOUND_CONFIGURATION: i32 = 0x10;
pub const CLIENTBOUND_PLAY: i32 = 0x89;
const MAX_METADATA_BYTES: usize = 32 * 1024;
const MAX_LINKS: usize = 32;
const MAX_URI_UNITS: usize = 32_767;

#[derive(Debug, PartialEq, Eq)]
pub enum ServerLinksError {
    TooLarge,
    Truncated,
    InvalidVarInt,
    InvalidCount,
    InvalidLinkKind,
    InvalidTitle(NbtError),
    InvalidAddressLength,
    InvalidAddressUtf8,
    TrailingBytes,
}

/// Check the packet shape and consume it without exposing anything to callers.
pub fn discard_links(mut body: &[u8]) -> Result<(), ServerLinksError> {
    if body.len() > MAX_METADATA_BYTES {
        return Err(ServerLinksError::TooLarge);
    }
    let count = usize::try_from(varint(&mut body)?)
        .ok()
        .filter(|count| *count <= MAX_LINKS)
        .ok_or(ServerLinksError::InvalidCount)?;
    for _ in 0..count {
        // Vanilla's readBoolean treats any nonzero byte as the built-in case.
        let (built_in, remaining) = body.split_first().ok_or(ServerLinksError::Truncated)?;
        body = remaining;
        if *built_in != 0 {
            if !(0..10).contains(&varint(&mut body)?) {
                return Err(ServerLinksError::InvalidLinkKind);
            }
        } else {
            let (_, used) = network_nbt::decode_prefix(body).map_err(ServerLinksError::InvalidTitle)?;
            body = &body[used..];
        }
        let size = usize::try_from(varint(&mut body)?)
            .ok()
            .filter(|size| *size <= MAX_URI_UNITS * 3)
            .ok_or(ServerLinksError::InvalidAddressLength)?;
        let field = body.get(..size).ok_or(ServerLinksError::Truncated)?;
        let text = std::str::from_utf8(field).map_err(|_| ServerLinksError::InvalidAddressUtf8)?;
        if text.encode_utf16().count() > MAX_URI_UNITS {
            return Err(ServerLinksError::InvalidAddressLength);
        }
        body = &body[size..];
    }
    if !body.is_empty() {
        return Err(ServerLinksError::TrailingBytes);
    }
    Ok(())
}

fn varint(input: &mut &[u8]) -> Result<i32, ServerLinksError> {
    let (value, used) = decode_varint(input).map_err(|error| match error {
        DecodeError::Incomplete => ServerLinksError::Truncated,
        DecodeError::Overflow => ServerLinksError::InvalidVarInt,
    })?;
    *input = &input[used..];
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumes_builtin_and_network_nbt_labels_without_returning_them() {
        let fixture = b"\x02\x01\x06\x15https://radio.invalid\x00\x08\x00\x04Test\x04/a/b";
        assert_eq!(discard_links(fixture), Ok(()));
        assert_eq!(discard_links(b"\x01\x02\x09\x00"), Ok(()));
        assert_eq!(discard_links(b"\x00"), Ok(()));
    }

    #[test]
    fn validates_lengths_and_discriminants_without_echoing_addresses() {
        assert_eq!(discard_links(&[33]), Err(ServerLinksError::InvalidCount));
        assert_eq!(discard_links(&[255, 255, 255, 255, 15]), Err(ServerLinksError::InvalidCount));
        assert_eq!(discard_links(&[255, 255, 255, 255, 31]), Err(ServerLinksError::InvalidVarInt));
        assert_eq!(discard_links(&[1, 1, 10]), Err(ServerLinksError::InvalidLinkKind));
        assert_eq!(discard_links(&[1, 0, 0, 0]), Err(ServerLinksError::InvalidTitle(NbtError::InvalidTag(0))));
        assert_eq!(discard_links(&[1, 1, 0, 1, 255]), Err(ServerLinksError::InvalidAddressUtf8));
        assert_eq!(discard_links(&[1, 1, 0, 2, b'a']), Err(ServerLinksError::Truncated));
        assert_eq!(discard_links(&[0, 0]), Err(ServerLinksError::TrailingBytes));
        assert_eq!(discard_links(&vec![0; MAX_METADATA_BYTES + 1]), Err(ServerLinksError::TooLarge));
    }
}
