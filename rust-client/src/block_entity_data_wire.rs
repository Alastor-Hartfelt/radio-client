//! Receipt-only Java 26.2 (776) standalone Block Entity Data 0x06.
//! Packet ID/layout and registry: mc26-data v0.262.2 packets.json,
//! packet_schema.json and registries.json. Mojang's exact 26.2 artifact
//! (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754) selects
//! TRUSTED_COMPOUND_TAG for this packet; ChunkHolder.broadcastBlockEntity
//! sends stock BlockEntity.getUpdatePacket results to tracking clients.
//! No coordinates, block entity data, labels, actions or state are returned.

use crate::{
    network_nbt::{self, NbtError},
    protocol::{decode_varint, DecodeError},
};

pub const BLOCK_ENTITY_DATA_ID: i32 = 0x06;

const BLOCK_ENTITY_TYPE_COUNT: i32 = 49;
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum BlockEntityDataError {
    TooLarge,
    Truncated,
    InvalidVarInt,
    UnknownBlockEntityType,
    InvalidCompound,
    TrailingBytes,
}

/// Validates one standalone packet payload after its ID. This is not the
/// chunk record format: TAG_End is not a legal root for this compound codec.
/// The caller must enforce the Play phase and discard successfully parsed data.
pub fn discard_block_entity_data(body: &[u8]) -> Result<(), BlockEntityDataError> {
    use BlockEntityDataError::*;
    if body.len() > MAX_BODY_BYTES {
        return Err(TooLarge);
    }
    // Packed BlockPos occupies exactly eight bytes, and all XYZ bit patterns
    // are structurally valid. This code doesn't project a world location.
    let fields = body.get(8..).ok_or(Truncated)?;
    let (kind, used) = decode_varint(fields).map_err(|error| match error {
        DecodeError::Incomplete => Truncated,
        DecodeError::Overflow => InvalidVarInt,
    })?;
    if !(0..BLOCK_ENTITY_TYPE_COUNT).contains(&kind) {
        return Err(UnknownBlockEntityType);
    }
    let compound = &fields[used..];
    match compound.first() {
        Some(10) => {}
        None => return Err(Truncated),
        Some(_) => return Err(InvalidCompound),
    }
    // Anonymous, allocation-free shared scan with the existing depth/tag
    // budgets (64 levels and 65,536 tags); no semantic tag reads.
    let (_, bytes) = network_nbt::decode_prefix(compound).map_err(|error| match error {
        NbtError::Incomplete => Truncated,
        _ => InvalidCompound,
    })?;
    if bytes != compound.len() {
        return Err(TrailingBytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // BlockPos (-1, -64, -2), stock Sign type 7, and one arbitrary synthetic
    // string entry. We check the structure, never interpret the entry.
    const SIGN: &[u8] = b"\xff\xff\xff\xff\xff\xff\xef\xc0\x07\x0a\x08\x00\x01x\x00\x02Hi\x00";
    const PREFIX: [u8; 8] = [0; 8];

    fn body(tail: &[u8]) -> Vec<u8> {
        let mut fields = PREFIX.to_vec();
        fields.extend_from_slice(tail);
        fields
    }

    #[test]
    fn verifies_signed_position_and_exact_compound_without_retaining_it() {
        assert_eq!(BLOCK_ENTITY_DATA_ID, 0x06);
        assert_eq!(discard_block_entity_data(SIGN), Ok(()));
        assert_eq!(discard_block_entity_data(&body(&[0, 10, 0])), Ok(()));
        assert_eq!(discard_block_entity_data(&body(&[48, 10, 0])), Ok(()));
        for cut in 0..SIGN.len() {
            assert_eq!(
                discard_block_entity_data(&SIGN[..cut]),
                Err(BlockEntityDataError::Truncated),
                "cut {cut}",
            );
        }
        let mut extra = SIGN.to_vec();
        extra.push(0);
        assert_eq!(
            discard_block_entity_data(&extra),
            Err(BlockEntityDataError::TrailingBytes)
        );
    }

    #[test]
    fn refuses_unknown_registry_ids_and_noncompound_network_nbt() {
        use BlockEntityDataError::*;
        assert_eq!(
            discard_block_entity_data(&body(&[49, 10, 0])),
            Err(UnknownBlockEntityType)
        );
        assert_eq!(
            discard_block_entity_data(&body(&[0xff, 0xff, 0xff, 0xff, 0x0f])),
            Err(UnknownBlockEntityType)
        );
        assert_eq!(
            discard_block_entity_data(&body(&[0xff, 0xff, 0xff, 0xff, 0x1f])),
            Err(InvalidVarInt)
        );
        assert_eq!(
            discard_block_entity_data(&body(&[7, 0])),
            Err(InvalidCompound)
        );
        assert_eq!(
            discard_block_entity_data(&body(&[7, 8, 0, 0])),
            Err(InvalidCompound)
        );
        assert_eq!(
            discard_block_entity_data(&body(&[7, 10, 9, 0, 0, 1, 0xff, 0xff, 0xff, 0xff])),
            Err(InvalidCompound)
        );
    }

    #[test]
    fn caps_packet_bytes_and_nesting_before_any_semantic_work() {
        use BlockEntityDataError::*;
        assert_eq!(
            discard_block_entity_data(&vec![0; MAX_BODY_BYTES + 1]),
            Err(TooLarge)
        );
        let mut nested = body(&[7, 10]);
        for _ in 0..65 {
            nested.extend([10, 0, 0]);
        }
        nested.extend([0; 66]);
        assert_eq!(discard_block_entity_data(&nested), Err(InvalidCompound));
    }
}
