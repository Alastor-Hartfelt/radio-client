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

const CLIENT_INFORMATION_ID: i32 = 0x00;
const MAX_LOCALE_UNITS: usize = 16;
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
    InvalidLocale,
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

/// Seven skin layers in the standard 26.2 order (bit 0 cape, bit 6 hat).
pub const ALL_SKIN_LAYERS: u8 = 0x7f;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ChatVisibility {
    Full = 0,
    System = 1,
    Hidden = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MainHand {
    Left = 0,
    Right = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Particles {
    All = 0,
    Decreased = 1,
    Minimal = 2,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ClientInformation<'a> {
    pub language: &'a str,
    pub view_distance: i8,
    pub chat_visibility: ChatVisibility,
    pub chat_colors: bool,
    pub model_customization: u8,
    pub main_hand: MainHand,
    pub text_filtering_enabled: bool,
    pub allows_listing: bool,
    pub particle_status: Particles,
}

impl Default for ClientInformation<'_> {
    fn default() -> Self {
        Self {
            language: "en_us",
            view_distance: 8,
            chat_visibility: ChatVisibility::Full,
            chat_colors: true,
            model_customization: ALL_SKIN_LAYERS,
            main_hand: MainHand::Right,
            text_filtering_enabled: false,
            allows_listing: false,
            particle_status: Particles::All,
        }
    }
}

impl ClientInformation<'_> {
    /// Start with the configuration-state packet ID; enum ordinals are VarInts.
    pub fn encode(&self) -> Result<Vec<u8>, ConfigExtraError> {
        if self.language.len() > MAX_LOCALE_UNITS * 3
            || self.language.encode_utf16().count() > MAX_LOCALE_UNITS
        {
            return Err(ConfigExtraError::InvalidLocale);
        }
        let mut body = Vec::with_capacity(10 + self.language.len());
        encode_varint(CLIENT_INFORMATION_ID, &mut body);
        encode_varint(self.language.len() as i32, &mut body);
        body.extend_from_slice(self.language.as_bytes());
        body.push(self.view_distance as u8);
        encode_varint(self.chat_visibility as i32, &mut body);
        body.extend_from_slice(&[u8::from(self.chat_colors), self.model_customization]);
        encode_varint(self.main_hand as i32, &mut body);
        body.extend_from_slice(&[u8::from(self.text_filtering_enabled), u8::from(self.allows_listing)]);
        encode_varint(self.particle_status as i32, &mut body);
        Ok(body)
    }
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
    #[test]
    fn client_information_defaults_match_wire_order_and_privacy() {
        assert_eq!(
            ClientInformation::default().encode().unwrap(),
            b"\x00\x05en_us\x08\x00\x01\x7f\x01\x00\x00\x00"
        );
    }

    #[test]
    fn client_information_custom_settings_and_utf16_locale_limit() {
        let mut information = ClientInformation {
            language: "💜",
            view_distance: -1,
            chat_visibility: ChatVisibility::Hidden,
            chat_colors: false,
            model_customization: 1,
            main_hand: MainHand::Left,
            text_filtering_enabled: true,
            allows_listing: true,
            particle_status: Particles::Minimal,
        };
        assert_eq!(
            information.encode().unwrap(),
            b"\x00\x04\xf0\x9f\x92\x9c\xff\x02\x00\x01\x00\x01\x01\x02"
        );
        information.language = "💜💜💜💜💜💜💜💜";
        assert!(information.encode().is_ok());
        information.language = "💜💜💜💜💜💜💜💜a";
        assert_eq!(information.encode(), Err(ConfigExtraError::InvalidLocale));
    }

}
