//! Receipt-only Java 26.2 / protocol 776 Set Equipment validation.
//! Layout and IDs: mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58,
//! confirmed against Mojang client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754
//! (ClientboundSetEquipmentPacket, EquipmentSlot, ItemStack, DataComponentPatch).
//! Equipment inherits the receipt-only component subset from inventory_wire.
use crate::{
    inventory_wire::{validate_received_stack_prefix, StackReceiptError},
    protocol::{decode_varint, DecodeError},
};

pub const PLAY_SET_EQUIPMENT_ID: i32 = 0x66;

const MAX_PAYLOAD: usize = 64 * 1024;
const SLOT_COUNT: u8 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EquipmentError {
    PayloadLimit,
    Incomplete,
    InvalidVarInt,
    InvalidEntityId,
    InvalidSlot,
    DuplicateSlot,
    TooManySlots,
    InvalidStackCount,
    InvalidItemId,
    InvalidComponentCount,
    InvalidComponentPatch(StackReceiptError),
    UnsupportedComponents,
    TrailingBytes,
}

/// Validate an unframed body, without storing equipment or its entity identity.
/// The low seven bits hold EquipmentSlot.ordinal(), not the EquipmentSlot
/// stream codec's other ID mapping. The top bit means another entry follows.
pub fn validate_set_equipment(payload: &[u8]) -> Result<(), EquipmentError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(EquipmentError::PayloadLimit);
    }
    let mut input = Input(payload);
    if input.varint()? < 0 {
        return Err(EquipmentError::InvalidEntityId);
    }
    let mut slots = 0u8;
    for _ in 0..SLOT_COUNT {
        let packed = input.byte()?;
        let slot = packed & 0x7f;
        if slot >= SLOT_COUNT {
            return Err(EquipmentError::InvalidSlot);
        }
        let bit = 1u8 << slot;
        if slots & bit != 0 {
            return Err(EquipmentError::DuplicateSlot);
        }
        slots |= bit;
        let used = validate_optional_item_stack_prefix(input.0)?;
        input.0 = &input.0[used..];
        if packed & 0x80 == 0 {
            return if input.0.is_empty() {
                Ok(())
            } else {
                Err(EquipmentError::TrailingBytes)
            };
        }
    }
    Err(EquipmentError::TooManySlots)
}

/// Validate exactly one vanilla OPTIONAL_ITEM_STACK prefix from a containing
/// packet, returning consumed bytes, not the item's identity or contents.
/// This is not the length-delimited untrusted variant. Unknown component
/// bodies cannot be skipped and must not be treated as the next field.
pub(crate) fn validate_optional_item_stack_prefix(bytes: &[u8]) -> Result<usize, EquipmentError> {
    validate_received_stack_prefix(bytes)
        .map(<[u8]>::len)
        .map_err(|error| match error {
            StackReceiptError::Incomplete => EquipmentError::Incomplete,
            StackReceiptError::InvalidVarInt => EquipmentError::InvalidVarInt,
            StackReceiptError::InvalidStackCount => EquipmentError::InvalidStackCount,
            StackReceiptError::InvalidItemId => EquipmentError::InvalidItemId,
            StackReceiptError::InvalidComponentCount => EquipmentError::InvalidComponentCount,
            StackReceiptError::UnsupportedComponents => EquipmentError::UnsupportedComponents,
            _ => EquipmentError::InvalidComponentPatch(error),
        })
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn byte(&mut self) -> Result<u8, EquipmentError> {
        let (&value, rest) = self.0.split_first().ok_or(EquipmentError::Incomplete)?;
        self.0 = rest;
        Ok(value)
    }

    fn varint(&mut self) -> Result<i32, EquipmentError> {
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => EquipmentError::Incomplete,
            DecodeError::Overflow => EquipmentError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_components_preserve_alignment_across_equipment_slots() {
        // Entity 42, continuing main hand with exact Iron Sword component patch,
        // then a separate terminal HEAD whose empty item must remain aligned.
        let packet = b"\x66\x2a\x80\x01\xbf\x07\x04\x01\x03\x07\x04\x06\x08\0\x01X\x0b\x01\x08\0\x01L\0\x05\0";
        assert_eq!(validate_set_equipment(&packet[1..]), Ok(()));
        for end in 1..packet.len() {
            assert_eq!(
                validate_set_equipment(&packet[1..end]),
                Err(EquipmentError::Incomplete)
            );
        }
        assert_eq!(
            validate_optional_item_stack_prefix(&[1, 1, 0, 1, 7, 0xff]),
            Ok(5)
        );
    }

    #[test]
    fn exact_mixed_26_2_slots_and_item_tokens() {
        // Entity 42, continuing MAINHAND0 iron sword 959, terminal HEAD5 iron
        // helmet 994. The two vanilla stacks declare empty component patches.
        let packet = b"\x66\x2a\x80\x01\xbf\x07\0\0\x05\x01\xe2\x07\0\0";
        assert_eq!(decode_varint(packet), Ok((PLAY_SET_EQUIPMENT_ID, 1)));
        let body = &packet[1..];
        assert_eq!(validate_set_equipment(body), Ok(()));
        for length in 0..body.len() {
            assert_eq!(
                validate_set_equipment(&body[..length]),
                Err(EquipmentError::Incomplete)
            );
        }
        assert_eq!(validate_set_equipment(b"\x2a\x01\0"), Ok(())); // Empty offhand.
        assert_eq!(
            validate_set_equipment(b"\x2a\x87\0\x86\0\x85\0\x84\0\x83\0\x82\0\x81\0\x00\0"),
            Ok(())
        );
    }

    #[test]
    fn rejects_packed_slot_errors_and_bounded_shape() {
        use EquipmentError::*;
        let cases: &[(&[u8], EquipmentError)] = &[
            (b"\x2a", Incomplete),
            (b"\x2a\x08\0", InvalidSlot),
            (b"\x2a\xff\0", InvalidSlot),
            (b"\x2a\x80\0\0\0", DuplicateSlot),
            (b"\x2a\x80\0", Incomplete),
            (
                b"\x2a\x80\0\x81\0\x82\0\x83\0\x84\0\x85\0\x86\0\x87\0",
                TooManySlots,
            ),
            (b"\x2a\0\0\0", TrailingBytes),
            (b"\xff\xff\xff\xff\x0f\0\0", InvalidEntityId),
            (b"\xff\xff\xff\xff\x10\0\0", InvalidVarInt),
        ];
        for &(payload, error) in cases {
            assert_eq!(validate_set_equipment(payload), Err(error));
        }
        assert_eq!(
            validate_set_equipment(&[0; MAX_PAYLOAD + 1]),
            Err(PayloadLimit)
        );
    }

    #[test]
    fn prefix_consumes_only_the_stack_and_rejects_unknown_components() {
        use EquipmentError::*;
        assert_eq!(validate_optional_item_stack_prefix(&[0, 7]), Ok(1));
        assert_eq!(
            validate_optional_item_stack_prefix(&[1, 0x80, 0x0c, 0, 0, 7]),
            Ok(5)
        ); // ID 1536.
        let cases: &[(&[u8], EquipmentError)] = &[
            (&[0x80, 0], InvalidStackCount),
            (&[0xff, 0xff, 0xff, 0xff, 0x0f], InvalidStackCount),
            (&[100], InvalidStackCount),
            (&[1, 0], InvalidItemId),
            (&[1, 0x81, 0x0c], InvalidItemId),
            (&[1, 1], Incomplete),
            (&[1, 1, 0], Incomplete),
            (&[1, 1, 1, 0, 1], UnsupportedComponents),
            (
                &[1, 1, 0, 1, 111],
                InvalidComponentPatch(StackReceiptError::InvalidComponentId),
            ),
            (
                &[1, 1, 0, 0xff, 0xff, 0xff, 0xff, 0x0f],
                InvalidComponentCount,
            ),
        ];
        for &(stack, error) in cases {
            assert_eq!(validate_optional_item_stack_prefix(stack), Err(error));
        }
    }
}
