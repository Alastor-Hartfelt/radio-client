//! Read-only wire validation of Java 26.2 / protocol 776 Update Attributes.
//! IDs and layout: mc26-data e8fe67509133c2999aaf40fa810f3b6a4a8c2a58
//! packets.json, packet_schema.json, registries.json; cross-checked with
//! Mojang 26.2 client SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754.
//! No profile or entity data is returned, and no modifiers are applied.
use crate::protocol::{decode_varint, DecodeError};

pub const PLAY_UPDATE_ATTRIBUTES_ID: i32 = 0x83;

// The protocol 776 attribute registry is fixed and dense, IDs 0..=39.
const ATTRIBUTE_COUNT: i32 = 40;
// Codec declares an upper bound of 128 snapshots. The remaining work bounds
// are local (not claimed as limits on the server's gameplay or registry).
const MAX_SNAPSHOTS: usize = 128;
const MAX_MODIFIERS_PER_ATTRIBUTE: usize = 256;
const MAX_MODIFIERS_PER_PACKET: usize = 1024;
const MAX_IDENTIFIER_BYTES: usize = 256;
const MAX_PAYLOAD_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeError {
    Incomplete,
    InvalidVarInt,
    NegativeCount,
    PayloadLimit,
    SnapshotLimit,
    ModifierLimit,
    IdentifierLimit,
    InvalidEntityId,
    UnknownAttribute,
    InvalidModifierIdentifier,
    InvalidOperation,
    NonFiniteBase,
    NonFiniteAmount,
    TrailingBytes,
}

/// Validate a packet body with the packet ID already consumed. The attribute
/// holder is a direct reference (not an inline-or-reference discriminant).
/// Signed/tiny finite values are left alone; this is not a stats reducer.
pub fn validate_update_attributes(payload: &[u8]) -> Result<(), AttributeError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(AttributeError::PayloadLimit);
    }
    let mut r = Reader(payload);
    if r.varint()? < 0 {
        return Err(AttributeError::InvalidEntityId);
    }
    let snapshots = r.count(MAX_SNAPSHOTS, AttributeError::SnapshotLimit)?;
    let mut remaining = MAX_MODIFIERS_PER_PACKET;
    for _ in 0..snapshots {
        if !(0..ATTRIBUTE_COUNT).contains(&r.varint()?) {
            return Err(AttributeError::UnknownAttribute);
        }
        r.finite_double(AttributeError::NonFiniteBase)?;
        let modifiers = r.count(
            MAX_MODIFIERS_PER_ATTRIBUTE.min(remaining),
            AttributeError::ModifierLimit,
        )?;
        remaining -= modifiers;
        for _ in 0..modifiers {
            r.identifier()?;
            r.finite_double(AttributeError::NonFiniteAmount)?;
            // ADD_VALUE, ADD_MULTIPLIED_BASE, ADD_MULTIPLIED_TOTAL.
            if !(0..=2).contains(&r.varint()?) {
                return Err(AttributeError::InvalidOperation);
            }
        }
    }
    if !r.0.is_empty() {
        return Err(AttributeError::TrailingBytes);
    }
    Ok(())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], AttributeError> {
        let (prefix, rest) = self
            .0
            .split_at_checked(len)
            .ok_or(AttributeError::Incomplete)?;
        self.0 = rest;
        Ok(prefix)
    }

    fn varint(&mut self) -> Result<i32, AttributeError> {
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => AttributeError::Incomplete,
            DecodeError::Overflow => AttributeError::InvalidVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn count(&mut self, cap: usize, limit: AttributeError) -> Result<usize, AttributeError> {
        let count = usize::try_from(self.varint()?).map_err(|_| AttributeError::NegativeCount)?;
        if count > cap {
            return Err(limit);
        }
        Ok(count)
    }

    fn finite_double(&mut self, invalid: AttributeError) -> Result<(), AttributeError> {
        let raw = self
            .take(8)?
            .try_into()
            .map_err(|_| AttributeError::Incomplete)?;
        if !f64::from_be_bytes(raw).is_finite() {
            return Err(invalid);
        }
        Ok(())
    }

    fn identifier(&mut self) -> Result<(), AttributeError> {
        let len = self.count(MAX_IDENTIFIER_BYTES, AttributeError::IdentifierLimit)?;
        let id = self.take(len)?;
        let path = if let Some(colon) = id.iter().position(|&byte| byte == b':') {
            let namespace = &id[..colon];
            if !namespace.iter().copied().all(identifier_character) {
                return Err(AttributeError::InvalidModifierIdentifier);
            }
            &id[colon + 1..] // Empty namespace means Minecraft's default.
        } else {
            id // No explicit namespace also means Minecraft's default.
        };
        if path.is_empty()
            || !path
                .iter()
                .copied()
                .all(|b| identifier_character(b) || b == b'/')
        {
            return Err(AttributeError::InvalidModifierIdentifier);
        }
        Ok(())
    }
}

fn identifier_character(b: u8) -> bool {
    matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_varint;

    const NEGATIVE: [u8; 5] = [0xff, 0xff, 0xff, 0xff, 0x0f];

    #[test]
    fn validates_exact_nonempty_776_fixture_and_every_strict_prefix() {
        let packet = b"\x83\x01\x17\x02\x17\x40\x34\0\0\0\0\0\0\x01\x0dradio:fixture\x3f\xc0\0\0\0\0\0\0\x01\x1a\x3f\xb9\x99\x99\x99\x99\x99\x9a\x00";
        assert_eq!(decode_varint(packet), Ok((PLAY_UPDATE_ATTRIBUTES_ID, 2)));
        let body = &packet[2..];
        assert_eq!(validate_update_attributes(body), Ok(()));
        for length in 0..body.len() {
            assert_eq!(
                validate_update_attributes(&body[..length]),
                Err(AttributeError::Incomplete),
                "prefix length {length}"
            );
        }
        let mut trailing = body.to_vec();
        trailing.push(0);
        assert_eq!(
            validate_update_attributes(&trailing),
            Err(AttributeError::TrailingBytes)
        );
    }

    #[test]
    fn rejects_unknown_layout_and_wrong_numeric_fields() {
        assert_eq!(
            validate_update_attributes(&NEGATIVE),
            Err(AttributeError::InvalidEntityId)
        );
        assert_eq!(
            validate_update_attributes(&[23, 0xff, 0xff, 0xff, 0xff, 0x10]),
            Err(AttributeError::InvalidVarInt)
        );
        let mut snapshots = vec![23];
        snapshots.extend(NEGATIVE);
        assert_eq!(
            validate_update_attributes(&snapshots),
            Err(AttributeError::NegativeCount)
        );
        assert_eq!(
            validate_update_attributes(&[23, 1, 40]),
            Err(AttributeError::UnknownAttribute)
        );
        assert_eq!(
            validate_update_attributes(&[23, 1, 23, 0x7f, 0xf8, 0, 0, 0, 0, 0, 0]),
            Err(AttributeError::NonFiniteBase)
        );
        assert_eq!(
            validate_update_attributes(
                b"\x17\x01\x17\0\0\0\0\0\0\0\0\x01\x01x\xff\xf0\0\0\0\0\0\0\x02"
            ),
            Err(AttributeError::NonFiniteAmount)
        );
        assert_eq!(
            validate_update_attributes(
                b"\x17\x01\x17\0\0\0\0\0\0\0\0\x01\x01x\0\0\0\0\0\0\0\0\x03"
            ),
            Err(AttributeError::InvalidOperation)
        );
        assert_eq!(validate_update_attributes(&[0, 0]), Ok(()));
    }

    #[test]
    fn supports_reference_id_zero_and_all_valid_operations() {
        let mut test = vec![23, 1, 0]; // ID 0 is an attribute, not an inline marker.
        test.extend((-0.0_f64).to_be_bytes());
        test.push(3);
        for (name, operation) in [(&b"a/b"[..], 0), (b"radio:walk_speed", 1), (b":short", 2)] {
            test.push(name.len() as u8);
            test.extend(name);
            test.extend((-1.25_f64).to_be_bytes());
            test.push(operation);
        }
        assert_eq!(validate_update_attributes(&test), Ok(()));
        for alias in [
            &b""[..],
            b"UPPER",
            b"wrong space",
            b"a:b:c",
            b"ns:",
            b"bad/namespace:path",
            &[0xff],
        ] {
            let mut invalid = b"\x17\x01\x17\0\0\0\0\0\0\0\0\x01".to_vec();
            invalid.push(alias.len() as u8);
            invalid.extend(alias);
            assert_eq!(
                validate_update_attributes(&invalid),
                Err(AttributeError::InvalidModifierIdentifier)
            );
        }
    }

    #[test]
    fn enforce_work_budgets_before_walking_entries() {
        assert_eq!(
            validate_update_attributes(&[23, 0x81, 1]),
            Err(AttributeError::SnapshotLimit)
        );
        assert_eq!(
            validate_update_attributes(b"\x17\x01\x17\0\0\0\0\0\0\0\0\x81\x02"),
            Err(AttributeError::ModifierLimit)
        );
        assert_eq!(
            validate_update_attributes(b"\x17\x01\x17\0\0\0\0\0\0\0\0\x01\x81\x02"),
            Err(AttributeError::IdentifierLimit)
        );
        assert_eq!(
            validate_update_attributes(&vec![0; MAX_PAYLOAD_BYTES + 1]),
            Err(AttributeError::PayloadLimit)
        );
        let mut aggregate = vec![23, 5];
        for id in 0..4 {
            aggregate.push(id);
            aggregate.extend([0; 8]);
            encode_varint(256, &mut aggregate);
            for _ in 0..256 {
                aggregate.extend(b"\x01x\0\0\0\0\0\0\0\0\0");
            }
        }
        aggregate.push(4);
        aggregate.extend([0; 8]);
        aggregate.push(1);
        assert_eq!(
            validate_update_attributes(&aggregate),
            Err(AttributeError::ModifierLimit)
        );
    }
}
