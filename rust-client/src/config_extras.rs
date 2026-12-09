//! Extra configuration-state packets for Minecraft Java 26.2 (776).
//! Pinned IDs: https://github.com/mj41/mc26-data/blob/v0.262.2/packets.json
//! Pinned layouts: https://github.com/mj41/mc26-data/blob/v0.262.2/packet_schema.json
//!
//! Decoders accept payloads after the packet ID. Encoders return packet bodies
//! including the packet ID; the caller is responsible for framing/compression.

use crate::framing::MAX_PACKET_BYTES;
use crate::protocol::{decode_varint, encode_varint};

pub const COOKIE_REQUEST_ID: i32 = 0x00;
pub const CUSTOM_PAYLOAD_ID: i32 = 0x01;
pub const STORE_COOKIE_ID: i32 = 0x0a;

const COOKIE_RESPONSE_ID: i32 = 0x01;
const MAX_STRING_UNITS: usize = 32_767;
const MAX_COOKIE_BYTES: usize = 5_120;
// Budget for opaque clientbound channels. This is not negotiated.
const MAX_CUSTOM_PAYLOAD_BYTES: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum ClientboundConfigExtra<'a> {
    CookieRequest { key: &'a str },
    StoreCookie { key: &'a str, payload: &'a [u8] },
    CustomPayload { channel: &'a str, data: &'a [u8] },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigExtraError {
    UnsupportedPacket(i32),
    PacketTooLarge,
    InvalidVarInt,
    InvalidLength,
    InvalidUtf8,
    InvalidIdentifier,
    CookieTooLarge,
    PayloadTooLarge,
    TrailingBytes,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Identifier<'a> {
    namespace: &'a str,
    path: &'a str,
}

impl<'a> Identifier<'a> {
    fn parse(text: &'a str) -> Result<Self, ConfigExtraError> {
        let (namespace, path) = text.split_once(':').unwrap_or(("", text));
        let common = |b: u8| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        };
        if path.is_empty()
            || !namespace.bytes().all(common)
            || !path.bytes().all(|b| common(b) || b == b'/')
        {
            return Err(ConfigExtraError::InvalidIdentifier);
        }
        let namespace = if namespace.is_empty() { "minecraft" } else { namespace };
        Ok(Self { namespace, path })
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Result<i32, ConfigExtraError> {
        let (value, used) = decode_varint(self.0).map_err(|_| ConfigExtraError::InvalidVarInt)?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn length(&mut self) -> Result<usize, ConfigExtraError> {
        usize::try_from(self.varint()?).map_err(|_| ConfigExtraError::InvalidLength)
    }

    fn bytes(&mut self, len: usize) -> Result<&'a [u8], ConfigExtraError> {
        if len > self.0.len() {
            return Err(ConfigExtraError::InvalidLength);
        }
        let (value, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(value)
    }

    fn identifier(&mut self) -> Result<&'a str, ConfigExtraError> {
        let len = self.length()?;
        if len > MAX_STRING_UNITS * 3 {
            return Err(ConfigExtraError::InvalidLength);
        }
        let value = self.bytes(len)?;
        let value = std::str::from_utf8(value).map_err(|_| ConfigExtraError::InvalidUtf8)?;
        if value.encode_utf16().count() > MAX_STRING_UNITS {
            return Err(ConfigExtraError::InvalidLength);
        }
        Identifier::parse(value)?;
        Ok(value)
    }

    fn take_rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.0)
    }

    fn finish(self) -> Result<(), ConfigExtraError> {
        if self.0.is_empty() { Ok(()) } else { Err(ConfigExtraError::TrailingBytes) }
    }
}

/// Decode selected clientbound configuration packets without acting on them.
pub fn decode_clientbound(
    id: i32,
    payload: &[u8],
) -> Result<ClientboundConfigExtra<'_>, ConfigExtraError> {
    if payload.len() >= MAX_PACKET_BYTES {
        return Err(ConfigExtraError::PacketTooLarge);
    }
    let mut reader = Reader(payload);
    let packet = match id {
        COOKIE_REQUEST_ID => ClientboundConfigExtra::CookieRequest { key: reader.identifier()? },
        STORE_COOKIE_ID => {
            let key = reader.identifier()?;
            let len = reader.length()?;
            if len > MAX_COOKIE_BYTES {
                return Err(ConfigExtraError::CookieTooLarge);
            }
            ClientboundConfigExtra::StoreCookie { key, payload: reader.bytes(len)? }
        }
        CUSTOM_PAYLOAD_ID => {
            let channel = reader.identifier()?;
            let data = reader.take_rest();
            if data.len() > MAX_CUSTOM_PAYLOAD_BYTES {
                return Err(ConfigExtraError::PayloadTooLarge);
            }
            ClientboundConfigExtra::CustomPayload { channel, data }
        }
        _ => return Err(ConfigExtraError::UnsupportedPacket(id)),
    };
    reader.finish()?;
    Ok(packet)
}

/// Respond without a stored value. This does not accept or persist server cookies.
pub fn encode_empty_cookie_response(key: &str) -> Result<Vec<u8>, ConfigExtraError> {
    if key.len() > MAX_STRING_UNITS * 3 || key.encode_utf16().count() > MAX_STRING_UNITS {
        return Err(ConfigExtraError::InvalidLength);
    }
    Identifier::parse(key)?;
    let mut body = Vec::with_capacity(key.len() + 5);
    encode_varint(COOKIE_RESPONSE_ID, &mut body);
    encode_varint(key.len() as i32, &mut body);
    body.extend_from_slice(key.as_bytes());
    body.push(0); // Optional value absent (not an empty byte array).
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_request_and_empty_response_have_exact_bytes() {
        assert_eq!(decode_clientbound(0, b"\x07test:id"), Ok(ClientboundConfigExtra::CookieRequest { key: "test:id" }));
        assert_eq!(encode_empty_cookie_response("test:id").unwrap(), b"\x01\x07test:id\x00");
        assert_eq!(decode_clientbound(0, b"\x07test:id\x00"), Err(ConfigExtraError::TrailingBytes));
        assert_eq!(encode_empty_cookie_response("test:ID"), Err(ConfigExtraError::InvalidIdentifier));
    }

    #[test]
    fn store_cookie_payload_is_length_prefixed_and_borrowed() {
        assert_eq!(decode_clientbound(10, b"\x03a:b\x02\x80\xff"), Ok(ClientboundConfigExtra::StoreCookie { key: "a:b", payload: &[0x80, 0xff] }));
        assert_eq!(decode_clientbound(10, b"\x03a:b\x02\x80"), Err(ConfigExtraError::InvalidLength));
        assert_eq!(decode_clientbound(10, b"\x03a:b\x00\x80"), Err(ConfigExtraError::TrailingBytes));
        let mut body = b"\x03a:b".to_vec();
        encode_varint((MAX_COOKIE_BYTES + 1) as i32, &mut body);
        assert_eq!(decode_clientbound(10, &body), Err(ConfigExtraError::CookieTooLarge));
    }

    #[test]
    fn unknown_custom_payload_is_opaque_borrowed_and_bounded() {
        assert_eq!(decode_clientbound(1, b"\x03a:b\x00\xff"), Ok(ClientboundConfigExtra::CustomPayload { channel: "a:b", data: &[0, 0xff] }));
        let mut body = b"\x03a:b".to_vec();
        body.resize(body.len() + MAX_CUSTOM_PAYLOAD_BYTES + 1, 0);
        assert_eq!(decode_clientbound(1, &body), Err(ConfigExtraError::PayloadTooLarge));
        assert_eq!(decode_clientbound(1, b"\x01\xff"), Err(ConfigExtraError::InvalidUtf8));
        assert_eq!(decode_clientbound(2, &[]), Err(ConfigExtraError::UnsupportedPacket(2)));
    }
}
