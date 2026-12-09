//! Bounded inventory packets for synthetic Minecraft 26.2 (protocol 776) fixtures.
//!
//! IDs and layouts checked against `mj41/mc26-data@e8fe67509133c2999aaf40fa810f3b6a4a8c2a58`
//! (`packets.json`, `packet_schema.json`, `docs/protocol.md`). This module
//! keeps editable inventory component-free. Its separate receipt parser validates
//! a bounded subset of component patches without converting them into ItemStack.
//! This module does not implement container clicks or authorize creative mode.
//! Serverbound encoders return the packet ID separately from the unframed payload.

use crate::{
    network_nbt,
    protocol::{decode_varint, encode_varint, DecodeError},
};

pub const CLIENTBOUND_CONTAINER_CONTENT: i32 = 0x12;
pub const CLIENTBOUND_CONTAINER_SLOT: i32 = 0x14;
pub const CLIENTBOUND_CURSOR_ITEM: i32 = 0x60;
pub const CLIENTBOUND_HELD_SLOT: i32 = 0x69;
pub const CLIENTBOUND_PLAYER_INVENTORY: i32 = 0x6c;
pub const SERVERBOUND_SELECT_HOTBAR: i32 = 0x35;
pub const SERVERBOUND_CREATIVE_SLOT: i32 = 0x38;

/// Fixture implementation bounds, not new protocol limits.
pub const MAX_CONTAINER_SLOTS: usize = 128;
pub const MAX_STACK_COUNT: u32 = 99;
const MAX_PAYLOAD_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ItemStack {
    pub item_id: u32,
    pub count: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InventoryPacket {
    Content {
        container_id: i32,
        state_id: i32,
        slots: Vec<Option<ItemStack>>,
        carried: Option<ItemStack>,
    },
    Slot {
        container_id: i32,
        state_id: i32,
        slot: i16,
        stack: Option<ItemStack>,
    },
    Cursor(Option<ItemStack>),
    HeldSlot(u8),
    PlayerInventory {
        slot: i32,
        stack: Option<ItemStack>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryError {
    UnsupportedPacket(i32),
    PayloadTooLarge,
    Incomplete,
    InvalidVarInt,
    TrailingBytes,
    InvalidSlotCount,
    InvalidStackCount,
    InvalidItemId,
    UnsupportedComponents,
    InvalidHotbarSlot,
    InvalidCreativeSlot,
}

/// Decodes one complete inventory packet's fields after its Play packet ID.
/// Container IDs, state IDs, and signed slot numbers are preserved as carried
/// on the wire; their interpretation and ownership belong to the inventory model.
pub fn decode_clientbound(id: i32, fields: &[u8]) -> Result<InventoryPacket, InventoryError> {
    if fields.len() > MAX_PAYLOAD_BYTES {
        return Err(InventoryError::PayloadTooLarge);
    }

    let mut input = Input(fields);
    let packet = match id {
        CLIENTBOUND_CONTAINER_CONTENT => {
            let container_id = input.varint()?;
            let state_id = input.varint()?;
            let count = input.varint()?;
            let count = usize::try_from(count).map_err(|_| InventoryError::InvalidSlotCount)?;
            if count > MAX_CONTAINER_SLOTS {
                return Err(InventoryError::InvalidSlotCount);
            }
            // Every optional stack takes at least one byte, including carried.
            if input.0.len() <= count {
                return Err(InventoryError::Incomplete);
            }
            let slots = (0..count)
                .map(|_| input.stack())
                .collect::<Result<_, _>>()?;
            InventoryPacket::Content {
                container_id,
                state_id,
                slots,
                carried: input.stack()?,
            }
        }
        CLIENTBOUND_CONTAINER_SLOT => InventoryPacket::Slot {
            container_id: input.varint()?,
            state_id: input.varint()?,
            slot: input.short()?,
            stack: input.stack()?,
        },
        CLIENTBOUND_CURSOR_ITEM => InventoryPacket::Cursor(input.stack()?),
        CLIENTBOUND_HELD_SLOT => InventoryPacket::HeldSlot(hotbar(input.varint()?)?),
        CLIENTBOUND_PLAYER_INVENTORY => InventoryPacket::PlayerInventory {
            slot: input.varint()?,
            stack: input.stack()?,
        },
        _ => return Err(InventoryError::UnsupportedPacket(id)),
    };
    if !input.0.is_empty() {
        return Err(InventoryError::TrailingBytes);
    }
    Ok(packet)
}

pub fn encode_select_hotbar(slot: u8) -> Result<(i32, Vec<u8>), InventoryError> {
    let slot = hotbar(i32::from(slot))?;
    Ok((
        SERVERBOUND_SELECT_HOTBAR,
        i16::from(slot).to_be_bytes().to_vec(),
    ))
}

/// Synthetic creative-menu action for player slots 1–45 or signed -1 (drop).
/// A nonempty stack encodes the delimited patch's two zero counts, with no runs.
pub fn encode_creative_slot(
    slot: i16,
    stack: Option<ItemStack>,
) -> Result<(i32, Vec<u8>), InventoryError> {
    if slot != -1 && !(1..=45).contains(&slot) {
        return Err(InventoryError::InvalidCreativeSlot);
    }
    let mut fields = Vec::with_capacity(10);
    fields.extend_from_slice(&slot.to_be_bytes());
    if let Some(stack) = stack {
        if !(1..=MAX_STACK_COUNT).contains(&stack.count) {
            return Err(InventoryError::InvalidStackCount);
        }
        let item_id = i32::try_from(stack.item_id).map_err(|_| InventoryError::InvalidItemId)?;
        if item_id == 0 {
            return Err(InventoryError::InvalidItemId);
        }
        encode_varint(stack.count as i32, &mut fields);
        encode_varint(item_id, &mut fields);
        fields.extend_from_slice(&[0, 0]);
    } else {
        fields.push(0);
    }
    Ok((SERVERBOUND_CREATIVE_SLOT, fields))
}

fn hotbar(slot: i32) -> Result<u8, InventoryError> {
    if !(0..=8).contains(&slot) {
        return Err(InventoryError::InvalidHotbarSlot);
    }
    Ok(slot as u8)
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn varint(&mut self) -> Result<i32, InventoryError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => InventoryError::Incomplete,
            DecodeError::Overflow => InventoryError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn short(&mut self) -> Result<i16, InventoryError> {
        let (bytes, rest) = self
            .0
            .split_at_checked(2)
            .ok_or(InventoryError::Incomplete)?;
        self.0 = rest;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn stack(&mut self) -> Result<Option<ItemStack>, InventoryError> {
        let count = self.varint()?;
        if count <= 0 {
            // Java 26.2's OptionalItemStack treats zero and negative as empty.
            return Ok(None);
        }
        if count as u32 > MAX_STACK_COUNT {
            return Err(InventoryError::InvalidStackCount);
        }
        let item_id = self.varint()?;
        if item_id <= 0 {
            return Err(InventoryError::InvalidItemId);
        }
        let adds = self.varint()?;
        let removals = self.varint()?;
        if adds != 0 || removals != 0 {
            // Do not consume or infer an unknown component layout.
            return Err(InventoryError::UnsupportedComponents);
        }
        Ok(Some(ItemStack {
            item_id: item_id as u32,
            count: count as u32,
        }))
    }
}

// Stock Java 26.2 protocol registry domains from the pinned registries.json.
const RECEIPT_ITEM_COUNT: i32 = 1537;
const COMPONENT_COUNT: i32 = 111;
const MAX_RECEIPT_STACK_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StackReceiptError {
    Incomplete,
    InvalidVarInt,
    InvalidStackCount,
    InvalidItemId,
    InvalidComponentCount,
    InvalidComponentId,
    DuplicateComponent,
    UnsupportedComponents,
    InvalidDamage,
    InvalidText,
    InvalidLoreCount,
}

/// Validate a trusted vanilla OPTIONAL_ITEM_STACK prefix exactly as transmitted.
/// The returned slice includes the complete component patch; no editable
/// ItemStack is produced and no byte in an unknown added component is skipped.
/// This is not the length-delimited untrusted component codec.
pub(crate) fn validate_received_stack_prefix(bytes: &[u8]) -> Result<&[u8], StackReceiptError> {
    use StackReceiptError::*;
    let bounded = &bytes[..bytes.len().min(MAX_RECEIPT_STACK_BYTES)];
    let mut input = ReceiptInput(bounded);
    let count = input.varint()?;
    if count == 0 && bytes.first() == Some(&0) {
        return Ok(&bytes[..1]);
    }
    // Retain the caller's strict canonical empty policy, although the Mojang
    // decoder also consumes negative counts as empty.
    if count <= 0 || count as u32 > MAX_STACK_COUNT {
        return Err(InvalidStackCount);
    }
    if !(1..RECEIPT_ITEM_COUNT).contains(&input.varint()?) {
        return Err(InvalidItemId);
    }
    let add = input.varint()?;
    let remove = input.varint()?;
    if add < 0 || remove < 0 || i64::from(add) + i64::from(remove) > i64::from(COMPONENT_COUNT) {
        return Err(InvalidComponentCount);
    }
    let mut seen = 0u128;
    for _ in 0..add {
        match input.component_id(&mut seen)? {
            3 => {
                // DataComponents.DAMAGE uses the nonnegative VarInt codec.
                if input.varint()? < 0 {
                    return Err(InvalidDamage);
                }
            }
            4 => {}             // UNBREAKABLE is Unit in 26.2, not an old tooltip Boolean.
            6 => input.text()?, // CUSTOM_NAME
            11 => {
                let lines = input.varint()?;
                if !(0..=256).contains(&lines) {
                    return Err(InvalidLoreCount);
                }
                for _ in 0..lines {
                    input.text()?;
                }
            }
            _ => return Err(UnsupportedComponents),
        }
    }
    for _ in 0..remove {
        // Removal is a registry ID alone. No payload codec is required.
        input.component_id(&mut seen)?;
    }
    Ok(&bytes[..bounded.len() - input.0.len()])
}

struct ReceiptInput<'a>(&'a [u8]);

impl ReceiptInput<'_> {
    fn varint(&mut self) -> Result<i32, StackReceiptError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => StackReceiptError::Incomplete,
            DecodeError::Overflow => StackReceiptError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn component_id(&mut self, seen: &mut u128) -> Result<i32, StackReceiptError> {
        let id = self.varint()?;
        if !(0..COMPONENT_COUNT).contains(&id) {
            return Err(StackReceiptError::InvalidComponentId);
        }
        let mask = 1u128 << id;
        if *seen & mask != 0 {
            return Err(StackReceiptError::DuplicateComponent);
        }
        *seen |= mask;
        Ok(id)
    }

    fn text(&mut self) -> Result<(), StackReceiptError> {
        let bounded = &self.0[..self.0.len().min(MAX_TEXT_BYTES)];
        if bounded.is_empty() {
            return Err(StackReceiptError::Incomplete);
        }
        if !matches!(bounded.first(), Some(8..=10)) {
            return Err(StackReceiptError::InvalidText);
        }
        let (_, used) = network_nbt::decode_prefix(bounded).map_err(|err| match err {
            network_nbt::NbtError::Incomplete if self.0.len() <= MAX_TEXT_BYTES => {
                StackReceiptError::Incomplete
            }
            _ => StackReceiptError::InvalidText,
        })?;
        self.0 = &self.0[used..];
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STACK: Option<ItemStack> = Some(ItemStack {
        item_id: 300,
        count: 64,
    });

    #[test]
    fn receipt_preserves_exact_supported_component_bytes_and_stops_before_next_field() {
        const STACK: &[u8] =
            b"\x01\xbf\x07\x04\x01\x03\x07\x04\x06\x08\0\x01X\x0b\x01\x08\0\x01L\0";
        let mut input = STACK.to_vec();
        input.extend([0xff, 0x04]);
        assert_eq!(validate_received_stack_prefix(&input), Ok(STACK));
        for end in 0..STACK.len() {
            assert_eq!(
                validate_received_stack_prefix(&STACK[..end]),
                Err(StackReceiptError::Incomplete)
            );
        }
        // Same valid component stack cannot become the sendable, component-free
        // ItemStack representation used by the existing gameplay fixtures.
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CURSOR_ITEM, STACK),
            Err(InventoryError::UnsupportedComponents)
        );
        let mut content = vec![0, 1, 2, 0];
        content.extend(STACK);
        content.push(0);
        assert_eq!(
            decode_clientbound(CLIENTBOUND_CONTAINER_CONTENT, &content),
            Err(InventoryError::UnsupportedComponents)
        );
    }

    #[test]
    fn unknown_additions_and_invalid_removals_never_desynchronize() {
        use StackReceiptError::*;
        let cases: &[(&[u8], StackReceiptError)] = &[
            (&[1, 1, 1, 0, 1, 0xff], UnsupportedComponents),
            (&[1, 1, 1, 0, 111], InvalidComponentId),
            (&[1, 1, 0, 1, 111], InvalidComponentId),
            (&[1, 1, 0, 2, 110, 110], DuplicateComponent),
            (&[1, 1, 1, 1, 4, 4], DuplicateComponent),
            (&[1, 1, 2, 0, 4, 4], DuplicateComponent),
            (&[1, 1, 111, 1], InvalidComponentCount),
            (
                &[1, 1, 1, 0, 3, 0xff, 0xff, 0xff, 0xff, 0x0f],
                InvalidDamage,
            ),
            (&[1, 1, 1, 0, 11, 0x81, 0x02], InvalidLoreCount),
            (&[1, 1, 1, 0, 6, 8, 0, 1, 0xff], InvalidText),
        ];
        for &(bytes, expected) in cases {
            assert_eq!(validate_received_stack_prefix(bytes), Err(expected));
        }
        assert_eq!(
            validate_received_stack_prefix(&[1, 1, 0, 2, 110, 0, 99]),
            Ok(&[1, 1, 0, 2, 110, 0][..])
        );
        // Exactly 256 lore strings is legal, but a single over-limit text is not.
        let mut lore = vec![1, 1, 1, 0, 11, 0x80, 2];
        for _ in 0..256 {
            lore.extend([8, 0, 0]);
        }
        assert_eq!(validate_received_stack_prefix(&lore), Ok(lore.as_slice()));
        let mut large = vec![1, 1, 1, 0, 6, 8, 0x40, 0];
        large.resize(8 + MAX_TEXT_BYTES, b'x');
        assert_eq!(validate_received_stack_prefix(&large), Err(InvalidText));
    }

    #[test]
    fn decodes_exact_full_content_and_optional_stacks() {
        assert_eq!(
            decode_clientbound(0x12, &[0, 0x81, 1, 2, 0, 64, 0xac, 2, 0, 0, 1, 1, 0, 0]),
            Ok(InventoryPacket::Content {
                container_id: 0,
                state_id: 129,
                slots: vec![None, STACK],
                carried: Some(ItemStack {
                    item_id: 1,
                    count: 1
                }),
            })
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 0, 0]),
            Ok(InventoryPacket::Content {
                container_id: 0,
                state_id: 0,
                slots: vec![],
                carried: None
            })
        );
        assert_eq!(
            decode_clientbound(0x60, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Ok(InventoryPacket::Cursor(None))
        );
    }

    #[test]
    fn decodes_exact_slot_hotbar_and_player_inventory_preserving_signed_values() {
        assert_eq!(
            decode_clientbound(0x14, &[0xff, 0xff, 0xff, 0xff, 0x0f, 7, 0xff, 0xff, 0]),
            Ok(InventoryPacket::Slot {
                container_id: -1,
                state_id: 7,
                slot: -1,
                stack: None
            })
        );
        assert_eq!(
            decode_clientbound(
                0x14,
                &[0xfe, 0xff, 0xff, 0xff, 0x0f, 8, 0xff, 0xfe, 64, 0xac, 2, 0, 0]
            ),
            Ok(InventoryPacket::Slot {
                container_id: -2,
                state_id: 8,
                slot: -2,
                stack: STACK
            })
        );
        assert_eq!(
            decode_clientbound(0x69, &[8]),
            Ok(InventoryPacket::HeldSlot(8))
        );
        assert_eq!(
            decode_clientbound(0x6c, &[0xac, 2, 64, 0xac, 2, 0, 0]),
            Ok(InventoryPacket::PlayerInventory {
                slot: 300,
                stack: STACK
            })
        );
    }

    #[test]
    fn encodes_exact_creative_slot_and_select_packets() {
        assert_eq!(encode_select_hotbar(8), Ok((0x35, vec![0, 8])));
        assert_eq!(
            encode_creative_slot(-1, STACK),
            Ok((0x38, vec![0xff, 0xff, 64, 0xac, 2, 0, 0]))
        );
        assert_eq!(encode_creative_slot(45, None), Ok((0x38, vec![0, 45, 0])));
        for invalid in [-2, 0, 46, i16::MAX] {
            assert_eq!(
                encode_creative_slot(invalid, None),
                Err(InventoryError::InvalidCreativeSlot)
            );
        }
        for count in [0, MAX_STACK_COUNT + 1] {
            assert_eq!(
                encode_creative_slot(1, Some(ItemStack { item_id: 1, count })),
                Err(InventoryError::InvalidStackCount)
            );
        }
        for item_id in [0, i32::MAX as u32 + 1] {
            assert_eq!(
                encode_creative_slot(1, Some(ItemStack { item_id, count: 1 })),
                Err(InventoryError::InvalidItemId)
            );
        }
        assert_eq!(
            encode_select_hotbar(9),
            Err(InventoryError::InvalidHotbarSlot)
        );
    }

    #[test]
    fn rejects_components_bad_lengths_and_unrelated_ids() {
        for fields in [[1, 1, 1, 0], [1, 1, 0, 1]] {
            assert_eq!(
                decode_clientbound(0x60, &fields),
                Err(InventoryError::UnsupportedComponents)
            );
        }
        assert_eq!(
            decode_clientbound(0x60, &[100]),
            Err(InventoryError::InvalidStackCount)
        );
        assert_eq!(
            decode_clientbound(0x60, &[1, 0, 0, 0]),
            Err(InventoryError::InvalidItemId)
        );
        assert_eq!(
            decode_clientbound(0x60, &[1, 1, 0]),
            Err(InventoryError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 0x81, 1]),
            Err(InventoryError::InvalidSlotCount)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(InventoryError::InvalidSlotCount)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0, 0, 1, 0]),
            Err(InventoryError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(0x14, &[0, 0, 0]),
            Err(InventoryError::Incomplete)
        );
        assert_eq!(
            decode_clientbound(0x69, &[9]),
            Err(InventoryError::InvalidHotbarSlot)
        );
        assert_eq!(
            decode_clientbound(0x69, &[0, 0]),
            Err(InventoryError::TrailingBytes)
        );
        assert_eq!(
            decode_clientbound(0x69, &[0x80; 5]),
            Err(InventoryError::InvalidVarInt)
        );
        assert_eq!(
            decode_clientbound(0x12, &[0; MAX_PAYLOAD_BYTES + 1]),
            Err(InventoryError::PayloadTooLarge)
        );
        assert_eq!(
            decode_clientbound(0x35, &[0, 0]),
            Err(InventoryError::UnsupportedPacket(0x35))
        );
    }
}
