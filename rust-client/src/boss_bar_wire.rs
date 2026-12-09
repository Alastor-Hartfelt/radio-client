//! Receipt-only Java 26.2 / protocol 776 Boss Event validation.
//! Wire layout: mc26-data v0.262.2 packets.json and packet_schema.json.
//! No bar state, title exposure, rendering, music, fog, or screen changes.
use crate::{
    network_nbt::{self, NbtError},
    protocol::{decode_varint, DecodeError},
};

pub const CLIENTBOUND_PLAY: i32 = 0x09;
const MAX_PAYLOAD_BYTES: usize = 32 * 1024;
const KNOWN_FLAGS: u8 = 0x07;

#[derive(Debug, PartialEq, Eq)]
pub enum BossBarError {
    TooLarge,
    Truncated,
    InvalidVarInt,
    UnsupportedAction(i32),
    UnsupportedTitleRoot(u8),
    InvalidTitle(NbtError),
    NonFiniteProgress,
    InvalidColor,
    InvalidOverlay,
    UnknownFlags,
    TrailingBytes,
}

/// Consume one complete payload (without its packet ID). Title checking is
/// structural NBT only, not semantic component decoding or formatting.
pub fn discard_boss_bar(payload: &[u8]) -> Result<(), BossBarError> {
    use BossBarError::*;
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(TooLarge);
    }
    let mut reader = Reader(payload);
    reader.take(16)?; // UUID; never retained.
    match reader.varint()? {
        0 => {
            reader.title()?;
            reader.progress()?;
            reader.style()?;
            reader.flags()?;
        }
        1 => {} // Remove
        2 => reader.progress()?,
        3 => reader.title()?,
        4 => reader.style()?,
        5 => reader.flags()?,
        id => return Err(UnsupportedAction(id)),
    }
    if !reader.0.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], BossBarError> {
        let prefix = self.0.get(..count).ok_or(BossBarError::Truncated)?;
        self.0 = &self.0[count..];
        Ok(prefix)
    }

    fn varint(&mut self) -> Result<i32, BossBarError> {
        let (value, size) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => BossBarError::Truncated,
            DecodeError::Overflow => BossBarError::InvalidVarInt,
        })?;
        self.take(size)?;
        Ok(value)
    }

    fn title(&mut self) -> Result<(), BossBarError> {
        use BossBarError::*;
        let root = *self.0.first().ok_or(Truncated)?;
        if !matches!(root, 8..=10) {
            // String, List, Compound
            return Err(UnsupportedTitleRoot(root));
        }
        let (_, size) = network_nbt::decode_prefix(self.0).map_err(InvalidTitle)?;
        self.take(size)?;
        Ok(())
    }

    fn progress(&mut self) -> Result<(), BossBarError> {
        let value = f32::from_be_bytes(self.take(4)?.try_into().unwrap());
        if !value.is_finite() {
            return Err(BossBarError::NonFiniteProgress);
        }
        // No UI or nominal [0,1] range claim; this is a raw finite f32.
        Ok(())
    }

    fn style(&mut self) -> Result<(), BossBarError> {
        if !(0..=6).contains(&self.varint()?) {
            return Err(BossBarError::InvalidColor);
        }
        if !(0..=4).contains(&self.varint()?) {
            return Err(BossBarError::InvalidOverlay);
        }
        Ok(())
    }

    fn flags(&mut self) -> Result<(), BossBarError> {
        // Darken screen, play music, and create world fog. Never acted on.
        if self.take(1)?[0] & !KNOWN_FLAGS != 0 {
            return Err(BossBarError::UnknownFlags);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: [u8; 16] = [
        0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde,
        0xf0,
    ];
    const ADD: &[u8] = b"\x00\x08\x00\x01B\x3f\x00\x00\x00\x02\x00\x07";

    fn fields(body: &[u8]) -> Vec<u8> {
        [UUID.as_slice(), body].concat()
    }

    #[test]
    fn validates_all_six_operations_and_structural_text_variants() {
        let cases: &[&[u8]] = &[
            ADD,
            b"\x01",
            b"\x02\x40\x00\x00\x00", // finite progress 2.0, no UI interpretation
            b"\x03\x0a\x08\x00\x04text\x00\x02Hi\x00", // compound
            b"\x03\x09\x08\x00\x00\x00\x01\x00\x01B", // list of one string
            b"\x04\x06\x04",
            b"\x05\x00",
            b"\x05\x07",
        ];
        for case in cases {
            let p = fields(case);
            assert_eq!(discard_boss_bar(&p), Ok(()));
            for end in 0..p.len() {
                assert!(
                    discard_boss_bar(&p[..end]).is_err(),
                    "accepted prefix {end}"
                );
            }
            let mut trailing = p;
            trailing.push(0);
            assert_eq!(
                discard_boss_bar(&trailing),
                Err(BossBarError::TrailingBytes)
            );
        }
    }

    #[test]
    fn rejects_unsupported_actions_and_malformed_fields() {
        use BossBarError::*;
        assert_eq!(discard_boss_bar(&fields(&[6])), Err(UnsupportedAction(6)));
        assert_eq!(
            discard_boss_bar(&fields(&[0xff, 0xff, 0xff, 0xff, 0x0f])),
            Err(UnsupportedAction(-1))
        );
        assert_eq!(
            discard_boss_bar(&fields(&[0xff, 0xff, 0xff, 0xff, 0x10])),
            Err(InvalidVarInt)
        );
        assert_eq!(discard_boss_bar(&fields(&[4, 7, 0])), Err(InvalidColor));
        assert_eq!(discard_boss_bar(&fields(&[4, 0, 5])), Err(InvalidOverlay));
        assert_eq!(discard_boss_bar(&fields(&[5, 0x08])), Err(UnknownFlags));
        assert_eq!(
            discard_boss_bar(&fields(&[3, 1, 1])),
            Err(UnsupportedTitleRoot(1))
        );
        assert_eq!(
            discard_boss_bar(&fields(&[3, 8, 0, 1, 0xff])),
            Err(InvalidTitle(NbtError::InvalidModifiedUtf8))
        );
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let p = fields(&[&[2u8][..], &value.to_be_bytes()[..]].concat());
            assert_eq!(discard_boss_bar(&p), Err(NonFiniteProgress));
        }
    }

    #[test]
    fn bounds_payload_and_structural_nbt_depth() {
        use BossBarError::*;
        assert_eq!(
            discard_boss_bar(&vec![0; MAX_PAYLOAD_BYTES + 1]),
            Err(TooLarge)
        );
        let mut p = fields(&[3, 10]);
        for _ in 0..66 {
            p.extend([10, 0, 0]); // nested compound, empty field name
        }
        p.extend([0; 67]);
        assert_eq!(
            discard_boss_bar(&p),
            Err(InvalidTitle(NbtError::DepthLimit))
        );
    }
}
