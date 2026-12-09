//! Receipt-only Java 26.2 (776) Play Map Item Data.
//! IDs/layouts: mc26-data v0.262.2 packets.json, packet_schema.json and
//! registries.json. Official 26.2 client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754
//! verifies ServerPlayer.doTick -> synchronizeSpecialItemUpdates and
//! HoldingPlayer.nextUpdatePacket emitting this packet, as well as the
//! MapPatch zero-width sentinel and MapDecorationType's registry holder codec.
//! Never exposes or retains coordinates, map colors, names, or images.

use crate::{
    network_nbt::{self, NbtError},
    protocol::{decode_varint, DecodeError},
};

pub const MAP_ITEM_DATA_ID: i32 = 0x33;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_DECORATIONS: usize = 1024;
const STOCK_DECORATION_TYPES: i32 = 35;
const MAP_SIDE: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub enum MapDataWireError {
    TooLarge,
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidMapId,
    InvalidScale,
    InvalidDecorationCount,
    UnknownDecorationType,
    InvalidName,
    InvalidPatchBounds,
    InvalidPixelCount,
}

/// Validates one packet payload after its ID. The caller enforces Play phase.
/// A bounded decoration name is checked structurally, never interpreted.
pub fn discard_map_item_data(body: &[u8]) -> Result<(), MapDataWireError> {
    use MapDataWireError::*;
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    let mut r = Reader(body);
    if r.varint()? < 0 {
        return Err(InvalidMapId);
    }
    if r.byte()? > 4 {
        return Err(InvalidScale);
    }
    r.byte()?; // locked
    if r.present()? {
        let count = usize::try_from(r.varint()?)
            .ok()
            .filter(|count| *count <= MAX_DECORATIONS)
            .ok_or(InvalidDecorationCount)?;
        for _ in 0..count {
            // holderRegistry is the direct registry ID, not inline/plus one.
            if !(0..STOCK_DECORATION_TYPES).contains(&r.varint()?) {
                return Err(UnknownDecorationType);
            }
            r.take(3)?; // signed x/y and byte rotation; no transformation
            if r.present()? {
                r.name()?;
            }
        }
    }

    let width = usize::from(r.byte()?);
    if width != 0 {
        let height = usize::from(r.byte()?);
        let start_x = usize::from(r.byte()?);
        let start_y = usize::from(r.byte()?);
        if height == 0 || start_x + width > MAP_SIDE || start_y + height > MAP_SIDE {
            return Err(InvalidPatchBounds);
        }
        let expected = width * height;
        if usize::try_from(r.varint()?).ok() != Some(expected) {
            return Err(InvalidPixelCount);
        }
        r.take(expected)?;
    }
    if !r.0.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], MapDataWireError> {
        let (bytes, rest) = self
            .0
            .split_at_checked(n)
            .ok_or(MapDataWireError::Truncated)?;
        self.0 = rest;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, MapDataWireError> {
        Ok(self.take(1)?[0])
    }

    fn present(&mut self) -> Result<bool, MapDataWireError> {
        // Vanilla reader considers any nonzero byte true.
        Ok(self.byte()? != 0)
    }

    fn varint(&mut self) -> Result<i32, MapDataWireError> {
        use MapDataWireError::*;
        let (value, consumed) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => Truncated,
            DecodeError::Overflow => InvalidVarInt,
        })?;
        self.take(consumed)?;
        Ok(value)
    }

    fn name(&mut self) -> Result<(), MapDataWireError> {
        use MapDataWireError::*;
        match self.0.first() {
            Some(8..=10) => {}
            Some(_) => return Err(InvalidName),
            None => return Err(Truncated),
        }
        let (_, consumed) = network_nbt::decode_prefix(self.0).map_err(|err| match err {
            NbtError::Incomplete => Truncated,
            _ => InvalidName,
        })?;
        self.take(consumed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Map 300, scale 4, locked. Player marker and one synthetic name; 2x2
    // pixel update placed against the right/bottom edges.
    const UPDATE: &[u8] = b"\xac\x02\x04\x01\x01\x01\x00\xff\x02\x0f\x01\x08\x00\x01X\x02\x02\x7e\x7e\x04\x00\x01\xfe\xff";

    #[test]
    fn verifies_nonempty_exact_update_and_absence_sentinels() {
        assert_eq!(MAP_ITEM_DATA_ID, 0x33);
        assert_eq!(discard_map_item_data(UPDATE), Ok(()));
        assert_eq!(discard_map_item_data(b"\x01\x00\x00\x00\x00"), Ok(()));
        assert_eq!(discard_map_item_data(b"\x01\x00\x00\x01\x00\x00"), Ok(()));
        for cut in 0..UPDATE.len() {
            assert_eq!(
                discard_map_item_data(&UPDATE[..cut]),
                Err(MapDataWireError::Truncated),
                "cut {cut}"
            );
        }
        let mut extra = UPDATE.to_vec();
        extra.push(0);
        assert_eq!(
            discard_map_item_data(&extra),
            Err(MapDataWireError::TrailingBytes)
        );
    }

    #[test]
    fn enforces_palette_rectangle_size_and_bounds() {
        use MapDataWireError::*;
        let mut full = vec![42, 0, 0, 0, 128, 128, 0, 0, 0x80, 0x80, 1];
        full.resize(full.len() + 128 * 128, 0);
        assert_eq!(discard_map_item_data(&full), Ok(()));
        assert_eq!(
            discard_map_item_data(&[42, 0, 0, 0, 2, 1, 127, 0, 2, 0, 0]),
            Err(InvalidPatchBounds)
        );
        assert_eq!(
            discard_map_item_data(&[42, 0, 0, 0, 1, 0, 0, 0, 0]),
            Err(InvalidPatchBounds)
        );
        assert_eq!(
            discard_map_item_data(&[42, 0, 0, 0, 1, 1, 0, 0, 2, 0, 0]),
            Err(InvalidPixelCount)
        );
        assert_eq!(
            discard_map_item_data(&[42, 0, 0, 0, 1, 1, 0, 0, 0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(InvalidPixelCount)
        );
    }

    #[test]
    fn validates_types_nbt_lengths_and_maximum_work_without_exposure() {
        use MapDataWireError::*;
        assert_eq!(
            discard_map_item_data(&[42, 4, 0, 1, 1, 34, 0, 0, 0, 0, 0]),
            Ok(())
        );
        assert_eq!(
            discard_map_item_data(&[42, 4, 0, 1, 1, 35, 0, 0, 0, 0, 0]),
            Err(UnknownDecorationType)
        );
        assert_eq!(
            discard_map_item_data(&[42, 4, 0, 1, 0x81, 8]),
            Err(InvalidDecorationCount)
        );
        assert_eq!(
            discard_map_item_data(&[42, 4, 0, 1, 1, 0, 0, 0, 0, 1, 0]),
            Err(InvalidName)
        );
        assert_eq!(discard_map_item_data(&[42, 5, 0, 0, 0]), Err(InvalidScale));
        assert_eq!(
            discard_map_item_data(&[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(InvalidMapId)
        );
        assert_eq!(
            discard_map_item_data(&[0xff, 0xff, 0xff, 0xff, 0x1f]),
            Err(InvalidVarInt)
        );
        assert_eq!(
            discard_map_item_data(&vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
    }
}
