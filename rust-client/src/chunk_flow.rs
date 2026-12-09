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
