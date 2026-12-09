//! Minimal Minecraft Java 26.2 (776) configuration packet codecs.
//!
//! The caller must already be in configuration state and handle transport,
//! compression, registries, and all other configuration traffic separately.
//! IDs/fields: mc26-data v0.262.2, packets.json and packet_schema.json.

use crate::protocol::{decode_uncompressed_frame, decode_varint, StatusError, MAX_FRAME_BYTES};

const FINISH: i32 = 0x03;
const KEEP_ALIVE: i32 = 0x04;
const PING_PONG: i32 = 0x05;
const SELECT_KNOWN_PACKS: u8 = 0x07;
const OFFER_KNOWN_PACKS: i32 = 0x0e;

// Local defensive bound on incoming offers, not the serverbound limit of 64.
const MAX_OFFERED_PACKS: usize = 1024;
const MAX_STRING_UNITS: usize = 32767;

#[derive(Debug, PartialEq, Eq)]
pub struct KnownPack<'a> {
    pub namespace: &'a str,
    pub id: &'a str,
    pub version: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigurationPacket<'a> {
    Finish,
    KeepAlive(i64),
    Ping(i32),
    KnownPacks(Vec<KnownPack<'a>>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigurationError {
    IncompleteFrame,
    InvalidFrameLength,
    InvalidVarInt,
    InvalidPayload,
    TooManyPacks(usize),
    InvalidStringLength,
    InvalidUtf8,
    UnsupportedPacket(i32),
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

/// Decode an already extracted (and, if applicable, decompressed) packet body.
pub fn decode_clientbound_body(
    mut body: &[u8],
) -> Result<ConfigurationPacket<'_>, ConfigurationError> {
    if body.is_empty() || body.len() > MAX_FRAME_BYTES {
        return Err(ConfigurationError::InvalidFrameLength);
    }
    match read_varint(&mut body)? {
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
        id if id < 0 => Err(ConfigurationError::InvalidPayload),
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
        assert_eq!(decode_clientbound_frame(&[2, 0x0e, 0]), Ok((ConfigurationPacket::KnownPacks(vec![]), 3)));
        assert_eq!(encode_empty_pack_selection(), [2, 0x07, 0]);
    }

    #[test]
    fn keep_alive_and_pong_echo_signed_big_endian_values() {
        let keep_alive = [9, 4, 0x80, 0, 0, 0, 0, 0, 0, 0];
        let ping = [5, 5, 0xff, 0xff, 0xff, 0xfe];
        assert_eq!(decode_clientbound_frame(&keep_alive), Ok((ConfigurationPacket::KeepAlive(i64::MIN), 10)));
        assert_eq!(encode_keep_alive(i64::MIN), keep_alive);
        assert_eq!(decode_clientbound_frame(&ping), Ok((ConfigurationPacket::Ping(-2), 6)));
        assert_eq!(encode_pong(-2), ping);
    }

    #[test]
    fn finish_acknowledgment_consumes_exactly_one_frame() {
        assert_eq!(decode_clientbound_frame(&[1, 3, 5, 5, 0, 0, 0, 0]), Ok((ConfigurationPacket::Finish, 2)));
        assert_eq!(encode_finish_acknowledgment(), [1, 3]);
        assert_eq!(decode_clientbound_frame(&[2, 3, 0]), Err(ConfigurationError::InvalidPayload));
    }

    #[test]
    fn framing_and_unsupported_packets_fail_explicitly() {
        assert_eq!(decode_clientbound_frame(&[5, 5, 0]), Err(ConfigurationError::IncompleteFrame));
        assert_eq!(decode_clientbound_frame(&[0]), Err(ConfigurationError::InvalidFrameLength));
        assert_eq!(decode_clientbound_frame(&[0x80; 3]), Err(ConfigurationError::InvalidFrameLength));
        assert_eq!(decode_clientbound_body(&[0x80; 5]), Err(ConfigurationError::InvalidVarInt));
        assert_eq!(decode_clientbound_body(&[2]), Err(ConfigurationError::UnsupportedPacket(2)));
        assert_eq!(decode_clientbound_body(&[4, 0]), Err(ConfigurationError::InvalidPayload));
        assert_eq!(decode_clientbound_body(&[5, 0, 0, 0, 0, 0]), Err(ConfigurationError::InvalidPayload));
    }

    #[test]
    fn known_pack_count_strings_and_trailing_bytes_are_bounded() {
        use crate::protocol::encode_varint;
        let mut many_packs = vec![0x0e];
        encode_varint((MAX_OFFERED_PACKS + 1) as i32, &mut many_packs);
        assert_eq!(decode_clientbound_body(&many_packs), Err(ConfigurationError::TooManyPacks(MAX_OFFERED_PACKS + 1)));
        assert_eq!(decode_clientbound_body(&[0x0e, 1, 0, 0]), Err(ConfigurationError::InvalidPayload));
        assert_eq!(decode_clientbound_body(&[0x0e, 0, 0]), Err(ConfigurationError::InvalidPayload));
        assert_eq!(decode_clientbound_body(&[0x0e, 1, 1, 0xff, 0, 0]), Err(ConfigurationError::InvalidUtf8));

        let mut long_string = vec![0x0e, 1];
        encode_varint((MAX_STRING_UNITS + 1) as i32, &mut long_string);
        long_string.resize(long_string.len() + MAX_STRING_UNITS + 1, b'a');
        long_string.extend_from_slice(&[0, 0]);
        assert_eq!(decode_clientbound_body(&long_string), Err(ConfigurationError::InvalidStringLength));
    }
}
