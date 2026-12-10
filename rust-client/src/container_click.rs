//! Bounded Minecraft 26.2 (protocol 776) fixture Container Click encoders.
//! No component patches, general click actions, UI, or server I/O.
//!
//! Layout checked against the `mj41/mc26-data` v0.262.2 wire extraction at
//! `e8fe67509133c2999aaf40fa810f3b6a4a8c2a58` and against the official 26.2
//! server jar's HashedStack, HashedPatchMap, ContainerInput, and container
//! click codec bootstrap constants (823e2250d24b3ddac457a60c92a6a941943fcd6a).
//! The returned tuple separates the Play packet ID from unframed fields.

use crate::{
    client_inventory::MAX_CONTAINER_REVISION,
    inventory_wire::{ItemStack, MAX_STACK_COUNT},
    protocol::encode_varint,
};

pub const SERVERBOUND_CONTAINER_CLICK: i32 = 0x12;
const PLAYER_CONTAINER_ID: i32 = 0;
const PICKUP: i32 = 0;
const SWAP: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerClickError {
    InvalidContainer,
    InvalidRevision,
    InvalidSlot,
    InvalidHotbarButton,
    SameSlot,
    InvalidItemId,
    InvalidStackCount,
}

/// Primary pickup of slot 0 in a crafting table, from an empty cursor, for
/// a verified recipe with exactly one occupied grid slot containing one
/// ingredient and no crafting remainder. The caller checks these conditions.
///
/// The checksum-verified Mojang 26.2 client (2dc72797acbc1b63fc16a11c4ac393605f453754)
/// takes all of the result, calls ResultSlot.onTake for the input, then diffs
/// slot stacks and hashes post-click carried. The two emptied slots get
/// absent HashedStacks, and component-free result on cursor gets an empty patch.
/// These predictions are packet fields, not changes to the inventory.
pub(crate) fn encode_single_input_result_pickup(
    container_id: i32,
    state_id: i32,
    input_slot: u8,
    output: ItemStack,
) -> Result<(i32, Vec<u8>), ContainerClickError> {
    if container_id <= 0 {
        return Err(ContainerClickError::InvalidContainer);
    }
    if !(0..=MAX_CONTAINER_REVISION).contains(&state_id) {
        return Err(ContainerClickError::InvalidRevision);
    }
    if !(1..=9).contains(&input_slot) {
        return Err(ContainerClickError::InvalidSlot);
    }
    validate_hashed_stack(output)?;

    let mut fields = Vec::with_capacity(30);
    encode_varint(container_id, &mut fields);
    encode_varint(state_id, &mut fields);
    fields.extend_from_slice(&[0, 0, 0]); // result slot i16 BE; primary button i8
    encode_varint(PICKUP, &mut fields);
    encode_varint(2, &mut fields);
    for slot in [0, i16::from(input_slot)] {
        fields.extend_from_slice(&slot.to_be_bytes());
        append_hashed_stack(None, &mut fields);
    }
    append_hashed_stack(Some(output), &mut fields);
    Ok((SERVERBOUND_CONTAINER_CLICK, fields))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HotbarButton {
    One = 0,
    Two = 1,
    Three = 2,
    Four = 3,
    Five = 4,
    Six = 5,
    Seven = 6,
    Eight = 7,
    Nine = 8,
}

impl TryFrom<u8> for HotbarButton {
    type Error = ContainerClickError;

    /// Convert the wire button/logical hotbar index, not the visible key label.
    fn try_from(index: u8) -> Result<Self, Self::Error> {
        Ok(match index {
            0 => Self::One,
            1 => Self::Two,
            2 => Self::Three,
            3 => Self::Four,
            4 => Self::Five,
            5 => Self::Six,
            6 => Self::Seven,
            7 => Self::Eight,
            8 => Self::Nine,
            _ => return Err(ContainerClickError::InvalidHotbarButton),
        })
    }
}

impl HotbarButton {
    pub fn menu_slot(self) -> i16 {
        36 + self as i16
    }
}

/// Wire indices 9..=35 in the standard player menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageSlot(i16);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerMenuSlot {
    Storage(StorageSlot),
    Hotbar(HotbarButton),
}

impl TryFrom<i16> for PlayerMenuSlot {
    type Error = ContainerClickError;

    fn try_from(wire_id: i16) -> Result<Self, Self::Error> {
        match wire_id {
            9..=35 => Ok(Self::Storage(StorageSlot(wire_id))),
            36..=44 => Ok(Self::Hotbar(HotbarButton::try_from((wire_id - 36) as u8)?)),
            _ => Err(ContainerClickError::InvalidSlot),
        }
    }
}

impl PlayerMenuSlot {
    pub fn wire_id(self) -> i16 {
        match self {
            Self::Storage(StorageSlot(index)) => index,
            Self::Hotbar(button) => button.menu_slot(),
        }
    }
}

/// Compute the predicted entries for swapping two ordinary player-menu slots.
/// All three input stacks must come from a single current, component-free menu
/// state; this function does not establish that the revision is still current
/// or that the server accepts the action. Cursor contents are unchanged.
pub fn encode_hotbar_swap(
    state_id: i32,
    source: PlayerMenuSlot,
    button: HotbarButton,
    source_stack: Option<ItemStack>,
    hotbar_stack: Option<ItemStack>,
    carried: Option<ItemStack>,
) -> Result<(i32, Vec<u8>), ContainerClickError> {
    if !(0..=MAX_CONTAINER_REVISION).contains(&state_id) {
        return Err(ContainerClickError::InvalidRevision);
    }
    let source = source.wire_id();
    let target = button.menu_slot();
    if source == target {
        return Err(ContainerClickError::SameSlot);
    }
    for stack in [source_stack, hotbar_stack, carried].into_iter().flatten() {
        validate_hashed_stack(stack)?;
    }

    let mut fields = Vec::with_capacity(40);
    encode_varint(PLAYER_CONTAINER_ID, &mut fields);
    encode_varint(state_id, &mut fields);
    fields.extend_from_slice(&source.to_be_bytes());
    fields.push(button as u8);
    encode_varint(SWAP, &mut fields);

    if source_stack == hotbar_stack {
        encode_varint(0, &mut fields);
    } else {
        encode_varint(2, &mut fields);
        let mut changed = [(source, hotbar_stack), (target, source_stack)];
        changed.sort_unstable_by_key(|(slot, _)| *slot);
        for (slot, stack) in changed {
            fields.extend_from_slice(&slot.to_be_bytes());
            append_hashed_stack(stack, &mut fields);
        }
    }
    append_hashed_stack(carried, &mut fields);
    Ok((SERVERBOUND_CONTAINER_CLICK, fields))
}

/// One primary click into a verified empty owned crafting storage slot.
/// These predicted fields never alter the client snapshot.
pub(crate) fn encode_craft_storage(
    plan: &crate::craft_storage::CraftStoragePlan,
) -> (i32, Vec<u8>) {
    let (container, revision, slot, stack) = plan.click_fields();
    let slot_bytes = (slot as i16).to_be_bytes(); // Validated owned 10..=45.
    let mut fields = Vec::with_capacity(23);
    encode_varint(container, &mut fields);
    encode_varint(revision, &mut fields);
    fields.extend_from_slice(&slot_bytes);
    fields.push(0); // primary button
    encode_varint(PICKUP, &mut fields);
    encode_varint(1, &mut fields); // exactly one changed slot
    fields.extend_from_slice(&slot_bytes);
    append_hashed_stack(Some(stack), &mut fields);
    append_hashed_stack(None, &mut fields); // predicted empty cursor
    (SERVERBOUND_CONTAINER_CLICK, fields)
}

fn validate_hashed_stack(stack: ItemStack) -> Result<(), ContainerClickError> {
    if !(1..=i32::MAX as u32).contains(&stack.item_id) {
        return Err(ContainerClickError::InvalidItemId);
    }
    if !(1..=MAX_STACK_COUNT).contains(&stack.count) {
        return Err(ContainerClickError::InvalidStackCount);
    }
    Ok(())
}

fn append_hashed_stack(stack: Option<ItemStack>, fields: &mut Vec<u8>) {
    match stack {
        None => fields.push(0),
        Some(stack) => {
            fields.push(1);
            encode_varint(stack.item_id as i32, fields);
            encode_varint(stack.count as i32, fields);
            // Empty added-component hash map and removed-component list.
            fields.extend_from_slice(&[0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_primary_result_pickup_fields_and_domains() {
        let output = ItemStack {
            item_id: 63,
            count: 4,
        };
        assert_eq!(
            encode_single_input_result_pickup(2, 2, 5, output),
            Ok((
                0x12,
                vec![2, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 5, 0, 1, 63, 4, 0, 0]
            ))
        );
        assert_eq!(
            encode_single_input_result_pickup(128, 300, 9, output),
            Ok((
                0x12,
                vec![0x80, 1, 0xac, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 9, 0, 1, 63, 4, 0, 0]
            ))
        );
        for id in [-1, 0] {
            assert_eq!(
                encode_single_input_result_pickup(id, 2, 5, output),
                Err(ContainerClickError::InvalidContainer)
            );
        }
        for revision in [-1, MAX_CONTAINER_REVISION + 1] {
            assert_eq!(
                encode_single_input_result_pickup(2, revision, 5, output),
                Err(ContainerClickError::InvalidRevision)
            );
        }
        for slot in [0, 10, u8::MAX] {
            assert_eq!(
                encode_single_input_result_pickup(2, 2, slot, output),
                Err(ContainerClickError::InvalidSlot)
            );
        }
        assert_eq!(
            encode_single_input_result_pickup(2, 2, 5, ItemStack { count: 0, ..output }),
            Err(ContainerClickError::InvalidStackCount)
        );
    }

    const STONE: Option<ItemStack> = Some(ItemStack {
        item_id: 300,
        count: 64,
    });
    const OTHER: Option<ItemStack> = Some(ItemStack {
        item_id: 9,
        count: 4,
    });

    #[test]
    fn literal_wire_empty_and_one_stack_swap() {
        let storage = PlayerMenuSlot::try_from(9).unwrap();
        assert_eq!(
            encode_hotbar_swap(0, storage, HotbarButton::One, None, None, None),
            Ok((0x12, vec![0, 0, 0, 9, 0, 2, 0, 0]))
        );
        assert_eq!(
            encode_hotbar_swap(300, storage, HotbarButton::Nine, STONE, None, None),
            Ok((
                0x12,
                vec![0, 0xac, 2, 0, 9, 8, 2, 2, 0, 9, 0, 0, 44, 1, 0xac, 2, 64, 0, 0, 0]
            ))
        );
    }

    #[test]
    fn literal_wire_reverse_hotbar_swap_and_nonempty_carried() {
        assert_eq!(
            encode_hotbar_swap(
                0x7fff,
                PlayerMenuSlot::Hotbar(HotbarButton::Nine),
                HotbarButton::One,
                STONE,
                OTHER,
                OTHER
            ),
            Ok((
                0x12,
                vec![
                    0, 0xff, 0xff, 1, 0, 44, 0, 2, 2, 0, 36, 1, 0xac, 2, 64, 0, 0, 0, 44, 1, 9, 4,
                    0, 0, 1, 9, 4, 0, 0,
                ]
            ))
        );
        // Equal authoritative input stacks need no map records.
        assert_eq!(
            encode_hotbar_swap(
                1,
                PlayerMenuSlot::try_from(35).unwrap(),
                HotbarButton::Three,
                STONE,
                STONE,
                OTHER
            ),
            Ok((0x12, vec![0, 1, 0, 35, 2, 2, 0, 1, 9, 4, 0, 0]))
        );
    }

    #[test]
    fn enforces_revision_domains_and_rejects_unsupported_slots() {
        for slot in [-999, -1, 0, 8, 45, 46, i16::MAX] {
            assert_eq!(
                PlayerMenuSlot::try_from(slot),
                Err(ContainerClickError::InvalidSlot)
            );
        }
        for button in [9, 40, u8::MAX] {
            assert_eq!(
                HotbarButton::try_from(button),
                Err(ContainerClickError::InvalidHotbarButton)
            );
        }
        for revision in [-1, 0x8000, i32::MAX] {
            assert_eq!(
                encode_hotbar_swap(
                    revision,
                    PlayerMenuSlot::try_from(9).unwrap(),
                    HotbarButton::One,
                    None,
                    None,
                    None
                ),
                Err(ContainerClickError::InvalidRevision)
            );
        }
        assert_eq!(
            encode_hotbar_swap(
                0,
                PlayerMenuSlot::Hotbar(HotbarButton::One),
                HotbarButton::One,
                None,
                None,
                None
            ),
            Err(ContainerClickError::SameSlot)
        );
    }

    #[test]
    fn rejects_invalid_stacks_even_if_they_would_not_generate_entries() {
        let source = PlayerMenuSlot::try_from(9).unwrap();
        for (bad, error) in [
            (
                ItemStack {
                    item_id: 0,
                    count: 1,
                },
                ContainerClickError::InvalidItemId,
            ),
            (
                ItemStack {
                    item_id: i32::MAX as u32 + 1,
                    count: 1,
                },
                ContainerClickError::InvalidItemId,
            ),
            (
                ItemStack {
                    item_id: 1,
                    count: 0,
                },
                ContainerClickError::InvalidStackCount,
            ),
            (
                ItemStack {
                    item_id: 1,
                    count: MAX_STACK_COUNT + 1,
                },
                ContainerClickError::InvalidStackCount,
            ),
        ] {
            assert_eq!(
                encode_hotbar_swap(0, source, HotbarButton::One, Some(bad), Some(bad), None),
                Err(error)
            );
            assert_eq!(
                encode_hotbar_swap(0, source, HotbarButton::One, None, None, Some(bad)),
                Err(error)
            );
        }
    }
}
