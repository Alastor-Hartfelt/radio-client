//! Java 26.2/776 clientbound entity packet fields. Transport framing and
//! entity state are intentionally outside this module.
//! IDs/layouts: mc26-data v0.262.2; angles, LP_VEC3 and relative position
//! quantization cross-checked against Mojang's official 26.2 client artifact.
use crate::{
    play::Rotation,
    protocol::{decode_varint, DecodeError},
};

pub const CLIENTBOUND_SPAWN: i32 = 0x01;
pub const CLIENTBOUND_SYNC: i32 = 0x23;
pub const CLIENTBOUND_RELATIVE_POSITION: i32 = 0x35;
pub const CLIENTBOUND_RELATIVE_POSITION_ROTATION: i32 = 0x36;
pub const CLIENTBOUND_RELATIVE_ROTATION: i32 = 0x38;
pub const CLIENTBOUND_REMOVE: i32 = 0x4d;
pub const CLIENTBOUND_ROTATE_HEAD: i32 = 0x53;
pub const CLIENTBOUND_SET_MOTION: i32 = 0x65;
pub const CLIENTBOUND_TELEPORT: i32 = 0x7d;
const MAX_REMOVALS: usize = 65_536;
const GRID: f64 = 4096.0;

#[derive(Debug, PartialEq, Eq)]
pub enum EntityWireError {
    UnsupportedPacket(i32),
    Truncated,
    MalformedVarInt,
    InvalidIdentifier(i32),
    InvalidBoolean,
    InvalidRemovalCount(i32),
    NonFinite,
    PositionOutOfRange,
    TrailingBytes,
}

#[derive(Debug, PartialEq)]
pub enum EntityPacket {
    Spawn(EntitySpawn),
    Relative(EntityRelative),
    Sync(EntitySync),
    Teleport(EntityTeleport),
    Remove(Vec<i32>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntitySpawn {
    pub id: i32,
    pub uuid: [u8; 16],
    /// Index into the pinned entity_type registry, not a resolved type.
    pub kind: i32,
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: Rotation,
    pub head_yaw: f32,
    pub data: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityRelative {
    pub id: i32,
    /// Signed wire deltas; these act on the quantized packet base.
    pub delta: Option<[i16; 3]>,
    /// Absolute angles encoded compactly, not relative angle deltas.
    pub rotation: Option<Rotation>,
    pub on_ground: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntitySync {
    pub id: i32,
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: Rotation,
    pub on_ground: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityTeleport {
    pub id: i32,
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: Rotation,
    /// Raw 26.2 mask; the caller resolves it against the previous transform.
    pub relative_flags: u32,
    pub on_ground: bool,
}

/// Derive the next packet base instead of adding floats directly to the previous
/// base. For each unmoved axis vanilla keeps its exact previous coordinate.
pub fn decode_relative_position(
    base: [f64; 3],
    delta: [i16; 3],
) -> Result<[f64; 3], EntityWireError> {
    let mut out = base;
    for axis in 0..3 {
        if !base[axis].is_finite() {
            return Err(EntityWireError::NonFinite);
        }
        if delta[axis] != 0 {
            let scaled = base[axis] * GRID;
            // Java Math.round ties toward positive infinity, including -0.5.
            let floor = scaled.floor();
            let rounded = floor + if scaled - floor >= 0.5 { 1.0 } else { 0.0 };
            if !rounded.is_finite() || rounded < i64::MIN as f64 || rounded >= -(i64::MIN as f64) {
                return Err(EntityWireError::PositionOutOfRange);
            }
            let moved = (rounded as i64)
                .checked_add(i64::from(delta[axis]))
                .ok_or(EntityWireError::PositionOutOfRange)?;
            out[axis] = moved as f64 / GRID;
        }
    }
    Ok(out)
}

/// Validates the 26.2 Rotate Head or Set Entity Motion payload without
/// returning any movement pose or velocity. The caller enforces Play state.
pub fn discard_motion_notice(id: i32, payload: &[u8]) -> Result<(), EntityWireError> {
    let mut reader = Reader(payload);
    match id {
        CLIENTBOUND_ROTATE_HEAD => return decode_head_yaw(payload).map(|_| ()),
        CLIENTBOUND_SET_MOTION => {
            reader.identifier()?;
            reader.low_precision_vec3()?;
        }
        _ => return Err(EntityWireError::UnsupportedPacket(id)),
    }
    if !reader.0.is_empty() {
        return Err(EntityWireError::TrailingBytes);
    }
    Ok(())
}

/// Exact absolute head angle; this is independent of body/pose rotation.
pub(crate) fn decode_head_yaw(payload: &[u8]) -> Result<(i32, f32), EntityWireError> {
    let mut reader = Reader(payload);
    let id = reader.identifier()?;
    let yaw = reader.angle()?;
    if !reader.0.is_empty() {
        return Err(EntityWireError::TrailingBytes);
    }
    Ok((id, yaw))
}

pub fn decode_clientbound_packet(id: i32, payload: &[u8]) -> Result<EntityPacket, EntityWireError> {
    let mut r = Reader(payload);
    let packet = match id {
        CLIENTBOUND_SPAWN => {
            let id = r.identifier()?;
            let uuid = r.array()?;
            let kind = r.identifier()?;
            let position = r.vec3()?;
            let velocity = r.low_precision_vec3()?;
            // Spawn sends pitch before yaw; relative movement sends yaw first.
            let pitch = r.angle()?;
            let yaw = r.angle()?;
            EntityPacket::Spawn(EntitySpawn {
                id, uuid, kind, position, velocity,
                rotation: Rotation { yaw, pitch },
                head_yaw: r.angle()?,
                data: r.varint()?,
            })
        }
        CLIENTBOUND_RELATIVE_POSITION
        | CLIENTBOUND_RELATIVE_POSITION_ROTATION
        | CLIENTBOUND_RELATIVE_ROTATION => EntityPacket::Relative(EntityRelative {
            id: r.identifier()?,
            delta: if id != CLIENTBOUND_RELATIVE_ROTATION {
                Some([
                    i16::from_be_bytes(r.array()?),
                    i16::from_be_bytes(r.array()?),
                    i16::from_be_bytes(r.array()?),
                ])
            } else { None },
            rotation: if id != CLIENTBOUND_RELATIVE_POSITION {
                Some(Rotation { yaw: r.angle()?, pitch: r.angle()? })
            } else { None },
            on_ground: r.boolean()?,
        }),
        CLIENTBOUND_SYNC => EntityPacket::Sync(EntitySync {
            id: r.identifier()?,
            position: r.vec3()?,
            velocity: r.vec3()?,
            rotation: r.rotation()?,
            on_ground: r.boolean()?,
        }),
        CLIENTBOUND_TELEPORT => EntityPacket::Teleport(EntityTeleport {
            id: r.identifier()?,
            position: r.vec3()?,
            velocity: r.vec3()?,
            rotation: r.rotation()?,
            relative_flags: u32::from_be_bytes(r.array()?),
            on_ground: r.boolean()?,
        }),
        CLIENTBOUND_REMOVE => {
            let count = r.varint()?;
            let count = usize::try_from(count)
                .ok().filter(|len| *len <= MAX_REMOVALS)
                .ok_or(EntityWireError::InvalidRemovalCount(count))?;
            if count > r.0.len() {
                return Err(EntityWireError::Truncated);
            }
            let mut ids = Vec::with_capacity(count);
            for _ in 0..count {
                ids.push(r.identifier()?);
            }
            EntityPacket::Remove(ids)
        }
        other => return Err(EntityWireError::UnsupportedPacket(other)),
    };
    if !r.0.is_empty() {
        return Err(EntityWireError::TrailingBytes);
    }
    Ok(packet)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], EntityWireError> {
        if length > self.0.len() {
            return Err(EntityWireError::Truncated);
        }
        let (bytes, suffix) = self.0.split_at(length);
        self.0 = suffix;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], EntityWireError> {
        self.take(N)?.try_into().map_err(|_| EntityWireError::Truncated)
    }

    fn byte(&mut self) -> Result<u8, EntityWireError> {
        Ok(self.array::<1>()?[0])
    }

    fn boolean(&mut self) -> Result<bool, EntityWireError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(EntityWireError::InvalidBoolean),
        }
    }

    fn varint(&mut self) -> Result<i32, EntityWireError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => EntityWireError::Truncated,
            DecodeError::Overflow => EntityWireError::MalformedVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn identifier(&mut self) -> Result<i32, EntityWireError> {
        let id = self.varint()?;
        if id < 0 {
            Err(EntityWireError::InvalidIdentifier(id))
        } else {
            Ok(id)
        }
    }

    fn angle(&mut self) -> Result<f32, EntityWireError> {
        Ok(f32::from(self.byte()? as i8) * (360.0 / 256.0))
    }

    fn rotation(&mut self) -> Result<Rotation, EntityWireError> {
        let yaw = f32::from_be_bytes(self.array()?);
        let pitch = f32::from_be_bytes(self.array()?);
        if yaw.is_finite() && pitch.is_finite() {
            Ok(Rotation { yaw, pitch })
        } else {
            Err(EntityWireError::NonFinite)
        }
    }

    fn vec3(&mut self) -> Result<[f64; 3], EntityWireError> {
        let value = [
            f64::from_be_bytes(self.array()?),
            f64::from_be_bytes(self.array()?),
            f64::from_be_bytes(self.array()?),
        ];
        if value.iter().all(|coord| coord.is_finite()) {
            Ok(value)
        } else {
            Err(EntityWireError::NonFinite)
        }
    }

    fn low_precision_vec3(&mut self) -> Result<[f64; 3], EntityWireError> {
        let low = self.byte()?;
        if low == 0 {
            return Ok([0.0; 3]);
        }
        let mid = self.byte()?;
        let high = u32::from_be_bytes(self.array()?);
        let packed = u64::from(high) << 16 | u64::from(mid) << 8 | u64::from(low);
        let mut scale = u64::from(low & 3);
        if low & 4 != 0 {
            scale |= u64::from(self.varint()? as u32) << 2;
        }
        let component = |offset: u32| {
            let magnitude = ((packed >> offset) & 0x7fff_u64).min(32_766);
            (magnitude as f64 * 2.0 / 32_766.0 - 1.0) * scale as f64
        };
        Ok([component(3), component(18), component(33)])
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_notices_consume_exact_packed_776_payloads() {
        // Entity 300 and a signed angle (c0 = -90 degrees).
        let head = [0xac, 2, 0xc0];
        let zero_motion = [0xac, 2, 0];
        let short_motion = [0xac, 2, 0xf1, 0xff, 0x3f, 0xfe, 0xff, 0xff];
        let extended_motion = [0xac, 2, 0xf5, 0xff, 0x3f, 0xfe, 0xff, 0xff, 1];
        for (id, raw) in [
            (0x53, head.as_slice()),
            (0x65, zero_motion.as_slice()),
            (0x65, short_motion.as_slice()),
            (0x65, extended_motion.as_slice()),
        ] {
            assert_eq!(discard_motion_notice(id, raw), Ok(()));
            for end in 0..raw.len() {
                assert_eq!(discard_motion_notice(id, &raw[..end]), Err(EntityWireError::Truncated));
            }
            let mut tail = raw.to_vec();
            tail.push(0);
            assert_eq!(discard_motion_notice(id, &tail), Err(EntityWireError::TrailingBytes));
        }
    }

    #[test]
    fn motion_notices_reject_bad_ids_and_overflowing_lp_scale() {
        use EntityWireError::*;
        assert_eq!(discard_motion_notice(0x52, &[]), Err(UnsupportedPacket(0x52)));
        for id in [0x53, 0x65] {
            assert_eq!(discard_motion_notice(id, &[0xff, 0xff, 0xff, 0xff, 0x0f, 0]), Err(InvalidIdentifier(-1)));
            assert_eq!(discard_motion_notice(id, &[0xff, 0xff, 0xff, 0xff, 0x1f, 0]), Err(MalformedVarInt));
        }
        let overflow = [42, 0xf5, 0xff, 0x3f, 0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x1f];
        assert_eq!(discard_motion_notice(0x65, &overflow), Err(MalformedVarInt));
    }

    #[test]
    fn spawn_reads_mixed_endian_lp_velocity_then_pitch_yaw_head_yaw() {
        let mut wire = vec![0xac, 2];
        wire.extend([0x12; 16]);
        wire.push(8);
        wire.extend_from_slice(b"\x3f\xf0\x00\x00\x00\x00\x00\x00\xc0\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        let base = wire.clone();
        wire.extend_from_slice(b"\xf5\xff\x3f\xfe\xff\xff\x01\x40\xc0\x80\x81\x01");
        let EntityPacket::Spawn(entity) = decode_clientbound_packet(0x01, &wire).unwrap() else {
            panic!("expected spawn");
        };
        assert_eq!((entity.id, entity.kind, entity.uuid, entity.data), (300, 8, [0x12; 16], 129));
        assert_eq!(entity.position, [1.0, -2.0, 0.0]);
        assert_eq!(entity.rotation, Rotation { yaw: -90.0, pitch: 90.0 });
        assert_eq!(entity.head_yaw, -180.0);
        assert_eq!(entity.velocity, [5.0, 0.0, (8191.0 * 2.0 / 32766.0 - 1.0) * 5.0]);
        let mut zero = base;
        zero.extend([0, 0, 0, 0, 0]);
        assert!(matches!(decode_clientbound_packet(0x01, &zero), Ok(EntityPacket::Spawn(
            EntitySpawn { velocity: [0.0, 0.0, 0.0], .. }
        ))));
        assert_eq!(decode_clientbound_packet(0x01, &wire[..wire.len()-1]), Err(EntityWireError::Truncated));
    }

    #[test]
    fn relative_variants_and_vanilla_fixed_point_behavior() {
        let wire = b"\x05\x10\x00\xff\xff\x00\x00\xc0\x20\x01";
        assert_eq!(decode_clientbound_packet(0x36, wire), Ok(EntityPacket::Relative(EntityRelative {
            id: 5, delta: Some([4096, -1, 0]), rotation: Some(Rotation { yaw: -90.0, pitch: 45.0 }), on_ground: true,
        })));
        assert_eq!(decode_clientbound_packet(0x35, b"\x05\x10\x00\xff\xff\x00\x00\x00"),
            Ok(EntityPacket::Relative(EntityRelative { id: 5, delta: Some([4096, -1, 0]), rotation: None, on_ground: false })));
        assert_eq!(decode_clientbound_packet(0x38, b"\x05\x40\xc0\x00"),
            Ok(EntityPacket::Relative(EntityRelative { id: 5, delta: None, rotation: Some(Rotation { yaw: 90.0, pitch: -90.0 }), on_ground: false })));
        let base = [0.5 / GRID, -0.5 / GRID, -0.00013];
        assert_eq!(decode_relative_position(base, [1, -1, 0]), Ok([2.0 / GRID, -1.0 / GRID, base[2]]));
        assert_eq!(decode_relative_position([f64::MAX, 0.0, 0.0], [1, 0, 0]), Err(EntityWireError::PositionOutOfRange));
    }

    #[test]
    fn sync_and_teleport_preserve_distinct_payloads() {
        let mut values = vec![7];
        values.extend([0; 48]);
        values.extend_from_slice(b"\x42\xb4\0\0\xc2\x34\0\0");
        let mut sync = values.clone();
        sync.push(1);
        assert_eq!(decode_clientbound_packet(0x23, &sync), Ok(EntityPacket::Sync(EntitySync {
            id: 7, position: [0.0; 3], velocity: [0.0; 3], rotation: Rotation { yaw: 90.0, pitch: -45.0 }, on_ground: true,
        })));
        values.extend_from_slice(b"\x00\x00\x01\x05\x00");
        assert_eq!(decode_clientbound_packet(0x7d, &values), Ok(EntityPacket::Teleport(EntityTeleport {
            id: 7, position: [0.0; 3], velocity: [0.0; 3], rotation: Rotation { yaw: 90.0, pitch: -45.0 }, relative_flags: 0x105, on_ground: false,
        })));
        assert_eq!(decode_clientbound_packet(0x23, &values), Err(EntityWireError::TrailingBytes));
        sync[1..9].copy_from_slice(&f64::NAN.to_be_bytes());
        assert_eq!(decode_clientbound_packet(0x23, &sync), Err(EntityWireError::NonFinite));
        assert_eq!(decode_clientbound_packet(0x38, b"\x05\x40\xc0\x03"), Err(EntityWireError::InvalidBoolean));
    }

    #[test]
    fn removal_is_bounded_and_rejects_malformed_ids_and_trailing_bytes() {
        assert_eq!(decode_clientbound_packet(0x4d, b"\x03\x00\x05\xac\x02"), Ok(EntityPacket::Remove(vec![0, 5, 300])));
        assert_eq!(decode_clientbound_packet(0x4d, b"\x81\x80\x04"), Err(EntityWireError::InvalidRemovalCount(65_537)));
        assert_eq!(decode_clientbound_packet(0x4d, b"\x01\xff\xff\xff\xff\x0f"), Err(EntityWireError::InvalidIdentifier(-1)));
        assert_eq!(decode_clientbound_packet(0x4d, b"\x01\xff\xff\xff\xff\x1f"), Err(EntityWireError::MalformedVarInt));
        assert_eq!(decode_clientbound_packet(0x4d, b"\x01\x05\x00"), Err(EntityWireError::TrailingBytes));
    }
}
