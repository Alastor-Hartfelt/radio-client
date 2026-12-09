//! Java 26.2/776 Play liveness and timing payloads.
//! Wire IDs/layouts: mc26-data v0.262.2; world-clock and start-event
//! details cross-checked against the official 26.2 client artifact.
//! No tick scheduling, bundle dispatch, rendering, or text interpretation.
use crate::{
    network_nbt::{self, NbtError, NetworkNbt},
    protocol::{decode_varint, DecodeError},
};

pub const CLIENTBOUND_BUNDLE_DELIMITER: i32 = 0x00;
pub const CLIENTBOUND_GAME_EVENT: i32 = 0x26;
pub const CLIENTBOUND_PING: i32 = 0x3d;
pub const CLIENTBOUND_SERVER_DATA: i32 = 0x56;
pub const CLIENTBOUND_SET_TIME: i32 = 0x71;
pub const CLIENTBOUND_TICKING_STATE: i32 = 0x7f;
pub const CLIENTBOUND_TICKING_STEP: i32 = 0x80;
pub const SERVERBOUND_CLIENT_TICK_END: i32 = 0x0d;
pub const SERVERBOUND_PONG: i32 = 0x2d;
pub const LEVEL_CHUNKS_LOAD_START: u8 = 13;

const MAX_CLOCK_UPDATES: usize = 1024;
const MAX_SERVER_ICON_BYTES: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum LivenessError {
    UnsupportedPacket(i32),
    BundleRequiresSession,
    Truncated,
    MalformedVarInt,
    MalformedVarLong,
    InvalidBoolean,
    InvalidLength,
    InvalidClockId(i32),
    DuplicateClockId(i32),
    InvalidTickRate,
    InvalidTickSteps(i32),
    NonFinite,
    Nbt(NbtError),
    TrailingBytes,
}

#[derive(Debug, PartialEq)]
pub enum PlayLiveness<'a> {
    Ping(i32),
    SetTime { game_time: i64, clocks: Vec<ClockUpdate> },
    TickingState { tick_rate: f32, frozen: bool },
    TickingStep { steps: i32 },
    GameEvent { event: u8, parameter: f32 },
    /// The MOTD is a valid network NBT prefix, not a validated text component.
    ServerData { motd: NetworkNbt<'a>, icon_bytes: Option<&'a [u8]> },
}

#[derive(Debug, PartialEq)]
pub struct ClockUpdate {
    /// Wire ID into the dynamic world_clock registry.
    pub clock_id: i32,
    pub total_ticks: i64,
    pub partial_tick: f32,
    pub rate: f32,
}

pub const fn encode_pong(id: i32) -> (i32, [u8; 4]) {
    (SERVERBOUND_PONG, id.to_be_bytes())
}

pub const fn encode_client_tick_end() -> (i32, [u8; 0]) {
    (SERVERBOUND_CLIENT_TICK_END, [])
}

/// Decode a single payload after packet framing and ID have been removed.
/// A bundle delimiter is not an empty no-op: the enclosing session must decide
/// when to process bundled packets, and this entry point never does so.
pub fn decode_clientbound_packet(id: i32, payload: &[u8]) -> Result<PlayLiveness<'_>, LivenessError> {
    let mut r = Reader(payload);
    let packet = match id {
        CLIENTBOUND_BUNDLE_DELIMITER if payload.is_empty() => {
            return Err(LivenessError::BundleRequiresSession);
        }
        CLIENTBOUND_BUNDLE_DELIMITER => return Err(LivenessError::TrailingBytes),
        CLIENTBOUND_PING => PlayLiveness::Ping(i32::from_be_bytes(r.array()?)),
        CLIENTBOUND_SET_TIME => r.set_time()?,
        CLIENTBOUND_TICKING_STATE => {
            let tick_rate = r.float()?;
            if tick_rate <= 0.0 {
                return Err(LivenessError::InvalidTickRate);
            }
            PlayLiveness::TickingState { tick_rate, frozen: r.boolean()? }
        }
        CLIENTBOUND_TICKING_STEP => {
            let steps = r.varint()?;
            if steps < 0 {
                return Err(LivenessError::InvalidTickSteps(steps));
            }
            PlayLiveness::TickingStep { steps }
        }
        CLIENTBOUND_GAME_EVENT => PlayLiveness::GameEvent { event: r.byte()?, parameter: r.float()? },
        CLIENTBOUND_SERVER_DATA => {
            let (motd, used) = network_nbt::decode_prefix(r.0).map_err(LivenessError::Nbt)?;
            r.take(used)?;
            let icon_bytes = if r.boolean()? {
                let count = r.length(MAX_SERVER_ICON_BYTES)?;
                Some(r.take(count)?)
            } else {
                None
            };
            PlayLiveness::ServerData { motd, icon_bytes }
        }
        other => return Err(LivenessError::UnsupportedPacket(other)),
    };
    if !r.0.is_empty() {
        return Err(LivenessError::TrailingBytes);
    }
    Ok(packet)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], LivenessError> {
        if count > self.0.len() {
            return Err(LivenessError::Truncated);
        }
        let (field, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(field)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], LivenessError> {
        self.take(N)?.try_into().map_err(|_| LivenessError::Truncated)
    }

    fn byte(&mut self) -> Result<u8, LivenessError> {
        Ok(self.array::<1>()?[0])
    }

    fn boolean(&mut self) -> Result<bool, LivenessError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(LivenessError::InvalidBoolean),
        }
    }

    fn float(&mut self) -> Result<f32, LivenessError> {
        let value = f32::from_be_bytes(self.array()?);
        if value.is_finite() { Ok(value) } else { Err(LivenessError::NonFinite) }
    }

    fn varint(&mut self) -> Result<i32, LivenessError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => LivenessError::Truncated,
            DecodeError::Overflow => LivenessError::MalformedVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn varlong(&mut self) -> Result<i64, LivenessError> {
        let mut bits = 0u64;
        for i in 0..10 {
            let byte = self.byte()?;
            if i == 9 && byte > 1 {
                return Err(LivenessError::MalformedVarLong);
            }
            bits |= u64::from(byte & 0x7f) << (7 * i);
            if byte & 0x80 == 0 {
                return Ok(bits as i64);
            }
        }
        Err(LivenessError::MalformedVarLong)
    }

    fn length(&mut self, max: usize) -> Result<usize, LivenessError> {
        let len = usize::try_from(self.varint()?).map_err(|_| LivenessError::InvalidLength)?;
        if len > max {
            return Err(LivenessError::InvalidLength);
        }
        Ok(len)
    }

    fn set_time(&mut self) -> Result<PlayLiveness<'a>, LivenessError> {
        let game_time = i64::from_be_bytes(self.array()?);
        let count = self.length(MAX_CLOCK_UPDATES)?;
        if count > self.0.len() / 10 { // id, total ticks, two floats
            return Err(LivenessError::Truncated);
        }
        let mut clocks = Vec::with_capacity(count);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..count {
            let clock_id = self.varint()?;
            if clock_id < 0 {
                return Err(LivenessError::InvalidClockId(clock_id));
            }
            if !seen.insert(clock_id) {
                return Err(LivenessError::DuplicateClockId(clock_id));
            }
            clocks.push(ClockUpdate {
                clock_id,
                total_ticks: self.varlong()?,
                partial_tick: self.float()?,
                rate: self.float()?,
            });
        }
        Ok(PlayLiveness::SetTime { game_time, clocks })
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_and_pong_are_distinct_from_status_and_keepalive() {
        let payload = b"\xff\xff\xd8\xf0";
        assert_eq!(decode_clientbound_packet(0x3d, payload), Ok(PlayLiveness::Ping(-10_000)));
        assert_eq!(encode_pong(-10_000), (0x2d, *payload));
        assert_eq!(decode_clientbound_packet(0x3d, b"\0\0\0"), Err(LivenessError::Truncated));
        assert_eq!(decode_clientbound_packet(0x3d, b"\0\0\0\0\0"), Err(LivenessError::TrailingBytes));
    }

    #[test]
    fn validates_ticking_state_step_and_bundle_boundaries() {
        assert_eq!(decode_clientbound_packet(0x7f, b"\x41\xa0\0\0\x01"),
            Ok(PlayLiveness::TickingState { tick_rate: 20.0, frozen: true }));
        assert_eq!(decode_clientbound_packet(0x7f, b"\x41\xa0\0\0\x02"), Err(LivenessError::InvalidBoolean));
        assert_eq!(decode_clientbound_packet(0x7f, b"\0\0\0\0\0"), Err(LivenessError::InvalidTickRate));
        assert_eq!(decode_clientbound_packet(0x80, b"\xac\x02"), Ok(PlayLiveness::TickingStep { steps: 300 }));
        assert_eq!(encode_client_tick_end(), (0x0d, []));
        assert_eq!(decode_clientbound_packet(0, &[]), Err(LivenessError::BundleRequiresSession));
        assert_eq!(decode_clientbound_packet(0, &[1]), Err(LivenessError::TrailingBytes));
    }

    #[test]
    fn modern_time_has_registered_clock_states_not_two_legacy_longs() {
        let fixture = b"\x00\x00\x00\x00\x00\x00\x00\x11\x01\x02\xac\x02\x3f\x00\x00\x00\x3f\x80\x00\x00";
        assert_eq!(decode_clientbound_packet(0x71, fixture), Ok(PlayLiveness::SetTime {
            game_time: 17,
            clocks: vec![ClockUpdate { clock_id: 2, total_ticks: 300, partial_tick: 0.5, rate: 1.0 }],
        }));
        assert_eq!(decode_clientbound_packet(0x71, &[0; 16]), Err(LivenessError::TrailingBytes));

        let mut duplicate = fixture.to_vec();
        duplicate[8] = 2;
        duplicate.extend_from_slice(&fixture[9..]);
        assert_eq!(decode_clientbound_packet(0x71, &duplicate), Err(LivenessError::DuplicateClockId(2)));

        let mut negative_ticks = fixture[..10].to_vec();
        negative_ticks.extend([0xff; 9]);
        negative_ticks.push(1);
        negative_ticks.extend(&fixture[12..]);
        let PlayLiveness::SetTime { clocks, .. } = decode_clientbound_packet(0x71, &negative_ticks).unwrap() else {
            panic!("expected time");
        };
        assert_eq!(clocks[0].total_ticks, -1);
        negative_ticks[19] = 2;
        assert_eq!(decode_clientbound_packet(0x71, &negative_ticks), Err(LivenessError::MalformedVarLong));
    }

    #[test]
    fn level_start_and_optional_icon_are_bounded_recognition_only() {
        assert_eq!(decode_clientbound_packet(0x26, b"\x0d\0\0\0\0"),
            Ok(PlayLiveness::GameEvent { event: LEVEL_CHUNKS_LOAD_START, parameter: 0.0 }));
        let data = b"\x08\x00\x05Radio\x01\x03PNG";
        let PlayLiveness::ServerData { motd, icon_bytes } = decode_clientbound_packet(0x56, data).unwrap() else {
            panic!("expected server data");
        };
        assert_eq!(motd.as_bytes(), &data[..8]);
        assert_eq!(icon_bytes, Some(b"PNG".as_slice()));
        assert_eq!(decode_clientbound_packet(0x56, b"\x08\x00\x05Radio\x01\x81\x80\x40"),
            Err(LivenessError::InvalidLength));
    }
}
