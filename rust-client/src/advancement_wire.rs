//! Receipt-only Java 26.2 (776) Update Advancements (0x82).
//! IDs/layout: mc26-data v0.262.2 packets.json, packet_schema.json and
//! registries.json. Stock icon components audited against the 126 displayed
//! vanilla advancement resources in Mojang's 26.2 client (SHA-1
//! 2dc72797acbc1b63fc16a11c4ac393605f453754). ServerPlayer.tick calls
//! PlayerAdvancements.flushDirty, which emits this packet.
//! Nothing is retained or applied: no names, dates, UI, toast or telemetry.

use crate::{
    network_nbt::{self, NbtError},
    protocol::{decode_varint, DecodeError},
};

pub const UPDATE_ADVANCEMENTS_ID: i32 = 0x82;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_COLLECTION: usize = 4096;
const MAX_WORK_ENTRIES: usize = 65_536;
const MAX_STRING_BYTES: usize = 4096;
const MAX_ITEM_ID: i32 = 1536;
const COMPONENT_TYPES: usize = 111;
const MAX_BANNER_LAYERS: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub enum AdvancementWireError {
    TooLarge,
    Truncated,
    TrailingBytes,
    InvalidVarInt,
    InvalidLength,
    InvalidString,
    InvalidIdentifier,
    InvalidText,
    InvalidIcon,
    InvalidDisplay,
    InvalidComponent,
    UnsupportedIconComponent,
}

/// Validates the complete payload after the packet ID. The caller must
/// enforce Play phase. This supports the five icon component shapes used by
/// stock advancements; unknown unframed additions cannot safely be skipped.
pub fn discard_update_advancements(payload: &[u8]) -> Result<(), AdvancementWireError> {
    use AdvancementWireError::*;
    if payload.len() > MAX_BYTES {
        return Err(TooLarge);
    }
    let mut r = Reader {
        body: payload,
        entries: MAX_WORK_ENTRIES,
    };
    r.byte()?; // reset
    for _ in 0..r.count(MAX_COLLECTION)? {
        r.identifier()?; // advancement ID
        if r.present()? {
            r.identifier()?; // parent
        }
        if r.present()? {
            r.display()?;
        }
        for _ in 0..r.count(MAX_COLLECTION)? {
            for _ in 0..r.count(MAX_COLLECTION)? {
                r.string()?; // one criterion alternative
            }
        }
        r.byte()?; // sendsTelemetryEvent is never acted on.
    }
    for _ in 0..r.count(MAX_COLLECTION)? {
        r.identifier()?; // removed ID
    }
    for _ in 0..r.count(MAX_COLLECTION)? {
        r.identifier()?; // map key
        for _ in 0..r.count(MAX_COLLECTION)? {
            r.string()?; // criterion name
            if r.present()? {
                r.take(8)?; // Instant = signed big-endian epoch milliseconds.
            }
        }
    }
    r.byte()?; // showAdvancements, never acted on.
    if !r.body.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

struct Reader<'a> {
    body: &'a [u8],
    entries: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], AdvancementWireError> {
        let (head, rest) = self
            .body
            .split_at_checked(len)
            .ok_or(AdvancementWireError::Truncated)?;
        self.body = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, AdvancementWireError> {
        Ok(self.take(1)?[0])
    }

    fn present(&mut self) -> Result<bool, AdvancementWireError> {
        // FriendlyByteBuf/Netty's readBoolean treats any nonzero byte as true.
        Ok(self.byte()? != 0)
    }

    fn varint(&mut self) -> Result<i32, AdvancementWireError> {
        let (value, used) = decode_varint(self.body).map_err(|error| match error {
            DecodeError::Incomplete => AdvancementWireError::Truncated,
            DecodeError::Overflow => AdvancementWireError::InvalidVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn length(&mut self, max: usize) -> Result<usize, AdvancementWireError> {
        usize::try_from(self.varint()?)
            .ok()
            .filter(|n| *n <= max)
            .ok_or(AdvancementWireError::InvalidLength)
    }

    fn count(&mut self, max: usize) -> Result<usize, AdvancementWireError> {
        let n = self.length(max.min(self.entries))?;
        self.entries -= n;
        Ok(n)
    }

    fn string(&mut self) -> Result<&'a str, AdvancementWireError> {
        let len = self.length(MAX_STRING_BYTES)?;
        std::str::from_utf8(self.take(len)?).map_err(|_| AdvancementWireError::InvalidString)
    }

    fn identifier(&mut self) -> Result<(), AdvancementWireError> {
        let value = self.string()?;
        let (namespace, path) = value.split_once(':').unwrap_or(("", value));
        let common =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.');
        if path.is_empty()
            || !namespace.bytes().all(common)
            || !path.bytes().all(|b| common(b) || b == b'/')
        {
            return Err(AdvancementWireError::InvalidIdentifier);
        }
        Ok(())
    }

    fn text(&mut self) -> Result<(), AdvancementWireError> {
        use AdvancementWireError::*;
        match self.body.first() {
            Some(8..=10) => {}
            Some(_) => return Err(InvalidText),
            None => return Err(Truncated),
        }
        let (_, used) = network_nbt::decode_prefix(self.body).map_err(|error| match error {
            NbtError::Incomplete => Truncated,
            _ => InvalidText,
        })?;
        self.take(used)?;
        Ok(())
    }

    fn display(&mut self) -> Result<(), AdvancementWireError> {
        use AdvancementWireError::*;
        self.text()?;
        self.text()?;
        self.icon()?;
        if !(0..=2).contains(&self.varint()?) {
            // task/challenge/goal
            return Err(InvalidDisplay);
        }
        let flags = u32::from_be_bytes(self.take(4)?.try_into().map_err(|_| Truncated)?);
        if flags & !7 != 0 {
            // background, toast, hidden
            return Err(InvalidDisplay);
        }
        if flags & 1 != 0 {
            self.identifier()?; // resource texture, never opened
        }
        for value in self.take(8)?.chunks_exact(4) {
            let raw = [value[0], value[1], value[2], value[3]];
            if !f32::from_be_bytes(raw).is_finite() {
                return Err(InvalidDisplay);
            }
        }
        Ok(())
    }

    fn item(&mut self) -> Result<(), AdvancementWireError> {
        if !(0..=MAX_ITEM_ID).contains(&self.varint()?) {
            return Err(AdvancementWireError::InvalidIcon);
        }
        Ok(())
    }

    fn component(&mut self) -> Result<usize, AdvancementWireError> {
        usize::try_from(self.varint()?)
            .ok()
            .filter(|id| *id < COMPONENT_TYPES)
            .ok_or(AdvancementWireError::InvalidComponent)
    }

    fn icon(&mut self) -> Result<(), AdvancementWireError> {
        use AdvancementWireError::*;
        // ItemStackTemplate places the item ID before count, not the optional
        // ItemStack layout used by inventory packets.
        self.item()?;
        if !(1..=99).contains(&self.varint()?) {
            return Err(InvalidIcon);
        }
        let adds = self.count(COMPONENT_TYPES)?;
        let removes = self.count(COMPONENT_TYPES)?;
        let mut seen = [false; COMPONENT_TYPES];
        for _ in 0..adds {
            let id = self.component()?;
            if std::mem::replace(&mut seen[id], true) {
                return Err(InvalidComponent);
            }
            self.added_component(id)?;
        }
        for _ in 0..removes {
            let id = self.component()?;
            if std::mem::replace(&mut seen[id], true) {
                return Err(InvalidComponent);
            }
        }
        Ok(())
    }

    fn added_component(&mut self, id: usize) -> Result<(), AdvancementWireError> {
        use AdvancementWireError::*;
        match id {
            9 => self.text()?, // item_name
            12 => {
                // rarity
                if !(0..=3).contains(&self.varint()?) {
                    return Err(InvalidComponent);
                }
            }
            18 => {
                // tooltip_display: hide tooltip, hidden component IDs
                self.byte()?;
                let mut seen = [false; COMPONENT_TYPES];
                for _ in 0..self.count(COMPONENT_TYPES)? {
                    let id = self.component()?;
                    if std::mem::replace(&mut seen[id], true) {
                        return Err(InvalidComponent);
                    }
                }
            }
            72 => {
                // banner_patterns
                for _ in 0..self.count(MAX_BANNER_LAYERS)? {
                    // Holder stream: zero = inline pattern; positive = registry
                    // index + one. The synchronized registry is not resolved.
                    if self.length(MAX_COLLECTION)? == 0 {
                        self.identifier()?; // asset id
                        self.string()?; // translation key
                    }
                    if !(0..=15).contains(&self.varint()?) {
                        // DyeColor
                        return Err(InvalidComponent);
                    }
                }
            }
            74 => {
                // pot_decorations: up to four item IDs
                for _ in 0..self.count(4)? {
                    self.item()?;
                }
            }
            _ => return Err(UnsupportedIconComponent),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    // Reset; one advancement (ID a) with title A, description B, item ID 1,
    // background texture bg, one criterion k; one removed entry r, progress
    // timestamp for criterion k on a; then show=true. No text is returned.
    const JOIN: &[u8] = b"\x01\x01\x01a\x00\x01\x08\x00\x01A\x08\x00\x01B\x01\x01\x00\x00\x00\x00\x00\x00\x01\x02bg\x00\x00\x00\x00\x00\x00\x00\x00\x01\x01\x01k\x00\x01\x01r\x01\x01a\x01\x01k\x01\x00\x00\x01\x94\x1f\x29\x7c\x00\x01";

    fn with_patch(patch: &[u8]) -> Vec<u8> {
        let mut body = JOIN[..16].to_vec();
        body.extend_from_slice(patch);
        body.extend_from_slice(&JOIN[18..]);
        body
    }

    #[test]
    fn validates_nonempty_exact_stock_join_and_every_strict_prefix() {
        assert_eq!(UPDATE_ADVANCEMENTS_ID, 0x82);
        assert_eq!(discard_update_advancements(JOIN), Ok(()));
        assert_eq!(discard_update_advancements(&[1, 0, 0, 0, 0]), Ok(()));
        // Parent present, display absent, no requirements, telemetry true.
        assert_eq!(
            discard_update_advancements(b"\x01\x01\x01a\x01\x01b\x00\x00\x01\x00\x00\x00"),
            Ok(())
        );
        for cut in 0..JOIN.len() {
            assert!(
                discard_update_advancements(&JOIN[..cut]).is_err(),
                "cut {cut}"
            );
        }
        let mut extra = JOIN.to_vec();
        extra.push(0);
        assert_eq!(
            discard_update_advancements(&extra),
            Err(AdvancementWireError::TrailingBytes)
        );
    }

    #[test]
    fn validates_all_five_stock_icon_component_layouts() {
        // Decorated pot. Four item registry entries.
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 0, 74, 4, 1, 2, 3, 4])),
            Ok(())
        );
        // Ominous banner icon: components may appear in any order under
        // the patch. Flags/dye indices here are synthetic wire samples.
        let mut banner = vec![4, 0, 72, 1, 3, 9, 9];
        banner.extend_from_slice(b"\x08\x00\x01X"); // item name, text
        banner.extend([12, 1, 18, 0, 1, 72]); // rarity, hidden banner patterns
        assert_eq!(discard_update_advancements(&with_patch(&banner)), Ok(()));
        let inline_pattern = b"\x01\x00\x48\x01\x00\x03foo\x03bar\x09";
        assert_eq!(
            discard_update_advancements(&with_patch(inline_pattern)),
            Ok(())
        );
        assert_eq!(
            discard_update_advancements(&with_patch(&[0, 1, 110])),
            Ok(())
        );
    }

    #[test]
    fn malformed_unframed_and_numeric_variants_fail_closed() {
        use AdvancementWireError::*;
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 0, 10])),
            Err(UnsupportedIconComponent)
        );
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 0, 111])),
            Err(InvalidComponent)
        );
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 1, 12, 1, 12])),
            Err(InvalidComponent)
        );
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 0, 12, 4])),
            Err(InvalidComponent)
        );
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 0, 72, 1, 3, 16])),
            Err(InvalidComponent)
        );
        assert_eq!(
            discard_update_advancements(&with_patch(&[1, 0, 74, 5])),
            Err(InvalidLength)
        );
        let mut nan = JOIN.to_vec();
        nan[26..30].copy_from_slice(&f32::NAN.to_be_bytes());
        assert_eq!(discard_update_advancements(&nan), Err(InvalidDisplay));
        let mut unknown_flag = JOIN.to_vec();
        unknown_flag[22] = 0x08;
        assert_eq!(
            discard_update_advancements(&unknown_flag),
            Err(InvalidDisplay)
        );
        assert_eq!(
            discard_update_advancements(&vec![0; MAX_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(
            discard_update_advancements(&[1, 0x81, 0x20]),
            Err(InvalidLength)
        );
        let mut excessive = Vec::new();
        encode_varint((MAX_STRING_BYTES + 1) as i32, &mut excessive);
        let mut invalid_key = vec![1, 1];
        invalid_key.extend(excessive);
        assert_eq!(
            discard_update_advancements(&invalid_key),
            Err(InvalidLength)
        );
    }
}
