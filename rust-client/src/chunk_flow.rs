//! Minecraft Java 26.2 (protocol 776) Play chunk pacing and cache-control codecs.
//! IDs and field layouts: mc26-data v0.262.2, `packets.json` and
//! `packet_schema.json` (https://github.com/mj41/mc26-data/tree/v0.262.2).
//! No framing, buffering, timers, cache eviction, or network I/O.

use crate::protocol::{decode_varint, DecodeError};

pub const CHUNK_BATCH_FINISH_ID: i32 = 0x0b;
pub const CHUNK_BATCH_START_ID: i32 = 0x0c;
pub const CHUNK_CACHE_CENTER_ID: i32 = 0x5e;
pub const CHUNK_CACHE_RADIUS_ID: i32 = 0x5f;
pub const SIMULATION_DISTANCE_ID: i32 = 0x6f;
pub const CHUNK_BATCH_RECEIVED_ID: i32 = 0x0b;

// Local client limits, not requirements on every Minecraft implementation.
pub const MAX_BATCH_CHUNKS: u32 = 256;
pub const MAX_CACHE_DISTANCE: i32 = 64;
pub const MIN_CHUNKS_PER_TICK: f32 = 0.01;
pub const MAX_CHUNKS_PER_TICK: f32 = 64.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkFlowPacket {
    Start,
    Finish { count: u32 },
    CacheCenter { x: i32, z: i32 },
    CacheRadius { radius: u32 },
    SimulationDistance { distance: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkFlowError {
    UnsupportedPacket(i32),
    Truncated,
    InvalidVarInt,
    TrailingBytes,
    InvalidBatchCount(i64),
    InvalidCacheDistance(i64),
    InvalidRate,
    AlreadyInBatch,
    NoOpenBatch,
    BatchLimit(u32),
    BatchCountMismatch { advertised: u32, accepted: u32 },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ChunkCacheHints {
    pub center: Option<(i32, i32)>,
    pub radius: Option<u32>,
    pub simulation_distance: Option<u32>,
}

/// Decode a complete clientbound packet payload, after stripping frame and packet ID.
pub fn decode_chunk_flow(id: i32, mut data: &[u8]) -> Result<ChunkFlowPacket, ChunkFlowError> {
    let packet = match id {
        CHUNK_BATCH_START_ID => ChunkFlowPacket::Start,
        CHUNK_BATCH_FINISH_ID => {
            let count = varint(&mut data)?;
            let count = u32::try_from(count)
                .map_err(|_| ChunkFlowError::InvalidBatchCount(count as i64))?;
            validate_count(count)?;
            ChunkFlowPacket::Finish { count }
        }
        CHUNK_CACHE_CENTER_ID => ChunkFlowPacket::CacheCenter {
            x: varint(&mut data)?,
            z: varint(&mut data)?,
        },
        CHUNK_CACHE_RADIUS_ID | SIMULATION_DISTANCE_ID => {
            let value = varint(&mut data)?;
            let value = u32::try_from(value)
                .map_err(|_| ChunkFlowError::InvalidCacheDistance(value as i64))?;
            validate_distance(value)?;
            if id == CHUNK_CACHE_RADIUS_ID {
                ChunkFlowPacket::CacheRadius { radius: value }
            } else {
                ChunkFlowPacket::SimulationDistance { distance: value }
            }
        }
        _ => return Err(ChunkFlowError::UnsupportedPacket(id)),
    };
    if !data.is_empty() {
        return Err(ChunkFlowError::TrailingBytes);
    }
    Ok(packet)
}

/// Complete serverbound packet body (ID and big-endian float), without frame length
/// or a compression wrapper. Pass its ID and payload to the active framing codec.
pub fn encode_chunk_batch_ack(chunks_per_tick: f32) -> Result<[u8; 5], ChunkFlowError> {
    if !chunks_per_tick.is_finite()
        || !(MIN_CHUNKS_PER_TICK..=MAX_CHUNKS_PER_TICK).contains(&chunks_per_tick)
    {
        return Err(ChunkFlowError::InvalidRate);
    }
    let mut body = [0; 5];
    body[0] = CHUNK_BATCH_RECEIVED_ID as u8;
    body[1..].copy_from_slice(&chunks_per_tick.to_be_bytes());
    Ok(body)
}

/// Tracks a single ordered receive batch. The caller accounts for each accepted
/// level chunk and sends the returned ACK after a valid completion. Pacing rate
/// is a caller-controlled bounded hint, not an observed rendering throughput.
#[derive(Debug)]
pub struct ChunkPacer {
    ack: [u8; 5],
    pending: Option<u32>,
    hints: ChunkCacheHints,
}

impl ChunkPacer {
    pub fn new(chunks_per_tick: f32) -> Result<Self, ChunkFlowError> {
        Ok(Self {
            ack: encode_chunk_batch_ack(chunks_per_tick)?,
            pending: None,
            hints: ChunkCacheHints::default(),
        })
    }

    /// Adjust the advertised rate for the next valid completion.
    pub fn set_rate(&mut self, chunks_per_tick: f32) -> Result<(), ChunkFlowError> {
        self.ack = encode_chunk_batch_ack(chunks_per_tick)?;
        Ok(())
    }

    pub fn cache_hints(&self) -> ChunkCacheHints {
        self.hints
    }

    /// Number of accepted chunks in the currently open batch, if any.
    pub fn pending_chunks(&self) -> Option<u32> {
        self.pending
    }

    /// Call only after validating/enqueueing one complete level chunk. Updates
    /// such as light or biome deltas are not full level chunks and do not count.
    pub fn accepted_chunk(&mut self) -> Result<(), ChunkFlowError> {
        let Some(count) = self.pending else {
            return Err(ChunkFlowError::NoOpenBatch);
        };
        if count >= MAX_BATCH_CHUNKS {
            return Err(ChunkFlowError::BatchLimit(MAX_BATCH_CHUNKS));
        }
        self.pending = Some(count + 1);
        Ok(())
    }

    pub fn handle_control(
        &mut self,
        packet: ChunkFlowPacket,
    ) -> Result<Option<[u8; 5]>, ChunkFlowError> {
        match packet {
            ChunkFlowPacket::Start => {
                if self.pending.is_some() {
                    return Err(ChunkFlowError::AlreadyInBatch);
                }
                self.pending = Some(0);
            }
            ChunkFlowPacket::Finish { count } => {
                validate_count(count)?;
                let Some(accepted) = self.pending else {
                    return Err(ChunkFlowError::NoOpenBatch);
                };
                if accepted != count {
                    return Err(ChunkFlowError::BatchCountMismatch {
                        advertised: count,
                        accepted,
                    });
                }
                self.pending = None;
                return Ok(Some(self.ack));
            }
            ChunkFlowPacket::CacheCenter { x, z } => self.hints.center = Some((x, z)),
            ChunkFlowPacket::CacheRadius { radius } => {
                validate_distance(radius)?;
                self.hints.radius = Some(radius);
            }
            ChunkFlowPacket::SimulationDistance { distance } => {
                validate_distance(distance)?;
                self.hints.simulation_distance = Some(distance);
            }
        }
        Ok(None)
    }
}

fn validate_count(count: u32) -> Result<(), ChunkFlowError> {
    if count > MAX_BATCH_CHUNKS {
        Err(ChunkFlowError::InvalidBatchCount(count as i64))
    } else {
        Ok(())
    }
}

fn validate_distance(distance: u32) -> Result<(), ChunkFlowError> {
    if distance > MAX_CACHE_DISTANCE as u32 {
        Err(ChunkFlowError::InvalidCacheDistance(distance as i64))
    } else {
        Ok(())
    }
}

fn varint(data: &mut &[u8]) -> Result<i32, ChunkFlowError> {
    let (value, len) = decode_varint(data).map_err(|err| match err {
        DecodeError::Incomplete => ChunkFlowError::Truncated,
        DecodeError::Overflow => ChunkFlowError::InvalidVarInt,
    })?;
    *data = &data[len..];
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_776_clientbound_wire_vectors() {
        assert_eq!(decode_chunk_flow(12, &[]), Ok(ChunkFlowPacket::Start));
        assert_eq!(
            decode_chunk_flow(11, &[0x80, 0x02]),
            Ok(ChunkFlowPacket::Finish { count: 256 })
        );
        assert_eq!(
            decode_chunk_flow(94, &[0xef, 0xff, 0xff, 0xff, 0x0f, 0xac, 0x02]),
            Ok(ChunkFlowPacket::CacheCenter { x: -17, z: 300 })
        );
        assert_eq!(
            decode_chunk_flow(95, &[32]),
            Ok(ChunkFlowPacket::CacheRadius { radius: 32 })
        );
        assert_eq!(
            decode_chunk_flow(111, &[8]),
            Ok(ChunkFlowPacket::SimulationDistance { distance: 8 })
        );
        assert_eq!(
            decode_chunk_flow(13, &[]),
            Err(ChunkFlowError::UnsupportedPacket(13))
        );
    }

    #[test]
    fn malformed_control_packets_are_rejected() {
        let negative = [255, 255, 255, 255, 15];
        for (id, data, error) in [
            (12, &[0][..], ChunkFlowError::TrailingBytes),
            (11, &[0, 0], ChunkFlowError::TrailingBytes),
            (11, &[0x81, 0x02], ChunkFlowError::InvalidBatchCount(257)),
            (11, &negative, ChunkFlowError::InvalidBatchCount(-1)),
            (
                11,
                &[128, 128, 128, 128, 128],
                ChunkFlowError::InvalidVarInt,
            ),
            (94, &[0], ChunkFlowError::Truncated),
            (95, &[128], ChunkFlowError::Truncated),
            (95, &[65], ChunkFlowError::InvalidCacheDistance(65)),
            (111, &negative, ChunkFlowError::InvalidCacheDistance(-1)),
        ] {
            assert_eq!(decode_chunk_flow(id, data), Err(error));
        }
    }

    #[test]
    fn ack_float_is_big_endian_and_only_finite_supported_rates_are_encoded() {
        assert_eq!(encode_chunk_batch_ack(2.5), Ok([11, 0x40, 0x20, 0, 0]));
        assert_eq!(encode_chunk_batch_ack(64.0), Ok([11, 0x42, 0x80, 0, 0]));
        assert!(encode_chunk_batch_ack(0.01).is_ok());
        for rate in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -2.0,
            0.0,
            0.009,
            64.01,
        ] {
            assert_eq!(
                encode_chunk_batch_ack(rate),
                Err(ChunkFlowError::InvalidRate)
            );
        }
    }

    #[test]
    fn only_matching_batch_finishes_acknowledge_and_allow_next_batch() {
        let mut pacer = ChunkPacer::new(2.5).unwrap();
        assert_eq!(pacer.accepted_chunk(), Err(ChunkFlowError::NoOpenBatch));
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::Finish { count: 0 }),
            Err(ChunkFlowError::NoOpenBatch)
        );
        assert_eq!(pacer.handle_control(ChunkFlowPacket::Start), Ok(None));
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::Start),
            Err(ChunkFlowError::AlreadyInBatch)
        );
        pacer.accepted_chunk().unwrap();
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::Finish { count: 2 }),
            Err(ChunkFlowError::BatchCountMismatch {
                advertised: 2,
                accepted: 1
            })
        );
        assert_eq!(pacer.pending_chunks(), Some(1));
        assert_eq!(pacer.set_rate(f32::NAN), Err(ChunkFlowError::InvalidRate));
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::Finish { count: 1 }),
            Ok(Some([11, 0x40, 0x20, 0, 0]))
        );
        assert_eq!(pacer.pending_chunks(), None);

        pacer.handle_control(ChunkFlowPacket::Start).unwrap();
        pacer.set_rate(64.0).unwrap();
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::Finish { count: 0 }),
            Ok(Some([11, 0x42, 0x80, 0, 0]))
        );
    }

    #[test]
    fn count_limit_and_independent_cache_updates_remain_bounded() {
        let mut pacer = ChunkPacer::new(1.0).unwrap();
        pacer.handle_control(ChunkFlowPacket::Start).unwrap();
        for _ in 0..MAX_BATCH_CHUNKS {
            pacer.accepted_chunk().unwrap();
        }
        assert_eq!(pacer.accepted_chunk(), Err(ChunkFlowError::BatchLimit(256)));
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::Finish { count: 257 }),
            Err(ChunkFlowError::InvalidBatchCount(257))
        );
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::CacheRadius { radius: 64 }),
            Ok(None)
        );
        assert_eq!(
            pacer.handle_control(ChunkFlowPacket::CacheRadius { radius: u32::MAX }),
            Err(ChunkFlowError::InvalidCacheDistance(u32::MAX as i64))
        );
        pacer
            .handle_control(ChunkFlowPacket::CacheCenter { x: -123, z: 456 })
            .unwrap();
        pacer
            .handle_control(ChunkFlowPacket::SimulationDistance { distance: 8 })
            .unwrap();
        assert_eq!(
            pacer.cache_hints(),
            ChunkCacheHints {
                center: Some((-123, 456)),
                radius: Some(64),
                simulation_distance: Some(8),
            }
        );
        assert_eq!(pacer.pending_chunks(), Some(256));
        assert!(pacer
            .handle_control(ChunkFlowPacket::Finish { count: 256 })
            .unwrap()
            .is_some());
    }
}
