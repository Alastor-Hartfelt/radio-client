//! Policies and wire codecs for sensitive Java 26.2 configuration packets.
//! Pinned extraction: mc26-data v0.262.2, e8fe67509133c2999aaf40fa810f3b6a4a8c2a58,
//! `packets.json`, `packet_schema.json`, and `docs/protocol.md` (TEXT).
//! This code never connects, downloads, accepts rules, or installs packs.

use crate::framing::MAX_PACKET_BYTES;
use crate::network_nbt::{decode_prefix, NbtError, NetworkNbt};
use crate::protocol::decode_varint;

pub const DISCONNECT_ID: i32 = 0x02;
pub const RESOURCE_PACK_POP_ID: i32 = 0x08;
pub const RESOURCE_PACK_PUSH_ID: i32 = 0x09;
pub const TRANSFER_ID: i32 = 0x0b;
pub const CODE_OF_CONDUCT_ID: i32 = 0x13;
pub const RESOURCE_PACK_RESPONSE_ID: u8 = 0x06;
const MAX_STRING_UNITS: usize = 32_767;
const MAX_HASH_UNITS: usize = 40;

pub type PackId = [u8; 16];

#[derive(Debug, PartialEq, Eq)]
pub struct ResourcePackPush<'a> {
    pub id: PackId,
    /// Untrusted wire value, not a validated or approved download URL.
    pub url: &'a str,
    pub hash: &'a str,
    pub required: bool,
    /// Uninterpreted structural text. Do not execute links or click events.
    pub prompt: Option<NetworkNbt<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackDecision {
    DeclineOptional,
    RefuseRequired,
}

impl ResourcePackPush<'_> {
    /// The fixture never fetches packs, even when the server marks one required.
    pub fn decision(&self) -> PackDecision {
        if self.required { PackDecision::RefuseRequired } else { PackDecision::DeclineOptional }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigSafetyPacket<'a> {
    Disconnect { reason: NetworkNbt<'a> },
    ResourcePackPop { id: Option<PackId> },
    ResourcePackPush(ResourcePackPush<'a>),
    BlockedTransfer { host: &'a str, port: u16 },
    BlockedCodeOfConduct { text: &'a str },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigSafetyError {
    UnsupportedPacket(i32),
    PacketTooLarge,
    InvalidVarInt,
    InvalidLength,
    Truncated,
    InvalidUtf8,
    InvalidBoolean(u8),
    InvalidNbt(NbtError),
    InvalidTextRoot(u8),
    EmptyTextList,
    InvalidPort(i32),
    TrailingBytes,
}

/// Wire order is pinned to ServerboundResourcePackPacket.Action (26.2).
/// These are status values, not permission to send an affirmative response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ResourcePackAction {
    SuccessfullyLoaded = 0,
    Declined = 1,
    FailedDownload = 2,
    Accepted = 3,
    Downloaded = 4,
    InvalidUrl = 5,
    FailedReload = 6,
    Discarded = 7,
}

/// Return a configuration packet body including the ID, without framing.
pub fn encode_pack_decline(id: PackId) -> [u8; 18] {
    let mut body = [0; 18];
    body[0] = RESOURCE_PACK_RESPONSE_ID;
    body[1..17].copy_from_slice(&id);
    body[17] = ResourcePackAction::Declined as u8;
    body
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], ConfigSafetyError> {
        let bytes = self.0.get(..len).ok_or(ConfigSafetyError::Truncated)?;
        self.0 = &self.0[len..];
        Ok(bytes)
    }

    fn varint(&mut self) -> Result<i32, ConfigSafetyError> {
        let (value, len) = decode_varint(self.0).map_err(|_| ConfigSafetyError::InvalidVarInt)?;
        self.0 = &self.0[len..];
        Ok(value)
    }

    fn boolean(&mut self) -> Result<bool, ConfigSafetyError> {
        match self.take(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(ConfigSafetyError::InvalidBoolean(value)),
        }
    }

    fn uuid(&mut self) -> Result<PackId, ConfigSafetyError> {
        let mut id = [0; 16];
        id.copy_from_slice(self.take(16)?);
        Ok(id)
    }

    fn string(&mut self, limit: usize) -> Result<&'a str, ConfigSafetyError> {
        let len = usize::try_from(self.varint()?).map_err(|_| ConfigSafetyError::InvalidLength)?;
        if len > limit * 3 {
            return Err(ConfigSafetyError::InvalidLength);
        }
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| ConfigSafetyError::InvalidUtf8)?;
        if text.encode_utf16().count() > limit {
            return Err(ConfigSafetyError::InvalidLength);
        }
        Ok(text)
    }

    fn text(&mut self) -> Result<NetworkNbt<'a>, ConfigSafetyError> {
        let (nbt, len) = decode_prefix(self.0).map_err(ConfigSafetyError::InvalidNbt)?;
        let bytes = nbt.as_bytes();
        match bytes[0] {
            8 | 10 => {}
            // NBT list header is root tag, member tag, 4-byte big-endian count;
            // the structural decoder already checked all six bytes.
            9 if bytes[2..6] != [0; 4] => {}
            9 => return Err(ConfigSafetyError::EmptyTextList),
            id => return Err(ConfigSafetyError::InvalidTextRoot(id)),
        }
        // This checks the outer component shape, not component schemas or styles.
        self.0 = &self.0[len..];
        Ok(nbt)
    }
}

/// The terminal Play packet uses the same anonymous TEXT codec as the
/// Configuration disconnect. No message, links or context leave this helper.
pub(crate) fn discard_disconnect_reason(payload: &[u8]) -> Result<(), ConfigSafetyError> {
    const MAX_DISCONNECT_REASON_BYTES: usize = 64 * 1024;
    if payload.len() > MAX_DISCONNECT_REASON_BYTES {
        return Err(ConfigSafetyError::PacketTooLarge);
    }
    let mut reader = Reader(payload);
    reader.text()?;
    if !reader.0.is_empty() {
        return Err(ConfigSafetyError::TrailingBytes);
    }
    Ok(())
}

/// Parse a selected configuration packet payload. No returned text, address,
/// or URL grants permission to act. Unknown packets fail explicitly.
pub fn decode_clientbound(
    id: i32,
    payload: &[u8],
) -> Result<ConfigSafetyPacket<'_>, ConfigSafetyError> {
    if payload.len() >= MAX_PACKET_BYTES {
        return Err(ConfigSafetyError::PacketTooLarge);
    }
    let mut reader = Reader(payload);
    let result = match id {
        DISCONNECT_ID => ConfigSafetyPacket::Disconnect { reason: reader.text()? },
        RESOURCE_PACK_POP_ID => {
            let id = if reader.boolean()? { Some(reader.uuid()?) } else { None };
            ConfigSafetyPacket::ResourcePackPop { id }
        }
        RESOURCE_PACK_PUSH_ID => {
            let id = reader.uuid()?;
            let url = reader.string(MAX_STRING_UNITS)?;
            let hash = reader.string(MAX_HASH_UNITS)?;
            let required = reader.boolean()?;
            let prompt = if reader.boolean()? { Some(reader.text()?) } else { None };
            ConfigSafetyPacket::ResourcePackPush(ResourcePackPush { id, url, hash, required, prompt })
        }
        TRANSFER_ID => {
            let host = reader.string(MAX_STRING_UNITS)?;
            let port = reader.varint()?;
            let port = u16::try_from(port).ok().filter(|port| *port != 0)
                .ok_or(ConfigSafetyError::InvalidPort(port))?;
            ConfigSafetyPacket::BlockedTransfer { host, port }
        }
        CODE_OF_CONDUCT_ID => {
            ConfigSafetyPacket::BlockedCodeOfConduct { text: reader.string(MAX_STRING_UNITS)? }
        }
        _ => return Err(ConfigSafetyError::UnsupportedPacket(id)),
    };
    if !reader.0.is_empty() {
        return Err(ConfigSafetyError::TrailingBytes);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: PackId = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    const TEXT: &[u8] = b"\x08\x00\x04stop";

    #[test]
    fn disconnect_requires_one_anonymous_network_nbt_component() {
        let ConfigSafetyPacket::Disconnect { reason } = decode_clientbound(2, TEXT).unwrap() else {
            panic!("expected disconnect");
        };
        assert_eq!(reason.as_bytes(), TEXT);
        assert_eq!(decode_clientbound(2, b"\x03\x00\x00\x00\x01"), Err(ConfigSafetyError::InvalidTextRoot(3)));
        assert_eq!(decode_clientbound(2, b"\x09\x00\x00\x00\x00\x00"), Err(ConfigSafetyError::EmptyTextList));
        assert_eq!(decode_clientbound(2, b"\x08\x00\x04sto"), Err(ConfigSafetyError::InvalidNbt(NbtError::Incomplete)));
        assert_eq!(decode_clientbound(2, b"\x08\x00\x04stop\x00"), Err(ConfigSafetyError::TrailingBytes));
    }

    #[test]
    fn pop_optional_uuid_and_decline_body_match_wire() {
        assert_eq!(decode_clientbound(8, &[0]), Ok(ConfigSafetyPacket::ResourcePackPop { id: None }));
        assert_eq!(
            decode_clientbound(8, &[&[1][..], &ID].concat()),
            Ok(ConfigSafetyPacket::ResourcePackPop { id: Some(ID) })
        );
        assert_eq!(decode_clientbound(8, &[2]), Err(ConfigSafetyError::InvalidBoolean(2)));
        assert_eq!(
            encode_pack_decline(ID),
            [6, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 1]
        );
    }

    #[test]
    fn push_policy_declines_optional_and_refuses_required_without_fetching() {
        let prefix = [&ID[..], b"\x05local\x00"].concat();
        for (flags, suffix, expected) in [
            ([0, 0], &[][..], PackDecision::DeclineOptional),
            ([1, 1], TEXT, PackDecision::RefuseRequired),
        ] {
            let bytes = [&prefix[..], &flags, suffix].concat();
            let ConfigSafetyPacket::ResourcePackPush(pack) = decode_clientbound(9, &bytes).unwrap() else {
                panic!("expected push");
            };
            assert_eq!(pack.url, "local");
            assert_eq!(pack.hash, "");
            assert_eq!(pack.id, ID);
            assert_eq!(pack.decision(), expected);
            assert_eq!(pack.prompt.map(|text| text.as_bytes()), (flags[1] == 1).then_some(TEXT));
        }
    }

    #[test]
    fn validates_hash_utf16_cap_and_required_prompt_booleans() {
        let mut bytes = [&ID[..], &[0, 82]].concat();
        // 21 four-byte scalars are 42 UTF-16 units but pass the byte precheck.
        bytes[17] = 84;
        bytes.extend_from_slice("💜".repeat(21).as_bytes());
        bytes.extend_from_slice(&[0, 0]);
        assert_eq!(decode_clientbound(9, &bytes), Err(ConfigSafetyError::InvalidLength));
        let bytes = [&ID[..], &[0, 0, 0, 2]].concat();
        assert_eq!(decode_clientbound(9, &bytes), Err(ConfigSafetyError::InvalidBoolean(2)));
    }

    #[test]
    fn transfer_and_conduct_are_recognized_only_as_blocked() {
        assert_eq!(
            decode_clientbound(0x0b, b"\x05local\xdd\xc7\x01"),
            Ok(ConfigSafetyPacket::BlockedTransfer { host: "local", port: 25_565 })
        );
        assert_eq!(decode_clientbound(0x0b, b"\x05local\x00"), Err(ConfigSafetyError::InvalidPort(0)));
        assert_eq!(
            decode_clientbound(0x13, b"\x05rules"),
            Ok(ConfigSafetyPacket::BlockedCodeOfConduct { text: "rules" })
        );
        assert_eq!(decode_clientbound(0x13, b"\x01\xff"), Err(ConfigSafetyError::InvalidUtf8));
        assert_eq!(decode_clientbound(0x12, b""), Err(ConfigSafetyError::UnsupportedPacket(0x12)));
    }
}
