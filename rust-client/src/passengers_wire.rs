//! Bounds-check and discard Java 26.2 (776) Set Passengers.
//! ID and fields: mc26-data v0.262.2 packets.json and packet_schema.json.
//! Official 26.2 client artifact (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754)
//! confirms VarIntArray and ServerEntity.sendPairingData/sendChanges usage.
//! No lookup, mounting, entity graph, movement, or camera changes.

use crate::protocol::{decode_varint, DecodeError};
use std::collections::BTreeSet;

pub const SET_PASSENGERS_ID: i32 = 0x6b;
const MAX_PASSENGERS: usize = 256; // Local receipt work budget, not a vanilla rail rule.

#[derive(Debug, PartialEq, Eq)]
pub enum PassengerWireError {
    Truncated,
    InvalidVarInt,
    NegativeEntity,
    InvalidCount,
    SelfPassenger,
    DuplicatePassenger,
    TrailingBytes,
}

/// Validate the packet payload after the ID, in Play. The empty list is valid.
/// A reference can be syntactically valid even if no entity is in our cache.
pub fn discard_passengers(mut payload: &[u8]) -> Result<(), PassengerWireError> {
    use PassengerWireError::*;
    let vehicle = entity(&mut payload)?;
    let count = usize::try_from(varint(&mut payload)?)
        .ok()
        .filter(|count| *count <= MAX_PASSENGERS)
        .ok_or(InvalidCount)?;
    if count > payload.len() {
        return Err(Truncated);
    }
    let mut encountered = BTreeSet::new();
    for _ in 0..count {
        let id = entity(&mut payload)?;
        if id == vehicle {
            return Err(SelfPassenger);
        }
        if !encountered.insert(id) {
            return Err(DuplicatePassenger);
        }
    }
    if !payload.is_empty() {
        return Err(TrailingBytes);
    }
    Ok(())
}

fn entity(payload: &mut &[u8]) -> Result<i32, PassengerWireError> {
    let id = varint(payload)?;
    if id < 0 {
        return Err(PassengerWireError::NegativeEntity);
    }
    Ok(id)
}

fn varint(payload: &mut &[u8]) -> Result<i32, PassengerWireError> {
    let (value, consumed) = decode_varint(payload).map_err(|err| match err {
        DecodeError::Incomplete => PassengerWireError::Truncated,
        DecodeError::Overflow => PassengerWireError::InvalidVarInt,
    })?;
    *payload = &payload[consumed..];
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    #[test]
    fn exact_pairing_and_dismount_vectors() {
        // Vehicle 300; passengers 23 and 301. An empty array is two fields, not
        // a packet with the ID or count omitted.
        let paired = [0xac, 2, 2, 23, 0xad, 2];
        let empty = [0xac, 2, 0];
        assert_eq!(SET_PASSENGERS_ID, 0x6b);
        for body in [paired.as_slice(), empty.as_slice()] {
            assert_eq!(discard_passengers(body), Ok(()));
            for i in 0..body.len() {
                assert_eq!(
                    discard_passengers(&body[..i]),
                    Err(PassengerWireError::Truncated)
                );
            }
            let mut trailing = body.to_vec();
            trailing.push(0);
            assert_eq!(
                discard_passengers(&trailing),
                Err(PassengerWireError::TrailingBytes)
            );
        }
    }

    #[test]
    fn rejects_invalid_graph_ids_and_counts() {
        use PassengerWireError::*;
        assert_eq!(discard_passengers(&[42, 1, 42]), Err(SelfPassenger));
        assert_eq!(discard_passengers(&[42, 2, 1, 1]), Err(DuplicatePassenger));
        assert_eq!(
            discard_passengers(&[42, 1, 255, 255, 255, 255, 15]),
            Err(NegativeEntity)
        );
        assert_eq!(
            discard_passengers(&[255, 255, 255, 255, 15, 0]),
            Err(NegativeEntity)
        );
        assert_eq!(
            discard_passengers(&[42, 255, 255, 255, 255, 15]),
            Err(InvalidCount)
        );
        assert_eq!(
            discard_passengers(&[42, 255, 255, 255, 255, 31]),
            Err(InvalidVarInt)
        );
        assert_eq!(discard_passengers(&[42, 0x81, 2]), Err(InvalidCount)); // 257
    }

    #[test]
    fn checks_fixed_local_budget_and_preserves_full_entity_id_range() {
        let mut payload = Vec::new();
        encode_varint(i32::MAX, &mut payload);
        encode_varint(MAX_PASSENGERS as i32, &mut payload);
        for id in 0..MAX_PASSENGERS {
            encode_varint(id as i32, &mut payload);
        }
        assert_eq!(discard_passengers(&payload), Ok(()));
    }
}
