//! Receipt-only Java 26.2 / protocol 776 Set Equipment validation.
//! Layout and IDs: mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58,
//! confirmed against Mojang client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754
//! (ClientboundSetEquipmentPacket, EquipmentSlot, ItemStack, DataComponentPatch).
//! We deliberately accept only canonical empty and component-free item stacks.
use crate::{
    inventory_wire::MAX_STACK_COUNT,
    protocol::{decode_varint, DecodeError},
};

pub const PLAY_SET_EQUIPMENT_ID: i32 = 0x66;

const MAX_PAYLOAD: usize = 1024;
const SLOT_COUNT: u8 = 8;
// The stock 26.2 registry is dense 0..=1536; air (0) is not a nonempty stack.
const ITEM_COUNT: i32 = 1537;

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
    let mut input = Input(bytes);
    let count = input.varint()?;
    if count == 0 && bytes.first() == Some(&0) {
        return Ok(1);
    }
    // Mojang decodes negative counts as empty; reject these and overlong zero
    // explicitly in this strict subset. Use the current client stack bound.
    if count <= 0 || count as u32 > MAX_STACK_COUNT {
        return Err(EquipmentError::InvalidStackCount);
    }
    if !(1..ITEM_COUNT).contains(&input.varint()?) {
        return Err(EquipmentError::InvalidItemId);
    }
    let added = input.varint()?;
    let removed = input.varint()?;
    if added < 0 || removed < 0 {
        return Err(EquipmentError::InvalidComponentCount);
    }
    if added != 0 || removed != 0 {
        return Err(EquipmentError::UnsupportedComponents);
    }
    Ok(bytes.len() - input.0.len())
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
            (&[1, 1, 1, 0], UnsupportedComponents),
            (&[1, 1, 0, 1, 7], UnsupportedComponents),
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
