//! Receipt-only Java 26.2 (protocol 776) Update Recipes and Recipe Book Add.
//! Official 26.2 artifact SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754
//! confirms PlayerList.placeNewPlayer -> ServerRecipeBook.sendInitialRecipeBook
//! -> ClientboundRecipeBookAddPacket and the notification/highlight flag bits.
//! Wire layout: mc26-data v0.262.2 packet_schema.json and registries.json.
//! Receipt-only callers retain nothing. The isolated owned fixture can
//! track one exact semantic display without advertising general crafting.
use crate::{
    network_nbt,
    protocol::{decode_varint, DecodeError},
};
use std::collections::BTreeSet;

pub const CLIENTBOUND_PLAY: i32 = 0x85;
pub const RECIPE_BOOK_ADD_ID: i32 = 0x4a;
pub const RECIPE_BOOK_REMOVE_ID: i32 = 0x4b;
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
// Stock 26.2 registry IDs from the pinned registries report; the effect list
// count is a local receipt limit, not a claim about the server's codec.
const SUSPICIOUS_STEW_EFFECTS: usize = 53;
const MOB_EFFECT_COUNT: i32 = 40;
const MAX_STEW_EFFECTS: usize = 32;
const MAX_RECIPE_GRID_SIDE: usize = 16;
const MAX_INGREDIENTS: usize = MAX_RECIPE_GRID_SIDE * MAX_RECIPE_GRID_SIDE;
const RECIPE_CATEGORY_COUNT: i32 = 13;
const MAX_TRIM_PATTERN_REFERENCE: i32 = 4096;
const MAX_TRIM_TEXT_BYTES: usize = 16 * 1024;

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
    DuplicateAddedComponent,
    InvalidStackCount,
    DisplayLimit,
    UnsupportedDisplay(i32),
    UnsupportedComponentAdditions,
    InvalidRecipeId,
    DuplicateRecipeId,
    InvalidRecipeGrid,
    UnsupportedRecipeDisplay,
    UnknownRecipeCategory,
    InvalidRecipeFlags,
    InvalidFurnaceFields,
    InvalidTrimPattern,
    InvalidStewEffect,
    InvalidStewDuration,
    TrailingBytes,
}

/// Validate the payload after separating its packet ID, then discard the fields.
/// Includes bounded composites, structurally validated trim patterns, and the
/// verified suspicious stew effects component used by stock recipe results.
/// Other additions are unlength-prefixed and cannot be safely skipped.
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

/// Validates a full unlocked Recipe Book Add packet, including its replace
/// flag. No saved recipe progress, toast, highlight, or craft result is kept.
/// SlotDisplay support is shared with Update Recipes: unverified unframed
/// stack component additions remain fail-closed.
pub fn discard_recipe_book_add(payload: &[u8]) -> Result<(), RecipeSyncError> {
    parse_recipe_book_add(payload, false, None).map(|_| ())
}

// The pinned protocol-776 fixture advertises one shapeless oak log (161),
// an unmodified stack of four oak planks (63), and crafting table (360).
// Do not treat tags, composites, or unrelated displays as authority.
const OWNED_OAK_DISPLAY: &[u8] = &[0, 1, 4, 0xa1, 1, 5, 63, 4, 0, 0, 4, 0xe8, 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FixtureDisplay {
    #[default]
    Absent,
    Unique(i32),
    Ambiguous,
}

struct FixtureAdd {
    display: FixtureDisplay,
    replace: bool,
    tracked_id_present: bool,
}

fn parse_recipe_book_add(
    payload: &[u8],
    retain_fixture_display: bool,
    tracked_id: Option<i32>,
) -> Result<FixtureAdd, RecipeSyncError> {
    use RecipeSyncError::*;
    if payload.len() > MAX_BYTES {
        return Err(PacketTooLarge);
    }
    let mut reader = Reader {
        bytes: payload,
        nodes: MAX_DISPLAY_NODES,
    };
    let count = reader.count(MAX_RECIPES)?;
    let mut seen = BTreeSet::new();
    let mut display = FixtureDisplay::Absent;
    for _ in 0..count {
        let id = reader.varint()?;
        if id < 0 {
            return Err(InvalidRecipeId);
        }
        if !seen.insert(id) {
            return Err(DuplicateRecipeId);
        }
        let before_display = reader.bytes;
        reader.recipe_display()?;
        if retain_fixture_display
            && &before_display[..before_display.len() - reader.bytes.len()] == OWNED_OAK_DISPLAY
        {
            display = match display {
                FixtureDisplay::Absent if id > 0 => FixtureDisplay::Unique(id),
                _ => FixtureDisplay::Ambiguous,
            };
        }
        if reader.varint()? < 0 {
            // optional group: 0 absent; positive value is group+1
            return Err(InvalidRecipeId);
        }
        if !(0..RECIPE_CATEGORY_COUNT).contains(&reader.varint()?) {
            return Err(UnknownRecipeCategory);
        }
        // Optional list of Ingredient holder sets.
        if reader.byte()? != 0 {
            for _ in 0..reader.count(MAX_INGREDIENTS)? {
                reader.item_holder_set()?;
            }
        }
        if reader.byte()? & !0x03 != 0 {
            // notification and highlight
            return Err(InvalidRecipeFlags);
        }
    }
    let replace = reader.byte()? != 0;
    if !reader.bytes.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(FixtureAdd {
        display,
        replace,
        tracked_id_present: tracked_id.is_some_and(|id| seen.contains(&id)),
    })
}

fn parse_recipe_book_remove(payload: &[u8], tracked: Option<i32>) -> Result<bool, RecipeSyncError> {
    use RecipeSyncError::*;
    if payload.len() > MAX_BYTES {
        return Err(PacketTooLarge);
    }
    let mut reader = Reader {
        bytes: payload,
        nodes: 0,
    };
    let mut seen = BTreeSet::new();
    for _ in 0..reader.count(MAX_RECIPES)? {
        let id = reader.varint()?;
        if id < 0 {
            return Err(InvalidRecipeId);
        }
        if !seen.insert(id) {
            return Err(DuplicateRecipeId);
        }
    }
    if !reader.bytes.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(tracked.is_some_and(|id| seen.contains(&id)))
}

pub fn discard_recipe_book_remove(payload: &[u8]) -> Result<(), RecipeSyncError> {
    parse_recipe_book_remove(payload, None).map(|_| ())
}

/// Scoped admission state; independently require the current trusted crafting
/// menu and an intentional fill before emitting anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OwnedOakAuthority(FixtureDisplay);

impl OwnedOakAuthority {
    pub fn active(&self) -> Option<i32> {
        match self.0 {
            FixtureDisplay::Unique(id) => Some(id),
            _ => None,
        }
    }

    pub fn apply_add(&mut self, payload: &[u8]) -> Result<(), RecipeSyncError> {
        use FixtureDisplay::*;
        let add = match parse_recipe_book_add(payload, true, self.active()) {
            Ok(add) => add,
            Err(error) => {
                self.0 = Ambiguous;
                return Err(error);
            }
        };
        self.0 = if add.replace {
            add.display
        } else {
            match (self.0, add.display) {
                (Ambiguous, _) | (_, Ambiguous) => Ambiguous,
                (Absent, next) => next,
                (Unique(old), Absent) if !add.tracked_id_present => Unique(old),
                (Unique(_), Absent) => Absent,
                (Unique(old), Unique(next)) if old == next || add.tracked_id_present => {
                    Unique(next)
                }
                (Unique(_), Unique(_)) => Ambiguous,
            }
        };
        Ok(())
    }

    pub fn apply_remove(&mut self, payload: &[u8]) -> Result<(), RecipeSyncError> {
        match parse_recipe_book_remove(payload, self.active()) {
            Ok(false) => Ok(()),
            Ok(true) => {
                self.0 = FixtureDisplay::Absent;
                Ok(())
            }
            Err(error) => {
                self.0 = FixtureDisplay::Ambiguous;
                Err(error)
            }
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    nodes: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], RecipeSyncError> {
        let (bytes, rest) = self
            .bytes
            .split_at_checked(n)
            .ok_or(RecipeSyncError::Truncated)?;
        self.bytes = rest;
        Ok(bytes)
    }
    fn byte(&mut self) -> Result<u8, RecipeSyncError> {
        Ok(self.take(1)?[0])
    }
    fn item_holder_set(&mut self) -> Result<(), RecipeSyncError> {
        // Zero is a tag; an explicit list encodes the count plus one.
        let count = self.count(MAX_ITEMS_PER_SET + 1)?;
        if count == 0 {
            self.identifier()?;
        } else {
            self.items(count - 1)?;
        }
        Ok(())
    }
    fn recipe_display(&mut self) -> Result<(), RecipeSyncError> {
        use RecipeSyncError::*;
        let slots = match self.varint()? {
            0 => self.count(MAX_INGREDIENTS)? + 2, // shapeless: ingredients, result, station
            1 => {
                let width = self.count(MAX_RECIPE_GRID_SIDE)?;
                let height = self.count(MAX_RECIPE_GRID_SIDE)?;
                let count = self.count(MAX_INGREDIENTS)?;
                if width == 0 || height == 0 || width * height != count {
                    return Err(InvalidRecipeGrid);
                }
                count + 2
            }
            2 => {
                for _ in 0..4 {
                    // ingredient, fuel, result, station
                    self.display(1)?;
                }
                let duration = self.varint()?;
                let raw: [u8; 4] = self.take(4)?.try_into().map_err(|_| Truncated)?;
                let experience = f32::from_be_bytes(raw);
                if duration < 0 || !experience.is_finite() || experience < 0.0 {
                    return Err(InvalidFurnaceFields);
                }
                return Ok(());
            }
            3 => 3, // stonecutter: input, result, station
            4 => 5, // smithing: template, base, addition, result, station
            _ => return Err(UnsupportedRecipeDisplay),
        };
        for _ in 0..slots {
            self.display(1)?;
        }
        Ok(())
    }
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
            8 => {
                self.display(depth + 1)?; // Base
                self.display(depth + 1)?; // Trim material
                self.trim_pattern()?;
            }
            10 => {
                for _ in 0..self.count(MAX_COMPOSITE_CHILDREN)? {
                    self.display(depth + 1)?;
                }
            }
            id => return Err(UnsupportedDisplay(id)),
        }
        Ok(())
    }
    fn trim_pattern(&mut self) -> Result<(), RecipeSyncError> {
        use RecipeSyncError::*;
        // Mojang 26.2 SlotDisplay$SmithingTrimDemoSlotDisplay composes base,
        // material, and TrimPattern.STREAM_CODEC. ByteBufCodecs.holder encodes
        // 0 = inline, positive = dynamic registry index + 1. We do not use or
        // resolve the dynamic reference for any behavior.
        match self.varint()? {
            1..=MAX_TRIM_PATTERN_REFERENCE => return Ok(()),
            0 => {}
            _ => return Err(InvalidTrimPattern),
        }
        // TrimPattern.DIRECT_STREAM_CODEC: asset Identifier, Text, decal BOOL.
        self.identifier()?;
        let bounded = &self.bytes[..self.bytes.len().min(MAX_TRIM_TEXT_BYTES)];
        if bounded.is_empty() {
            return Err(Truncated);
        }
        if !matches!(bounded.first(), Some(8..=10)) {
            return Err(InvalidTrimPattern);
        }
        let (_, consumed) = network_nbt::decode_prefix(bounded).map_err(|err| match err {
            network_nbt::NbtError::Incomplete if self.bytes.len() <= MAX_TRIM_TEXT_BYTES => {
                Truncated
            }
            _ => InvalidTrimPattern,
        })?;
        self.take(consumed)?;
        self.byte()?; // Vanilla BOOL: nonzero means true.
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
        if added + removed > components {
            return Err(InvalidLength);
        }
        let mut seen = [false; (MAX_COMPONENT_ID + 1) as usize];
        for _ in 0..added {
            let id = self.component()?;
            if seen[id] {
                return Err(DuplicateAddedComponent);
            }
            seen[id] = true;
            match id {
                SUSPICIOUS_STEW_EFFECTS => self.stew_effects()?,
                _ => return Err(UnsupportedComponentAdditions),
            }
        }
        for _ in 0..removed {
            let id = self.component()?;
            if seen[id] {
                return Err(DuplicateRemovedComponent);
            }
            seen[id] = true;
        }
        Ok(())
    }
    fn stew_effects(&mut self) -> Result<(), RecipeSyncError> {
        // Mojang 26.2 SuspiciousStewEffects / Entry: list of the stock
        // MobEffect holderRegistry reference (raw zero-based ID), followed
        // by duration VarInt. Validate the reference and a nonnegative
        // duration; nothing is applied, retained, or reflected in the UI.
        for _ in 0..self.count(MAX_STEW_EFFECTS)? {
            if !(0..MOB_EFFECT_COUNT).contains(&self.varint()?) {
                return Err(RecipeSyncError::InvalidStewEffect);
            }
            if self.varint()? < 0 {
                return Err(RecipeSyncError::InvalidStewDuration);
            }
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
        assert_eq!(validate_update_recipes(&[0, 1, 2, 1, 8, 0]), Err(Truncated));
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 11]),
            Err(UnsupportedDisplay(11))
        );
        assert_eq!(
            validate_update_recipes(&[0, 1, 2, 1, 5, 1, 1, 1, 0, 1]),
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

#[cfg(test)]
mod recipe_book_add_tests {
    use super::*;

    // One unlocked oak log -> four planks display, with a crafting station
    // and one explicit item holder set for the input. Replace=true.
    const SIMPLE: &[u8] = &[
        1, 7, 0, 1, 4, 0xa1, 1, 5, 63, 4, 0, 0, 4, 0xe8, 2, 0, 0, 1, 1, 2, 0xa1, 1, 2, 1,
    ];

    #[test]
    fn verifies_nonempty_exact_startup_recipe_through_play() {
        assert_eq!(RECIPE_BOOK_ADD_ID, 0x4a);
        assert_eq!(discard_recipe_book_add(SIMPLE), Ok(()));
        assert_eq!(discard_recipe_book_add(&[0, 1]), Ok(()));
        assert_eq!(
            crate::play::decode_clientbound_packet(0x4a, SIMPLE),
            Ok(crate::play::PlayPacket::IgnoredMetadata),
        );
        for cut in 0..SIMPLE.len() {
            assert_eq!(
                discard_recipe_book_add(&SIMPLE[..cut]),
                Err(RecipeSyncError::Truncated),
                "cut at {cut}",
            );
        }
        let mut trailing = SIMPLE.to_vec();
        trailing.push(0);
        assert_eq!(
            discard_recipe_book_add(&trailing),
            Err(RecipeSyncError::TrailingBytes)
        );
    }

    fn packet_with_display(display: &[u8]) -> Vec<u8> {
        let mut body = vec![1, 3];
        body.extend_from_slice(display);
        body.extend([0, 0, 0, 0, 1]); // group/category/requirements/flags/replace
        body
    }

    #[test]
    fn validates_each_remaining_exact_recipe_display_envelope() {
        let displays = [
            [1, 2, 1, 2, 4, 1, 0, 4, 2, 4, 3].as_slice(), // shaped 2x1
            &[2, 4, 1, 1, 4, 2, 4, 3, 0xc8, 1, 0x3f, 0, 0, 0], // furnace, 200 ticks, xp 0.5
            &[3, 4, 1, 4, 2, 4, 3],                       // stonecutter
            &[4, 4, 1, 4, 2, 4, 3, 4, 4, 4, 5],           // ordinary smithing
        ];
        for display in displays {
            assert_eq!(
                discard_recipe_book_add(&packet_with_display(display)),
                Ok(())
            );
        }
    }

    fn tag(display: &mut Vec<u8>, name: &[u8]) {
        display.extend([6, name.len() as u8]);
        display.extend_from_slice(name);
    }

    // Stock display values independently checked in SHA-1 verified Mojang jar:
    // data/minecraft/recipe/{iron_pickaxe,brick,coast_armor_trim_smithing_template_smithing_trim}.json,
    // ShapedRecipe.display, AbstractCookingRecipe.display and SmithingTrimRecipe.display.
    // Display IDs, optional requirements and flags are a synthetic Book envelope.
    fn stock_shaped_pickaxe() -> Vec<u8> {
        let mut display = vec![1, 3, 3, 9];
        for _ in 0..3 {
            tag(&mut display, b"minecraft:iron_tool_materials");
        }
        for _ in 0..2 {
            // A direct singleton Ingredient becomes a Composite containing Item.
            display.extend([0, 10, 1, 4, 0xce, 7, 0]); // Empty, stick 974, empty.
        }
        display.extend([5, 0xc1, 7, 1, 0, 0, 4, 0xe8, 2]); // Pickaxe 961, table 360.
        display
    }

    fn stock_furnace_brick() -> Vec<u8> {
        let mut display = vec![
            2, 10, 1, 4, 0x9f, 8, 1, // Clay ball 1055, any fuel.
            5, 0x9e, 8, 1, 0, 0, 4, 0xea, 2, // Brick 1054, furnace 362.
            0xc8, 1, // Default smelting duration 200 ticks.
        ];
        display.extend(0.3f32.to_be_bytes());
        display
    }

    fn coast_trim_book(inline_pattern: bool) -> Vec<u8> {
        let mut display = vec![4, 10, 1, 4, 0xb5, 11]; // Smithing, template item 1461.
        tag(&mut display, b"minecraft:trimmable_armor");
        tag(&mut display, b"minecraft:trim_materials");
        display.push(8);
        tag(&mut display, b"minecraft:trimmable_armor");
        tag(&mut display, b"minecraft:trim_materials");
        if inline_pattern {
            display.extend([0, 15]); // Inline TrimPattern, asset.
            display.extend(b"minecraft:coast");
            // The stock description is a translate component, not a flattened string.
            display.extend([10, 8, 0, 9]);
            display.extend(b"translate");
            let description = b"trim_pattern.minecraft.coast";
            display.extend((description.len() as u16).to_be_bytes());
            display.extend(description);
            display.extend([0, 0]); // End compound, decal=false.
        } else {
            display.push(1); // Structural dynamic-reference fixture, not stock Coast ID.
        }
        display.extend([4, 0xef, 10]); // Smithing table 1391.
        display
    }

    #[test]
    fn accepts_mixed_stock_shaped_and_furnace_and_trim_displays_through_play() {
        let displays = [
            stock_shaped_pickaxe(),
            stock_furnace_brick(),
            coast_trim_book(true),
        ];
        let mut body = vec![3];
        for (index, display) in displays.iter().enumerate() {
            body.push(7 + index as u8);
            body.extend(display);
            body.extend([0, [2, 6, 11][index], 0, 0]);
        }
        body.push(1);
        assert_eq!(discard_recipe_book_add(&body), Ok(()));
        assert_eq!(
            crate::play::decode_clientbound_packet(0x4a, &body),
            Ok(crate::play::PlayPacket::IgnoredMetadata)
        );
        for cut in 0..body.len() {
            assert_eq!(
                discard_recipe_book_add(&body[..cut]),
                Err(RecipeSyncError::Truncated),
                "cut {cut}"
            );
        }
        body.push(0);
        assert_eq!(
            discard_recipe_book_add(&body),
            Err(RecipeSyncError::TrailingBytes)
        );
    }

    #[test]
    fn trim_holder_grammar_is_bounded_and_non_executing() {
        use RecipeSyncError::*;
        assert_eq!(
            discard_recipe_book_add(&packet_with_display(&coast_trim_book(false))),
            Ok(())
        );
        let reader = |bytes| Reader {
            bytes,
            nodes: MAX_DISPLAY_NODES,
        };
        assert_eq!(reader(&[8, 0, 1, 1]).display(1), Ok(()));
        assert_eq!(
            reader(&[8, 0, 1, 0x81, 0x20]).display(1),
            Err(InvalidTrimPattern)
        ); // 4097
        assert_eq!(
            reader(&[8, 0, 1, 0, 1, b'a', 3]).display(1),
            Err(InvalidTrimPattern)
        ); // bad NBT Text root
        assert_eq!(
            reader(&[8, 0, 1, 0, 1, b'a', 8, 0, 0]).display(1),
            Err(Truncated)
        ); // no decal bool
        assert_eq!(
            reader(&[8, 0, 0, 1]).display(MAX_DISPLAY_DEPTH),
            Err(DisplayLimit)
        );
        let mut minimal_inline = reader(&[8, 0, 0, 0, 1, b'a', 8, 0, 0, 1, 0x5a]);
        assert_eq!(minimal_inline.display(1), Ok(()));
        assert_eq!(minimal_inline.bytes, &[0x5a], "exact tail alignment");
    }

    // Actual stock display values from Mojang 26.2's checksum-verified
    // data/minecraft/recipe/suspicious_stew_from_allium.json. Seventeen stock
    // recipes use the same result component. The unlock ID/flags are synthetic.
    const ALLIUM_STEW: &[u8] = &[
        1, 14, // One synthetic unlock ID.
        0, 4, // Shapeless, four singleton Composite ingredients.
        10, 1, 4, 0x98, 7, // Bowl (920).
        10, 1, 4, 0x93, 2, // Brown mushroom (275).
        10, 1, 4, 0x94, 2, // Red mushroom (276).
        10, 1, 4, 0x86, 2, // Allium (262).
        5, 0xdb, 10, 1, 1, 0, // Stew (1371), one item, one add, zero removals.
        53, 1, 11, 60, // SuspiciousStewEffects, one entry Fire Resistance (11), 60 ticks.
        4, 0xe8, 2, // Crafting table (360).
        0, 3, 0, 0,
        1, // No group in this envelope; category crafting misc; no requirements; replace.
    ];

    #[test]
    fn accepts_actual_stock_component_layout_through_recipe_book_play_entry() {
        assert_eq!(discard_recipe_book_add(ALLIUM_STEW), Ok(()));
        assert_eq!(
            crate::play::decode_clientbound_packet(RECIPE_BOOK_ADD_ID, ALLIUM_STEW),
            Ok(crate::play::PlayPacket::IgnoredMetadata)
        );
        for cut in 0..ALLIUM_STEW.len() {
            assert_eq!(
                discard_recipe_book_add(&ALLIUM_STEW[..cut]),
                Err(RecipeSyncError::Truncated),
                "cut {cut}"
            );
        }
        let mut extra = ALLIUM_STEW.to_vec();
        extra.push(0);
        assert_eq!(
            discard_recipe_book_add(&extra),
            Err(RecipeSyncError::TrailingBytes)
        );
    }

    #[test]
    fn unsupported_or_malformed_stew_patches_never_skip_or_misalign() {
        use RecipeSyncError::*;
        let stack = |bytes| Reader {
            bytes,
            nodes: MAX_DISPLAY_NODES,
        };
        assert_eq!(stack(&[1, 1, 1, 0, 53, 33]).stack(), Err(InvalidLength));
        assert_eq!(
            stack(&[1, 1, 1, 0, 53, 1, 40, 60]).stack(),
            Err(InvalidStewEffect)
        );
        assert_eq!(
            stack(&[1, 1, 1, 0, 53, 1, 11, 0xff, 0xff, 0xff, 0xff, 0x0f]).stack(),
            Err(InvalidStewDuration)
        );
        assert_eq!(stack(&[1, 1, 1, 0, 53, 1, 11]).stack(), Err(Truncated));
        assert_eq!(
            stack(&[1, 1, 2, 0, 53, 0, 53]).stack(),
            Err(DuplicateAddedComponent)
        );
        assert_eq!(
            stack(&[1, 1, 1, 1, 53, 0, 53]).stack(),
            Err(DuplicateRemovedComponent)
        );
        assert_eq!(
            stack(&[1, 1, 2, 0, 53, 0, 54]).stack(),
            Err(UnsupportedComponentAdditions)
        );
        let mut trailing = stack(&[1, 1, 1, 1, 53, 2, 0, 1, 39, 2, 54, 0x5a]);
        assert_eq!(trailing.stack(), Ok(()));
        assert_eq!(trailing.bytes, &[0x5a]);
    }

    #[test]
    fn fails_closed_for_unverified_or_malformed_data() {
        use RecipeSyncError::*;
        for (display, error) in [
            ([5].as_slice(), UnsupportedRecipeDisplay),
            (&[1, 2, 2, 3], InvalidRecipeGrid),
            (&[4, 11], UnsupportedDisplay(11)),
            (&[3, 5, 1, 1, 1, 0, 1], UnsupportedComponentAdditions),
            (&[2, 0, 0, 0, 0, 1, 0x7f, 0xc0, 0, 0], InvalidFurnaceFields),
        ] {
            assert_eq!(
                discard_recipe_book_add(&packet_with_display(display)),
                Err(error)
            );
        }
        let mut bad = SIMPLE.to_vec();
        bad[16] = 13;
        assert_eq!(discard_recipe_book_add(&bad), Err(UnknownRecipeCategory));
        bad[16] = 0;
        bad[22] = 0x80;
        assert_eq!(discard_recipe_book_add(&bad), Err(InvalidRecipeFlags));

        let mut duplicate = vec![2];
        duplicate.extend_from_slice(&SIMPLE[1..SIMPLE.len() - 1]);
        duplicate.extend_from_slice(&SIMPLE[1..]);
        assert_eq!(discard_recipe_book_add(&duplicate), Err(DuplicateRecipeId));
        assert_eq!(discard_recipe_book_add(&[0x81, 0x20]), Err(InvalidLength)); // 4097 entries
    }
}

#[cfg(test)]
mod fixture_recipe_lifecycle_tests {
    use super::*;
    use crate::protocol::encode_varint;

    fn entry(station: i32, count: i32) -> Vec<u8> {
        let mut data = Vec::new();
        for v in [0, 1, 4, 161, 5, 63, count, 0, 0, 4, station] {
            encode_varint(v, &mut data);
        }
        data
    }

    fn add(entries: &[(i32, Vec<u8>)], replace: bool) -> Vec<u8> {
        let mut data = Vec::new();
        encode_varint(entries.len() as i32, &mut data);
        for (id, recipe) in entries {
            encode_varint(*id, &mut data);
            data.extend(recipe);
            data.extend([0, 0, 0, 0]); // optional group and ingredients absent; no flags
        }
        data.push(u8::from(replace));
        data
    }

    #[test]
    fn stock_remove_vector_revokes_only_a_matching_selected_id() {
        // From the pinned Minestom protocol 776 native serializer: two
        // Java display IDs, one single-byte VarInt and one multi-byte.
        let removal = [0x02, 0x67, 0xb4, 0x02];
        assert_eq!(RECIPE_BOOK_REMOVE_ID, 0x4b);
        assert_eq!(discard_recipe_book_remove(&removal), Ok(()));
        for (id, expected) in [(103, None), (308, None), (309, Some(309))] {
            let mut led = OwnedOakAuthority::default();
            led.apply_add(&add(&[(7, entry(360, 1)), (id, entry(360, 4))], true))
                .unwrap();
            assert_eq!(led.active(), Some(id));
            led.apply_remove(&removal).unwrap();
            assert_eq!(led.active(), expected);
        }
    }

    #[test]
    fn a_redefinition_replaces_the_prior_semantics() {
        let mut led = OwnedOakAuthority::default();
        led.apply_add(&add(&[(308, entry(360, 4))], true)).unwrap();
        led.apply_add(&add(&[(7, entry(360, 1))], false)).unwrap();
        assert_eq!(led.active(), Some(308));
        led.apply_add(&add(&[(308, entry(361, 4))], false)).unwrap();
        assert_eq!(led.active(), None);
    }

    #[test]
    fn ambiguity_and_malformed_packets_are_closed_until_clean_replace() {
        let mut led = OwnedOakAuthority::default();
        led.apply_add(&add(&[(103, entry(360, 4)), (308, entry(360, 4))], true))
            .unwrap();
        led.apply_add(&add(&[(308, entry(360, 4))], false)).unwrap();
        assert_eq!(led.active(), None);
        led.apply_add(&add(&[(308, entry(360, 4))], true)).unwrap();
        assert_eq!(led.active(), Some(308));
        assert_eq!(
            led.apply_remove(&[1, 0xb4]),
            Err(RecipeSyncError::Truncated)
        );
        assert_eq!(led.active(), None);
        assert_eq!(
            discard_recipe_book_remove(&[2, 7, 7]),
            Err(RecipeSyncError::DuplicateRecipeId)
        );
        assert_eq!(
            discard_recipe_book_remove(&[0, 7]),
            Err(RecipeSyncError::TrailingBytes)
        );
        led.apply_add(&add(&[(0, entry(360, 4))], true)).unwrap();
        assert_eq!(led.active(), None);
    }
}
