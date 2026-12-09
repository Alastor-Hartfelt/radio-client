//! Bounded Java 26.2/776 Block Update and Section Blocks Update field codecs.
//! IDs and container fields: mc26-data v0.262.2; signed section coordinates
//! and local/state packing verified against Mojang's 26.2 client artifact.
//! Parsing is atomic: no world mutation is performed, even for a malformed batch.
use crate::{
    block_registry::BLOCK_STATE_ID_LIMIT,
    protocol::{decode_varint, DecodeError},
};

pub const CLIENTBOUND_BLOCK_UPDATE: i32 = 0x08;
pub const CLIENTBOUND_SECTION_BLOCKS_UPDATE: i32 = 0x54;
const MAX_CHANGES: usize = 16 * 16 * 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockMutation {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub state_id: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BlockUpdateError {
    Truncated,
    MalformedVarInt,
    MalformedVarLong,
    InvalidChangeCount(i32),
    InvalidBlockState(u64),
    NegativeBlockState(i32),
    TrailingBytes,
}

/// Parse the payload after transport framing and packet ID have been removed.
pub fn decode_block_update(mut payload: &[u8]) -> Result<BlockMutation, BlockUpdateError> {
    let pos = take_position(&mut payload)?;
    let state = take_varint(&mut payload)?;
    let state = u64::try_from(state).map_err(|_| BlockUpdateError::NegativeBlockState(state))?;
    let result = BlockMutation {
        x: signed_field(pos, 38, 26),
        y: signed_field(pos, 0, 12),
        z: signed_field(pos, 12, 26),
        state_id: validate_state(state)?,
    };
    if !payload.is_empty() {
        return Err(BlockUpdateError::TrailingBytes);
    }
    Ok(result)
}

/// Parse a bounded ordered batch. Repeated positions, if present, retain
/// their wire order; the caller decides when to apply the complete batch.
pub fn decode_section_blocks_update(
    mut payload: &[u8],
) -> Result<Vec<BlockMutation>, BlockUpdateError> {
    let section = take_position(&mut payload)?;
    let raw_count = take_varint(&mut payload)?;
    let count = usize::try_from(raw_count)
        .ok()
        .filter(|count| *count <= MAX_CHANGES)
        .ok_or(BlockUpdateError::InvalidChangeCount(raw_count))?;
    if count > payload.len() {
        return Err(BlockUpdateError::Truncated);
    }

    let base_x = signed_field(section, 42, 22) * 16;
    let base_y = signed_field(section, 0, 20) * 16;
    let base_z = signed_field(section, 20, 22) * 16;
    let mut changes = Vec::with_capacity(count);
    for _ in 0..count {
        let packed = take_varlong(&mut payload)?;
        let state_id = validate_state(packed >> 12)?;
        changes.push(BlockMutation {
            x: base_x + ((packed >> 8) & 15) as i32,
            y: base_y + (packed & 15) as i32,
            z: base_z + ((packed >> 4) & 15) as i32,
            state_id,
        });
    }
    if !payload.is_empty() {
        return Err(BlockUpdateError::TrailingBytes);
    }
    Ok(changes)
}

fn validate_state(state: u64) -> Result<u32, BlockUpdateError> {
    if state >= u64::from(BLOCK_STATE_ID_LIMIT) {
        Err(BlockUpdateError::InvalidBlockState(state))
    } else {
        Ok(state as u32)
    }
}

fn signed_field(raw: u64, offset: u32, width: u32) -> i32 {
    let shift = 64 - width;
    ((((raw >> offset) << shift) as i64) >> shift) as i32
}

fn take_position(input: &mut &[u8]) -> Result<u64, BlockUpdateError> {
    let bytes: [u8; 8] = input
        .get(..8)
        .ok_or(BlockUpdateError::Truncated)?
        .try_into()
        .map_err(|_| BlockUpdateError::Truncated)?;
    *input = &input[8..];
    Ok(u64::from_be_bytes(bytes))
}

fn take_varint(input: &mut &[u8]) -> Result<i32, BlockUpdateError> {
    let (value, used) = decode_varint(input).map_err(|error| match error {
        DecodeError::Incomplete => BlockUpdateError::Truncated,
        DecodeError::Overflow => BlockUpdateError::MalformedVarInt,
    })?;
    *input = &input[used..];
    Ok(value)
}

fn take_varlong(input: &mut &[u8]) -> Result<u64, BlockUpdateError> {
    let mut value = 0u64;
    for i in 0..10 {
        let byte = *input.get(i).ok_or(BlockUpdateError::Truncated)?;
        // At most one data bit remains in the tenth byte.
        if i == 9 && byte > 1 {
            return Err(BlockUpdateError::MalformedVarLong);
        }
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            *input = &input[i + 1..];
            return Ok(value);
        }
    }
    Err(BlockUpdateError::MalformedVarLong)
}


#[cfg(test)]
mod tests {
    use super::*;

    const SINGLE: &[u8] = b"\xff\xff\xfb\xc0\x00\x12\xcf\xc0\xed\xfc\x01";
    const SECTION: &[u8] = b"\xff\xff\xf8\x00\x00\x3f\xff\xfc\x02\x81\x3e\xe9\xa3\x9b\x3f";

    #[test]
    fn exact_wire_bytes_decode_signed_positions_and_registry_highest() {
        assert_eq!(CLIENTBOUND_BLOCK_UPDATE, 0x08);
        assert_eq!(CLIENTBOUND_SECTION_BLOCKS_UPDATE, 0x54);
        assert_eq!(
            decode_block_update(SINGLE),
            Ok(BlockMutation { x: -17, y: -64, z: 300, state_id: BLOCK_STATE_ID_LIMIT - 1 }),
        );
        assert_eq!(
            decode_section_blocks_update(SECTION),
            Ok(vec![
                BlockMutation { x: -17, y: -63, z: 48, state_id: 1 },
                BlockMutation { x: -31, y: -55, z: 62, state_id: BLOCK_STATE_ID_LIMIT - 1 },
            ]),
        );
        assert_eq!(decode_block_update(b"\xff\xff\xff\xff\xff\xff\xff\xff\x00"),
            Ok(BlockMutation { x: -1, y: -1, z: -1, state_id: 0 }));
    }

    #[test]
    fn validates_boundaries_counts_and_exact_consumption() {
        let mut single = SINGLE.to_vec();
        single[8] = 0xee;
        assert_eq!(decode_block_update(&single), Err(BlockUpdateError::InvalidBlockState(32_366)));
        single[8..].copy_from_slice(&[0, 0, 0]);
        assert_eq!(decode_block_update(&single), Err(BlockUpdateError::TrailingBytes));
        assert_eq!(decode_block_update(&SINGLE[..10]), Err(BlockUpdateError::Truncated));

        let mut section = SECTION[..8].to_vec();
        section.extend_from_slice(b"\x81\x20");
        assert_eq!(decode_section_blocks_update(&section), Err(BlockUpdateError::InvalidChangeCount(4097)));
        section.truncate(8);
        section.extend_from_slice(b"\x01\x80\xc0\x9b\x3f");
        assert_eq!(decode_section_blocks_update(&section), Err(BlockUpdateError::InvalidBlockState(32_366)));
        assert_eq!(decode_section_blocks_update(&SECTION[..SECTION.len()-1]), Err(BlockUpdateError::Truncated));
        let mut section = SECTION.to_vec();
        section.push(0);
        assert_eq!(decode_section_blocks_update(&section), Err(BlockUpdateError::TrailingBytes));
    }

    #[test]
    fn rejects_varlong_overflow_and_does_not_truncate_large_state_ids() {
        let mut section = vec![0; 8];
        section.push(1);
        section.extend([0xff; 9]);
        section.push(2);
        assert_eq!(decode_section_blocks_update(&section), Err(BlockUpdateError::MalformedVarLong));
        section[18] = 1;
        assert_eq!(decode_section_blocks_update(&section), Err(BlockUpdateError::InvalidBlockState((1 << 52) - 1)));
        let last = section.len() - 1;
        section[last] = 0x80;
        assert_eq!(decode_section_blocks_update(&section), Err(BlockUpdateError::MalformedVarLong));
    }

    #[test]
    fn ordered_duplicate_positions_and_empty_batch_are_preserved() {
        let mut section = vec![0; 8];
        section.extend_from_slice(b"\x02\x00\x80\x20");
        let changes = decode_section_blocks_update(&section).unwrap();
        assert_eq!(changes, [
            BlockMutation { x: 0, y: 0, z: 0, state_id: 0 },
            BlockMutation { x: 0, y: 0, z: 0, state_id: 1 },
        ]);
        assert_eq!(decode_section_blocks_update(&[0; 9]), Ok(Vec::new()));
    }
}
