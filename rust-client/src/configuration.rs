//! Minimal Minecraft Java 26.2 (776) configuration packet codecs.
//!
//! The caller must already be in configuration state and handle transport,
//! compression, registry installation, and other configuration traffic separately.
//! Packet IDs: https://github.com/mj41/mc26-data/blob/v0.262.2/packets.json
//! Field order: https://github.com/mj41/mc26-data/blob/v0.262.2/packet_schema.json

use crate::framing::MAX_PACKET_BYTES;
use crate::network_nbt::{self, NbtError, NetworkNbt};
use crate::protocol::{decode_uncompressed_frame, decode_varint, StatusError};
use crate::server_links::{self, ServerLinksError};

const FINISH: i32 = 0x03;
const KEEP_ALIVE: i32 = 0x04;
const PING_PONG: i32 = 0x05;
const SELECT_KNOWN_PACKS: u8 = 0x07;
const REGISTRY_DATA: i32 = 0x07;
const UPDATE_ENABLED_FEATURES: i32 = 0x0c;
const OFFER_KNOWN_PACKS: i32 = 0x0e;

// Local defensive bound on incoming offers, not the serverbound limit of 64.
const MAX_OFFERED_PACKS: usize = 1024;
// Local resource caps, not limits advertised by the packet schema.
const MAX_REGISTRY_ENTRIES: usize = 65_536;
const MAX_ENABLED_FEATURES: usize = 1_024;
const MAX_STRING_UNITS: usize = 32767;

#[derive(Debug, PartialEq, Eq)]
pub struct KnownPack<'a> {
    pub namespace: &'a str,
    pub id: &'a str,
    pub version: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RegistryEntry<'a> {
    pub id: &'a str,
    /// None indicates an entry expected from negotiated local data packs.
    pub data: Option<NetworkNbt<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RegistryData<'a> {
    pub registry: &'a str,
    /// Entries retain wire order; callers must not sort them before assigning IDs.
    pub entries: Vec<RegistryEntry<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigurationPacket<'a> {
    Finish,
    KeepAlive(i64),
    Ping(i32),
    KnownPacks(Vec<KnownPack<'a>>),
    RegistryData(RegistryData<'a>),
    EnabledFeatures(Vec<&'a str>),
    IgnoredServerLinks,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigurationError {
    IncompleteFrame,
    InvalidFrameLength,
    InvalidVarInt,
    InvalidPayload,
    TooManyPacks(usize),
    TooManyRegistryEntries(usize),
    TooManyFeatures(usize),
    InvalidIdentifier,
    InvalidPresenceFlag(u8),
    InvalidNbt(NbtError),
    InvalidStringLength,
    InvalidUtf8,
    UnsupportedPacket(i32),
    ServerLinks(ServerLinksError),
}

fn read_varint(input: &mut &[u8]) -> Result<i32, ConfigurationError> {
    let (value, used) = decode_varint(input).map_err(|_| ConfigurationError::InvalidVarInt)?;
    *input = &input[used..];
    Ok(value)
}

fn read_string<'a>(input: &mut &'a [u8]) -> Result<&'a str, ConfigurationError> {
    let size = usize::try_from(read_varint(input)?)
        .map_err(|_| ConfigurationError::InvalidStringLength)?;
    if size > MAX_STRING_UNITS * 3 || size > input.len() {
        return Err(ConfigurationError::InvalidStringLength);
    }
    let (bytes, rest) = input.split_at(size);
    let value = std::str::from_utf8(bytes).map_err(|_| ConfigurationError::InvalidUtf8)?;
    if value.encode_utf16().count() > MAX_STRING_UNITS {
        return Err(ConfigurationError::InvalidStringLength);
    }
    *input = rest;
    Ok(value)
}

/// Read a Java identifier without normalizing the namespace or allocating.
fn read_identifier<'a>(input: &mut &'a [u8]) -> Result<&'a str, ConfigurationError> {
    let value = read_string(input)?;
    let (namespace, path) = value.split_once(':').unwrap_or(("", value));
    let common =
        |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.');
    if path.is_empty()
        || !namespace.bytes().all(common)
        || !path.bytes().all(|b| common(b) || b == b'/')
    {
        return Err(ConfigurationError::InvalidIdentifier);
    }
    Ok(value)
}

fn read_registry(mut input: &[u8]) -> Result<RegistryData<'_>, ConfigurationError> {
    let registry = read_identifier(&mut input)?;
    let count = usize::try_from(read_varint(&mut input)?)
        .map_err(|_| ConfigurationError::InvalidPayload)?;
    if count > MAX_REGISTRY_ENTRIES {
        return Err(ConfigurationError::TooManyRegistryEntries(count));
    }
    // Minimal entry: one length byte, one ID byte, one presence byte.
    if count > input.len() / 3 {
        return Err(ConfigurationError::InvalidPayload);
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let id = read_identifier(&mut input)?;
        let (&present, rest) = input
            .split_first()
            .ok_or(ConfigurationError::InvalidPayload)?;
        input = rest;
        let data = match present {
            0 => None,
            1 => {
                let (nbt, used) =
                    network_nbt::decode_prefix(input).map_err(ConfigurationError::InvalidNbt)?;
                input = &input[used..];
                Some(nbt)
            }
            other => return Err(ConfigurationError::InvalidPresenceFlag(other)),
        };
        entries.push(RegistryEntry { id, data });
    }
    if !input.is_empty() {
        return Err(ConfigurationError::InvalidPayload);
    }
    Ok(RegistryData { registry, entries })
}

fn read_features(mut input: &[u8]) -> Result<Vec<&str>, ConfigurationError> {
    let count = usize::try_from(read_varint(&mut input)?)
        .map_err(|_| ConfigurationError::InvalidPayload)?;
    if count > MAX_ENABLED_FEATURES {
        return Err(ConfigurationError::TooManyFeatures(count));
    }
    if count > input.len() / 2 {
        return Err(ConfigurationError::InvalidPayload);
    }
    let mut features = Vec::with_capacity(count);
    for _ in 0..count {
        features.push(read_identifier(&mut input)?);
    }
    if !input.is_empty() {
        return Err(ConfigurationError::InvalidPayload);
    }
    Ok(features)
}

/// Decode an already extracted (and, if applicable, decompressed) packet body.
pub fn decode_clientbound_body(
    mut body: &[u8],
) -> Result<ConfigurationPacket<'_>, ConfigurationError> {
    if body.is_empty() || body.len() > MAX_PACKET_BYTES {
        return Err(ConfigurationError::InvalidFrameLength);
    }
    let id = read_varint(&mut body)?;
    decode_clientbound_packet(id, body)
}

/// Decode the borrowed payload directly after the transport has parsed the ID.
pub(crate) fn decode_clientbound_packet(
    id: i32,
    mut body: &[u8],
) -> Result<ConfigurationPacket<'_>, ConfigurationError> {
    if id < 0 {
        return Err(ConfigurationError::InvalidPayload);
    }
    // The framing limit includes the canonical VarInt packet ID.
    let id_len = if id <= 0x7f {
        1
    } else if id <= 0x3fff {
        2
    } else if id <= 0x1f_ffff {
        3
    } else if id <= 0x0fff_ffff {
        4
    } else {
        5
    };
    if body.len() > MAX_PACKET_BYTES - id_len {
        return Err(ConfigurationError::InvalidFrameLength);
    }
    match id {
        FINISH if body.is_empty() => Ok(ConfigurationPacket::Finish),
        FINISH => Err(ConfigurationError::InvalidPayload),
        KEEP_ALIVE => body
            .try_into()
            .map(|bytes| ConfigurationPacket::KeepAlive(i64::from_be_bytes(bytes)))
            .map_err(|_| ConfigurationError::InvalidPayload),
        PING_PONG => body
            .try_into()
            .map(|bytes| ConfigurationPacket::Ping(i32::from_be_bytes(bytes)))
            .map_err(|_| ConfigurationError::InvalidPayload),
        REGISTRY_DATA => read_registry(body).map(ConfigurationPacket::RegistryData),
        UPDATE_ENABLED_FEATURES => read_features(body).map(ConfigurationPacket::EnabledFeatures),
        server_links::CLIENTBOUND_CONFIGURATION => {
            server_links::discard_links(body).map_err(ConfigurationError::ServerLinks)?;
            Ok(ConfigurationPacket::IgnoredServerLinks)
        }
        OFFER_KNOWN_PACKS => {
            let count = usize::try_from(read_varint(&mut body)?)
                .map_err(|_| ConfigurationError::InvalidPayload)?;
            if count > MAX_OFFERED_PACKS {
                return Err(ConfigurationError::TooManyPacks(count));
            }
            if count > body.len() / 3 {
                return Err(ConfigurationError::InvalidPayload);
            }
            let mut packs = Vec::with_capacity(count);
            for _ in 0..count {
                packs.push(KnownPack {
                    namespace: read_string(&mut body)?,
                    id: read_string(&mut body)?,
                    version: read_string(&mut body)?,
                });
            }
            if !body.is_empty() {
                return Err(ConfigurationError::InvalidPayload);
            }
            Ok(ConfigurationPacket::KnownPacks(packs))
        }
        id => Err(ConfigurationError::UnsupportedPacket(id)),
    }
}

/// Decode one uncompressed frame, leaving subsequent frames unread.
pub fn decode_clientbound_frame(
    input: &[u8],
) -> Result<(ConfigurationPacket<'_>, usize), ConfigurationError> {
    let (body, used) = decode_uncompressed_frame(input).map_err(|error| match error {
        StatusError::Incomplete => ConfigurationError::IncompleteFrame,
        _ => ConfigurationError::InvalidFrameLength,
    })?;
    Ok((decode_clientbound_body(body)?, used))
}

/// Empty selection: the Rust client does not claim to have any offered packs.
pub fn encode_empty_pack_selection() -> [u8; 3] {
    [2, SELECT_KNOWN_PACKS, 0]
}

pub fn encode_keep_alive(id: i64) -> [u8; 10] {
    let mut frame = [0; 10];
    frame[0] = 9;
    frame[1] = KEEP_ALIVE as u8;
    frame[2..].copy_from_slice(&id.to_be_bytes());
    frame
}

pub fn encode_pong(id: i32) -> [u8; 6] {
    let mut frame = [0; 6];
    frame[0] = 5;
    frame[1] = PING_PONG as u8;
    frame[2..].copy_from_slice(&id.to_be_bytes());
    frame
}

pub fn encode_finish_acknowledgment() -> [u8; 2] {
    [1, FINISH as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_pack_offer_and_empty_reply_are_exact() {
        let wire = b"\x13\x0e\x01\x09minecraft\x04core\x01v";
        assert_eq!(
            decode_clientbound_frame(wire),
            Ok((
                ConfigurationPacket::KnownPacks(vec![KnownPack {
                    namespace: "minecraft",
                    id: "core",
                    version: "v",
                }]),
                wire.len(),
            ))
        );
        assert_eq!(
            decode_clientbound_frame(&[2, 0x0e, 0]),
            Ok((ConfigurationPacket::KnownPacks(vec![]), 3))
        );
        assert_eq!(encode_empty_pack_selection(), [2, 0x07, 0]);
    }

    #[test]
    fn keep_alive_and_pong_echo_signed_big_endian_values() {
        let keep_alive = [9, 4, 0x80, 0, 0, 0, 0, 0, 0, 0];
        let ping = [5, 5, 0xff, 0xff, 0xff, 0xfe];
        assert_eq!(
            decode_clientbound_frame(&keep_alive),
            Ok((ConfigurationPacket::KeepAlive(i64::MIN), 10))
        );
        assert_eq!(encode_keep_alive(i64::MIN), keep_alive);
        assert_eq!(
            decode_clientbound_frame(&ping),
            Ok((ConfigurationPacket::Ping(-2), 6))
        );
        assert_eq!(encode_pong(-2), ping);
    }

    #[test]
    fn finish_acknowledgment_consumes_exactly_one_frame() {
        assert_eq!(
            decode_clientbound_frame(&[1, 3, 5, 5, 0, 0, 0, 0]),
            Ok((ConfigurationPacket::Finish, 2))
        );
        assert_eq!(encode_finish_acknowledgment(), [1, 3]);
        assert_eq!(
            decode_clientbound_frame(&[2, 3, 0]),
            Err(ConfigurationError::InvalidPayload)
        );
    }

    #[test]
    fn framing_and_unsupported_packets_fail_explicitly() {
        assert_eq!(
            decode_clientbound_frame(&[5, 5, 0]),
            Err(ConfigurationError::IncompleteFrame)
        );
        assert_eq!(
            decode_clientbound_frame(&[0]),
            Err(ConfigurationError::InvalidFrameLength)
        );
        assert_eq!(
            decode_clientbound_frame(&[0x80; 3]),
            Err(ConfigurationError::InvalidFrameLength)
        );
        assert_eq!(
            decode_clientbound_body(&[0x80; 5]),
            Err(ConfigurationError::InvalidVarInt)
        );
        assert_eq!(
            decode_clientbound_body(&[2]),
            Err(ConfigurationError::UnsupportedPacket(2))
        );
        assert_eq!(
            decode_clientbound_body(&[4, 0]),
            Err(ConfigurationError::InvalidPayload)
        );
        assert_eq!(
            decode_clientbound_body(&[5, 0, 0, 0, 0, 0]),
            Err(ConfigurationError::InvalidPayload)
        );
    }

    #[test]
    fn known_pack_count_strings_and_trailing_bytes_are_bounded() {
        use crate::protocol::encode_varint;
        let mut many_packs = vec![0x0e];
        encode_varint((MAX_OFFERED_PACKS + 1) as i32, &mut many_packs);
        assert_eq!(
            decode_clientbound_body(&many_packs),
            Err(ConfigurationError::TooManyPacks(MAX_OFFERED_PACKS + 1))
        );
        assert_eq!(
            decode_clientbound_body(&[0x0e, 1, 0, 0]),
            Err(ConfigurationError::InvalidPayload)
        );
        assert_eq!(
            decode_clientbound_body(&[0x0e, 0, 0]),
            Err(ConfigurationError::InvalidPayload)
        );
        assert_eq!(
            decode_clientbound_body(&[0x0e, 1, 1, 0xff, 0, 0]),
            Err(ConfigurationError::InvalidUtf8)
        );

        let mut long_string = vec![0x0e, 1];
        encode_varint((MAX_STRING_UNITS + 1) as i32, &mut long_string);
        long_string.resize(long_string.len() + MAX_STRING_UNITS + 1, b'a');
        long_string.extend_from_slice(&[0, 0]);
        assert_eq!(
            decode_clientbound_body(&long_string),
            Err(ConfigurationError::InvalidStringLength)
        );
    }

    #[test]
    fn registry_preserves_wire_order_and_optional_data() {
        let body =
            b"\x07\x0bminecraft:r\x03\x03z:x\x01\x0a\x00\x03z:y\x00\x03z:a\x01\x03\x00\x00\x00\x2a";
        let ConfigurationPacket::RegistryData(packet) = decode_clientbound_body(body).unwrap()
        else {
            panic!("expected registry data");
        };
        assert_eq!(packet.registry, "minecraft:r");
        assert_eq!(packet.entries[0].id, "z:x");
        assert_eq!(packet.entries[0].data.unwrap().as_bytes(), &[10, 0]);
        assert_eq!(
            packet.entries[1],
            RegistryEntry {
                id: "z:y",
                data: None
            }
        );
        assert_eq!(packet.entries[2].id, "z:a");
        assert_eq!(
            packet.entries[2].data.unwrap().as_bytes(),
            &[3, 0, 0, 0, 42]
        );
    }

    #[test]
    fn feature_flags_decode_scoped_and_default_namespace_identifiers() {
        let body = b"\x0c\x02\x11minecraft:vanilla\x05a/b.c";
        assert_eq!(
            decode_clientbound_body(body),
            Ok(ConfigurationPacket::EnabledFeatures(vec![
                "minecraft:vanilla",
                "a/b.c"
            ]))
        );
        assert_eq!(
            decode_clientbound_body(&[12, 0]),
            Ok(ConfigurationPacket::EnabledFeatures(vec![]))
        );
    }

    #[test]
    fn registry_invalid_entries_fail_without_retaining_partial_data() {
        assert_eq!(
            decode_clientbound_body(b"\x07\x01r\x01\x01a\x02"),
            Err(ConfigurationError::InvalidPresenceFlag(2))
        );
        assert_eq!(
            decode_clientbound_body(b"\x07\x01r\x01\x01a\x01\x0a"),
            Err(ConfigurationError::InvalidNbt(NbtError::Incomplete))
        );
        assert_eq!(
            decode_clientbound_body(b"\x07\x01r\x00\x00"),
            Err(ConfigurationError::InvalidPayload)
        );
        assert_eq!(
            decode_clientbound_body(b"\x07\x01r\x01\x01a\x01\x00"),
            Err(ConfigurationError::InvalidNbt(NbtError::InvalidTag(0)))
        );
    }

    #[test]
    fn collection_sizes_identifiers_and_trailing_data_are_checked() {
        use crate::protocol::encode_varint;
        let mut registry = b"\x07\x01r".to_vec();
        encode_varint((MAX_REGISTRY_ENTRIES + 1) as i32, &mut registry);
        assert_eq!(
            decode_clientbound_body(&registry),
            Err(ConfigurationError::TooManyRegistryEntries(
                MAX_REGISTRY_ENTRIES + 1
            ))
        );
        let mut features = vec![12];
        encode_varint((MAX_ENABLED_FEATURES + 1) as i32, &mut features);
        assert_eq!(
            decode_clientbound_body(&features),
            Err(ConfigurationError::TooManyFeatures(
                MAX_ENABLED_FEATURES + 1
            ))
        );
        assert_eq!(
            decode_clientbound_body(b"\x0c\x00\x00"),
            Err(ConfigurationError::InvalidPayload)
        );
        assert_eq!(
            decode_clientbound_body(b"\x0c\x01\x03a:B"),
            Err(ConfigurationError::InvalidIdentifier)
        );
        assert_eq!(
            decode_clientbound_body(b"\x0c\x01\x03a::"),
            Err(ConfigurationError::InvalidIdentifier)
        );
        assert_eq!(
            decode_clientbound_body(b"\x0c\x01\x02a:"),
            Err(ConfigurationError::InvalidIdentifier)
        );
    }
}
