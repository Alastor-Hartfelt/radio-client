//! Observational entity combat payloads for Java 26.2 / protocol 776.
//! Packet IDs and fields: mc26-data v0.262.2 packets.json and packet_schema.json.
//! Holder and optional ID encodings independently verified against Mojang's
//! official 26.2 client (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754).
//! Neither message identifies damage magnitude, health, or an accepted attack.
use crate::protocol::{decode_varint, DecodeError};

pub const CLIENTBOUND_DAMAGE_EVENT: i32 = 0x19;
pub const CLIENTBOUND_HURT_ANIMATION: i32 = 0x2a;
const MAX_PAYLOAD_BYTES: usize = 4 * 5 + 1 + 3 * 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatPacket {
    Damage(DamageEvent),
    Hurt(HurtAnimation),
}

impl CombatPacket {
    pub fn victim_id(self) -> i32 {
        match self {
            Self::Damage(value) => value.victim_id,
            Self::Hurt(value) => value.victim_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HurtAnimation {
    pub victim_id: i32,
    pub yaw: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageEvent {
    pub victim_id: i32,
    /// Zero-based dynamic damage_type registry index. Not a damage amount.
    pub source_type_id: i32,
    /// Unresolved optional entity IDs from this packet, not current entity handles.
    pub source_cause_id: Option<i32>,
    pub source_direct_id: Option<i32>,
    pub source_position: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombatWireError {
    UnsupportedPacket(i32),
    PayloadTooLarge,
    Truncated,
    InvalidVarInt,
    InvalidEntityId(i32),
    InvalidDamageType(i32),
    InvalidBoolean,
    NonFinite,
    TrailingBytes,
}

pub fn decode_clientbound_packet(id: i32, payload: &[u8]) -> Result<CombatPacket, CombatWireError> {
    if id != CLIENTBOUND_HURT_ANIMATION && id != CLIENTBOUND_DAMAGE_EVENT {
        return Err(CombatWireError::UnsupportedPacket(id));
    }
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(CombatWireError::PayloadTooLarge);
    }
    let mut reader = Reader(payload);
    let victim_id = reader.entity_id()?;
    let packet = if id == CLIENTBOUND_HURT_ANIMATION {
        let yaw = f32::from_be_bytes(reader.array()?);
        if !yaw.is_finite() {
            return Err(CombatWireError::NonFinite);
        }
        CombatPacket::Hurt(HurtAnimation { victim_id, yaw })
    } else {
        // DamageType uses holderRegistry(), not the holder() direct/registry
        // discriminant used by sound. Registry zero is an ordinary index.
        let source_type_id = reader.varint()?;
        if source_type_id < 0 {
            return Err(CombatWireError::InvalidDamageType(source_type_id));
        }
        let source_cause_id = reader.optional_entity_id()?;
        let source_direct_id = reader.optional_entity_id()?;
        let source_position = match reader.array::<1>()?[0] {
            0 => None,
            1 => {
                let point = [
                    f64::from_be_bytes(reader.array()?),
                    f64::from_be_bytes(reader.array()?),
                    f64::from_be_bytes(reader.array()?),
                ];
                if !point.iter().all(|coord| coord.is_finite()) {
                    return Err(CombatWireError::NonFinite);
                }
                Some(point)
            }
            _ => return Err(CombatWireError::InvalidBoolean),
        };
        CombatPacket::Damage(DamageEvent {
            victim_id, source_type_id, source_cause_id, source_direct_id, source_position,
        })
    };
    if !reader.0.is_empty() {
        return Err(CombatWireError::TrailingBytes);
    }
    Ok(packet)
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], CombatWireError> {
        let bytes = self.0.get(..N).ok_or(CombatWireError::Truncated)?;
        self.0 = &self.0[N..];
        bytes.try_into().map_err(|_| CombatWireError::Truncated)
    }

    fn varint(&mut self) -> Result<i32, CombatWireError> {
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => CombatWireError::Truncated,
            DecodeError::Overflow => CombatWireError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn entity_id(&mut self) -> Result<i32, CombatWireError> {
        let value = self.varint()?;
        if value < 0 {
            return Err(CombatWireError::InvalidEntityId(value));
        }
        Ok(value)
    }

    fn optional_entity_id(&mut self) -> Result<Option<i32>, CombatWireError> {
        // Vanilla sends the absent sentinel as zero and ID n as n+1.
        Ok(self.entity_id()?.checked_sub(1).filter(|id| *id >= 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_hurt_and_damage_fixture_bytes_match_776() {
        assert_eq!(CLIENTBOUND_HURT_ANIMATION, 0x2a);
        assert_eq!(CLIENTBOUND_DAMAGE_EVENT, 0x19);
        assert_eq!(decode_clientbound_packet(0x2a, b"\xac\x02\xc2\xb4\0\0"),
            Ok(CombatPacket::Hurt(HurtAnimation { victim_id: 300, yaw: -90.0 })));
        assert_eq!(decode_clientbound_packet(0x19, b"\xac\x02\0\x01\x81\x01\0"),
            Ok(CombatPacket::Damage(DamageEvent {
                victim_id: 300, source_type_id: 0, source_cause_id: Some(0),
                source_direct_id: Some(128), source_position: None,
            })));
        let position = b"\x17\x03\0\0\x01\x3f\xf0\0\0\0\0\0\0\xc0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        assert_eq!(decode_clientbound_packet(0x19, position),
            Ok(CombatPacket::Damage(DamageEvent {
                victim_id: 23, source_type_id: 3, source_cause_id: None,
                source_direct_id: None, source_position: Some([1.0, -2.0, 0.0]),
            })));
    }

    #[test]
    fn rejects_malformed_entity_ids_discriminants_and_nonfinite_values() {
        assert_eq!(decode_clientbound_packet(0x19, b"\x17\0\0\0\x02"), Err(CombatWireError::InvalidBoolean));
        assert_eq!(decode_clientbound_packet(0x19, b"\x17\0\xff\xff\xff\xff\x0f"),
            Err(CombatWireError::InvalidEntityId(-1)));
        assert_eq!(decode_clientbound_packet(0x19, b"\x17\xff\xff\xff\xff\x0f"),
            Err(CombatWireError::InvalidDamageType(-1)));
        assert_eq!(decode_clientbound_packet(0x2a, b"\xff\xff\xff\xff\x1f"),
            Err(CombatWireError::InvalidVarInt));
        assert_eq!(decode_clientbound_packet(0x2a, b"\x17\x7f\x80\0\0"), Err(CombatWireError::NonFinite));
        let mut infinite_point = vec![23, 0, 0, 0, 1];
        infinite_point.extend_from_slice(&f64::INFINITY.to_be_bytes());
        infinite_point.extend_from_slice(&[0; 16]);
        assert_eq!(decode_clientbound_packet(0x19, &infinite_point), Err(CombatWireError::NonFinite));
    }

    #[test]
    fn rejects_truncated_trailing_and_oversized_packets_before_observation() {
        assert_eq!(decode_clientbound_packet(0x19, b"\x17\0\0\0\x01\0"),
            Err(CombatWireError::Truncated));
        assert_eq!(decode_clientbound_packet(0x19, b"\x17\0\0\0\0\0"), Err(CombatWireError::TrailingBytes));
        assert_eq!(decode_clientbound_packet(0x2a, &[0; MAX_PAYLOAD_BYTES + 1]), Err(CombatWireError::PayloadTooLarge));
        assert_eq!(decode_clientbound_packet(0x2b, &[]), Err(CombatWireError::UnsupportedPacket(0x2b)));
    }
}
