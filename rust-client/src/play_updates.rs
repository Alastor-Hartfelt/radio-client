//! Java 26.2/776 Play maintenance packets and pure position/rotation updates.
//! Packet IDs, packing, and fields verified with mc26-data v0.262.2; movement
//! semantics verified against Mojang's 26.2 client artifact. No network I/O.
use crate::play::{PlayerPosition, Rotation};

pub const CLIENTBOUND_KEEP_ALIVE: i32 = 0x2c;
pub const SERVERBOUND_KEEP_ALIVE: i32 = 0x1c;
pub const CLIENTBOUND_FORGET_CHUNK: i32 = 0x25;
pub const CLIENTBOUND_PLAYER_ROTATION: i32 = 0x49;

pub const RELATIVE_X: u32 = 1 << 0;
pub const RELATIVE_Y: u32 = 1 << 1;
pub const RELATIVE_Z: u32 = 1 << 2;
pub const RELATIVE_YAW: u32 = 1 << 3;
pub const RELATIVE_PITCH: u32 = 1 << 4;
pub const RELATIVE_VELOCITY_X: u32 = 1 << 5;
pub const RELATIVE_VELOCITY_Y: u32 = 1 << 6;
pub const RELATIVE_VELOCITY_Z: u32 = 1 << 7;
pub const ROTATE_VELOCITY: u32 = 1 << 8;
pub const KNOWN_RELATIVE_FLAGS: u32 = (1 << 9) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    InvalidLength,
    InvalidBoolean,
    NonFiniteTransform,
    UnknownRelativeFlags(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkCoordinates {
    pub x: i32,
    pub z: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerRotation {
    pub rotation: Rotation,
    pub relative_yaw: bool,
    pub relative_pitch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: Rotation,
}

impl Default for Transform {
    fn default() -> Self {
        Self { position: [0.0; 3], velocity: [0.0; 3], rotation: Rotation { yaw: 0.0, pitch: 0.0 } }
    }
}

pub fn decode_keep_alive(payload: &[u8]) -> Result<i64, UpdateError> {
    Ok(i64::from_be_bytes(payload.try_into().map_err(|_| UpdateError::InvalidLength)?))
}

pub fn encode_keep_alive(id: i64) -> (i32, [u8; 8]) {
    (SERVERBOUND_KEEP_ALIVE, id.to_be_bytes())
}

/// The network long emits the high 32 bits (Z) first and the low 32 bits (X) last.
pub fn decode_forget_chunk(payload: &[u8]) -> Result<ChunkCoordinates, UpdateError> {
    let [z0, z1, z2, z3, x0, x1, x2, x3] = payload.try_into().map_err(|_| UpdateError::InvalidLength)?;
    Ok(ChunkCoordinates {
        x: i32::from_be_bytes([x0, x1, x2, x3]),
        z: i32::from_be_bytes([z0, z1, z2, z3]),
    })
}

pub fn decode_player_rotation(payload: &[u8]) -> Result<PlayerRotation, UpdateError> {
    fn boolean(b: u8) -> Result<bool, UpdateError> {
        match b {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(UpdateError::InvalidBoolean),
        }
    }
    let [y0, y1, y2, y3, yr, p0, p1, p2, p3, pr] =
        payload.try_into().map_err(|_| UpdateError::InvalidLength)?;
    let rotation = validate_rotation(Rotation {
        yaw: f32::from_be_bytes([y0, y1, y2, y3]),
        pitch: f32::from_be_bytes([p0, p1, p2, p3]),
    })?;
    Ok(PlayerRotation { rotation, relative_yaw: boolean(yr)?, relative_pitch: boolean(pr)? })
}

fn validate_rotation(value: Rotation) -> Result<Rotation, UpdateError> {
    if !value.yaw.is_finite() || !value.pitch.is_finite() {
        return Err(UpdateError::NonFiniteTransform);
    }
    Ok(value)
}

/// Apply a rotation-only update without moving the player or changing velocity.
pub fn resolve_rotation(previous: Rotation, packet: PlayerRotation) -> Result<Rotation, UpdateError> {
    let yaw = packet.rotation.yaw + if packet.relative_yaw { previous.yaw } else { 0.0 };
    let pitch = packet.rotation.pitch + if packet.relative_pitch { previous.pitch } else { 0.0 };
    let value = validate_rotation(Rotation { yaw, pitch })?;
    Ok(Rotation { pitch: value.pitch.clamp(-90.0, 90.0), ..value })
}

/// Resolve selected relative fields against the current transform. Unknown
/// flags fail explicitly rather than silently applying a partial teleport.
pub fn resolve_teleport(previous: Transform, packet: PlayerPosition) -> Result<Transform, UpdateError> {
    let flags = packet.relative_flags;
    let unknown = flags & !KNOWN_RELATIVE_FLAGS;
    if unknown != 0 {
        return Err(UpdateError::UnknownRelativeFlags(unknown));
    }
    let set = |flag| flags & flag != 0;
    let rotation = resolve_rotation(previous.rotation, PlayerRotation {
        rotation: packet.rotation,
        relative_yaw: set(RELATIVE_YAW),
        relative_pitch: set(RELATIVE_PITCH),
    })?;
    let mut prior_velocity = previous.velocity;
    if set(ROTATE_VELOCITY) {
        let pitch = previous.rotation.pitch - rotation.pitch;
        let yaw = previous.rotation.yaw - rotation.yaw;
        if !pitch.is_finite() || !yaw.is_finite() {
            return Err(UpdateError::NonFiniteTransform);
        }
        // Vanilla rotates old velocity about X first, then about Y. Use
        // quantized trigonometry as in 26.2, but compute the selected entries
        // on demand instead of allocating a complete sine table.
        let [x, y, z] = prior_velocity;
        let (sin_x, cos_x) = quantized_sin_cos(pitch);
        let y_rotated = y * cos_x + z * sin_x;
        let z_rotated = z * cos_x - y * sin_x;
        let (sin_y, cos_y) = quantized_sin_cos(yaw);
        prior_velocity = [x * cos_y + z_rotated * sin_y, y_rotated, z_rotated * cos_y - x * sin_y];
    }

    let mut position = packet.position;
    let mut velocity = packet.delta_movement;
    for axis in 0..3 {
        if set([RELATIVE_X, RELATIVE_Y, RELATIVE_Z][axis]) {
            position[axis] += previous.position[axis];
        }
        if set([RELATIVE_VELOCITY_X, RELATIVE_VELOCITY_Y, RELATIVE_VELOCITY_Z][axis]) {
            velocity[axis] += prior_velocity[axis];
        }
        if !position[axis].is_finite() || !velocity[axis].is_finite() {
            return Err(UpdateError::NonFiniteTransform);
        }
    }

    Ok(Transform { position, velocity, rotation })
}

fn quantized_sin_cos(degrees: f32) -> (f64, f64) {
    const TICKS_PER_RADIAN: f64 = 65536.0 / std::f64::consts::TAU;
    let radians = f64::from(f64::from(degrees).to_radians() as f32);
    let ticks = radians * TICKS_PER_RADIAN;
    let sample = |ticks: f64| {
        let unsigned_index = (ticks as i64) & 0xffff;
        f64::from(((unsigned_index as f64) / TICKS_PER_RADIAN).sin() as f32)
    };
    (sample(ticks), sample(ticks + 16384.0))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_alive_and_forget_are_fixed_width_and_preserve_signed_values() {
        let heartbeat = [0x80, 1, 2, 3, 4, 5, 6, 7];
        let id = decode_keep_alive(&heartbeat).unwrap();
        assert!(id < 0);
        assert_eq!(encode_keep_alive(id), (0x1c, heartbeat));
        assert_eq!(decode_keep_alive(&heartbeat[..7]), Err(UpdateError::InvalidLength));
        assert_eq!(
            decode_forget_chunk(&[1, 2, 3, 4, 0xff, 0xff, 0xff, 0xfb]),
            Ok(ChunkCoordinates { x: -5, z: 0x01020304 })
        );
        assert_eq!(decode_forget_chunk(&[0; 9]), Err(UpdateError::InvalidLength));
    }

    #[test]
    fn rotation_wire_interleaves_angles_and_flags_and_clamps_pitch() {
        let fixture = [0x42, 0x34, 0, 0, 1, 0xc2, 0xc8, 0, 0, 0]; // yaw +45, absolute pitch -100
        let packet = decode_player_rotation(&fixture).unwrap();
        assert!(packet.relative_yaw && !packet.relative_pitch);
        let prior = Rotation { yaw: 350.0, pitch: 1.0 };
        assert_eq!(resolve_rotation(prior, packet), Ok(Rotation { yaw: 395.0, pitch: -90.0 }));
        let mut invalid = fixture;
        invalid[4] = 2;
        assert_eq!(decode_player_rotation(&invalid), Err(UpdateError::InvalidBoolean));
        invalid = fixture;
        invalid[..4].copy_from_slice(&f32::INFINITY.to_be_bytes());
        assert_eq!(decode_player_rotation(&invalid), Err(UpdateError::NonFiniteTransform));
    }

    #[test]
    fn teleport_selects_position_angle_and_velocity_bases_independently() {
        let previous = Transform {
            position: [10.0, 20.0, 30.0],
            velocity: [1.0, 2.0, 3.0],
            rotation: Rotation { yaw: 180.0, pitch: 80.0 },
        };
        let packet = PlayerPosition {
            teleport_id: 9,
            position: [3.0, 4.0, 5.0],
            delta_movement: [0.5, 0.75, 1.0],
            rotation: Rotation { yaw: 5.0, pitch: 45.0 },
            relative_flags: RELATIVE_X | RELATIVE_Z | RELATIVE_PITCH | RELATIVE_VELOCITY_Y,
        };
        assert_eq!(resolve_teleport(previous, packet), Ok(Transform {
            position: [13.0, 4.0, 35.0],
            velocity: [0.5, 2.75, 1.0],
            rotation: Rotation { yaw: 5.0, pitch: 90.0 },
        }));
        assert_eq!(resolve_teleport(previous, PlayerPosition { relative_flags: 1 << 12, ..packet }), Err(UpdateError::UnknownRelativeFlags(1 << 12)));
        let prior = Transform { position: [f64::MAX, 0.0, 0.0], ..previous };
        assert_eq!(resolve_teleport(prior, PlayerPosition { position: [f64::MAX, 0.0, 0.0], ..packet }), Err(UpdateError::NonFiniteTransform));
    }

    #[test]
    fn prior_velocity_rotates_pitch_then_yaw_before_selecting_relative_axes() {
        let previous = Transform { velocity: [0.0, 1.0, 0.0], ..Transform::default() };
        let packet = PlayerPosition {
            teleport_id: 10,
            position: [0.0; 3],
            delta_movement: [0.5, 7.0, 0.25],
            rotation: Rotation { yaw: 90.0, pitch: 90.0 },
            relative_flags: ROTATE_VELOCITY | RELATIVE_VELOCITY_X | RELATIVE_VELOCITY_Z,
        };
        let resolved = resolve_teleport(previous, packet).unwrap();
        assert!((resolved.velocity[0] + 0.5).abs() < 0.000_2);
        assert_eq!(resolved.velocity[1], 7.0);
        assert!((resolved.velocity[2] - 0.25).abs() < 0.000_2);
    }
}
