//! Minecraft signed VarInt wire primitive. Transport framing is separate.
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
}
