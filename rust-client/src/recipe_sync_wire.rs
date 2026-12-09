//! Receipt-only Java 26.2 (protocol 776) Update Recipes validation.
//! Wire layout: mc26-data v0.262.2 packet_schema.json and registries.json.
//! No recipe data is retained or used to advertise crafting support.
use crate::protocol::{decode_varint, DecodeError};
use std::collections::BTreeSet;

pub const CLIENTBOUND_PLAY: i32 = 0x85;
// Local resource limits, not protocol claims.
const MAX_BYTES: usize = 256 * 1024;
const MAX_ITEM_SETS: usize = 64;
const MAX_RECIPES: usize = 4_096;
const MAX_ITEMS_PER_SET: usize = 1_537;
const MAX_IDENTIFIER_BYTES: usize = 32_767;
const MAX_DISPLAY_DEPTH: usize = 8;
const MAX_DISPLAY_NODES: usize = 16_384;
const MAX_COMPOSITE_CHILDREN: usize = 256;
const MAX_STACK_COUNT: i32 = 99;
const MAX_ITEM_ID: i32 = 1_536;
const MAX_COMPONENT_ID: i32 = 110;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipeSyncError {
    PacketTooLarge,
    Truncated,
    InvalidVarInt,
    InvalidLength,
    InvalidIdentifier,
    DuplicateItemSet,
    InvalidItem,
    InvalidComponent,
    DuplicateRemovedComponent,
    InvalidStackCount,
    DisplayLimit,
    UnsupportedDisplay(i32),
    UnsupportedComponentAdditions,
    TrailingBytes,
}

/// Validate the payload after separating its packet ID, then discard the fields.
/// Includes component-free or removal-only stack displays and bounded composites.
/// Smithing-trim displays and component additions are not decoded; neither is
/// length-delimited in a way that allows their payload to be safely skipped.
pub fn validate_update_recipes(payload: &[u8]) -> Result<(), RecipeSyncError> {
    use RecipeSyncError::*;
    if payload.len() > MAX_BYTES {
        return Err(PacketTooLarge);
    }
    let mut reader = Reader {
        bytes: payload,
        nodes: MAX_DISPLAY_NODES,
    };
    // Borrow map keys only during validation to detect duplicate resources.
    let mut keys = BTreeSet::new();
    for _ in 0..reader.count(MAX_ITEM_SETS)? {
        if !keys.insert(reader.identifier()?) {
            return Err(DuplicateItemSet);
        }
        let count = reader.count(MAX_ITEMS_PER_SET)?;
        reader.items(count)?;
    }
    for _ in 0..reader.count(MAX_RECIPES)? {
        // HolderSet uses zero for a tag; a direct set is length + 1.
        let count = reader.count(MAX_ITEMS_PER_SET + 1)?;
        if count == 0 {
            reader.identifier()?;
        } else {
            reader.items(count - 1)?;
        }
        reader.display(1)?;
    }
    if !reader.bytes.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    nodes: usize,
}
impl<'a> Reader<'a> {
    fn varint(&mut self) -> Result<i32, RecipeSyncError> {
        let (value, used) = decode_varint(self.bytes).map_err(|err| match err {
            DecodeError::Incomplete => RecipeSyncError::Truncated,
            DecodeError::Overflow => RecipeSyncError::InvalidVarInt,
        })?;
        self.bytes = &self.bytes[used..];
        Ok(value)
    }
    fn count(&mut self, max: usize) -> Result<usize, RecipeSyncError> {
        match usize::try_from(self.varint()?) {
            Ok(value) if value <= max => Ok(value),
            _ => Err(RecipeSyncError::InvalidLength),
        }
    }
    fn identifier(&mut self) -> Result<(&'a str, &'a str), RecipeSyncError> {
        use RecipeSyncError::*;
        let len = self.count(MAX_IDENTIFIER_BYTES)?;
        let bytes = self.bytes.get(..len).ok_or(Truncated)?;
        self.bytes = &self.bytes[len..];
        let value = std::str::from_utf8(bytes).map_err(|_| InvalidIdentifier)?;
        let (namespace, path) = value.split_once(':').unwrap_or(("minecraft", value));
        let namespace = if namespace.is_empty() {
            "minecraft"
        } else {
            namespace
        };
        fn resource_byte(byte: u8) -> bool {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        }
        if path.is_empty()
            || !namespace.bytes().all(resource_byte)
            || !path.bytes().all(|byte| resource_byte(byte) || byte == b'/')
        {
            return Err(InvalidIdentifier);
        }
        Ok((namespace, path))
    }
    fn item(&mut self) -> Result<(), RecipeSyncError> {
        if !(0..=MAX_ITEM_ID).contains(&self.varint()?) {
            return Err(RecipeSyncError::InvalidItem);
        }
        Ok(())
    }
    fn items(&mut self, count: usize) -> Result<(), RecipeSyncError> {
        for _ in 0..count {
            self.item()?;
        }
        Ok(())
    }
    fn component(&mut self) -> Result<usize, RecipeSyncError> {
        let id = self.varint()?;
        if !(0..=MAX_COMPONENT_ID).contains(&id) {
            return Err(RecipeSyncError::InvalidComponent);
        }
        Ok(id as usize)
    }
    fn display(&mut self, depth: usize) -> Result<(), RecipeSyncError> {
        use RecipeSyncError::*;
        if depth > MAX_DISPLAY_DEPTH || self.nodes == 0 {
            return Err(DisplayLimit);
        }
        self.nodes -= 1;
        match self.varint()? {
            0 | 1 => {}                    // empty, any_fuel
            2 => self.display(depth + 1)?, // with_any_potion
            3 => {
                self.display(depth + 1)?;
                self.component()?;
            } // only_with_component
            4 => self.item()?,
            5 => self.stack()?,
            6 => {
                self.identifier()?;
            } // tag
            7 | 9 => {
                self.display(depth + 1)?;
                self.display(depth + 1)?;
            } // dyed, with_remainder
            10 => {
                for _ in 0..self.count(MAX_COMPOSITE_CHILDREN)? {
                    self.display(depth + 1)?;
                }
            }
            id => return Err(UnsupportedDisplay(id)),
        }
        Ok(())
    }
    fn stack(&mut self) -> Result<(), RecipeSyncError> {
        use RecipeSyncError::*;
        // SlotDisplay.ItemStack uses item first, unlike the optional inventory slot.
        self.item()?;
        if !(1..=MAX_STACK_COUNT).contains(&self.varint()?) {
            return Err(InvalidStackCount);
        }
        let components = (MAX_COMPONENT_ID + 1) as usize;
        let added = self.count(components)?;
        let removed = self.count(components)?;
        if added != 0 {
            return Err(UnsupportedComponentAdditions);
        }
        let mut seen = [false; (MAX_COMPONENT_ID + 1) as usize];
        for _ in 0..removed {
            let id = self.component()?;
            if seen[id] {
                return Err(DuplicateRemovedComponent);
            }
            seen[id] = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    // Synthetic item-set key plus 26.2 vanilla stone-to-two-stone-slabs.
    const STONE_RECIPE: &[u8] = &[
        1, 11, b't', b'e', b's', b't', b':', b'i', b'n', b'p', b'u', b't', b's', 2, 1, 2, 1, 2, 1,
        5, 0xb7, 2, 2, 0, 0,
    ];

    #[test]
    fn validates_real_stonecutter_vector_and_exact_end() {
        assert_eq!(validate_update_recipes(&[0, 0]), Ok(()));
        assert_eq!(validate_update_recipes(STONE_RECIPE), Ok(()));
        for end in 0..STONE_RECIPE.len() {
            assert_eq!(
                validate_update_recipes(&STONE_RECIPE[..end]),
                Err(RecipeSyncError::Truncated),
                "{end}"
            );
        }
        let mut extra = STONE_RECIPE.to_vec();
        extra.push(0);
        assert_eq!(
            validate_update_recipes(&extra),
            Err(RecipeSyncError::TrailingBytes)
        );
    }

    #[test]
    fn validates_tag_input_composite_and_removal_only_stack() {
        let mut data = vec![0, 1, 0, 9];
        data.extend_from_slice(b"test:base");
        data.extend([10, 4, 0, 1, 7, 4, 1, 2, 6, 8]);
        data.extend_from_slice(b"test:tag");
        data.extend([9, 3, 4, 2, 110, 5, 1, 2, 0, 2, 0, 110]);
        assert_eq!(validate_update_recipes(&data), Ok(()));
        *data.last_mut().unwrap() = 0;
        assert_eq!(
            validate_update_recipes(&data),
            Err(RecipeSyncError::DuplicateRemovedComponent)
        );
        *data.last_mut().unwrap() = 111;
        assert_eq!(
            validate_update_recipes(&data),
            Err(RecipeSyncError::InvalidComponent)
        );
    }

    #[test]
    fn rejects_unhandled_shapes_and_bad_ids() {
        use RecipeSyncError::*;
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 8, 0]),
            Err(UnsupportedDisplay(8))
        );
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 11]),
            Err(UnsupportedDisplay(11))
        );
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 5, 1, 1, 1, 0]),
            Err(UnsupportedComponentAdditions)
        );
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 5, 1, 0, 0, 0]),
            Err(InvalidStackCount)
        );
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 5, 1, 100, 0, 0]),
            Err(InvalidStackCount)
        );
        assert_eq!(
            validate_update_recipes(&[1, 1, b'a', 1, 0x80, 12, 0]),
            Ok(())
        );
        assert_eq!(
            validate_update_recipes(&[1, 1, b'a', 1, 0x81, 12, 0]),
            Err(InvalidItem)
        );
        assert_eq!(
            validate_update_recipes(&[1, 1, b'A', 0, 0]),
            Err(InvalidIdentifier)
        );
        assert_eq!(
            validate_update_recipes(&[1, 1, 0xff, 0, 0]),
            Err(InvalidIdentifier)
        );
        assert_eq!(
            validate_update_recipes(&[0xff, 0xff, 0xff, 0xff, 0x10]),
            Err(InvalidVarInt)
        );
        assert_eq!(
            validate_update_recipes(&[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(InvalidLength)
        );
        let mut duplicate = vec![2, 1, b'x', 0, 11];
        duplicate.extend_from_slice(b"minecraft:x");
        duplicate.extend([0, 0]);
        assert_eq!(validate_update_recipes(&duplicate), Err(DuplicateItemSet));
    }

    #[test]
    fn enforces_packet_and_nested_work_caps() {
        use RecipeSyncError::*;
        assert_eq!(
            validate_update_recipes(&vec![0; MAX_BYTES + 1]),
            Err(PacketTooLarge)
        );
        assert_eq!(validate_update_recipes(&[65]), Err(InvalidLength));
        assert_eq!(
            validate_update_recipes(&[0, 0x81, 0x20]),
            Err(InvalidLength)
        );
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 10, 0x81, 2]),
            Err(InvalidLength)
        );
        let mut depth = vec![0, 1, 2, 1];
        depth.extend(std::iter::repeat_n(2, MAX_DISPLAY_DEPTH - 1));
        depth.push(0);
        assert_eq!(validate_update_recipes(&depth), Ok(()));
        depth.insert(4, 2);
        assert_eq!(validate_update_recipes(&depth), Err(DisplayLimit));
        let mut packet = vec![0];
        let repeats = MAX_DISPLAY_NODES / (MAX_COMPOSITE_CHILDREN + 1) + 1;
        encode_varint(repeats as i32, &mut packet);
        for _ in 0..repeats {
            packet.extend([2, 1, 10]);
            encode_varint(MAX_COMPOSITE_CHILDREN as i32, &mut packet);
            packet.extend(std::iter::repeat_n(0, MAX_COMPOSITE_CHILDREN));
        }
        assert_eq!(validate_update_recipes(&packet), Err(DisplayLimit));
    }
}
