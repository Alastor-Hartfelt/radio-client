//! Receipt-only Java 26.2 (776) Block Event, Play 0x07.
//! IDs and layout: mc26-data v0.262.2 packets.json, packet_schema.json and
//! registries.json. Mojang 26.2 SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754
//! verifies ChestBlockEntity.signalOpenCount -> Level.blockEvent,
//! ServerLevel.runBlockEvents emitting this packet, and readBlockPos,
//! two readUnsignedByte calls and direct block registry decoding.
//! No block or entity state, animations, sounds, or actions are produced.

use crate::protocol::{decode_varint, DecodeError};

pub const BLOCK_EVENT_ID: i32 = 0x07;
const STOCK_BLOCK_TYPES: i32 = 1196;
const FIXED_FIELDS: usize = 8 + 2;

#[derive(Debug, PartialEq, Eq)]
pub enum BlockEventWireError {
    Truncated,
    InvalidVarInt,
    UnknownBlockType,
    TrailingBytes,
}

/// Validates one Play payload after its opcode. All packed position values and
/// both unsigned event parameter bytes are structurally valid; their semantics
/// depend on the stock block-type ID and are deliberately not applied.
pub fn discard_block_event(body: &[u8]) -> Result<(), BlockEventWireError> {
    use BlockEventWireError::*;
    let block = body.get(FIXED_FIELDS..).ok_or(Truncated)?;
    let (id, used) = decode_varint(block).map_err(|error| match error {
        DecodeError::Incomplete => Truncated,
        DecodeError::Overflow => InvalidVarInt,
    })?;
    if !(0..STOCK_BLOCK_TYPES).contains(&id) {
        return Err(UnknownBlockType);
    }
    if used != block.len() {
        return Err(TrailingBytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // BlockPos (-1,-64,-2); Chest signalOpenCount event 1 with 2 viewers;
    // chest block ID 201, encoded as c9 01 (not its block-state ID).
    const CHEST: &[u8] = b"\xff\xff\xff\xff\xff\xff\xef\xc0\x01\x02\xc9\x01";

    #[test]
    fn checks_exact_chest_packet_and_every_truncation() {
        assert_eq!(BLOCK_EVENT_ID, 0x07);
        assert_eq!(discard_block_event(CHEST), Ok(()));
        for cut in 0..CHEST.len() {
            assert_eq!(
                discard_block_event(&CHEST[..cut]),
                Err(BlockEventWireError::Truncated)
            );
        }
        let mut extra = CHEST.to_vec();
        extra.push(0);
        assert_eq!(
            discard_block_event(&extra),
            Err(BlockEventWireError::TrailingBytes)
        );
    }

    #[test]
    fn permits_both_full_byte_params_and_valid_registry_endpoints() {
        assert_eq!(discard_block_event(b"\0\0\0\0\0\0\0\0\xff\xff\x00"), Ok(()));
        assert_eq!(
            discard_block_event(b"\0\0\0\0\0\0\0\0\x00\xff\xab\x09"),
            Ok(())
        ); // 1195
    }

    #[test]
    fn rejects_unknown_negative_or_overflowed_block_types() {
        use BlockEventWireError::*;
        assert_eq!(
            discard_block_event(b"\0\0\0\0\0\0\0\0\0\0\xac\x09"),
            Err(UnknownBlockType)
        );
        assert_eq!(
            discard_block_event(b"\0\0\0\0\0\0\0\0\0\0\xff\xff\xff\xff\x0f"),
            Err(UnknownBlockType)
        );
        assert_eq!(
            discard_block_event(b"\0\0\0\0\0\0\0\0\0\0\xff\xff\xff\xff\x1f"),
            Err(InvalidVarInt)
        );
    }
}
