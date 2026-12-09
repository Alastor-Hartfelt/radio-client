//! Java 26.2 / protocol 776 player-list validation with an optional bounded identity projection.
//! Wire order: mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58,
//! packets.json and packet_schema.json (from the Mojang 26.2 server).
//! Checked against Mojang client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754
//! (Action table, ByteBufCodecs$32, FriendlyByteBuf and ProfilePublicKey$Data).
//! Nothing here verifies identities/signatures, fetches textures, or enables chat.
use crate::{
    network_nbt,
    protocol::{decode_varint, DecodeError},
};

pub const PLAY_PLAYER_INFO_UPDATE_ID: i32 = 0x46;
pub const PLAY_PLAYER_INFO_REMOVE_ID: i32 = 0x45;

// Local work limits, not claims about a server's maximum player count.
const MAX_PAYLOAD: usize = 256 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_PROPERTIES: usize = 16;
const MAX_TEXT_NBT: usize = 32 * 1024;
const MAX_NAME_UNITS: usize = 16;
const MAX_PROPERTY_NAME_UNITS: usize = 64;
const MAX_PROPERTY_VALUE_UNITS: usize = 32_767;
const MAX_PROPERTY_SIGNATURE_UNITS: usize = 1024;
const MAX_PUBLIC_KEY_BYTES: usize = 512;
const MAX_KEY_SIGNATURE_BYTES: usize = 4096;

const ADD_PLAYER: u8 = 1 << 0;
const INITIALIZE_CHAT: u8 = 1 << 1;
const UPDATE_GAME_MODE: u8 = 1 << 2;
const UPDATE_LISTED: u8 = 1 << 3;
const UPDATE_LATENCY: u8 = 1 << 4;
const UPDATE_DISPLAY_NAME: u8 = 1 << 5;
const UPDATE_LIST_ORDER: u8 = 1 << 6;
const UPDATE_HAT: u8 = 1 << 7;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PlayerInfoError {
    PayloadLimit,
    Incomplete,
    InvalidVarInt,
    InvalidLength,
    Limit,
    InvalidBoolean,
    InvalidUtf8,
    InvalidGameMode,
    InvalidDisplayName,
    InvalidPublicKey,
    TrailingBytes,
}

/// Validate the payload after the packet ID. The fixed mask occupies exactly
/// one byte: all eight bit positions have meanings in 776. Entries use the
/// same mask and encode fields in its ascending bit order, not action blocks.
pub fn validate_player_info_update(payload: &[u8]) -> Result<(), PlayerInfoError> {
    walk_updates(payload, |_, _| {})
}

pub(crate) const MAX_PREVIEW_NAMES_PER_PACKET: usize = 64;

pub(crate) fn preview_profile_updates(payload: &[u8])
    -> Result<Option<Vec<([u8;16], &str)>>, PlayerInfoError>
{
    let mut names = Vec::new();
    let mut overflow = false;
    walk_updates(payload, |uuid, name| {
        if names.len() < MAX_PREVIEW_NAMES_PER_PACKET { names.push((uuid, name)); }
        else { overflow = true; }
    })?;
    Ok((!overflow).then_some(names))
}

fn walk_updates<'a>(payload: &'a [u8], mut profile: impl FnMut([u8;16], &'a str)) -> Result<(), PlayerInfoError> {
    let mut r = Reader::new(payload)?;
    let mask = r.byte()?;
    let count = r.length(MAX_ENTRIES)?;
    for _ in 0..count {
        let uuid: [u8;16] = r.take(16)?.try_into().unwrap();
        if mask & ADD_PLAYER != 0 {
            let name = r.utf(MAX_NAME_UNITS)?;
            let props = r.length(MAX_PROPERTIES)?;
            for _ in 0..props {
                r.utf(MAX_PROPERTY_NAME_UNITS)?;
                r.utf(MAX_PROPERTY_VALUE_UNITS)?;
                if r.bool()? {
                    r.utf(MAX_PROPERTY_SIGNATURE_UNITS)?;
                }
            }
            profile(uuid, name);
        }
        if mask & INITIALIZE_CHAT != 0 && r.bool()? {
            r.take(16 + 8)?; // Session UUID and expiry (epoch milliseconds).
            let key = r.byte_array(MAX_PUBLIC_KEY_BYTES)?;
            if !is_rsa_spki(key) {
                return Err(PlayerInfoError::InvalidPublicKey);
            }
            r.byte_array(MAX_KEY_SIGNATURE_BYTES)?;
        }
        if mask & UPDATE_GAME_MODE != 0 && !(0..=3).contains(&r.varint()?) {
            return Err(PlayerInfoError::InvalidGameMode);
        }
        if mask & UPDATE_LISTED != 0 {
            r.bool()?;
        }
        if mask & UPDATE_LATENCY != 0 {
            r.varint()?;
        }
        if mask & UPDATE_DISPLAY_NAME != 0 && r.bool()? {
            r.component()?;
        }
        if mask & UPDATE_LIST_ORDER != 0 {
            r.varint()?;
        }
        if mask & UPDATE_HAT != 0 {
            r.bool()?;
        }
    }
    r.finish()
}

/// Remove contains only a VarInt count followed by that many 16-byte UUIDs.
pub fn validate_player_info_remove(payload: &[u8]) -> Result<(), PlayerInfoError> {
    let mut r = Reader::new(payload)?;
    let count = r.length(MAX_ENTRIES)?;
    r.take(count * 16)?;
    r.finish()
}

pub(crate) fn preview_profile_removals(payload: &[u8])
    -> Result<Option<Vec<[u8;16]>>, PlayerInfoError>
{
    let mut r = Reader::new(payload)?;
    let count = r.length(MAX_ENTRIES)?;
    let ids = r.take(count * 16)?;
    r.finish()?;
    Ok((count <= MAX_PREVIEW_NAMES_PER_PACKET).then(|| {
        ids.chunks_exact(16).map(|id| id.try_into().unwrap()).collect()
    }))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn new(input: &'a [u8]) -> Result<Self, PlayerInfoError> {
        if input.len() > MAX_PAYLOAD {
            return Err(PlayerInfoError::PayloadLimit);
        }
        Ok(Self(input))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], PlayerInfoError> {
        let (head, tail) = self
            .0
            .split_at_checked(length)
            .ok_or(PlayerInfoError::Incomplete)?;
        self.0 = tail;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, PlayerInfoError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, PlayerInfoError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(PlayerInfoError::InvalidBoolean),
        }
    }

    fn varint(&mut self) -> Result<i32, PlayerInfoError> {
        let (value, len) = decode_varint(self.0).map_err(|e| match e {
            DecodeError::Incomplete => PlayerInfoError::Incomplete,
            DecodeError::Overflow => PlayerInfoError::InvalidVarInt,
        })?;
        self.take(len)?;
        Ok(value)
    }

    fn length(&mut self, cap: usize) -> Result<usize, PlayerInfoError> {
        let len = usize::try_from(self.varint()?).map_err(|_| PlayerInfoError::InvalidLength)?;
        if len > cap {
            return Err(PlayerInfoError::Limit);
        }
        Ok(len)
    }

    fn byte_array(&mut self, cap: usize) -> Result<&'a [u8], PlayerInfoError> {
        let length = self.length(cap)?;
        self.take(length)
    }

    fn utf(&mut self, max_units: usize) -> Result<&'a str, PlayerInfoError> {
        let bytes = self.byte_array(max_units * 3)?;
        let s = std::str::from_utf8(bytes).map_err(|_| PlayerInfoError::InvalidUtf8)?;
        if s.encode_utf16().count() > max_units {
            return Err(PlayerInfoError::Limit);
        }
        Ok(s)
    }

    fn component(&mut self) -> Result<(), PlayerInfoError> {
        let input = &self.0[..self.0.len().min(MAX_TEXT_NBT)];
        // The wire component starts with a string, list or compound root.
        // Validate its NBT structure only; do not interpret component contents.
        if !matches!(input.first(), Some(8..=10)) {
            return Err(PlayerInfoError::InvalidDisplayName);
        }
        let (_, used) =
            network_nbt::decode_prefix(input).map_err(|_| PlayerInfoError::InvalidDisplayName)?;
        self.take(used)?;
        Ok(())
    }

    fn finish(self) -> Result<(), PlayerInfoError> {
        if !self.0.is_empty() {
            return Err(PlayerInfoError::TrailingBytes);
        }
        Ok(())
    }
}

// Minimum format validation of the wire's X.509 SubjectPublicKeyInfo for RSA.
// Not RSA key-policy, signatures, expiry, authentication or trust validation.
fn is_rsa_spki(mut data: &[u8]) -> bool {
    const RSA_ENCRYPTION_OID: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
    let Some(mut seq) = der(&mut data, 0x30) else {
        return false;
    };
    if !data.is_empty() {
        return false;
    }
    let Some(mut alg) = der(&mut seq, 0x30) else {
        return false;
    };
    if der(&mut alg, 0x06) != Some(RSA_ENCRYPTION_OID) || (!alg.is_empty() && alg != [5, 0]) {
        return false;
    }
    let Some(mut bits) = der(&mut seq, 0x03).and_then(|b| b.strip_prefix(&[0])) else {
        return false;
    };
    let Some(mut rsa) = der(&mut bits, 0x30) else {
        return false;
    };
    seq.is_empty()
        && bits.is_empty()
        && der(&mut rsa, 0x02).is_some_and(positive_der_integer)
        && der(&mut rsa, 0x02).is_some_and(positive_der_integer)
        && rsa.is_empty()
}

fn positive_der_integer(bytes: &[u8]) -> bool {
    match bytes {
        [0, next, ..] => *next >= 0x80,
        [1..=0x7f, ..] => true,
        _ => false,
    }
}

fn der<'a>(data: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    let (&lead, rest) = data.strip_prefix(&[tag])?.split_first()?;
    let (length, rest) = if lead < 128 {
        (usize::from(lead), rest)
    } else {
        let width = usize::from(lead & 127);
        if !(1..=2).contains(&width) {
            return None;
        }
        let (encoded, rest) = rest.split_at_checked(width)?;
        let length = encoded
            .iter()
            .fold(0usize, |n, b| (n << 8) | usize::from(*b));
        if encoded[0] == 0 || length < 128 {
            return None;
        }
        (length, rest)
    };
    let (body, tail) = rest.split_at_checked(length)?;
    *data = tail;
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_only_retains_add_names_and_exact_removals_after_full_validation() {
        let uuid = [7u8; 16];
        let mut addition = vec![1 | 0x20, 1];
        addition.extend(uuid);
        addition.extend([4, b'P', b'e', b'e', b'r', 0, 1, 8, 0, 4, b'F', b'a', b'k', b'e']);
        // Truncated literal component: no partial identity result.
        let mut truncated = addition.clone();
        truncated.pop();
        assert!(preview_profile_updates(&truncated).is_err());
        assert_eq!(preview_profile_updates(&addition), Ok(Some(vec![(uuid, "Peer")])));
        assert_eq!(preview_profile_updates(&[0, 0]), Ok(Some(vec![])));
        let mut remove = vec![1];
        remove.extend(uuid);
        assert_eq!(preview_profile_removals(&remove), Ok(Some(vec![uuid])));
        remove.push(0);
        assert_eq!(preview_profile_removals(&remove), Err(PlayerInfoError::TrailingBytes));
    }

    use crate::protocol::encode_varint;

    const NEGATIVE_ONE: [u8; 5] = [0xff, 0xff, 0xff, 0xff, 0x0f];
    const FIRST_ID: [u8; 16] = [0x5a; 16];
    const SECOND_ID: [u8; 16] = [0x37; 16];

    fn single(mask: u8, fields: &[u8]) -> Vec<u8> {
        let mut bytes = vec![mask, 1];
        bytes.extend(FIRST_ID);
        bytes.extend(fields);
        bytes
    }

    // Independent synthetic 512-bit RSA SPKI generated with OpenSSL solely
    // for DER layout tests. This is not a trusted or linked account key.
    fn synthetic_public_key() -> Vec<u8> {
        const HEX: &str = "305c300d06092a864886f70d0101010500034b003048024100bb7d1d2e4de6ea1a16bf56bbaca5206f39786c1deb4f6b3176bccafe439f8e5021a37f29cf84b066480be2b0cab2fc4781329128bd2a89c72a1f3f73bdf59fa30203010001";
        (0..HEX.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&HEX[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn accepts_two_all_action_entries_with_different_optional_values() {
        let key = synthetic_public_key();
        let mut payload = vec![0xff, 2];
        payload.extend(FIRST_ID);
        payload.extend(b"\x05Radio\x01\x08textures\x01x\x01\x01s\x01");
        payload.extend([0x77; 16]); // Synthetic chat session ID.
        payload.extend([0, 0, 1, 0x8b, 0xc4, 0x21, 0x33, 0x30]); // Epoch ms.
        payload.push(94); // Length of the generated SPKI, not an assumed fixed 776 width.
        payload.extend(key);
        payload.extend([3, 0x11, 0x22, 0x33]); // Opaque, unauthenticated signature.
        payload.extend([1, 1, 0x96, 1, 1, 8, 0, 2, b'O', b'K', 0xac, 2, 0]);
        payload.extend(SECOND_ID);
        payload.extend(b"\x04Peer\x00\x00\x03\x00");
        payload.extend(NEGATIVE_ONE); // Signed VarInt latency, including -1.
        payload.extend([0, 4, 1]); // No display override; order 4; show hat.
        assert_eq!(validate_player_info_update(&payload), Ok(()));
        for i in 0..payload.len() {
            assert!(
                validate_player_info_update(&payload[..i]).is_err(),
                "accepted truncated length {i}"
            );
        }
        payload.push(0);
        assert_eq!(
            validate_player_info_update(&payload),
            Err(PlayerInfoError::TrailingBytes)
        );
    }

    #[test]
    fn partial_masks_are_independent_and_empty_lists_are_well_formed() {
        assert_eq!(
            validate_player_info_update(&single(0x1d, b"\x05Radio\x00\x01\x01\x96\x01")),
            Ok(())
        );
        assert_eq!(
            validate_player_info_update(&single(0x10, &NEGATIVE_ONE)),
            Ok(())
        );
        assert_eq!(validate_player_info_update(&single(0x80, &[1])), Ok(()));
        assert_eq!(validate_player_info_update(&[0, 0]), Ok(()));
        assert_eq!(validate_player_info_update(&[0x80, 0]), Ok(()));
        assert_eq!(validate_player_info_remove(&[0]), Ok(()));
        let mut remove = vec![2];
        remove.extend(FIRST_ID);
        remove.extend(SECOND_ID);
        assert_eq!(validate_player_info_remove(&remove), Ok(()));
        assert_eq!(
            validate_player_info_remove(&remove[..32]),
            Err(PlayerInfoError::Incomplete)
        );
        remove.push(0);
        assert_eq!(
            validate_player_info_remove(&remove),
            Err(PlayerInfoError::TrailingBytes)
        );
    }

    #[test]
    fn rejects_malformed_boolean_utf8_nbt_key_and_mode() {
        for mask in [0x02, 0x08, 0x20, 0x80] {
            assert_eq!(
                validate_player_info_update(&single(mask, &[2])),
                Err(PlayerInfoError::InvalidBoolean)
            );
        }
        assert_eq!(
            validate_player_info_update(&single(1, b"\x01x\x01\x01n\x01v\x02")),
            Err(PlayerInfoError::InvalidBoolean)
        );
        assert_eq!(
            validate_player_info_update(&single(1, &[1, 0xff])),
            Err(PlayerInfoError::InvalidUtf8)
        );
        assert_eq!(
            validate_player_info_update(&single(4, &[4])),
            Err(PlayerInfoError::InvalidGameMode)
        );
        for bad_component in [&[1, 0][..], &[1, 3, 0, 0, 0, 1], &[1, 8, 0, 1, 0xff]] {
            assert_eq!(
                validate_player_info_update(&single(0x20, bad_component)),
                Err(PlayerInfoError::InvalidDisplayName)
            );
        }
        let mut chat = vec![1];
        chat.extend([0; 24]);
        chat.extend([2, 0x30, 0, 0]); // DER SEQUENCE without RSA SPKI fields.
        assert_eq!(
            validate_player_info_update(&single(2, &chat)),
            Err(PlayerInfoError::InvalidPublicKey)
        );
    }

    #[test]
    fn caps_lengths_before_processing_and_counts_utf16_units() {
        assert_eq!(
            validate_player_info_remove(&[0x81, 0x20]),
            Err(PlayerInfoError::Limit)
        );
        assert_eq!(
            validate_player_info_remove(&NEGATIVE_ONE),
            Err(PlayerInfoError::InvalidLength)
        );
        assert_eq!(
            validate_player_info_remove(&[0xff, 0xff, 0xff, 0xff, 0x10]),
            Err(PlayerInfoError::InvalidVarInt)
        );
        assert_eq!(
            validate_player_info_update(&[0; 0]),
            Err(PlayerInfoError::Incomplete)
        );
        assert_eq!(
            validate_player_info_update(&vec![0; MAX_PAYLOAD + 1]),
            Err(PlayerInfoError::PayloadLimit)
        );
        assert_eq!(
            validate_player_info_update(&single(1, &[1, b'x', 17])),
            Err(PlayerInfoError::Limit)
        );
        let mut fields = vec![36];
        fields.extend("🚀".repeat(9).as_bytes()); // 36 bytes, but 18 UTF-16 units.
        fields.push(0);
        assert_eq!(
            validate_player_info_update(&single(1, &fields)),
            Err(PlayerInfoError::Limit)
        );

        let mut fields = vec![1];
        fields.extend([0; 24]);
        encode_varint(513, &mut fields);
        assert_eq!(
            validate_player_info_update(&single(2, &fields)),
            Err(PlayerInfoError::Limit)
        );
        fields.truncate(25);
        let key = synthetic_public_key();
        encode_varint(key.len() as i32, &mut fields);
        fields.extend(key);
        encode_varint(4097, &mut fields);
        assert_eq!(
            validate_player_info_update(&single(2, &fields)),
            Err(PlayerInfoError::Limit)
        );

        // Syntax would be valid NBT without the per-component size cap.
        let mut fields = vec![1, 8, 0x80, 0x00];
        fields.resize(MAX_TEXT_NBT + 4, b'x');
        assert_eq!(
            validate_player_info_update(&single(0x20, &fields)),
            Err(PlayerInfoError::InvalidDisplayName)
        );
    }
}
