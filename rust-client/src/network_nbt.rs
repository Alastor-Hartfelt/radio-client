//! Structural scanner for the anonymous, big-endian NBT used on the Java wire.
//! Unlike file NBT, a network root has a tag ID but no name. Compound members
//! still have Java modified UTF-8 names. This codec does not interpret schemas.

const MAX_DEPTH: usize = 64;
const MAX_TAGS: usize = 65_536;
const MAX_BYTES: usize = crate::framing::MAX_PACKET_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkNbt<'a>(&'a [u8]);

impl<'a> NetworkNbt<'a> {
    pub fn as_bytes(&self) -> &'a [u8] {
        self.0
    }

    /// Walk the top-level compound without allocating or visiting nested fields.
    /// Names remain Java modified UTF-8; payloads exclude the tag ID and name.
    pub fn visit_compound(
        &self,
        mut visitor: impl FnMut(&'a [u8], u8, &'a [u8]),
    ) -> Result<(), NbtError> {
        let mut reader = Reader {
            input: self.0,
            cursor: 0,
            tags: 1,
        };
        let root = reader.byte()?;
        if root != 10 {
            return Err(NbtError::InvalidTag(root));
        }
        loop {
            let tag = reader.byte()?;
            if tag == 0 {
                return Ok(());
            }
            let name = reader.string()?;
            let start = reader.cursor;
            reader.payload(tag, 1)?;
            visitor(name, tag, &self.0[start..reader.cursor]);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum NbtError {
    Incomplete,
    InvalidTag(u8),
    InvalidLength,
    InvalidModifiedUtf8,
    DepthLimit,
    TagLimit,
    ByteLimit,
}

/// Validate one complete tag prefix. Returns the borrowed tag and bytes consumed.
/// Rejects TAG_End as a root: optional registry data uses a separate presence flag.
pub fn decode_prefix(input: &[u8]) -> Result<(NetworkNbt<'_>, usize), NbtError> {
    let mut reader = Reader {
        input,
        cursor: 0,
        tags: 0,
    };
    let tag = reader.byte()?;
    reader.payload(tag, 0)?;
    let used = reader.cursor;
    Ok((NetworkNbt(&input[..used]), used))
}

struct Reader<'a> {
    input: &'a [u8],
    cursor: usize,
    tags: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], NbtError> {
        let end = self.cursor.checked_add(count).ok_or(NbtError::ByteLimit)?;
        if end > MAX_BYTES {
            return Err(NbtError::ByteLimit);
        }
        let result = self
            .input
            .get(self.cursor..end)
            .ok_or(NbtError::Incomplete)?;
        self.cursor = end;
        Ok(result)
    }

    fn byte(&mut self) -> Result<u8, NbtError> {
        Ok(self.take(1)?[0])
    }

    fn length(&mut self) -> Result<i32, NbtError> {
        let bytes = self.take(4)?;
        Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn array(&mut self, width: usize) -> Result<(), NbtError> {
        let count = usize::try_from(self.length()?).map_err(|_| NbtError::InvalidLength)?;
        let size = count.checked_mul(width).ok_or(NbtError::ByteLimit)?;
        self.take(size)?;
        Ok(())
    }

    fn string(&mut self) -> Result<&'a [u8], NbtError> {
        let length = self.take(2)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        let bytes = self.take(length)?;
        // Match the byte forms accepted by DataInput.readUTF without allocating
        // Java UTF-16; supplementary characters arrive as two surrogate units.
        let mut offset = 0;
        while offset < bytes.len() {
            let continuations = match bytes[offset] {
                0x00..=0x7f => 0,
                0xc0..=0xdf => 1,
                0xe0..=0xef => 2,
                _ => return Err(NbtError::InvalidModifiedUtf8),
            };
            offset += 1;
            let suffix = bytes
                .get(offset..offset + continuations)
                .ok_or(NbtError::InvalidModifiedUtf8)?;
            if suffix.iter().any(|b| b & 0xc0 != 0x80) {
                return Err(NbtError::InvalidModifiedUtf8);
            }
            offset += continuations;
        }
        Ok(bytes)
    }

    fn payload(&mut self, tag: u8, depth: usize) -> Result<(), NbtError> {
        if depth > MAX_DEPTH {
            return Err(NbtError::DepthLimit);
        }
        if self.tags == MAX_TAGS {
            return Err(NbtError::TagLimit);
        }
        self.tags += 1;
        match tag {
            1 => {
                self.take(1)?;
            }
            2 => {
                self.take(2)?;
            }
            3 | 5 => {
                self.take(4)?;
            }
            4 | 6 => {
                self.take(8)?;
            }
            7 => self.array(1)?,
            8 => {
                self.string()?;
            }
            9 => {
                let item_tag = self.byte()?;
                let length =
                    usize::try_from(self.length()?).map_err(|_| NbtError::InvalidLength)?;
                if item_tag > 12 || (item_tag == 0 && length != 0) {
                    return Err(NbtError::InvalidTag(item_tag));
                }
                if length > MAX_TAGS - self.tags {
                    return Err(NbtError::TagLimit);
                }
                for _ in 0..length {
                    self.payload(item_tag, depth + 1)?;
                }
            }
            10 => loop {
                let child = self.byte()?;
                if child == 0 {
                    break;
                }
                if child > 12 {
                    return Err(NbtError::InvalidTag(child));
                }
                self.string()?;
                self.payload(child, depth + 1)?;
            },
            11 => self.array(4)?,
            12 => self.array(8)?,
            _ => return Err(NbtError::InvalidTag(tag)),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_level_visitor_skips_nested_fields_and_borrows_exact_payloads() {
        let wire = b"

\x00\x01c\x01\x00\x01x\x01\x00\x03\x00\x01y\x00\x00\x01\x80\x00";
        let (tag, _) = decode_prefix(wire).unwrap();
        let mut visited = Vec::new();
        tag.visit_compound(|name, tag, value| visited.push((name, tag, value)))
            .unwrap();
        assert_eq!(
            visited,
            [
                (&b"c"[..], 10, &b"\x01\x00\x01x\x01\x00"[..]),
                (&b"y"[..], 3, &b"\x00\x00\x01\x80"[..]),
            ]
        );
        let (number, _) = decode_prefix(b"\x01\x00").unwrap();
        assert_eq!(
            number.visit_compound(|_, _, _| unreachable!()),
            Err(NbtError::InvalidTag(1))
        );
    }

    #[test]
    fn anonymous_compound_list_and_java_utf_are_scanned_without_overread() {
        let bytes = [
            10, 8, 0, 1, b's', 0, 8, 0xc0, 0x80, 0xed, 0xa0, 0xbd, 0xed, 0xb2, 0x9c, 9, 0, 1, b'l',
            3, 0, 0, 0, 1, 0, 0, 0, 5, 0, 99,
        ];
        let (tag, used) = decode_prefix(&bytes).unwrap();
        assert_eq!(tag.as_bytes(), &bytes[..bytes.len() - 1]);
        assert_eq!(used, bytes.len() - 1);
    }

    #[test]
    fn each_numeric_and_array_type_has_its_wire_width() {
        for (tag, width) in [(1, 1), (2, 2), (3, 4), (4, 8), (5, 4), (6, 8)] {
            let mut bytes = vec![tag];
            bytes.resize(1 + width, 0);
            assert_eq!(decode_prefix(&bytes).unwrap().1, 1 + width);
            bytes.pop();
            assert_eq!(decode_prefix(&bytes), Err(NbtError::Incomplete));
        }
        for (tag, width) in [(7, 1), (11, 4), (12, 8)] {
            let mut bytes = vec![tag, 0, 0, 0, 2];
            bytes.resize(5 + width * 2, 0);
            assert_eq!(decode_prefix(&bytes).unwrap().1, 5 + width * 2);
            bytes.pop();
            assert_eq!(decode_prefix(&bytes), Err(NbtError::Incomplete));
        }
    }

    #[test]
    fn malformed_nbt_is_rejected() {
        for (wire, expected) in [
            (&[0][..], NbtError::InvalidTag(0)),
            (&[10, 13][..], NbtError::InvalidTag(13)),
            (&[7, 255, 255, 255, 255][..], NbtError::InvalidLength),
            (&[9, 0, 0, 0, 0, 1][..], NbtError::InvalidTag(0)),
            (&[8, 0, 1, 0xff][..], NbtError::InvalidModifiedUtf8),
            (&[10, 8, 0, 0, 0, 0][..], NbtError::Incomplete),
        ] {
            assert_eq!(decode_prefix(wire), Err(expected));
        }
    }

    #[test]
    fn depth_node_and_byte_limits_are_enforced_before_large_work() {
        let mut nested = vec![10];
        for _ in 0..=MAX_DEPTH {
            nested.extend_from_slice(&[10, 0, 0]);
        }
        assert_eq!(decode_prefix(&nested), Err(NbtError::DepthLimit));
        assert_eq!(decode_prefix(&[9, 1, 0, 1, 0, 0]), Err(NbtError::TagLimit));
        assert_eq!(
            decode_prefix(&[12, 127, 255, 255, 255]),
            Err(NbtError::ByteLimit)
        );
    }
}
