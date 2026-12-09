//! Receipt-only Java 26.2 (776) Set Entity Link.
//! mc26-data v0.262.2 packet_schema.json/packets.json specify opcode 0x64
//! and two fixed signed big-endian ints. Mojang's exact 26.2 artifact
//! (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754) confirms field order,
//! zero destination on detach, and emission in ServerEntity.sendPairingData.
//! No entity lookup, leash physics, visual, or outgoing action.

pub const SET_ENTITY_LINK_ID: i32 = 0x64;

#[derive(Debug, PartialEq, Eq)]
pub enum EntityLinkWireError {
    Truncated,
    TrailingBytes,
    NegativeEntity,
    SelfLink,
}

/// Validates one Play body with ID omitted. Destination zero is the detach
/// sentinel. References do not require existing tracked entities.
pub fn discard_entity_link(body: &[u8]) -> Result<(), EntityLinkWireError> {
    use EntityLinkWireError::*;
    let &[a, b, c, d, e, f, g, h] = body else {
        return Err(if body.len() < 8 {
            Truncated
        } else {
            TrailingBytes
        });
    };
    let source = i32::from_be_bytes([a, b, c, d]);
    let destination = i32::from_be_bytes([e, f, g, h]);
    if source < 0 || destination < 0 {
        return Err(NegativeEntity);
    }
    if destination != 0 && source == destination {
        return Err(SelfLink);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_exact_attach_and_explicit_zero_detach() {
        assert_eq!(SET_ENTITY_LINK_ID, 0x64);
        for body in [
            [0, 0, 1, 44, 0, 0, 0, 23], // attach source 300 to destination 23
            [0, 0, 1, 44, 0, 0, 0, 0],  // detach source 300
        ] {
            assert_eq!(discard_entity_link(&body), Ok(()));
            for end in 0..body.len() {
                assert_eq!(
                    discard_entity_link(&body[..end]),
                    Err(EntityLinkWireError::Truncated)
                );
            }
            let mut trailing = body.to_vec();
            trailing.push(0);
            assert_eq!(
                discard_entity_link(&trailing),
                Err(EntityLinkWireError::TrailingBytes)
            );
        }
        assert_eq!(
            discard_entity_link(&[0x7f, 0xff, 0xff, 0xff, 0, 0, 0, 23]),
            Ok(())
        );
    }

    #[test]
    fn rejects_bad_references_and_varint_lookalikes() {
        use EntityLinkWireError::*;
        assert_eq!(
            discard_entity_link(&[0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]),
            Err(NegativeEntity)
        );
        assert_eq!(
            discard_entity_link(&[0, 0, 0, 1, 0x80, 0, 0, 0]),
            Err(NegativeEntity)
        );
        assert_eq!(
            discard_entity_link(&[0, 0, 0, 1, 0, 0, 0, 1]),
            Err(SelfLink)
        );
        assert_eq!(discard_entity_link(&[0xac, 2, 23]), Err(Truncated));
    }

    #[test]
    fn shared_play_route_returns_only_a_receipt() {
        use crate::play::{decode_clientbound_packet, PlayError, PlayPacket};
        assert_eq!(
            decode_clientbound_packet(0x64, &[0, 0, 1, 44, 0, 0, 0, 23]),
            Ok(PlayPacket::IgnoredMetadata)
        );
        assert_eq!(
            decode_clientbound_packet(0x64, &[0, 0, 0, 23, 0, 0, 0, 23]),
            Err(PlayError::EntityLink(EntityLinkWireError::SelfLink))
        );
    }
}
