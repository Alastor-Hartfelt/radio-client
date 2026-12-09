//! Bounded Minecraft Java 26.2 packet framing. WebSocket and Eaglercraft handshakes are separate.
use crate::protocol::{decode_varint, encode_varint, MAX_FRAME_BYTES};
use miniz_oxide::{
    deflate::compress_to_vec_zlib,
    inflate::stream::{inflate, InflateState},
    DataFormat, MZFlush, MZStatus,
};

/// Maximum uncompressed ID plus payload of a compressed Java packet.
pub const MAX_PACKET_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    InvalidFrameLength,
    InvalidPacketId,
    InvalidDataLength,
    PacketTooLarge,
    BelowCompressionThreshold,
    AboveCompressionThreshold,
    InvalidZlib,
    TrailingZlibBytes,
    DecompressedLengthMismatch,
    DecoderFailed,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Packet {
    pub id: i32,
    pub payload: Vec<u8>,
}

/// Consumes one complete packet at a time. The caller can change the compression
/// mode between packets even when the transport supplied them in the same read.
#[derive(Default)]
pub struct FrameCodec {
    threshold: Option<usize>,
    prefix: [u8; 3],
    prefix_len: usize,
    frame_len: Option<usize>,
    body: Vec<u8>,
    failed: bool,
}

impl FrameCodec {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply Set Compression after consuming the complete packet carrying it.
    /// The current frame must be empty; otherwise the mode stays unchanged.
    pub fn set_compression(&mut self, threshold: i32) -> bool {
        if self.failed || self.prefix_len != 0 {
            return false;
        }
        self.threshold = usize::try_from(threshold).ok();
        true
    }

    /// Consume bytes until one packet is ready or the supplied chunk ends.
    /// The caller must feed any suffix after `consumed` back after processing that packet.
    /// Any decoding error invalidates the codec; use a new one for a new connection.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(usize, Option<Packet>), FrameError> {
        if self.failed {
            return Err(FrameError::DecoderFailed);
        }
        let result = self.push_inner(bytes);
        if result.is_err() {
            self.failed = true;
            self.body = Vec::new();
        }
        result
    }

    fn push_inner(&mut self, bytes: &[u8]) -> Result<(usize, Option<Packet>), FrameError> {
        let mut used = 0;
        if self.frame_len.is_none() {
            while let Some(&byte) = bytes.get(used) {
                self.prefix[self.prefix_len] = byte;
                self.prefix_len += 1;
                used += 1;
                if byte & 128 == 0 {
                    let (length, _) = decode_varint(&self.prefix[..self.prefix_len])
                        .map_err(|_| FrameError::InvalidFrameLength)?;
                    let length = length as usize;
                    if length == 0 || length > MAX_FRAME_BYTES {
                        return Err(FrameError::InvalidFrameLength);
                    }
                    self.frame_len = Some(length);
                    break;
                }
                if self.prefix_len == 3 {
                    return Err(FrameError::InvalidFrameLength);
                }
            }
        }
        let Some(frame_len) = self.frame_len else {
            return Ok((used, None));
        };
        // Grow only for bytes actually received, not for the entire advertised frame.
        let take = (frame_len - self.body.len()).min(bytes.len() - used);
        self.body.extend_from_slice(&bytes[used..used + take]);
        used += take;
        if self.body.len() != frame_len {
            return Ok((used, None));
        }
        let packet = decode_body(&self.body, self.threshold)?;
        self.prefix_len = 0;
        self.frame_len = None;
        self.body.clear();
        Ok((used, Some(packet)))
    }

    pub fn encode(&self, id: i32, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
        if self.failed {
            return Err(FrameError::DecoderFailed);
        }
        if id < 0 {
            return Err(FrameError::InvalidPacketId);
        }
        let mut id_bytes = Vec::with_capacity(5);
        encode_varint(id, &mut id_bytes);
        let len = id_bytes.len().saturating_add(payload.len());
        if len > MAX_PACKET_BYTES {
            return Err(FrameError::PacketTooLarge);
        }

        let mut body = Vec::new();
        match self.threshold {
            Some(threshold) if len >= threshold => {
                id_bytes.extend_from_slice(payload);
                encode_varint(len as i32, &mut body);
                body.extend_from_slice(&compress_to_vec_zlib(&id_bytes, 6));
            }
            mode => {
                if len + usize::from(mode.is_some()) > MAX_FRAME_BYTES {
                    return Err(FrameError::InvalidFrameLength);
                }
                if mode.is_some() {
                    body.push(0);
                }
                body.extend_from_slice(&id_bytes);
                body.extend_from_slice(payload);
            }
        }
        if body.len() > MAX_FRAME_BYTES {
            return Err(FrameError::InvalidFrameLength);
        }
        let mut framed = Vec::with_capacity(body.len() + 3);
        encode_varint(body.len() as i32, &mut framed);
        framed.extend_from_slice(&body);
        Ok(framed)
    }
}

fn decode_body(body: &[u8], threshold: Option<usize>) -> Result<Packet, FrameError> {
    let expanded;
    let data = if let Some(threshold) = threshold {
        let (declared, width) = decode_varint(body).map_err(|_| FrameError::InvalidDataLength)?;
        let declared = usize::try_from(declared).map_err(|_| FrameError::InvalidDataLength)?;
        let data = &body[width..];
        if declared == 0 {
            if data.len() >= threshold {
                return Err(FrameError::AboveCompressionThreshold);
            }
            data
        } else {
            if declared > MAX_PACKET_BYTES {
                return Err(FrameError::PacketTooLarge);
            }
            if declared < threshold {
                return Err(FrameError::BelowCompressionThreshold);
            }
            if data.is_empty() {
                return Err(FrameError::InvalidZlib);
            }
            // An extra byte allows a valid stream's trailer to be processed and detects
            // any stream whose output exceeds the declaration without unbounded inflation.
            let mut decoded = vec![0; declared + 1];
            let mut state = InflateState::new_boxed(DataFormat::Zlib);
            let result = inflate(&mut state, data, &mut decoded, MZFlush::Finish);
            if result.bytes_written > declared {
                return Err(FrameError::DecompressedLengthMismatch);
            }
            if result.status != Ok(MZStatus::StreamEnd) {
                return Err(FrameError::InvalidZlib);
            }
            if result.bytes_consumed != data.len() {
                return Err(FrameError::TrailingZlibBytes);
            }
            if result.bytes_written != declared {
                return Err(FrameError::DecompressedLengthMismatch);
            }
            decoded.truncate(declared);
            expanded = decoded;
            &expanded
        }
    } else {
        body
    };
    let (id, offset) = decode_varint(data).map_err(|_| FrameError::InvalidPacketId)?;
    if id < 0 {
        return Err(FrameError::InvalidPacketId);
    }
    Ok(Packet {
        id,
        payload: data[offset..].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codec(threshold: i32) -> FrameCodec {
        let mut codec = FrameCodec::new();
        assert!(codec.set_compression(threshold));
        codec
    }

    fn wrap(declared: i32, data: &[u8]) -> Vec<u8> {
        let mut wrapped = Vec::new();
        encode_varint(declared, &mut wrapped);
        wrapped.extend_from_slice(data);
        let mut outer = Vec::new();
        encode_varint(wrapped.len() as i32, &mut outer);
        outer.extend_from_slice(&wrapped);
        outer
    }

    #[test]
    fn consumes_one_packet_and_preserves_negotiation_boundary() {
        let mut codec = codec(-1);
        let mut data = codec.encode(3, &[0]).unwrap();
        let first_len = data.len();
        assert!(codec.set_compression(0));
        data.extend(codec.encode(4, b"second").unwrap());
        assert!(codec.set_compression(-1));
        let (consumed, packet) = codec.push(&data).unwrap();
        assert_eq!(consumed, first_len);
        assert_eq!(
            packet.unwrap(),
            Packet {
                id: 3,
                payload: vec![0]
            }
        );
        assert!(codec.set_compression(0));
        let (consumed, packet) = codec.push(&data[consumed..]).unwrap();
        assert_eq!(consumed + first_len, data.len());
        assert_eq!(
            packet.unwrap(),
            Packet {
                id: 4,
                payload: b"second".to_vec()
            }
        );
    }

    #[test]
    fn accepts_single_byte_chunks_through_multibyte_frame_and_id() {
        let mut codec = codec(-1);
        let payload = vec![7; 257];
        let data = codec.encode(300, &payload).unwrap();
        for (i, byte) in data.iter().enumerate() {
            let (used, packet) = codec.push(&[*byte]).unwrap();
            assert_eq!(used, 1);
            if i + 1 < data.len() {
                assert!(packet.is_none());
                assert!(!codec.set_compression(0));
            } else {
                assert_eq!(
                    packet.unwrap(),
                    Packet {
                        id: 300,
                        payload: payload.clone()
                    }
                );
            }
        }
    }

    #[test]
    fn threshold_counts_packet_id() {
        let mut codec = codec(3);
        assert_eq!(codec.encode(128, b"").unwrap(), [3, 0, 128, 1]);
        let compressed = codec.encode(128, b"x").unwrap();
        assert_eq!(compressed[1], 3);
        assert_eq!(codec.push(&compressed).unwrap().1.unwrap().payload, b"x");
        assert_eq!(
            codec.push(&[4, 0, 128, 1, b'x']),
            Err(FrameError::AboveCompressionThreshold)
        );
    }

    #[test]
    fn validates_outer_length_and_packet_id() {
        assert_eq!(codec(-1).push(&[0]), Err(FrameError::InvalidFrameLength));
        let mut broken = codec(-1);
        assert_eq!(broken.push(&[128, 128]).unwrap(), (2, None));
        assert_eq!(broken.push(&[128]), Err(FrameError::InvalidFrameLength));
        assert_eq!(broken.push(&[1, 0]), Err(FrameError::DecoderFailed));
        assert_eq!(codec(-1).push(&[1, 128]), Err(FrameError::InvalidPacketId));
        assert_eq!(
            codec(-1).push(&[5, 255, 255, 255, 255, 15]),
            Err(FrameError::InvalidPacketId)
        );
        assert_eq!(codec(-1).encode(-1, &[]), Err(FrameError::InvalidPacketId));
    }

    #[test]
    fn checks_both_caps_and_truncated_lengths() {
        assert_eq!(
            codec(0).push(&wrap(MAX_PACKET_BYTES as i32 + 1, &[1])),
            Err(FrameError::PacketTooLarge)
        );
        assert_eq!(
            codec(50).push(&wrap(49, &[1])),
            Err(FrameError::BelowCompressionThreshold)
        );
        assert_eq!(
            codec(0).push(&wrap(-1, &[])),
            Err(FrameError::InvalidDataLength)
        );
        assert_eq!(codec(0).push(&[1, 128]), Err(FrameError::InvalidDataLength));
        assert_eq!(
            codec(0).push(&[1, 0]),
            Err(FrameError::AboveCompressionThreshold)
        );
        let payload = vec![0; MAX_FRAME_BYTES];
        assert_eq!(
            codec(-1).encode(0, &payload),
            Err(FrameError::InvalidFrameLength)
        );
    }

    #[test]
    fn checks_exact_zlib_output_consumption_and_checksum() {
        // Precomputed independently with Python's zlib.compress(bytes([1,2,3])).
        let zlib = [
            0x78, 0x9c, 0x63, 0x64, 0x62, 0x06, 0x00, 0x00, 0x0d, 0x00, 0x07,
        ];
        assert_eq!(
            codec(0).push(&wrap(3, &zlib)).unwrap().1.unwrap(),
            Packet {
                id: 1,
                payload: vec![2, 3]
            }
        );
        assert_eq!(
            codec(0).push(&wrap(2, &zlib)),
            Err(FrameError::DecompressedLengthMismatch)
        );
        assert_eq!(
            codec(0).push(&wrap(4, &zlib)),
            Err(FrameError::DecompressedLengthMismatch)
        );
        let mut trailing = zlib.to_vec();
        trailing.push(0);
        assert_eq!(
            codec(0).push(&wrap(3, &trailing)),
            Err(FrameError::TrailingZlibBytes)
        );
        assert_eq!(
            codec(0).push(&wrap(3, &zlib[..10])),
            Err(FrameError::InvalidZlib)
        );
        let mut invalid = zlib;
        invalid[10] ^= 1;
        assert_eq!(
            codec(0).push(&wrap(3, &invalid)),
            Err(FrameError::InvalidZlib)
        );
    }
}
