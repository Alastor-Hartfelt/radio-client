//! Bounded inventory packets for synthetic Minecraft 26.2 (protocol 776) fixtures.
//!
//! IDs and layouts checked against `mj41/mc26-data@e8fe67509133c2999aaf40fa810f3b6a4a8c2a58`
//! (`packets.json`, `packet_schema.json`, `docs/protocol.md`). This module
//! deliberately rejects all item component patches, does not validate registry
//! membership, and does not implement container clicks or authorize creative mode.
//! Serverbound encoders return the packet ID separately from the unframed payload.

use crate::protocol::{decode_varint, encode_varint, DecodeError};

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

#[cfg(test)]
mod tests {
    use super::*;

    const STACK: Option<ItemStack> = Some(ItemStack {
        item_id: 300,
        count: 64,
    });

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
