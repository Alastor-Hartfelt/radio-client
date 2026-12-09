//! Receipt-only validation for common Java 26.2 (776) entity data values.
//! Packet ID, terminator, serializer IDs and layouts: mc26-data v0.262.2
//! `packets.json`, `packet_schema.json`, `entity_data.json`.
//! No entity state, names, visibility, stats, or presentation are updated.

use crate::{
    block_registry::BLOCK_STATE_ID_LIMIT,
    equipment_wire::validate_optional_item_stack_prefix,
    network_nbt,
    protocol::{decode_varint, DecodeError},
};

pub const SET_ENTITY_DATA_ID: i32 = 0x63;

const MAX_PACKET_BYTES: usize = 64 * 1024;
const MAX_FIELDS: usize = 255; // slots 0..=254, with 255 reserved as the terminator
const MAX_STRING_UNITS: usize = 32_767;

#[derive(Debug, PartialEq, Eq)]
pub enum EntityMetadataError {
    TooLarge,
    Truncated,
    InvalidVarInt,
    InvalidVarLong,
    InvalidEntity,
    DuplicateSlot,
    TrailingBytes,
    UnsupportedSerializer,
    UnsupportedParticles,
    InvalidString,
    InvalidText,
    InvalidStack,
    InvalidIdentifier,
    InvalidNumber,
    InvalidChoice,
    InvalidBlockState,
}

/// Consumes a complete Play payload after removing the packet ID. Callers must
/// enforce the Play phase. Does not resolve entities or return metadata. Unknown
/// serializers cannot be skipped because values have no independent lengths.
pub fn discard_entity_metadata(payload: &[u8]) -> Result<(), EntityMetadataError> {
    use EntityMetadataError::*;
    if payload.len() > MAX_PACKET_BYTES {
        return Err(TooLarge);
    }
    let mut reader = Reader(payload);
    if reader.varint()? < 0 {
        return Err(InvalidEntity);
    }
    let mut seen = [false; MAX_FIELDS];
    loop {
        let index = reader.byte()? as usize;
        if index == MAX_FIELDS {
            return if reader.0.is_empty() {
                Ok(())
            } else {
                Err(TrailingBytes)
            };
        }
        if std::mem::replace(&mut seen[index], true) {
            return Err(DuplicateSlot);
        }
        reader.value()?;
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], EntityMetadataError> {
        let (out, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(EntityMetadataError::Truncated)?;
        self.0 = rest;
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8, EntityMetadataError> {
        Ok(self.take(1)?[0])
    }

    fn boolean(&mut self) -> Result<bool, EntityMetadataError> {
        // FriendlyByteBuf.readBoolean treats all nonzero bytes as true.
        Ok(self.byte()? != 0)
    }

    fn varint(&mut self) -> Result<i32, EntityMetadataError> {
        let (value, consumed) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => EntityMetadataError::Truncated,
            DecodeError::Overflow => EntityMetadataError::InvalidVarInt,
        })?;
        self.0 = &self.0[consumed..];
        Ok(value)
    }

    fn varlong(&mut self) -> Result<(), EntityMetadataError> {
        for index in 0..10 {
            let byte = self.byte()?;
            if index == 9 && byte > 1 {
                return Err(EntityMetadataError::InvalidVarLong);
            }
            if byte & 0x80 == 0 {
                return Ok(());
            }
        }
        Err(EntityMetadataError::InvalidVarLong)
    }

    fn floats(&mut self, count: usize) -> Result<(), EntityMetadataError> {
        for bytes in self.take(count * 4)?.chunks_exact(4) {
            if !f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).is_finite() {
                return Err(EntityMetadataError::InvalidNumber);
            }
        }
        Ok(())
    }

    fn string(&mut self) -> Result<&'a str, EntityMetadataError> {
        use EntityMetadataError::InvalidString;
        let size = usize::try_from(self.varint()?)
            .ok()
            .filter(|size| *size <= MAX_STRING_UNITS * 3)
            .ok_or(InvalidString)?;
        let text = std::str::from_utf8(self.take(size)?).map_err(|_| InvalidString)?;
        if text.encode_utf16().count() > MAX_STRING_UNITS {
            return Err(InvalidString);
        }
        Ok(text)
    }

    fn identifier(&mut self) -> Result<(), EntityMetadataError> {
        let text = self.string()?;
        let (namespace, path) = text.split_once(':').unwrap_or(("", text));
        let valid =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.');
        if path.is_empty()
            || !namespace.bytes().all(valid)
            || !path.bytes().all(|b| valid(b) || b == b'/')
        {
            return Err(EntityMetadataError::InvalidIdentifier);
        }
        Ok(())
    }

    fn text(&mut self) -> Result<(), EntityMetadataError> {
        use EntityMetadataError::*;
        match self.0.first() {
            None => return Err(Truncated),
            Some(8..=10) => {}
            _ => return Err(InvalidText),
        }
        // Scan one anonymous tag with no allocation, respecting existing size,
        // tag count and depth limits. No component semantics or text exposure.
        let (_, consumed) = network_nbt::decode_prefix(self.0).map_err(|err| match err {
            network_nbt::NbtError::Incomplete => Truncated,
            _ => InvalidText,
        })?;
        self.take(consumed)?;
        Ok(())
    }

    fn enum_choice(&mut self, count: i32) -> Result<(), EntityMetadataError> {
        if !(0..count).contains(&self.varint()?) {
            return Err(EntityMetadataError::InvalidChoice);
        }
        Ok(())
    }

    fn value(&mut self) -> Result<(), EntityMetadataError> {
        use EntityMetadataError::*;
        match self.varint()? {
            0 | 8 => {
                self.byte()?;
            } // byte and boolean
            1 => {
                self.varint()?;
            }
            2 => self.varlong()?,
            3 => self.floats(1)?,
            4 => {
                self.string()?;
            }
            5 => self.text()?,
            6 => {
                if self.boolean()? {
                    self.text()?;
                }
            }
            7 => {
                let n = validate_optional_item_stack_prefix(self.0).map_err(|_| InvalidStack)?;
                self.take(n)?;
            }
            9 | 39 => self.floats(3)?, // rotations and vector
            10 => {
                self.take(8)?;
            } // packed block position
            11 => {
                if self.boolean()? {
                    self.take(8)?;
                }
            }
            12 => self.enum_choice(6)?, // direction
            13 => {
                if self.boolean()? {
                    self.take(16)?;
                }
            } // living entity UUID
            14 | 15 => {
                // Official 26.2 EntityDataSerializers$2 writes raw Block.getId
                // for serializer 15; zero means absent and there is no +1.
                if !u32::try_from(self.varint()?).is_ok_and(|id| id < BLOCK_STATE_ID_LIMIT) {
                    return Err(InvalidBlockState);
                }
            }
            17 => {
                // Accept vanilla's empty effect-particle list only. Nonempty
                // particle options are a separate unframed dispatch.
                if self.varint()? != 0 {
                    return Err(UnsupportedParticles);
                }
            }
            19 => {
                if self.varint()? < 0 {
                    return Err(InvalidNumber);
                }
            }
            20 => self.enum_choice(18)?, // pose
            33 => {
                if self.boolean()? {
                    self.identifier()?;
                    self.take(8)?;
                }
            }
            35 => self.enum_choice(7)?,      // sniffer state
            36 | 38 => self.enum_choice(4)?, // armadillo and copper weathering states
            37 => self.enum_choice(5)?,      // copper golem state
            40 => self.floats(4)?,           // quaternion
            42 => self.enum_choice(2)?,      // humanoid arm
            // Particle, villager data, variants and dynamic profile templates
            // require other registries/codecs. Never infer their value length.
            _ => return Err(UnsupportedSerializer),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    #[test]
    fn accepts_exact_pig_zombie_and_player_metadata_without_effects() {
        assert_eq!(SET_ENTITY_DATA_ID, 0x63);
        assert_eq!(
            discard_entity_metadata(b"\x2a\x00\x00\x20\x09\x03\x41\x20\x00\x00\xff"),
            Ok(())
        );
        assert_eq!(
            discard_entity_metadata(b"\x2a\x09\x03\x41\xa0\x00\x00\x10\x08\x01\xff"),
            Ok(())
        );
        // Float health, empty effect particles, absent sleeping position,
        // arm enum and VAR_INT score on a multi-byte entity ID.
        let data = b"\xac\x02\x09\x03\x41\xa0\x00\x00\x0a\x11\x00\x0e\x0b\x00\x0f\x2a\x01\x12\x01\x90\x03\xff";
        assert_eq!(discard_entity_metadata(data), Ok(()));
        for end in 0..data.len() {
            assert!(
                discard_entity_metadata(&data[..end]).is_err(),
                "cut at {end}"
            );
        }
    }

    #[test]
    fn terminator_is_a_slot_not_an_opaque_value_delimiter() {
        use EntityMetadataError::*;
        assert_eq!(discard_entity_metadata(&[42, 3, 0, 255, 255]), Ok(()));
        assert_eq!(discard_entity_metadata(&[42, 255]), Ok(()));
        assert_eq!(discard_entity_metadata(&[42, 3, 0, 255]), Err(Truncated));
        assert_eq!(discard_entity_metadata(&[42, 255, 0]), Err(TrailingBytes));
        assert_eq!(
            discard_entity_metadata(&[42, 3, 8, 1, 3, 8, 0, 255]),
            Err(DuplicateSlot)
        );
        assert_eq!(discard_entity_metadata(&[42, 3, 8, 255, 255]), Ok(()));
        for id in [16, 18, 21, 34, 41, 127] {
            assert_eq!(
                discard_entity_metadata(&[42, 9, id, 255]),
                Err(UnsupportedSerializer)
            );
        }
        assert_eq!(
            discard_entity_metadata(&[42, 9, 17, 1, 255]),
            Err(UnsupportedParticles)
        );
    }

    #[test]
    fn validates_supported_variable_values_and_nonfinite_numbers() {
        use EntityMetadataError::*;
        // Anonymous NBT literal, optional NBT compound, present block
        // position and absent entity reference.
        let data = b"\x01\x03\x05\x08\x00\x02Hi\x02\x06\x01\x0a\x08\x00\x04text\x00\x02Hi\x00\x04\x0b\x01\xff\xff\xff\xff\xff\xff\xff\xff\x05\x0d\x00\xff";
        assert_eq!(discard_entity_metadata(data), Ok(()));
        assert_eq!(
            discard_entity_metadata(b"\x01\x04\x05\x00\xff"),
            Err(InvalidText)
        );
        assert_eq!(discard_entity_metadata(b"\x01\x04\x06\x00\xff"), Ok(()));
        assert_eq!(
            discard_entity_metadata(b"\x01\x04\x04\x01\xff\xff"),
            Err(InvalidString)
        );
        assert_eq!(
            discard_entity_metadata(b"\x01\x04\x03\x7f\xc0\x00\x00\xff"),
            Err(InvalidNumber)
        );
        assert_eq!(
            discard_entity_metadata(b"\x01\x04\x14\x12\xff"),
            Err(InvalidChoice)
        );
        assert_eq!(
            discard_entity_metadata(b"\x01\x04\x21\x01\x01A\xff"),
            Err(InvalidIdentifier)
        );
        assert_eq!(
            discard_entity_metadata(b"\x01\x04\x07\x01\x01\x00\x00\xff"),
            Ok(())
        );
    }

    #[test]
    fn checks_wire_count_and_integer_bounds() {
        use EntityMetadataError::*;
        assert_eq!(
            discard_entity_metadata(&vec![0; MAX_PACKET_BYTES + 1]),
            Err(TooLarge)
        );
        assert_eq!(
            discard_entity_metadata(&[255, 255, 255, 255, 15]),
            Err(InvalidEntity)
        );
        assert_eq!(
            discard_entity_metadata(&[255, 255, 255, 255, 31]),
            Err(InvalidVarInt)
        );
        let mut long = vec![42, 9, 2];
        long.extend([255; 9]);
        long.extend([1, 255]);
        assert_eq!(discard_entity_metadata(&long), Ok(()));
        long[12] = 2;
        assert_eq!(discard_entity_metadata(&long), Err(InvalidVarLong));

        let mut max_fields = vec![42];
        for slot in 0..255 {
            max_fields.extend([slot, 0, 255]);
        }
        max_fields.push(255);
        assert_eq!(discard_entity_metadata(&max_fields), Ok(()));
        let mut out_of_range_block = vec![42, 9, 14];
        encode_varint(BLOCK_STATE_ID_LIMIT as i32, &mut out_of_range_block);
        out_of_range_block.push(255);
        assert_eq!(
            discard_entity_metadata(&out_of_range_block),
            Err(InvalidBlockState)
        );
        out_of_range_block[2] = 15;
        assert_eq!(
            discard_entity_metadata(&out_of_range_block),
            Err(InvalidBlockState)
        );
        let mut last_optional_block = vec![42, 9, 15];
        encode_varint((BLOCK_STATE_ID_LIMIT - 1) as i32, &mut last_optional_block);
        last_optional_block.push(255);
        assert_eq!(discard_entity_metadata(&last_optional_block), Ok(()));
    }
}
