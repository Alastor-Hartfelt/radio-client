//! Extra configuration-state packets for Minecraft Java 26.2 (776).
//! Pinned IDs: https://github.com/mj41/mc26-data/blob/v0.262.2/packets.json
//! Pinned layouts: https://github.com/mj41/mc26-data/blob/v0.262.2/packet_schema.json
//!
//! Decoders accept payloads after the packet ID. Encoders return packet bodies
//! including the packet ID; the caller is responsible for framing/compression.

use crate::framing::MAX_PACKET_BYTES;
use crate::protocol::{decode_varint, encode_varint};
use std::collections::HashSet;

pub const COOKIE_REQUEST_ID: i32 = 0x00;
pub const CUSTOM_PAYLOAD_ID: i32 = 0x01;
pub const STORE_COOKIE_ID: i32 = 0x0a;
pub const UPDATE_TAGS_ID: i32 = 0x0d;

const CLIENT_INFORMATION_ID: i32 = 0x00;
const MAX_LOCALE_UNITS: usize = 16;
const COOKIE_RESPONSE_ID: i32 = 0x01;
const MAX_STRING_UNITS: usize = 32_767;
const MAX_COOKIE_BYTES: usize = 5_120;
// Budget for opaque clientbound channels. This is not negotiated.
const MAX_CUSTOM_PAYLOAD_BYTES: usize = 1 << 20;
// Local defensive limits on one packet's nested maps and aggregate members.
const MAX_TAG_REGISTRIES: usize = 256;
const MAX_TAGS: usize = 65_536;
const MAX_TAG_MEMBERS: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
pub struct RegistryTags<'a> {
    pub registry: &'a str,
    pub tags: Vec<Tag<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Tag<'a> {
    pub name: &'a str,
    /// Nonnegative wire IDs. Resolving them to registry entries is separate.
    pub members: Vec<i32>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClientboundConfigExtra<'a> {
    CookieRequest { key: &'a str },
    StoreCookie { key: &'a str, payload: &'a [u8] },
    CustomPayload { channel: &'a str, data: &'a [u8] },
    UpdateTags(Vec<RegistryTags<'a>>),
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
    TagRegistryLimit,
    TagLimit,
    TagMemberLimit,
    InvalidTagMember(i32),
    DuplicateTagRegistry,
    DuplicateTag,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Identifier<'a> {
    namespace: &'a str,
    path: &'a str,
}

impl<'a> Identifier<'a> {
    fn parse(text: &'a str) -> Result<Self, ConfigExtraError> {
        let (namespace, path) = text.split_once(':').unwrap_or(("", text));
        let common =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.');
        if path.is_empty()
            || !namespace.bytes().all(common)
            || !path.bytes().all(|b| common(b) || b == b'/')
        {
            return Err(ConfigExtraError::InvalidIdentifier);
        }
        let namespace = if namespace.is_empty() {
            "minecraft"
        } else {
            namespace
        };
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
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ConfigExtraError::TrailingBytes)
        }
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
        COOKIE_REQUEST_ID => ClientboundConfigExtra::CookieRequest {
            key: reader.identifier()?,
        },
        STORE_COOKIE_ID => {
            let key = reader.identifier()?;
            let len = reader.length()?;
            if len > MAX_COOKIE_BYTES {
                return Err(ConfigExtraError::CookieTooLarge);
            }
            ClientboundConfigExtra::StoreCookie {
                key,
                payload: reader.bytes(len)?,
            }
        }
        CUSTOM_PAYLOAD_ID => {
            let channel = reader.identifier()?;
            let data = reader.take_rest();
            if data.len() > MAX_CUSTOM_PAYLOAD_BYTES {
                return Err(ConfigExtraError::PayloadTooLarge);
            }
            ClientboundConfigExtra::CustomPayload { channel, data }
        }
        UPDATE_TAGS_ID => ClientboundConfigExtra::UpdateTags(decode_tags(&mut reader)?),
        _ => return Err(ConfigExtraError::UnsupportedPacket(id)),
    };
    reader.finish()?;
    Ok(packet)
}

fn decode_tags<'a>(reader: &mut Reader<'a>) -> Result<Vec<RegistryTags<'a>>, ConfigExtraError> {
    let registry_count = reader.length()?;
    if registry_count > MAX_TAG_REGISTRIES {
        return Err(ConfigExtraError::TagRegistryLimit);
    }
    // Registry ID takes >=2 bytes (one length, one path); tag count takes >=1.
    if registry_count > reader.0.len() / 3 {
        return Err(ConfigExtraError::InvalidLength);
    }
    let mut seen_registries = HashSet::with_capacity(registry_count);
    let mut registries = Vec::with_capacity(registry_count);
    let mut remaining_tags = MAX_TAGS;
    let mut remaining_members = MAX_TAG_MEMBERS;
    for _ in 0..registry_count {
        let registry = reader.identifier()?;
        if !seen_registries.insert(Identifier::parse(registry)?) {
            return Err(ConfigExtraError::DuplicateTagRegistry);
        }
        let count = reader.length()?;
        remaining_tags = remaining_tags
            .checked_sub(count)
            .ok_or(ConfigExtraError::TagLimit)?;
        if count > reader.0.len() / 3 {
            return Err(ConfigExtraError::InvalidLength);
        }
        let mut seen_tags = HashSet::with_capacity(count);
        let mut tags = Vec::with_capacity(count);
        for _ in 0..count {
            let name = reader.identifier()?;
            if !seen_tags.insert(Identifier::parse(name)?) {
                return Err(ConfigExtraError::DuplicateTag);
            }
            let count = reader.length()?;
            remaining_members = remaining_members
                .checked_sub(count)
                .ok_or(ConfigExtraError::TagMemberLimit)?;
            if count > reader.0.len() {
                return Err(ConfigExtraError::InvalidLength);
            }
            let mut members = Vec::with_capacity(count);
            for _ in 0..count {
                let id = reader.varint()?;
                if id < 0 {
                    return Err(ConfigExtraError::InvalidTagMember(id));
                }
                members.push(id);
            }
            tags.push(Tag { name, members });
        }
        registries.push(RegistryTags { registry, tags });
    }
    Ok(registries)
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
        body.extend_from_slice(&[
            u8::from(self.text_filtering_enabled),
            u8::from(self.allows_listing),
        ]);
        encode_varint(self.particle_status as i32, &mut body);
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_request_and_empty_response_have_exact_bytes() {
        assert_eq!(
            decode_clientbound(0, b"\x07test:id"),
            Ok(ClientboundConfigExtra::CookieRequest { key: "test:id" })
        );
        assert_eq!(
            encode_empty_cookie_response("test:id").unwrap(),
            b"\x01\x07test:id\x00"
        );
        assert_eq!(
            decode_clientbound(0, b"\x07test:id\x00"),
            Err(ConfigExtraError::TrailingBytes)
        );
        assert_eq!(
            encode_empty_cookie_response("test:ID"),
            Err(ConfigExtraError::InvalidIdentifier)
        );
    }

    #[test]
    fn store_cookie_payload_is_length_prefixed_and_borrowed() {
        assert_eq!(
            decode_clientbound(10, b"\x03a:b\x02\x80\xff"),
            Ok(ClientboundConfigExtra::StoreCookie {
                key: "a:b",
                payload: &[0x80, 0xff]
            })
        );
        assert_eq!(
            decode_clientbound(10, b"\x03a:b\x02\x80"),
            Err(ConfigExtraError::InvalidLength)
        );
        assert_eq!(
            decode_clientbound(10, b"\x03a:b\x00\x80"),
            Err(ConfigExtraError::TrailingBytes)
        );
        let mut body = b"\x03a:b".to_vec();
        encode_varint((MAX_COOKIE_BYTES + 1) as i32, &mut body);
        assert_eq!(
            decode_clientbound(10, &body),
            Err(ConfigExtraError::CookieTooLarge)
        );
    }

    #[test]
    fn unknown_custom_payload_is_opaque_borrowed_and_bounded() {
        assert_eq!(
            decode_clientbound(1, b"\x03a:b\x00\xff"),
            Ok(ClientboundConfigExtra::CustomPayload {
                channel: "a:b",
                data: &[0, 0xff]
            })
        );
        let mut body = b"\x03a:b".to_vec();
        body.resize(body.len() + MAX_CUSTOM_PAYLOAD_BYTES + 1, 0);
        assert_eq!(
            decode_clientbound(1, &body),
            Err(ConfigExtraError::PayloadTooLarge)
        );
        assert_eq!(
            decode_clientbound(1, b"\x01\xff"),
            Err(ConfigExtraError::InvalidUtf8)
        );
        assert_eq!(
            decode_clientbound(2, &[]),
            Err(ConfigExtraError::UnsupportedPacket(2))
        );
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

    #[test]
    fn tags_preserve_nested_order_empty_tags_and_multibyte_ids() {
        assert_eq!(
            decode_clientbound(
                13,
                b"\x02\x03a:z\x02\x01b\x02\x00\xac\x02\x01a\x00\x01r\x00"
            ),
            Ok(ClientboundConfigExtra::UpdateTags(vec![
                RegistryTags {
                    registry: "a:z",
                    tags: vec![
                        Tag {
                            name: "b",
                            members: vec![0, 300]
                        },
                        Tag {
                            name: "a",
                            members: vec![]
                        },
                    ]
                },
                RegistryTags {
                    registry: "r",
                    tags: vec![]
                },
            ]))
        );
        assert_eq!(
            decode_clientbound(13, &[0]),
            Ok(ClientboundConfigExtra::UpdateTags(vec![]))
        );
    }

    #[test]
    fn tags_reject_duplicate_names_and_malformed_fields() {
        assert_eq!(
            decode_clientbound(13, b"\x02\x01r\x00\x02:r\x00"),
            Err(ConfigExtraError::DuplicateTagRegistry)
        );
        assert_eq!(
            decode_clientbound(13, b"\x01\x01r\x02\x01a\x00\x02:a\x00"),
            Err(ConfigExtraError::DuplicateTag)
        );
        assert_eq!(
            decode_clientbound(13, b"\x01\x01r\x01\x01a\x01\xff\xff\xff\xff\x0f"),
            Err(ConfigExtraError::InvalidTagMember(-1))
        );
        assert_eq!(
            decode_clientbound(13, b"\x01\x01r\x01\x01a\x01\x80"),
            Err(ConfigExtraError::InvalidVarInt)
        );
        assert_eq!(
            decode_clientbound(13, b"\x00\x00"),
            Err(ConfigExtraError::TrailingBytes)
        );
    }

    #[test]
    fn tags_reject_counts_before_allocating() {
        for (prefix, limit, error) in [
            (
                &b""[..],
                MAX_TAG_REGISTRIES,
                ConfigExtraError::TagRegistryLimit,
            ),
            (&b"\x01\x01r"[..], MAX_TAGS, ConfigExtraError::TagLimit),
            (
                &b"\x01\x01r\x01\x01a"[..],
                MAX_TAG_MEMBERS,
                ConfigExtraError::TagMemberLimit,
            ),
        ] {
            let mut payload = prefix.to_vec();
            encode_varint((limit + 1) as i32, &mut payload);
            assert_eq!(decode_clientbound(13, &payload), Err(error));
        }
    }
}
