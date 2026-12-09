//! Receipt-only validation for Java 26.2 / protocol 776 Set Player Team.
//! Provenance: mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58
//! packets.json and packet_schema.json, confirmed against the Mojang 26.2
//! client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754.
//! No team text, player names, or membership is stored, logged, or rendered.
use crate::{
    network_nbt,
    protocol::{decode_varint, DecodeError},
};

pub const PLAY_SET_TEAM_ID: i32 = 0x6d;

// Local work limits, not assertions about server limits. Members are score
// holder strings, not restricted to a Minecraft login name or UUID syntax.
const MAX_PACKET_BYTES: usize = 64 * 1024;
const MAX_TEXT_NBT_BYTES: usize = 32 * 1024;
const MAX_NAME_UTF16_UNITS: usize = 1024;
const MAX_MEMBERS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TeamError {
    PayloadLimit,
    Incomplete,
    InvalidVarInt,
    InvalidLength,
    NameLimit,
    MemberLimit,
    InvalidUtf8,
    InvalidAction,
    InvalidText,
    InvalidVisibility,
    InvalidCollisionRule,
    InvalidColorFlag,
    InvalidColor,
    InvalidOptions,
    TrailingBytes,
}

/// Validate after the packet ID. Create has settings and members; remove
/// has neither; update has settings only; join/leave have members only.
pub fn validate_set_team(payload: &[u8]) -> Result<(), TeamError> {
    if payload.len() > MAX_PACKET_BYTES {
        return Err(TeamError::PayloadLimit);
    }
    let mut input = Input(payload);
    input.name()?;
    let (settings, members) = match input.byte()? {
        0 => (true, true),
        1 => (false, false),
        2 => (true, false),
        3 | 4 => (false, true),
        _ => return Err(TeamError::InvalidAction),
    };
    if settings {
        input.settings()?;
    }
    if members {
        let count = input.length(MAX_MEMBERS, TeamError::MemberLimit)?;
        for _ in 0..count {
            input.name()?;
        }
    }
    if !input.0.is_empty() {
        return Err(TeamError::TrailingBytes);
    }
    Ok(())
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], TeamError> {
        let (bytes, rest) = self
            .0
            .split_at_checked(length)
            .ok_or(TeamError::Incomplete)?;
        self.0 = rest;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, TeamError> {
        Ok(self.take(1)?[0])
    }

    fn varint(&mut self) -> Result<i32, TeamError> {
        let (value, used) = decode_varint(self.0).map_err(|e| match e {
            DecodeError::Incomplete => TeamError::Incomplete,
            DecodeError::Overflow => TeamError::InvalidVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn length(&mut self, limit: usize, exceeded: TeamError) -> Result<usize, TeamError> {
        let length = usize::try_from(self.varint()?).map_err(|_| TeamError::InvalidLength)?;
        if length > limit {
            return Err(exceeded);
        }
        Ok(length)
    }

    fn name(&mut self) -> Result<(), TeamError> {
        let length = self.length(3 * MAX_NAME_UTF16_UNITS, TeamError::NameLimit)?;
        let bytes = self.take(length)?;
        let name = std::str::from_utf8(bytes).map_err(|_| TeamError::InvalidUtf8)?;
        if name.encode_utf16().count() > MAX_NAME_UTF16_UNITS {
            return Err(TeamError::NameLimit);
        }
        Ok(())
    }

    fn text(&mut self) -> Result<(), TeamError> {
        let bounded = &self.0[..self.0.len().min(MAX_TEXT_NBT_BYTES)];
        if bounded.is_empty() {
            return Err(TeamError::Incomplete);
        }
        if !matches!(bounded.first(), Some(8..=10)) {
            return Err(TeamError::InvalidText);
        }
        // Check network NBT structure only; no text component schema or
        // interactive events are interpreted by this receipt-only decoder.
        let (_, used) = network_nbt::decode_prefix(bounded).map_err(|e| match e {
            network_nbt::NbtError::Incomplete if self.0.len() <= MAX_TEXT_NBT_BYTES => {
                TeamError::Incomplete
            }
            _ => TeamError::InvalidText,
        })?;
        self.take(used)?;
        Ok(())
    }

    fn settings(&mut self) -> Result<(), TeamError> {
        self.text()?; // Display name
        self.text()?; // Prefix
        self.text()?; // Suffix
        if !(0..=3).contains(&self.varint()?) {
            return Err(TeamError::InvalidVisibility);
        }
        if !(0..=3).contains(&self.varint()?) {
            return Err(TeamError::InvalidCollisionRule);
        }
        match self.byte()? {
            0 => {}
            1 => {
                if !(0..=15).contains(&self.varint()?) {
                    return Err(TeamError::InvalidColor);
                }
            }
            _ => return Err(TeamError::InvalidColorFlag),
        }
        // PlayerTeam.packOptions emits friendly-fire and see-invisible only.
        if self.byte()? & !0b11 != 0 {
            return Err(TeamError::InvalidOptions);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    const CREATE_PACKET: &[u8] =
        b"\x6d\x01t\0\x08\0\x01T\x08\0\0\x08\0\0\0\0\x01\x0c\x03\x01\x05Radio";
    const UPDATE_WITHOUT_COLOR: &[u8] = b"\x01t\x02\x08\0\x01T\x08\0\0\x08\0\0\x03\x02\0\x01";

    #[test]
    fn validates_exact_action_layouts() {
        assert_eq!(decode_varint(CREATE_PACKET), Ok((PLAY_SET_TEAM_ID, 1)));
        let create = &CREATE_PACKET[1..];
        assert_eq!(validate_set_team(create), Ok(()));
        for i in 0..create.len() {
            assert_eq!(
                validate_set_team(&create[..i]),
                Err(TeamError::Incomplete),
                "valid prefix {i}"
            );
        }
        assert_eq!(validate_set_team(UPDATE_WITHOUT_COLOR), Ok(()));
        assert_eq!(validate_set_team(b"\x01t\x01"), Ok(()));
        assert_eq!(validate_set_team(b"\x01t\x03\x01\x05Radio"), Ok(()));
        assert_eq!(validate_set_team(b"\x01t\x04\x01\x05Radio"), Ok(()));
        assert_eq!(validate_set_team(b"\x01t\x04\0"), Ok(()));
    }

    #[test]
    fn rejects_unknown_action_wrong_settings_and_action_trailing_bytes() {
        assert_eq!(
            validate_set_team(b"\x01t\x05"),
            Err(TeamError::InvalidAction)
        );
        assert_eq!(
            validate_set_team(b"\x01t\xff"),
            Err(TeamError::InvalidAction)
        );
        assert_eq!(
            validate_set_team(b"\x01t\x01\0"),
            Err(TeamError::TrailingBytes)
        );
        let mut update = UPDATE_WITHOUT_COLOR.to_vec();
        update.push(0); // Update cannot include a member list, even empty.
        assert_eq!(validate_set_team(&update), Err(TeamError::TrailingBytes));
        let settings_start = 1 + 3 + 4 + 3 + 3;
        for (offset, value, error) in [
            (0, 4, TeamError::InvalidVisibility),
            (1, 4, TeamError::InvalidCollisionRule),
            (2, 2, TeamError::InvalidColorFlag),
            (3, 16, TeamError::InvalidColor),
            (4, 4, TeamError::InvalidOptions),
        ] {
            let mut packet = CREATE_PACKET.to_vec();
            packet[settings_start + offset] = value;
            assert_eq!(validate_set_team(&packet[1..]), Err(error));
        }
        assert_eq!(
            validate_set_team(b"\x01t\x02\x03\0\0\0\x01"),
            Err(TeamError::InvalidText)
        );
        assert_eq!(
            validate_set_team(b"\x01t\x02\x08\0\x01\xff"),
            Err(TeamError::InvalidText)
        );
    }

    #[test]
    fn rejects_bad_lengths_utf8_and_oversized_packets_before_work() {
        assert_eq!(
            validate_set_team(b"\xff\xff\xff\xff\x10"),
            Err(TeamError::InvalidVarInt)
        );
        assert_eq!(
            validate_set_team(b"\x01\xff\x01"),
            Err(TeamError::InvalidUtf8)
        );
        assert_eq!(
            validate_set_team(b"\x01t\x04\x01\x01\xff"),
            Err(TeamError::InvalidUtf8)
        );
        assert_eq!(
            validate_set_team(b"\x01t\x04\xff\xff\xff\xff\x0f"),
            Err(TeamError::InvalidLength)
        );
        assert_eq!(
            validate_set_team(b"\x01t\x04\x81\x02"),
            Err(TeamError::MemberLimit)
        );
        assert_eq!(
            validate_set_team(&[0; MAX_PACKET_BYTES + 1]),
            Err(TeamError::PayloadLimit)
        );
        let suffix = "🚀".repeat(MAX_NAME_UTF16_UNITS / 2 + 1);
        let mut name = Vec::new();
        encode_varint(suffix.len() as i32, &mut name);
        name.extend(suffix.bytes());
        name.push(1);
        assert_eq!(validate_set_team(&name), Err(TeamError::NameLimit));
        let mut update = b"\x01t\x02\x08\x80\0".to_vec();
        update.resize(6 + MAX_TEXT_NBT_BYTES, b'a');
        assert_eq!(validate_set_team(&update), Err(TeamError::InvalidText));
    }
}
