//! Bounded codecs for the initial Java 26.2 / protocol 776 Play exchange.
//! Packet IDs and layouts: mc26-data v0.262.2 packets.json and packet_schema.json.
//! These are packet fields only, not movement simulation or server interoperability.
use crate::{
    advancement_wire::{self, AdvancementWireError},
    attribute_wire::{self, AttributeError},
    boss_bar_wire::{self, BossBarError},
    block_entity_data_wire::{self, BlockEntityDataError},
    command_tree_wire::{self, CommandTreeError},
    config_safety::{self, ConfigSafetyError},
    entity_link_wire::{self, EntityLinkWireError},
    entity_metadata_wire::{self, EntityMetadataError},
    entity_wire::{self, EntityWireError},
    equipment_wire::{self, EquipmentError},
    gameplay_notice_wire::{self, GameplayNoticeError},
    mob_effect_wire::{self, MobEffectWireError},
    map_data_wire::{self, MapDataWireError},
    item_cooldown_wire::{self, ItemCooldownWireError},
    block_event_wire::{self, BlockEventWireError},
    level_event_wire::{self, LevelEventWireError},
    passengers_wire::{self, PassengerWireError},
    play_startup_wire::{self, PlayStartupError},
    play_metadata::{self, PlayMetadataError},
    system_chat_wire::{self, SystemChatError},
    scoreboard_wire::{self, ScoreboardWireError},
    teams_wire::{self, TeamError},
    tracking_notice_wire::{self, TrackingNoticeError},
    framing::MAX_PACKET_BYTES,
    player_info_wire::{self, PlayerInfoError},
    recipe_sync_wire::{self, RecipeSyncError},
    server_links::{self, ServerLinksError},
    protocol::{decode_varint, encode_varint, DecodeError},
};

pub const CLIENTBOUND_DISCONNECT: i32 = 0x20;
pub const CLIENTBOUND_LOGIN: i32 = 0x31;
pub const CLIENTBOUND_POSITION: i32 = 0x48;
pub const CLIENTBOUND_RESPAWN: i32 = 0x52;
pub const SERVERBOUND_TELEPORT_ACK: i32 = 0x00;
pub const SERVERBOUND_MOVE_POSITION: i32 = 0x1e;
pub const SERVERBOUND_MOVE_POSITION_ROTATION: i32 = 0x1f;
pub const SERVERBOUND_MOVE_ROTATION: i32 = 0x20;
pub const SERVERBOUND_MOVE_STATUS: i32 = 0x21;
pub const SERVERBOUND_PLAYER_LOADED: i32 = 0x2c;

const MAX_DIMENSIONS: usize = 1024; // Local fixture resource bound.
const MAX_IDENTIFIER_BYTES: usize = 32_767; // Resource identifiers use ASCII.

#[derive(Debug, PartialEq, Eq)]
pub enum PlayError {
    UnsupportedPacket(i32),
    PacketTooLarge,
    Truncated,
    InvalidVarInt,
    InvalidLength,
    InvalidIdentifier,
    InvalidBoolean,
    InvalidGameMode,
    NegativeId,
    NonFiniteMovement,
    TrailingBytes,
    ServerLinks(ServerLinksError),
    CommandTree(CommandTreeError),
    DisconnectReason(ConfigSafetyError),
    BossBar(BossBarError),
    Scoreboard(ScoreboardWireError),
    Team(TeamError),
    EntityLink(EntityLinkWireError),
    BlockEntityData(BlockEntityDataError),
    EntityMetadata(EntityMetadataError),
    MotionNotice(EntityWireError),
    Equipment(EquipmentError),
    GameplayNotice(GameplayNoticeError),
    MobEffect(MobEffectWireError),
    Passengers(PassengerWireError),
    Attributes(AttributeError),
    Advancement(AdvancementWireError),
    TrackingNotice(TrackingNoticeError),
    MapData(MapDataWireError),
    ItemCooldown(ItemCooldownWireError),
    BlockEvent(BlockEventWireError),
    LevelEvent(LevelEventWireError),
    StartupMetadata(PlayStartupError),
    BorderDelta(PlayMetadataError),
    SystemChat(SystemChatError),
    PlayerInfo(PlayerInfoError),
    RecipeSync(RecipeSyncError),
}

#[derive(Debug, PartialEq)]
pub enum PlayPacket<'a> {
    Login(PlayLogin<'a>),
    Position(PlayerPosition),
    Respawn(Respawn<'a>),
    Disconnected,
    IgnoredServerLinks,
    IgnoredMetadata,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PlayLogin<'a> {
    pub player_id: i32,
    pub hardcore: bool,
    pub levels: Vec<&'a str>,
    pub max_players: i32,
    pub chunk_radius: i32,
    pub simulation_distance: i32,
    pub reduced_debug_info: bool,
    pub show_death_screen: bool,
    pub limited_crafting: bool,
    pub spawn: SpawnInfo<'a>,
    pub online_mode: bool,
    pub enforces_secure_chat: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SpawnInfo<'a> {
    /// Dynamic dimension-type registry index, without a client-side lookup.
    pub dimension_type: i32,
    pub dimension: &'a str,
    pub seed: i64,
    pub game_mode: u8,
    pub previous_game_mode: Option<u8>,
    pub is_debug: bool,
    pub is_flat: bool,
    pub last_death_location: Option<DeathLocation<'a>>,
    pub portal_cooldown: i32,
    pub sea_level: i32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DeathLocation<'a> {
    pub dimension: &'a str,
    /// Packed BlockPos bits, preserving the complete signed-coordinate encoding.
    pub packed_position: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Respawn<'a> {
    pub spawn: SpawnInfo<'a>,
    pub data_to_keep: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerPosition {
    pub teleport_id: i32,
    pub position: [f64; 3],
    pub delta_movement: [f64; 3],
    pub rotation: Rotation,
    /// Wire flags preserved for the caller. This codec does not apply relative transforms.
    pub relative_flags: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation {
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Movement {
    pub change: MovementChange,
    pub on_ground: bool,
    pub horizontal_collision: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MovementChange {
    Position([f64; 3]),
    PositionRotation([f64; 3], Rotation),
    Rotation(Rotation),
    StatusOnly,
}

/// Decode a packet whose transport framing, compression, and ID are already separated.
pub fn decode_clientbound_packet(id: i32, payload: &[u8]) -> Result<PlayPacket<'_>, PlayError> {
    if payload.len() >= MAX_PACKET_BYTES {
        return Err(PlayError::PacketTooLarge);
    }
    if id == CLIENTBOUND_DISCONNECT {
        config_safety::discard_disconnect_reason(payload).map_err(PlayError::DisconnectReason)?;
        return Ok(PlayPacket::Disconnected);
    }
    if id == server_links::CLIENTBOUND_PLAY {
        server_links::discard_links(payload).map_err(PlayError::ServerLinks)?;
        return Ok(PlayPacket::IgnoredServerLinks);
    }
    match id {
        attribute_wire::PLAY_UPDATE_ATTRIBUTES_ID =>
            attribute_wire::validate_update_attributes(payload).map_err(PlayError::Attributes)?,
        play_startup_wire::DEFAULT_SPAWN_POSITION_ID
        | play_startup_wire::PERMISSION_ENTITY_EVENT_ID
        | play_startup_wire::RECIPE_BOOK_SETTINGS_ID =>
            play_startup_wire::discard_startup_metadata(id, payload).map_err(PlayError::StartupMetadata)?,
        system_chat_wire::SYSTEM_CHAT_ID | system_chat_wire::ACTION_BAR_ID =>
            system_chat_wire::discard_chat(id, payload).map_err(PlayError::SystemChat)?,
        block_entity_data_wire::BLOCK_ENTITY_DATA_ID =>
            block_entity_data_wire::discard_block_entity_data(payload).map_err(PlayError::BlockEntityData)?,
        entity_link_wire::SET_ENTITY_LINK_ID =>
            entity_link_wire::discard_entity_link(payload).map_err(PlayError::EntityLink)?,
        entity_metadata_wire::SET_ENTITY_DATA_ID =>
            entity_metadata_wire::discard_entity_metadata(payload).map_err(PlayError::EntityMetadata)?,
        gameplay_notice_wire::ANIMATE_ID | gameplay_notice_wire::TAKE_ITEM_ENTITY_ID =>
            gameplay_notice_wire::discard_gameplay_notice(id, payload).map_err(PlayError::GameplayNotice)?,
        mob_effect_wire::UPDATE_MOB_EFFECT_ID | mob_effect_wire::REMOVE_MOB_EFFECT_ID =>
            mob_effect_wire::discard_mob_effect(id, payload).map_err(PlayError::MobEffect)?,
        entity_wire::CLIENTBOUND_ROTATE_HEAD | entity_wire::CLIENTBOUND_SET_MOTION =>
            entity_wire::discard_motion_notice(id, payload).map_err(PlayError::MotionNotice)?,
        play_metadata::SET_BORDER_CENTER_ID | play_metadata::SET_BORDER_LERP_SIZE_ID
        | play_metadata::SET_BORDER_SIZE_ID | play_metadata::SET_BORDER_WARNING_DELAY_ID
        | play_metadata::SET_BORDER_WARNING_DISTANCE_ID =>
            play_metadata::discard_border_delta(id, payload).map_err(PlayError::BorderDelta)?,
        passengers_wire::SET_PASSENGERS_ID =>
            passengers_wire::discard_passengers(payload).map_err(PlayError::Passengers)?,
        equipment_wire::PLAY_SET_EQUIPMENT_ID =>
            equipment_wire::validate_set_equipment(payload).map_err(PlayError::Equipment)?,
        boss_bar_wire::CLIENTBOUND_PLAY =>
            boss_bar_wire::discard_boss_bar(payload).map_err(PlayError::BossBar)?,
        scoreboard_wire::SET_OBJECTIVE_ID | scoreboard_wire::SET_DISPLAY_OBJECTIVE_ID
        | scoreboard_wire::SET_SCORE_ID | scoreboard_wire::RESET_SCORE_ID =>
            scoreboard_wire::discard_scoreboard(id, payload).map_err(PlayError::Scoreboard)?,
        teams_wire::PLAY_SET_TEAM_ID =>
            teams_wire::validate_set_team(payload).map_err(PlayError::Team)?,
        command_tree_wire::CLIENTBOUND_COMMANDS =>
            command_tree_wire::validate_commands(payload).map_err(PlayError::CommandTree)?,
        player_info_wire::PLAY_PLAYER_INFO_UPDATE_ID =>
            player_info_wire::validate_player_info_update(payload).map_err(PlayError::PlayerInfo)?,
        player_info_wire::PLAY_PLAYER_INFO_REMOVE_ID =>
            player_info_wire::validate_player_info_remove(payload).map_err(PlayError::PlayerInfo)?,
        tracking_notice_wire::BLOCK_DESTRUCTION_ID | tracking_notice_wire::PROJECTILE_POWER_ID =>
            tracking_notice_wire::discard_tracking_notice(id, payload).map_err(PlayError::TrackingNotice)?,
        level_event_wire::LEVEL_EVENT_ID =>
            level_event_wire::discard_level_event(payload).map_err(PlayError::LevelEvent)?,
        block_event_wire::BLOCK_EVENT_ID =>
            block_event_wire::discard_block_event(payload).map_err(PlayError::BlockEvent)?,
        item_cooldown_wire::ITEM_COOLDOWN_ID =>
            item_cooldown_wire::discard_item_cooldown(payload).map_err(PlayError::ItemCooldown)?,
        map_data_wire::MAP_ITEM_DATA_ID =>
            map_data_wire::discard_map_item_data(payload).map_err(PlayError::MapData)?,
        advancement_wire::UPDATE_ADVANCEMENTS_ID =>
            advancement_wire::discard_update_advancements(payload).map_err(PlayError::Advancement)?,
        recipe_sync_wire::RECIPE_BOOK_ADD_ID =>
            recipe_sync_wire::discard_recipe_book_add(payload).map_err(PlayError::RecipeSync)?,
        recipe_sync_wire::CLIENTBOUND_PLAY =>
            recipe_sync_wire::validate_update_recipes(payload).map_err(PlayError::RecipeSync)?,
        _ => return decode_player_packet(id, payload),
    }
    // Receipt only: don't transfer the payload into session storage or any UI.
    Ok(PlayPacket::IgnoredMetadata)
}

fn decode_player_packet(id: i32, payload: &[u8]) -> Result<PlayPacket<'_>, PlayError> {
    let mut r = Reader(payload);
    let packet = match id {
        CLIENTBOUND_LOGIN => PlayPacket::Login(r.login()?),
        CLIENTBOUND_POSITION => PlayPacket::Position(PlayerPosition {
            teleport_id: r.nonnegative()?,
            position: r.vec3()?,
            delta_movement: r.vec3()?,
            rotation: r.rotation()?,
            relative_flags: u32::from_be_bytes(r.array()?),
        }),
        CLIENTBOUND_RESPAWN => PlayPacket::Respawn(Respawn {
            spawn: r.spawn()?,
            data_to_keep: r.byte()?,
        }),
        other => return Err(PlayError::UnsupportedPacket(other)),
    };
    if !r.0.is_empty() {
        return Err(PlayError::TrailingBytes);
    }
    Ok(packet)
}

pub fn encode_teleport_ack(teleport_id: i32) -> Result<(i32, Vec<u8>), PlayError> {
    if teleport_id < 0 {
        return Err(PlayError::NegativeId);
    }
    let mut payload = Vec::with_capacity(5);
    encode_varint(teleport_id, &mut payload);
    Ok((SERVERBOUND_TELEPORT_ACK, payload))
}

pub fn encode_movement(movement: Movement) -> Result<(i32, Vec<u8>), PlayError> {
    fn push_position(bytes: &mut Vec<u8>, position: [f64; 3]) -> Result<(), PlayError> {
        for coord in position {
            if !coord.is_finite() {
                return Err(PlayError::NonFiniteMovement);
            }
            bytes.extend_from_slice(&coord.to_be_bytes());
        }
        Ok(())
    }
    fn push_rotation(bytes: &mut Vec<u8>, rotation: Rotation) -> Result<(), PlayError> {
        for angle in [rotation.yaw, rotation.pitch] {
            if !angle.is_finite() {
                return Err(PlayError::NonFiniteMovement);
            }
            bytes.extend_from_slice(&angle.to_be_bytes());
        }
        Ok(())
    }

    let mut payload = Vec::with_capacity(33);
    let id = match movement.change {
        MovementChange::Position(position) => {
            push_position(&mut payload, position)?;
            SERVERBOUND_MOVE_POSITION
        }
        MovementChange::PositionRotation(position, rotation) => {
            push_position(&mut payload, position)?;
            push_rotation(&mut payload, rotation)?;
            SERVERBOUND_MOVE_POSITION_ROTATION
        }
        MovementChange::Rotation(rotation) => {
            push_rotation(&mut payload, rotation)?;
            SERVERBOUND_MOVE_ROTATION
        }
        MovementChange::StatusOnly => SERVERBOUND_MOVE_STATUS,
    };
    payload.push(u8::from(movement.on_ground) | (u8::from(movement.horizontal_collision) << 1));
    Ok((id, payload))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], PlayError> {
        if length > self.0.len() {
            return Err(PlayError::Truncated);
        }
        let (bytes, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], PlayError> {
        self.take(N)?.try_into().map_err(|_| PlayError::Truncated)
    }

    fn byte(&mut self) -> Result<u8, PlayError> {
        Ok(self.array::<1>()?[0])
    }

    fn boolean(&mut self) -> Result<bool, PlayError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(PlayError::InvalidBoolean),
        }
    }

    fn varint(&mut self) -> Result<i32, PlayError> {
        let (value, used) = decode_varint(self.0).map_err(|error| match error {
            DecodeError::Incomplete => PlayError::Truncated,
            DecodeError::Overflow => PlayError::InvalidVarInt,
        })?;
        self.take(used)?;
        Ok(value)
    }

    fn nonnegative(&mut self) -> Result<i32, PlayError> {
        let value = self.varint()?;
        if value < 0 {
            return Err(PlayError::NegativeId);
        }
        Ok(value)
    }

    fn identifier(&mut self) -> Result<&'a str, PlayError> {
        let length = usize::try_from(self.varint()?).map_err(|_| PlayError::InvalidLength)?;
        if length == 0 || length > MAX_IDENTIFIER_BYTES {
            return Err(PlayError::InvalidLength);
        }
        let value =
            std::str::from_utf8(self.take(length)?).map_err(|_| PlayError::InvalidIdentifier)?;
        fn namespace(byte: u8) -> bool {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
        }
        let path = match value.split_once(':') {
            Some((prefix, path)) if prefix.bytes().all(namespace) => path,
            Some(_) => return Err(PlayError::InvalidIdentifier),
            None => value,
        };
        if path.is_empty() || !path.bytes().all(|byte| namespace(byte) || byte == b'/') {
            return Err(PlayError::InvalidIdentifier);
        }
        Ok(value)
    }

    fn vec3(&mut self) -> Result<[f64; 3], PlayError> {
        let coords = [
            f64::from_be_bytes(self.array()?),
            f64::from_be_bytes(self.array()?),
            f64::from_be_bytes(self.array()?),
        ];
        if coords.iter().all(|coord| coord.is_finite()) {
            Ok(coords)
        } else {
            Err(PlayError::NonFiniteMovement)
        }
    }

    fn rotation(&mut self) -> Result<Rotation, PlayError> {
        let yaw = f32::from_be_bytes(self.array()?);
        let pitch = f32::from_be_bytes(self.array()?);
        if yaw.is_finite() && pitch.is_finite() {
            Ok(Rotation { yaw, pitch })
        } else {
            Err(PlayError::NonFiniteMovement)
        }
    }

    fn login(&mut self) -> Result<PlayLogin<'a>, PlayError> {
        let player_id = i32::from_be_bytes(self.array()?);
        let hardcore = self.boolean()?;
        let level_count = usize::try_from(self.varint()?).map_err(|_| PlayError::InvalidLength)?;
        if level_count > MAX_DIMENSIONS || level_count > self.0.len() / 2 {
            return Err(PlayError::InvalidLength);
        }
        let mut levels = Vec::with_capacity(level_count);
        for _ in 0..level_count {
            levels.push(self.identifier()?);
        }
        Ok(PlayLogin {
            player_id,
            hardcore,
            levels,
            max_players: self.varint()?,
            chunk_radius: self.varint()?,
            simulation_distance: self.varint()?,
            reduced_debug_info: self.boolean()?,
            show_death_screen: self.boolean()?,
            limited_crafting: self.boolean()?,
            spawn: self.spawn()?,
            online_mode: self.boolean()?,
            enforces_secure_chat: self.boolean()?,
        })
    }

    fn spawn(&mut self) -> Result<SpawnInfo<'a>, PlayError> {
        let dimension_type = self.nonnegative()?;
        let dimension = self.identifier()?;
        let seed = i64::from_be_bytes(self.array()?);
        let game_mode = self.byte()?;
        let previous_game_mode = match self.byte()? {
            0xff => None,
            mode @ 0..=3 => Some(mode),
            _ => return Err(PlayError::InvalidGameMode),
        };
        if game_mode > 3 {
            return Err(PlayError::InvalidGameMode);
        }
        let is_debug = self.boolean()?;
        let is_flat = self.boolean()?;
        let last_death_location = if self.boolean()? {
            Some(DeathLocation {
                dimension: self.identifier()?,
                packed_position: i64::from_be_bytes(self.array()?),
            })
        } else {
            None
        };
        Ok(SpawnInfo {
            dimension_type,
            dimension,
            seed,
            game_mode,
            previous_game_mode,
            is_debug,
            is_flat,
            last_death_location,
            portal_cooldown: self.varint()?,
            sea_level: self.varint()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPAWN: &[u8] =
        b"\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f";
    const LOGIN_PREFIX: &[u8] =
        b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00";

    #[test]
    fn play_disconnect_is_terminal_and_never_exposes_reason_text() {
        let expected = Ok(PlayPacket::Disconnected);
        for bytes in [
            &[8, 0, 5, 97, 98, 99, 100, 101][..],
            &[10, 8, 0, 4, 116, 101, 120, 116, 0, 2, 72, 105, 0][..],
            &[9, 8, 0, 0, 0, 1, 0, 2, 72, 105][..],
        ] {
            assert_eq!(decode_clientbound_packet(0x20, bytes), expected);
        }
        assert_eq!(decode_clientbound_packet(0x20, &[8, 0, 1, 97, 0]),
            Err(PlayError::DisconnectReason(ConfigSafetyError::TrailingBytes)));
        assert_eq!(decode_clientbound_packet(0x20, &[3, 0, 0, 0, 0]),
            Err(PlayError::DisconnectReason(ConfigSafetyError::InvalidTextRoot(3))));
        assert_eq!(decode_clientbound_packet(0x20, &[0; 65537]),
            Err(PlayError::DisconnectReason(ConfigSafetyError::PacketTooLarge)));
    }

    #[test]
    fn login_and_respawn_keep_their_distinct_trailing_fields() {
        let mut payload = LOGIN_PREFIX.to_vec();
        payload.extend(SPAWN);
        payload.extend([0, 1]);
        let PlayPacket::Login(login) = decode_clientbound_packet(0x31, &payload).unwrap() else {
            panic!("expected login");
        };
        assert_eq!(login.player_id, 23);
        assert_eq!(login.levels, ["minecraft:overworld"]);
        assert_eq!(login.chunk_radius, 8);
        assert_eq!(login.spawn.dimension_type, 0);
        assert_eq!(login.spawn.seed, 42);
        assert_eq!(login.spawn.game_mode, 1);
        assert_eq!(login.spawn.previous_game_mode, None);
        assert!(login.spawn.is_flat);
        assert_eq!(login.spawn.sea_level, 63);
        assert!(!login.online_mode);
        assert!(login.enforces_secure_chat);
        assert_eq!(
            decode_clientbound_packet(0x31, &payload[..payload.len() - 1]),
            Err(PlayError::Truncated)
        );
        payload.push(0);
        assert_eq!(
            decode_clientbound_packet(0x31, &payload),
            Err(PlayError::TrailingBytes)
        );

        let mut respawn = SPAWN[..SPAWN.len() - 3].to_vec();
        respawn.extend(b"\x01\x07the_end\xff\xff\xff\xff\xff\xff\xff\xff\x05\x40\x03");
        let PlayPacket::Respawn(respawn) = decode_clientbound_packet(0x52, &respawn).unwrap()
        else {
            panic!("expected respawn");
        };
        assert_eq!(
            respawn.spawn.last_death_location,
            Some(DeathLocation {
                dimension: "the_end",
                packed_position: -1
            })
        );
        assert_eq!(respawn.spawn.portal_cooldown, 5);
        assert_eq!(respawn.spawn.sea_level, 64);
        assert_eq!(respawn.data_to_keep, 3);
    }

    #[test]
    fn position_has_delta_rotation_and_32_bit_flags() {
        let mut fixture = vec![0xac, 2]; // teleport ID 300
        fixture.extend(b"\x3f\xf0\x00\x00\x00\x00\x00\x00\xc0\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        fixture.extend([0; 24]); // delta zero
        fixture.extend(b"\x42\xb4\x00\x00\xc1\x20\x00\x00\x00\x00\x01\x21");
        assert_eq!(
            decode_clientbound_packet(0x48, &fixture),
            Ok(PlayPacket::Position(PlayerPosition {
                teleport_id: 300,
                position: [1.0, -2.0, 0.0],
                delta_movement: [0.0; 3],
                rotation: Rotation {
                    yaw: 90.0,
                    pitch: -10.0
                },
                relative_flags: 0x121,
            }))
        );
        assert_eq!(encode_teleport_ack(300), Ok((0x00, vec![0xac, 2])));
        assert_eq!(encode_teleport_ack(-1), Err(PlayError::NegativeId));
        assert_eq!(
            decode_clientbound_packet(0x48, &fixture[..fixture.len() - 3]),
            Err(PlayError::Truncated)
        );
        fixture[2..10].copy_from_slice(&f64::INFINITY.to_be_bytes());
        assert_eq!(
            decode_clientbound_packet(0x48, &fixture),
            Err(PlayError::NonFiniteMovement)
        );
    }

    #[test]
    fn movement_variants_encode_big_endian_values_and_flags() {
        let rotation = Rotation {
            yaw: 90.0,
            pitch: -10.0,
        };
        let position = [1.0, -2.0, 0.0];
        let encode = |change| {
            encode_movement(Movement {
                change,
                on_ground: false,
                horizontal_collision: true,
            })
            .unwrap()
        };
        let expected_position = b"\x3f\xf0\x00\x00\x00\x00\x00\x00\xc0\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
        let expected_rotation = b"\x42\xb4\x00\x00\xc1\x20\x00\x00";
        assert_eq!(
            encode(MovementChange::Position(position)),
            (0x1e, [expected_position.as_slice(), &[2]].concat())
        );
        assert_eq!(
            encode(MovementChange::PositionRotation(position, rotation)),
            (
                0x1f,
                [expected_position.as_slice(), expected_rotation, &[2]].concat()
            )
        );
        assert_eq!(
            encode(MovementChange::Rotation(rotation)),
            (0x20, [expected_rotation.as_slice(), &[2]].concat())
        );
        assert_eq!(encode(MovementChange::StatusOnly), (0x21, vec![2]));
        assert_eq!(
            encode_movement(Movement {
                change: MovementChange::StatusOnly,
                on_ground: true,
                horizontal_collision: true
            }),
            Ok((0x21, vec![3]))
        );
        assert_eq!(
            encode_movement(Movement {
                change: MovementChange::Position([0.0, f64::NAN, 0.0]),
                on_ground: false,
                horizontal_collision: false
            }),
            Err(PlayError::NonFiniteMovement)
        );
    }

    #[test]
    fn rejects_invalid_field_values_and_keeps_other_play_ids_unimplemented() {
        assert_eq!(
            decode_clientbound_packet(0x49, &[]),
            Err(PlayError::UnsupportedPacket(0x49))
        );
        assert_eq!(
            decode_clientbound_packet(0x31, b"\x00\x00\x00\x17\x02"),
            Err(PlayError::InvalidBoolean)
        );
        assert_eq!(
            decode_clientbound_packet(0x31, b"\x00\x00\x00\x17\x00\x81\x08"),
            Err(PlayError::InvalidLength)
        );
        assert_eq!(
            decode_clientbound_packet(0x52, b"\x00\x02A!"),
            Err(PlayError::InvalidIdentifier)
        );
        assert_eq!(
            decode_clientbound_packet(0x52, b"\x80\x80\x80\x80\x10"),
            Err(PlayError::InvalidVarInt)
        );
        let mut payload = SPAWN.to_vec();
        payload[30] = 5;
        payload.push(0);
        assert_eq!(
            decode_clientbound_packet(0x52, &payload),
            Err(PlayError::InvalidGameMode)
        );
    }
}


// Verify the normal, receipt-only Play dispatch used by all transports.
#[cfg(test)]
mod mob_effect_receipts {
    use super::*;

    #[test]
    fn joins_valid_effect_notices_without_exporting_them() {
        assert_eq!(
            decode_clientbound_packet(0x84, &[42, 0, 1, 0xd8, 0x04, 6]),
            Ok(PlayPacket::IgnoredMetadata),
        );
        assert_eq!(
            decode_clientbound_packet(0x4e, &[42, 0]),
            Ok(PlayPacket::IgnoredMetadata),
        );
        assert_eq!(
            decode_clientbound_packet(0x84, &[42, 0, 1, 0xd8, 0x04, 16]),
            Err(PlayError::MobEffect(MobEffectWireError::InvalidFlags)),
        );
    }
}


#[cfg(test)]
mod motion_notices {
    use super::*;

    #[test]
    fn receipts_motion_without_exporting_a_transform() {
        assert_eq!(
            decode_clientbound_packet(0x53, &[23, 0xc0]),
            Ok(PlayPacket::IgnoredMetadata),
        );
        assert_eq!(
            decode_clientbound_packet(0x65, &[23, 0xf1, 0xff, 0x3f, 0xfe, 0xff, 0xff]),
            Ok(PlayPacket::IgnoredMetadata),
        );
        assert_eq!(
            decode_clientbound_packet(0x65, &[23, 0xf1]),
            Err(PlayError::MotionNotice(EntityWireError::Truncated)),
        );
    }
}

#[cfg(test)]
mod border_delta_receipts {
    use super::*;

    #[test]
    fn dispatch_validates_border_change_without_exporting_state() {
        assert_eq!(
            decode_clientbound_packet(0x5b, &[0x0f]),
            Ok(PlayPacket::IgnoredMetadata),
        );
        assert_eq!(
            decode_clientbound_packet(0x5c, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            Err(PlayError::BorderDelta(PlayMetadataError::InvalidBorder)),
        );
    }
}

#[cfg(test)]
mod passenger_receipt {
    use super::*;

    #[test]
    fn checks_vehicle_pairing_without_exporting_any_mount_state() {
        assert_eq!(
            decode_clientbound_packet(0x6b, &[0xac, 2, 2, 23, 0xad, 2]),
            Ok(PlayPacket::IgnoredMetadata),
        );
        assert_eq!(
            decode_clientbound_packet(0x6b, &[23, 1, 23]),
            Err(PlayError::Passengers(PassengerWireError::SelfPassenger)),
        );
    }
}
