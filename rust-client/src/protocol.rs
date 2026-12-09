//! Vanilla Java 26.2 status packets. This does not implement Eaglercraft WebSocket transport.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError { Incomplete, Overflow }

pub fn encode_varint(value: i32, out: &mut Vec<u8>) {
    let mut v = value as u32;
    loop {
        let b = (v & 127) as u8;
        v >>= 7;
        out.push(if v == 0 { b } else { b | 128 });
        if v == 0 { break; }
    }
}

pub fn decode_varint(input: &[u8]) -> Result<(i32, usize), DecodeError> {
    let mut value = 0u32;
    for i in 0..5 {
        let b = *input.get(i).ok_or(DecodeError::Incomplete)?;
        if i == 4 && b & 0xf0 != 0 { return Err(DecodeError::Overflow); }
        value |= ((b & 127) as u32) << (7*i);
        if b & 128 == 0 { return Ok((value as i32, i+1)); }
    }
    Err(DecodeError::Overflow)
}

/// Minecraft Java 26.2 protocol number. Eaglercraft transport, login and play are separate.
pub const JAVA_26_2_PROTOCOL: i32 = 776;
pub const MAX_FRAME_BYTES: usize = (1 << 21) - 1;
const MAX_HOST_UNITS: usize = 255;
const MAX_STATUS_UNITS: usize = 32767;

#[derive(Debug, PartialEq, Eq)]
pub enum StatusError {
    Incomplete,
    InvalidLength,
    InvalidVarInt,
    InvalidHost,
    InvalidUtf8,
    InvalidPayload,
    UnexpectedPacket(i32),
}

/// Borrow one uncompressed packet body and report consumed bytes, leaving subsequent data intact.
/// Java frame lengths are positive and constrained to a three-byte VarInt.
pub fn decode_uncompressed_frame(input: &[u8]) -> Result<(&[u8], usize), StatusError> {
    let prefix = &input[..input.len().min(3)];
    let (length, prefix_len) = match decode_varint(prefix) {
        Ok(value) => value,
        Err(DecodeError::Incomplete) if prefix.len() < 3 => return Err(StatusError::Incomplete),
        _ => return Err(StatusError::InvalidLength),
    };
    if length <= 0 || length as usize > MAX_FRAME_BYTES {
        return Err(StatusError::InvalidLength);
    }
    let end = prefix_len + length as usize;
    let body = input.get(prefix_len..end).ok_or(StatusError::Incomplete)?;
    Ok((body, end))
}

fn frame(body: &[u8]) -> Vec<u8> {
    debug_assert!(!body.is_empty() && body.len() <= MAX_FRAME_BYTES);
    let mut bytes = Vec::with_capacity(body.len() + 3);
    encode_varint(body.len() as i32, &mut bytes);
    bytes.extend_from_slice(body);
    bytes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandshakeIntent { Status = 1, Login = 2 }

pub fn encode_status_handshake(host: &str, port: u16) -> Result<Vec<u8>, StatusError> {
    encode_handshake(host, port, HandshakeIntent::Status)
}

pub fn encode_login_handshake(host: &str, port: u16) -> Result<Vec<u8>, StatusError> {
    encode_handshake(host, port, HandshakeIntent::Login)
}

fn encode_handshake(host: &str, port: u16, next: HandshakeIntent) -> Result<Vec<u8>, StatusError> {
    if host.is_empty()
        || host.len() > MAX_HOST_UNITS * 3
        || host.encode_utf16().count() > MAX_HOST_UNITS
    {
        return Err(StatusError::InvalidHost);
    }
    let mut body = Vec::with_capacity(host.len() + 8);
    encode_varint(0, &mut body);
    encode_varint(JAVA_26_2_PROTOCOL, &mut body);
    encode_varint(host.len() as i32, &mut body);
    body.extend_from_slice(host.as_bytes());
    body.extend_from_slice(&port.to_be_bytes());
    encode_varint(next as i32, &mut body);
    Ok(frame(&body))
}

pub fn encode_status_request() -> [u8; 2] {
    [1, 0] // One-byte body containing packet ID 0.
}

pub fn encode_status_ping(nonce: i64) -> [u8; 10] {
    let mut bytes = [0; 10];
    bytes[0] = 9;
    bytes[1] = 1;
    bytes[2..].copy_from_slice(&nonce.to_be_bytes());
    bytes
}

#[derive(Debug, PartialEq, Eq)]
pub enum StatusResponse<'a> {
    /// Valid wire string; its JSON syntax and schema have not been validated by this decoder.
    Json(&'a str),
    Pong(i64),
}

fn payload_varint(input: &[u8]) -> Result<(i32, usize), StatusError> {
    decode_varint(input).map_err(|error| match error {
        // The caller has already read the complete frame, so a truncated field is malformed.
        DecodeError::Incomplete => StatusError::InvalidPayload,
        DecodeError::Overflow => StatusError::InvalidVarInt,
    })
}

/// Decode one complete server response and return its frame length.
/// The caller retains phase/nonce validation and may parse the status JSON separately.
pub fn decode_status_response(input: &[u8]) -> Result<(StatusResponse<'_>, usize), StatusError> {
    let (body, consumed) = decode_uncompressed_frame(input)?;
    let (id, id_len) = payload_varint(body)?;
    let data = &body[id_len..];
    let result = match id {
        0 => {
            let (count, length_len) = payload_varint(data)?;
            let bytes = &data[length_len..];
            if count < 0 || count as usize > MAX_STATUS_UNITS * 3 || count as usize != bytes.len() {
                return Err(StatusError::InvalidLength);
            }
            let json = std::str::from_utf8(bytes).map_err(|_| StatusError::InvalidUtf8)?;
            if json.encode_utf16().count() > MAX_STATUS_UNITS {
                return Err(StatusError::InvalidLength);
            }
            StatusResponse::Json(json)
        }
        1 => {
            let bytes = data.try_into().map_err(|_| StatusError::InvalidPayload)?;
            StatusResponse::Pong(i64::from_be_bytes(bytes))
        }
        id => return Err(StatusError::UnexpectedPacket(id)),
    };
    Ok((result, consumed))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        for v in [0, 1, 127, 128, 255, 16384, -1, i32::MIN, i32::MAX] {
            let mut bytes = Vec::new();
            encode_varint(v, &mut bytes);
            assert_eq!(decode_varint(&bytes), Ok((v, bytes.len())));
        }
    }
    #[test]
    fn malformed() {
        assert_eq!(decode_varint(&[128]), Err(DecodeError::Incomplete));
        assert_eq!(decode_varint(&[255; 5]), Err(DecodeError::Overflow));
    }

    #[test]
    fn protocol_776_status_wire_fixtures() {
        assert_eq!(
            encode_status_handshake("localhost", 25565).unwrap(),
            [0x10, 0, 0x88, 6, 9, b'l', b'o', b'c', b'a', b'l', b'h', b'o', b's', b't', 0x63, 0xdd, 1]
        );
        assert_eq!(encode_status_request(), [1, 0]);
        let ping = encode_status_ping(-2);
        assert_eq!(ping, [9, 1, 255, 255, 255, 255, 255, 255, 255, 254]);
        assert_eq!(decode_status_response(&ping), Ok((StatusResponse::Pong(-2), 10)));
    }

    #[test]
    fn hostname_length_counts_utf16_units_and_frames_utf8() {
        let host = "é".repeat(255);
        let encoded = encode_status_handshake(&host, 42).unwrap();
        let (body, used) = decode_uncompressed_frame(&encoded).unwrap();
        assert_eq!(used, encoded.len());
        assert_eq!(&body[..5], &[0, 0x88, 6, 0xfe, 3]); // UTF-8 length: 510.
        assert_eq!(encode_status_handshake(&"💡".repeat(128), 42), Err(StatusError::InvalidHost));
        assert_eq!(encode_status_handshake("", 42), Err(StatusError::InvalidHost));
    }

    #[test]
    fn partial_and_coalesced_frames_are_not_malformed() {
        let json = r#"{"version":{"protocol":776}}"#;
        let mut body = vec![0];
        encode_varint(json.len() as i32, &mut body);
        body.extend_from_slice(json.as_bytes());
        let mut bytes = frame(&body);
        let len = bytes.len();
        for end in 0..len {
            assert_eq!(decode_status_response(&bytes[..end]), Err(StatusError::Incomplete));
        }
        bytes.extend_from_slice(&encode_status_ping(42));
        assert_eq!(decode_status_response(&bytes), Ok((StatusResponse::Json(json), len)));
        assert_eq!(decode_status_response(&bytes[len..]), Ok((StatusResponse::Pong(42), 10)));
        assert_eq!(decode_uncompressed_frame(&[0x80, 0x01]), Err(StatusError::Incomplete));
    }

    #[test]
    fn rejects_illegal_lengths_and_malformed_complete_packets() {
        for bytes in [&[0][..], &[0x80, 0x80, 0x80][..], &[0xff; 5][..]] {
            assert_eq!(decode_uncompressed_frame(bytes), Err(StatusError::InvalidLength));
        }
        assert_eq!(decode_status_response(&[1, 0]), Err(StatusError::InvalidPayload));
        assert_eq!(decode_status_response(&[1, 2]), Err(StatusError::UnexpectedPacket(2)));
        assert_eq!(decode_status_response(&[2, 0, 1]), Err(StatusError::InvalidLength));
        assert_eq!(decode_status_response(&[3, 0, 1, 0xff]), Err(StatusError::InvalidUtf8));
        assert_eq!(decode_status_response(&[3, 0, 0, 1]), Err(StatusError::InvalidLength));
        assert_eq!(decode_status_response(&[2, 1, 0]), Err(StatusError::InvalidPayload));
        let mut too_long = vec![0];
        encode_varint((MAX_STATUS_UNITS + 1) as i32, &mut too_long);
        too_long.resize(too_long.len() + MAX_STATUS_UNITS + 1, b'x');
        assert_eq!(decode_status_response(&frame(&too_long)), Err(StatusError::InvalidLength));
    }
}
