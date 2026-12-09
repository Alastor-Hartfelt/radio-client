//! Receipt-only Java 26.2 (776) scoreboard packet validation.
//! IDs and payloads: mc26-data v0.262.2 packets.json, packet_schema.json;
//! NumberFormat discriminator IDs from the corresponding registries.json.
//! Names, scores, styles and text are neither retained nor rendered.

use crate::{
    network_nbt,
    protocol::{decode_varint, DecodeError},
};

pub const SET_DISPLAY_OBJECTIVE_ID: i32 = 0x62;
pub const SET_OBJECTIVE_ID: i32 = 0x6a;
pub const SET_SCORE_ID: i32 = 0x6e;
pub const RESET_SCORE_ID: i32 = 0x4f;

const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_STRING_UNITS: usize = 32_767;
const DISPLAY_SLOT_COUNT: i32 = 19;

#[derive(Debug, PartialEq, Eq)]
pub enum ScoreboardWireError {
    UnsupportedPacket,
    TooLarge,
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidString,
    InvalidMethod,
    InvalidRenderType,
    InvalidDisplaySlot,
    InvalidText,
    InvalidStyle,
    UnsupportedNumberFormat,
}

/// Checks exactly one payload excluding the packet ID. The caller must enforce
/// the Play phase. No scoreboard state, display or callbacks are exposed.
pub fn discard_scoreboard(id: i32, body: &[u8]) -> Result<(), ScoreboardWireError> {
    use ScoreboardWireError::*;
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    let mut reader = Reader(body);
    match id {
        SET_OBJECTIVE_ID => {
            reader.string()?;
            match reader.byte()? {
                0 | 2 => {
                    reader.text()?;
                    if !(0..=1).contains(&reader.varint()?) {
                        return Err(InvalidRenderType);
                    }
                    reader.number_format()?;
                }
                1 => {} // Remove carries no more fields.
                _ => return Err(InvalidMethod),
            }
        }
        SET_DISPLAY_OBJECTIVE_ID => {
            if !(0..DISPLAY_SLOT_COUNT).contains(&reader.varint()?) {
                return Err(InvalidDisplaySlot);
            }
            reader.string()?; // An empty objective clears the slot.
        }
        SET_SCORE_ID => {
            reader.string()?; // Owner
            reader.string()?; // Objective
            reader.varint()?; // Signed score
            if reader.boolean()? {
                reader.text()?;
            }
            reader.number_format()?;
        }
        RESET_SCORE_ID => {
            reader.string()?; // Owner
            if reader.boolean()? {
                reader.string()?; // Absent means all objectives for the owner.
            }
        }
        _ => return Err(UnsupportedPacket),
    }
    if reader.0.is_empty() {
        Ok(())
    } else {
        Err(TrailingBytes)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], ScoreboardWireError> {
        let (value, rest) = self
            .0
            .split_at_checked(len)
            .ok_or(ScoreboardWireError::Truncated)?;
        self.0 = rest;
        Ok(value)
    }

    fn byte(&mut self) -> Result<u8, ScoreboardWireError> {
        Ok(self.take(1)?[0])
    }

    fn boolean(&mut self) -> Result<bool, ScoreboardWireError> {
        // Actual Minecraft/Netty readBoolean: any nonzero byte is true.
        Ok(self.byte()? != 0)
    }

    fn varint(&mut self) -> Result<i32, ScoreboardWireError> {
        use ScoreboardWireError::*;
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => Truncated,
            DecodeError::Overflow => InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn string(&mut self) -> Result<(), ScoreboardWireError> {
        use ScoreboardWireError::InvalidString;
        let len = usize::try_from(self.varint()?)
            .ok()
            .filter(|len| *len <= MAX_STRING_UNITS * 3)
            .ok_or(InvalidString)?;
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| InvalidString)?;
        if text.encode_utf16().count() > MAX_STRING_UNITS {
            return Err(InvalidString);
        }
        Ok(())
    }

    fn text(&mut self) -> Result<(), ScoreboardWireError> {
        self.nbt(8..=10, ScoreboardWireError::InvalidText)
    }

    fn nbt(
        &mut self,
        roots: std::ops::RangeInclusive<u8>,
        invalid: ScoreboardWireError,
    ) -> Result<(), ScoreboardWireError> {
        // The shared scanner is bounded to depth 64 and 65,536 tags.
        // We validate only structure, never semantic components or style.
        use ScoreboardWireError::Truncated;
        let tag = self.0.first().ok_or(Truncated)?;
        if !roots.contains(tag) {
            return Err(invalid);
        }
        let (_, used) = network_nbt::decode_prefix(self.0).map_err(|err| match err {
            network_nbt::NbtError::Incomplete => Truncated,
            _ => invalid,
        })?;
        self.take(used)?;
        Ok(())
    }

    fn number_format(&mut self) -> Result<(), ScoreboardWireError> {
        use ScoreboardWireError::*;
        if !self.boolean()? {
            return Ok(());
        }
        match self.varint()? {
            0 => Ok(()),                          // Blank: no data.
            1 => self.nbt(10..=10, InvalidStyle), // Styled: network NBT map.
            2 => self.text(),                     // Fixed: a network NBT component.
            _ => Err(UnsupportedNumberFormat),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    const OBJECTIVE: &[u8] = b"\x03obj\x00\x08\x00\x01X\x00\x01\x01\x0a\x00";
    const DISPLAY: &[u8] = b"\x01\x03obj";
    const SCORE: &[u8] = b"\x01A\x03obj\x07\x01\x08\x00\x01X\x01\x02\x08\x00\x017";
    const RESET: &[u8] = b"\x01A\x01\x03obj";

    #[test]
    fn accepts_real_scoreboard_receipts_and_requires_full_payloads() {
        for (id, body) in [
            (0x6a, OBJECTIVE),
            (0x62, DISPLAY),
            (0x6e, SCORE),
            (0x4f, RESET),
        ] {
            assert_eq!(discard_scoreboard(id, body), Ok(()), "id {id:#x}");
            for end in 0..body.len() {
                assert_eq!(
                    discard_scoreboard(id, &body[..end]),
                    Err(ScoreboardWireError::Truncated),
                    "id {id:#x}, cut {end}"
                );
            }
            let mut extra = body.to_vec();
            extra.push(0);
            assert_eq!(
                discard_scoreboard(id, &extra),
                Err(ScoreboardWireError::TrailingBytes)
            );
        }
    }

    #[test]
    fn conditional_fields_match_each_method_and_format() {
        // Objective update has hearts + blank, remove has no fields.
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x02\x08\x00\x01X\x01\x01\x00"),
            Ok(())
        );
        assert_eq!(discard_scoreboard(0x6a, b"\x03obj\x01"), Ok(()));
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x00\x00"),
            Ok(())
        );
        // Display clear and reset all objectives.
        assert_eq!(discard_scoreboard(0x62, b"\x12\x00"), Ok(()));
        assert_eq!(discard_scoreboard(0x4f, b"\x01A\x00"), Ok(()));
        // Vanilla considers nonzero presence true. Score allows negative values.
        assert_eq!(discard_scoreboard(0x4f, b"\x01A\x02\x03obj"), Ok(()));
        assert_eq!(
            discard_scoreboard(0x6e, b"\x01A\x03obj\xff\xff\xff\xff\x0f\x00\x00"),
            Ok(())
        );
        // Valid style is a self-delimiting compound, not an implicit struct.
        assert_eq!(
            discard_scoreboard(
                0x6a,
                b"\x03obj\x00\x08\x00\x01X\x00\x01\x01\x0a\x01\x00\x04bold\x01\x00"
            ),
            Ok(())
        );
    }

    #[test]
    fn fails_closed_for_unknown_layouts_and_bad_discriminants() {
        use ScoreboardWireError::*;
        assert_eq!(discard_scoreboard(0x63, DISPLAY), Err(UnsupportedPacket));
        assert_eq!(
            discard_scoreboard(0x62, b"\x13\x00"),
            Err(InvalidDisplaySlot)
        );
        assert_eq!(discard_scoreboard(0x6a, b"\x03obj\x03"), Err(InvalidMethod));
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x01\x00"),
            Err(TrailingBytes)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x02\x00"),
            Err(InvalidRenderType)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x00\x01\x07"),
            Err(UnsupportedNumberFormat)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x08\x00\x01X\x00\x01\x01\x08\x00\x00"),
            Err(InvalidStyle)
        );
        assert_eq!(
            discard_scoreboard(0x6a, b"\x03obj\x00\x00"),
            Err(InvalidText)
        );
        assert_eq!(
            discard_scoreboard(0x6e, b"\x01A\x03obj\x07\x00\x01\x02\x08\x00\x01\xff"),
            Err(InvalidText)
        );
    }

    #[test]
    fn bounds_utf16_strings_and_total_work() {
        use ScoreboardWireError::*;
        assert_eq!(
            discard_scoreboard(0x4f, &vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(
            discard_scoreboard(0x4f, b"\x01\xff\x00"),
            Err(InvalidString)
        );
        assert_eq!(
            discard_scoreboard(0x4f, b"\xff\xff\xff\xff\x0f"),
            Err(InvalidString)
        );
        assert_eq!(
            discard_scoreboard(0x4f, b"\xff\xff\xff\xff\x1f"),
            Err(InvalidVarInt)
        );

        let units = "a".repeat(MAX_STRING_UNITS);
        let mut max = Vec::new();
        encode_varint(units.len() as i32, &mut max);
        max.extend_from_slice(units.as_bytes());
        max.push(0);
        assert_eq!(discard_scoreboard(0x4f, &max), Ok(()));
        let mut excessive = Vec::new();
        encode_varint((units.len() + 1) as i32, &mut excessive);
        excessive.extend_from_slice(units.as_bytes());
        excessive.extend_from_slice(b"b\x00");
        assert_eq!(discard_scoreboard(0x4f, &excessive), Err(InvalidString));
    }
}
