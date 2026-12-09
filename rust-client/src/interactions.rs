//! Serverbound block interaction packet encoders for Minecraft 26.2 (776).
//!
//! Layout and IDs checked against Mojang server-jar extraction in
//! `mj41/mc26-data@e8fe67509133c2999aaf40fa810f3b6a4a8c2a58`
//! (`packet_schema.json`, `packets.json`, and `docs/protocol.md`).
//! These return the ID and unframed payload separately, like `crate::play`.
//! A caller must supply the session, framing/transport, and game logic.

use crate::protocol::encode_varint;

pub const SERVERBOUND_PLAYER_ACTION: i32 = 0x29;
pub const SERVERBOUND_SWING: i32 = 0x3f;
pub const SERVERBOUND_USE_ITEM_ON: i32 = 0x42;
pub const MAX_SEQUENCE: u32 = i32::MAX as u32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum DigAction {
    Start = 0,
    Abort = 1,
    Finish = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum BlockFace {
    Down = 0,
    Up = 1,
    North = 2,
    South = 3,
    West = 4,
    East = 5,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Hand {
    Main = 0,
    Off = 1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockPosition {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPosition {
    fn wire_bytes(self) -> Result<[u8; 8], InteractionError> {
        const XZ: std::ops::RangeInclusive<i32> = -(1 << 25)..=(1 << 25) - 1;
        const Y: std::ops::RangeInclusive<i32> = -(1 << 11)..=(1 << 11) - 1;
        if !XZ.contains(&self.x) || !XZ.contains(&self.z) || !Y.contains(&self.y) {
            return Err(InteractionError::InvalidPosition);
        }
        let x = (self.x as u64) & ((1 << 26) - 1);
        let z = (self.z as u64) & ((1 << 26) - 1);
        let y = (self.y as u64) & ((1 << 12) - 1);
        Ok(((x << 38) | (z << 12) | y).to_be_bytes())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockHit {
    pub position: BlockPosition,
    pub face: BlockFace,
    /// Finite, normalized X/Y/Z hit coordinates relative to the block.
    pub cursor: [f32; 3],
    pub inside_block: bool,
    pub world_border: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InteractionError {
    InvalidPosition,
    InvalidCursor,
    InvalidSequence,
}

fn checked_sequence(sequence: u32) -> Result<i32, InteractionError> {
    i32::try_from(sequence).map_err(|_| InteractionError::InvalidSequence)
}

/// Encode only the three block destruction actions, not item drops, swaps, or stabs.
pub fn encode_dig(
    action: DigAction,
    position: BlockPosition,
    face: BlockFace,
    sequence: u32,
) -> Result<(i32, Vec<u8>), InteractionError> {
    let sequence = checked_sequence(sequence)?;
    let position = position.wire_bytes()?;
    let mut fields = Vec::with_capacity(15);
    encode_varint(action as i32, &mut fields);
    fields.extend_from_slice(&position);
    fields.push(face as u8);
    encode_varint(sequence, &mut fields);
    Ok((SERVERBOUND_PLAYER_ACTION, fields))
}

pub fn encode_swing(hand: Hand) -> (i32, Vec<u8>) {
    // Each supported hand's enum VarInt is exactly one byte.
    (SERVERBOUND_SWING, vec![hand as u8])
}

pub fn encode_use_on_block(
    hand: Hand,
    hit: BlockHit,
    sequence: u32,
) -> Result<(i32, Vec<u8>), InteractionError> {
    let sequence = checked_sequence(sequence)?;
    let position = hit.position.wire_bytes()?;
    if hit.cursor.iter().any(|value| !(0.0..=1.0).contains(value)) {
        return Err(InteractionError::InvalidCursor);
    }

    let mut fields = Vec::with_capacity(29);
    encode_varint(hand as i32, &mut fields);
    fields.extend_from_slice(&position);
    encode_varint(hit.face as i32, &mut fields);
    for coordinate in hit.cursor {
        fields.extend_from_slice(&coordinate.to_be_bytes());
    }
    fields.push(u8::from(hit.inside_block));
    fields.push(u8::from(hit.world_border));
    encode_varint(sequence, &mut fields);
    Ok((SERVERBOUND_USE_ITEM_ON, fields))
}

#[cfg(test)]
mod tests {
    use super::*;

    const POS: BlockPosition = BlockPosition { x: -1, y: 64, z: 2 };
    const HIT: BlockHit = BlockHit {
        position: BlockPosition { x: -2, y: -3, z: 4 },
        face: BlockFace::East,
        cursor: [0.25, 0.5, 1.0],
        inside_block: true,
        world_border: false,
    };

    #[test]
    fn exact_player_action_vectors() {
        assert_eq!(
            encode_dig(DigAction::Start, POS, BlockFace::North, 300),
            Ok((
                0x29,
                vec![0, 0xff, 0xff, 0xff, 0xc0, 0, 0, 0x20, 0x40, 2, 0xac, 2]
            ))
        );
        assert_eq!(
            encode_dig(DigAction::Abort, POS, BlockFace::Down, 0),
            Ok((
                0x29,
                vec![1, 0xff, 0xff, 0xff, 0xc0, 0, 0, 0x20, 0x40, 0, 0]
            ))
        );
        assert_eq!(
            encode_dig(DigAction::Finish, POS, BlockFace::Up, MAX_SEQUENCE),
            Ok((
                0x29,
                vec![2, 0xff, 0xff, 0xff, 0xc0, 0, 0, 0x20, 0x40, 1, 0xff, 0xff, 0xff, 0xff, 7,]
            ))
        );
    }

    #[test]
    fn exact_swing_and_use_on_block_vectors() {
        assert_eq!(encode_swing(Hand::Main), (0x3f, vec![0]));
        assert_eq!(encode_swing(Hand::Off), (0x3f, vec![1]));
        assert_eq!(
            encode_use_on_block(Hand::Off, HIT, 128),
            Ok((
                0x42,
                vec![
                    1, 0xff, 0xff, 0xff, 0x80, 0, 0, 0x4f, 0xfd, 5, 0x3e, 0x80, 0, 0, 0x3f, 0, 0,
                    0, 0x3f, 0x80, 0, 0, 1, 0, 0x80, 1,
                ]
            ))
        );
        let border = BlockHit {
            position: BlockPosition { x: 0, y: 0, z: 0 },
            face: BlockFace::South,
            cursor: [0.0, 0.0, 0.0],
            inside_block: false,
            world_border: true,
        };
        assert_eq!(
            encode_use_on_block(Hand::Main, border, 0),
            Ok((
                0x42,
                vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0,]
            ))
        );
    }

    #[test]
    fn position_fields_do_not_wrap_and_sequences_do_not_go_negative() {
        let limits = BlockPosition {
            x: 33_554_431,
            y: 2047,
            z: -33_554_432,
        };
        assert_eq!(
            encode_dig(DigAction::Start, limits, BlockFace::West, 0),
            Ok((0x29, vec![0, 0x7f, 0xff, 0xff, 0xe0, 0, 0, 7, 0xff, 4, 0]))
        );
        for position in [
            BlockPosition {
                x: 33_554_432,
                ..POS
            },
            BlockPosition {
                x: -33_554_433,
                ..POS
            },
            BlockPosition {
                z: 33_554_432,
                ..POS
            },
            BlockPosition {
                z: -33_554_433,
                ..POS
            },
            BlockPosition { y: 2_048, ..POS },
            BlockPosition { y: -2_049, ..POS },
        ] {
            assert_eq!(
                encode_dig(DigAction::Finish, position, BlockFace::Down, 0),
                Err(InteractionError::InvalidPosition)
            );
            assert_eq!(
                encode_use_on_block(Hand::Main, BlockHit { position, ..HIT }, 0),
                Err(InteractionError::InvalidPosition)
            );
        }
        for seq in [MAX_SEQUENCE + 1, u32::MAX] {
            assert_eq!(
                encode_dig(DigAction::Start, POS, BlockFace::North, seq),
                Err(InteractionError::InvalidSequence)
            );
            assert_eq!(
                encode_use_on_block(Hand::Main, HIT, seq),
                Err(InteractionError::InvalidSequence)
            );
        }
    }

    #[test]
    fn rejects_non_finite_or_out_of_block_hit_coordinates() {
        for axis in 0..3 {
            for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.25, 1.25] {
                let mut hit = HIT;
                hit.cursor[axis] = value;
                assert_eq!(
                    encode_use_on_block(Hand::Main, hit, 0),
                    Err(InteractionError::InvalidCursor)
                );
            }
        }
    }
}
