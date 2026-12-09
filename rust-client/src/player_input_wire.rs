//! Java 26.2 (776) serverbound Play Player Input. The packet ID and byte
//! layout are pinned to mc26-data v0.262.2 packets.json and packet_schema.json.
//! Flag values were cross-checked against Input.FLAG_* and Input$1.encode
//! from Mojang's 26.2 client (SHA-1 2dc72797acbc1b63fc16a11c4ac393605f453754).
//! This module does not schedule or send packets and is independent of the
//! on-ground/horizontal-collision flags on serverbound movement packets.

pub const PLAYER_INPUT_ID: i32 = 0x2b;

pub const FORWARD: u8 = 0x01;
pub const BACKWARD: u8 = 0x02;
pub const LEFT: u8 = 0x04;
pub const RIGHT: u8 = 0x08;
pub const JUMP: u8 = 0x10;
pub const SNEAK: u8 = 0x20; // Input.FLAG_SHIFT in the official artifact
pub const SPRINT: u8 = 0x40;
const KNOWN_MASK: u8 = FORWARD | BACKWARD | LEFT | RIGHT | JUMP | SNEAK | SPRINT;

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct PlayerInput {
    pub forward: bool,
    pub backward: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PlayerInputError {
    Truncated,
    TrailingBytes,
    UnsupportedFlags,
}

impl PlayerInput {
    /// Builds the canonical typed form of a bitset. Vanilla's reader ignores
    /// bit 7, but its writer never sets it; receipt checks require that
    /// canonical encoding. Opposing key bits remain independent.
    pub fn from_mask(mask: u8) -> Result<Self, PlayerInputError> {
        if mask & !KNOWN_MASK != 0 {
            return Err(PlayerInputError::UnsupportedFlags);
        }
        Ok(Self {
            forward: mask & FORWARD != 0,
            backward: mask & BACKWARD != 0,
            left: mask & LEFT != 0,
            right: mask & RIGHT != 0,
            jump: mask & JUMP != 0,
            sneak: mask & SNEAK != 0,
            sprint: mask & SPRINT != 0,
        })
    }

    pub fn mask(self) -> u8 {
        let mut mask = 0;
        for (held, bit) in [
            (self.forward, FORWARD),
            (self.backward, BACKWARD),
            (self.left, LEFT),
            (self.right, RIGHT),
            (self.jump, JUMP),
            (self.sneak, SNEAK),
            (self.sprint, SPRINT),
        ] {
            if held {
                mask |= bit;
            }
        }
        mask
    }

    /// Includes the packet ID; excludes transport framing and compression.
    pub fn encode(self) -> [u8; 2] {
        [PLAYER_INPUT_ID as u8, self.mask()]
    }
}

/// Reads the exact unframed payload *after* the packet ID.
pub fn decode_player_input(payload: &[u8]) -> Result<PlayerInput, PlayerInputError> {
    match payload {
        [mask] => PlayerInput::from_mask(*mask),
        [] => Err(PlayerInputError::Truncated),
        _ => Err(PlayerInputError::TrailingBytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_official_flag_has_the_exact_raw_wire_byte() {
        let cases = [
            (
                PlayerInput {
                    forward: true,
                    ..Default::default()
                },
                [0x2b, 0x01],
            ),
            (
                PlayerInput {
                    backward: true,
                    ..Default::default()
                },
                [0x2b, 0x02],
            ),
            (
                PlayerInput {
                    left: true,
                    ..Default::default()
                },
                [0x2b, 0x04],
            ),
            (
                PlayerInput {
                    right: true,
                    ..Default::default()
                },
                [0x2b, 0x08],
            ),
            (
                PlayerInput {
                    jump: true,
                    ..Default::default()
                },
                [0x2b, 0x10],
            ),
            (
                PlayerInput {
                    sneak: true,
                    ..Default::default()
                },
                [0x2b, 0x20],
            ),
            (
                PlayerInput {
                    sprint: true,
                    ..Default::default()
                },
                [0x2b, 0x40],
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(input.encode(), expected);
            assert_eq!(decode_player_input(&expected[1..]), Ok(input));
        }
        assert_eq!(PlayerInput::default().encode(), [0x2b, 0]);
    }

    #[test]
    fn round_trips_every_known_combination_including_opposites() {
        for mask in 0..=127 {
            let input = decode_player_input(&[mask]).unwrap();
            assert_eq!(input.mask(), mask);
            assert_eq!(input.encode(), [0x2b, mask]);
        }
        let opposite = PlayerInput::from_mask(0x0f).unwrap();
        assert!(opposite.forward && opposite.backward && opposite.left && opposite.right);
        assert!(!opposite.jump && !opposite.sneak && !opposite.sprint);
    }

    #[test]
    fn rejects_bad_length_and_reserved_bit() {
        use PlayerInputError::*;
        assert_eq!(decode_player_input(&[]), Err(Truncated));
        assert_eq!(decode_player_input(&[0, 0]), Err(TrailingBytes));
        for reserved in 128..=255 {
            assert_eq!(decode_player_input(&[reserved]), Err(UnsupportedFlags));
        }
    }
}
