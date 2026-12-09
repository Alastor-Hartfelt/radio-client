//! Local v5 EaglerX → 26.2 Configuration → Play. No auth or public endpoint.
//! Capture mode stops at one column; live mode retains the shared Play reducer.
use crate::{
    dimension::DimensionLayout,
    direct_transport, eagler_sideband,
    eagler_v5::{Handshake, HandshakeError, Phase as HandshakePhase},
    interactions::BlockHit,
    network_chunk::NetworkChunk,
    offline_session::{OfflineSession, Phase, SceneUpdate, SessionError, SoundCue},
    play::{Movement, PlayerPosition},
    play_updates,
};

#[cfg(any(target_arch = "wasm32", test))]
use crate::player_input_wire::PlayerInput;

#[derive(Debug)]
pub enum DirectPlayError {
    Handshake(HandshakeError),
    Transport(String),
    Session(SessionError),
    WrongPhase,
}

pub struct DirectTerrain {
    pub chunk: NetworkChunk,
    pub layout: DimensionLayout,
    pub pose: PlayerPosition,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Capture,
    Live,
}

pub struct DirectPlay {
    mode: Mode,
    handshake: Handshake,
    session: OfflineSession,
    terrain: Option<DirectTerrain>,
    finished: bool,
    play_keep_alive_reply: bool,
}

impl DirectPlay {
    /// Original one-column terrain capture.
    pub fn new(username: &str) -> Result<Self, DirectPlayError> {
        Self::with_mode(username, Mode::Capture)
    }

    /// Keep reducing direct Play messages after the first terrain column.
    pub fn new_live(username: &str) -> Result<Self, DirectPlayError> {
        Self::with_mode(username, Mode::Live)
    }

    fn with_mode(username: &str, mode: Mode) -> Result<Self, DirectPlayError> {
        Ok(Self {
            mode,
            handshake: Handshake::new(username).map_err(DirectPlayError::Handshake)?,
            session: OfflineSession::default(),
            terrain: None,
            finished: false,
            play_keep_alive_reply: false,
        })
    }

    pub fn begin(&mut self) -> Result<Vec<u8>, DirectPlayError> {
        self.handshake
            .client_hello()
            .map_err(DirectPlayError::Handshake)
    }

    pub fn receive(&mut self, message: &[u8]) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        self.play_keep_alive_reply = false;
        if self.finished {
            return Err(DirectPlayError::WrongPhase);
        }
        let result = self.advance(message);
        if result.is_err() {
            self.finished = true;
        }
        result
    }

    /// Consumes evidence that the latest successful receive returned the exact
    /// raw Play Keep Alive echo. The caller must separately confirm it was sent.
    pub fn take_play_keep_alive_reply(&mut self) -> bool {
        std::mem::take(&mut self.play_keep_alive_reply)
    }

    fn advance(&mut self, message: &[u8]) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        if self.handshake.phase() != HandshakePhase::Complete {
            let next = self
                .handshake
                .receive(message)
                .map_err(DirectPlayError::Handshake)?;
            if let Some(reply) = next {
                return Ok(vec![reply]);
            }
            if self.handshake.phase() == HandshakePhase::Complete {
                if let Some(profile) = self.handshake.profile() {
                    self.session.local_preview_profile(profile.uuid);
                }
                return self
                    .session
                    .begin_direct_configuration()
                    .map(|body| vec![body])
                    .map_err(DirectPlayError::Session);
            }
            return Ok(Vec::new());
        }
        if eagler_sideband::is_sideband(message) {
            // V5 installs this reserved sideband even with null capabilities.
            // The fixture validates the envelope and ignores all addon actions.
            eagler_sideband::decode(message).map_err(|err| {
                DirectPlayError::Transport(format!("invalid Eagler sideband: {err:?}"))
            })?;
            return Ok(Vec::new());
        }
        let packet = direct_transport::decode_message(message)
            .map_err(|err| DirectPlayError::Transport(format!("{err:?}")))?;
        let keep_alive = if self.session.phase == Phase::Play
            && packet.id == play_updates::CLIENTBOUND_KEEP_ALIVE
        {
            play_updates::decode_keep_alive(&packet.payload).ok()
        } else {
            None
        };
        let replies = self
            .session
            .step_direct_packet(packet)
            .map_err(DirectPlayError::Session)?;
        // The shared packet reducer produces ordinary uncompressed Java frames;
        // a direct peer expects one raw packet per WebSocket binary message.
        let reply = Self::raw_replies(replies)?;
        if self.session.phase == Phase::ConfigurationFinished {
            self.session
                .enter_play()
                .map_err(DirectPlayError::Session)?;
        }
        if self.mode == Mode::Capture {
            self.capture_terrain()?;
        }
        self.play_keep_alive_reply = keep_alive.is_some_and(|counter| {
            let (id, body) = play_updates::encode_keep_alive(counter);
            matches!(reply.as_slice(), [raw]
                if raw.first() == Some(&(id as u8)) && raw[1..] == body)
        });
        Ok(reply)
    }

    fn capture_terrain(&mut self) -> Result<(), DirectPlayError> {
        for update in self.session.take_scene_updates() {
            if let SceneUpdate::Column(chunk, _) = update {
                let entry = self
                    .session
                    .play_entry()
                    .ok_or(DirectPlayError::WrongPhase)?;
                let pose = entry.position.ok_or(DirectPlayError::WrongPhase)?;
                self.terrain = Some(DirectTerrain {
                    chunk,
                    layout: entry.layout,
                    pose,
                });
            }
        }
        if self.terrain.is_some() {
            self.session
                .finish_play_input()
                .map_err(DirectPlayError::Session)?;
            self.finished = true;
        }
        Ok(())
    }

    fn raw_replies(plain: Vec<u8>) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        direct_transport::split_plain_replies(&plain)
            .map_err(|err| DirectPlayError::Transport(format!("{err:?}")))
    }

    fn ensure_live_play(&self) -> Result<(), DirectPlayError> {
        if !self.finished && self.mode == Mode::Live && self.session.phase == Phase::Play {
            Ok(())
        } else {
            Err(DirectPlayError::WrongPhase)
        }
    }

    pub fn session(&self) -> &OfflineSession {
        &self.session
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn session_mut(&mut self) -> &mut OfflineSession {
        &mut self.session
    }

    pub fn take_scene_updates(&mut self) -> Vec<SceneUpdate> {
        self.session.take_scene_updates()
    }

    pub fn take_sounds(&mut self) -> Vec<SoundCue> {
        self.session.take_sounds()
    }

    pub fn encode_and_record_movement(
        &mut self,
        movement: Movement,
    ) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        self.ensure_live_play()?;
        Self::raw_replies(
            self.session
                .encode_and_record_movement(movement)
                .map_err(DirectPlayError::Session)?,
        )
    }

    /// One complete unframed Java message on the local Direct Play route.
    /// This is a keyboard state, not a pose or movement flag.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn player_input(&self, input: PlayerInput) -> Result<[u8; 2], DirectPlayError> {
        self.ensure_live_play()?;
        Ok(input.encode())
    }

    pub fn select_hotbar(&mut self, slot: u8) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        self.ensure_live_play()?;
        Self::raw_replies(
            self.session
                .select_hotbar(slot)
                .map_err(DirectPlayError::Session)?,
        )
    }

    pub fn encode_block_action(
        &mut self,
        hit: BlockHit,
        break_block: bool,
    ) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        self.ensure_live_play()?;
        Self::raw_replies(
            self.session
                .encode_block_action(hit, break_block)
                .map_err(DirectPlayError::Session)?,
        )
    }

    pub fn encode_entity_action(
        &self,
        id: i32,
        relative_hit: [f64; 3],
        attack: bool,
    ) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        self.ensure_live_play()?;
        Self::raw_replies(
            self.session
                .encode_entity_action(id, relative_hit, attack)
                .map_err(DirectPlayError::Session)?,
        )
    }

    /// End a live stream. An open packet bundle remains a protocol error.
    pub fn finish_play_input(&mut self) -> Result<(), DirectPlayError> {
        if self.finished || self.mode != Mode::Live || !self.handshake_complete() {
            return Err(DirectPlayError::WrongPhase);
        }
        self.play_keep_alive_reply = false;
        self.finished = true;
        self.session
            .finish_play_input()
            .map_err(DirectPlayError::Session)
    }

    pub fn handshake_complete(&self) -> bool {
        self.handshake.phase() == HandshakePhase::Complete
    }

    pub fn take_terrain(&mut self) -> Option<DirectTerrain> {
        self.terrain.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_direct_starts_with_the_requested_no_auth_name() {
        let mut client = DirectPlay::new_live("Test_42").unwrap();
        assert_eq!(
            client.begin().unwrap(),
            b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x08\x05Radio\x04test\x00\x07Test_42"
        );
        let offer = b"\x02\x00\x05\x03\x08\x07Fixture\x04test\x00\x00\x00\x00";
        assert_eq!(
            client.receive(offer).unwrap(),
            [b"\x04\x07Test_42\x00\x00\x00\x00\x00\x00".to_vec()]
        );
    }

    #[test]
    fn direct_input_is_unframed_and_only_available_to_live_play() {
        let state = PlayerInput::from_mask(0x21).unwrap();
        let mut live = DirectPlay::new_live("Radio").unwrap();
        assert!(matches!(live.player_input(state), Err(DirectPlayError::WrongPhase)));
        live.session.phase = Phase::Play;
        assert_eq!(live.player_input(state).unwrap(), [0x2b, 0x21]);
        assert_eq!(live.player_input(PlayerInput::default()).unwrap(), [0x2b, 0]);
        live.finished = true;
        assert!(matches!(live.player_input(state), Err(DirectPlayError::WrongPhase)));
        let mut capture = DirectPlay::new("Radio").unwrap();
        capture.session.phase = Phase::Play;
        assert!(matches!(capture.player_input(state), Err(DirectPlayError::WrongPhase)));
    }


    #[test]
    fn sends_configuration_preferences_but_not_a_vanilla_ack_after_direct_finish() {
        let mut fixture = DirectPlay::new("Radio").unwrap();
        assert_eq!(fixture.begin().unwrap()[0], 1);
        let selector = b"\x02\x00\x05\x03\x08\x07Fixture\x04test\x00\x00\x00\x00";
        assert_eq!(fixture.receive(selector).unwrap()[0][0], 4);
        let mut allow = b"\x05\x05Radio".to_vec();
        allow.extend([0x11; 16]);
        allow.extend([0, 0]);
        assert_eq!(fixture.receive(&allow).unwrap(), [vec![8]]);
        assert_eq!(
            fixture.receive(&[9]).unwrap(),
            [b"\x00\x05en_us\x08\x00\x01\x7f\x01\x00\x00\x00".to_vec()]
        );
        assert!(fixture.receive(&[0xee, 0xa0, 0x7f]).unwrap().is_empty());
        assert_eq!(
            fixture.receive(b"\x05\x00\x00\x12\x34").unwrap(),
            [b"\x05\x00\x00\x12\x34".to_vec()]
        );
        assert_eq!(
            fixture.receive(b"\x04\x80\x01\x02\x03\x04\x05\x06\x07").unwrap(),
            [b"\x04\x80\x01\x02\x03\x04\x05\x06\x07".to_vec()]
        );
        assert!(!fixture.take_play_keep_alive_reply());
        assert_eq!(fixture.receive(&[3]).unwrap(), [vec![3]]);
        assert_eq!(fixture.session.phase, Phase::AwaitingPlayLogin);
        assert!(fixture.receive(b"\x2c\x80\x01\x02\x03\x04\x05\x06\x07").is_err());
        assert!(!fixture.take_play_keep_alive_reply());
    }

    fn enter_fixture_play(fixture: &mut DirectPlay) {
        assert_eq!(fixture.begin().unwrap()[0], 1);
        let offer = b"\x02\x00\x05\x03\x08\x07Fixture\x04test\x00\x00\x00\x00";
        assert_eq!(fixture.receive(offer).unwrap()[0][0], 4);
        let mut allow = b"\x05\x05Radio".to_vec();
        allow.extend([0x11; 16]);
        allow.extend([0, 0]);
        assert_eq!(fixture.receive(&allow).unwrap(), [vec![8]]);
        assert_eq!(fixture.receive(&[9]).unwrap()[0][0], 0);
        let dimension = b"\x07\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let biome = b"\x07\x18minecraft:worldgen/biome\x01\x10minecraft:plains\x00";
        assert!(fixture.receive(dimension).unwrap().is_empty());
        assert!(fixture.receive(biome).unwrap().is_empty());
        assert_eq!(fixture.receive(&[3]).unwrap(), [vec![3]]);

        let login = b"\x31\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        assert!(fixture.receive(login).unwrap().is_empty());
        let mut position = vec![0x48, 0xac, 2];
        for value in [2.0f64, 1.0, 3.0, 0.0, 0.0, 0.0] {
            position.extend(value.to_be_bytes());
        }
        position.extend([0; 12]);
        let replies = fixture.receive(&position).unwrap();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[0], [0, 0xac, 2]);
        assert_eq!((replies[1][0], replies[1].len()), (0x1f, 34));
    }

    fn empty_column() -> Vec<u8> {
        let mut chunk = vec![0x2d];
        chunk.extend([0; 8]); // world column (0,0)
        chunk.extend([0, 8]); // zero heightmaps, eight section bytes
        chunk.extend([0; 8]); // empty counts, single-valued air and biome zero
        chunk.extend([0; 7]); // no block entities or lighting data
        chunk
    }

    #[test]
    fn capture_stops_but_live_reduces_updates_after_the_first_column() {
        let mut capture = DirectPlay::new("Radio").unwrap();
        enter_fixture_play(&mut capture);
        assert!(capture.receive(&empty_column()).unwrap().is_empty());
        assert!(capture.take_terrain().is_some());
        assert!(matches!(
            capture.receive(&[0x25; 9]),
            Err(DirectPlayError::WrongPhase)
        ));

        let mut live = DirectPlay::new_live("Radio").unwrap();
        enter_fixture_play(&mut live);
        assert!(live.receive(&empty_column()).unwrap().is_empty());
        assert!(live.take_terrain().is_none());
        assert!(matches!(
            live.take_scene_updates().as_slice(),
            [SceneUpdate::Column(..)]
        ));
        assert!(live
            .receive(&[0x25, 0, 0, 0, 0, 0, 0, 0, 0])
            .unwrap()
            .is_empty());
        assert!(matches!(
            live.take_scene_updates().as_slice(),
            [SceneUpdate::Unload([0, 0])]
        ));
        assert_eq!(live.session().phase, Phase::Play);
    }

    #[test]
    fn live_controls_emit_individual_raw_ws_messages() {
        use crate::{
            interactions::{BlockFace, BlockPosition},
            play::MovementChange,
        };
        let mut live = DirectPlay::new_live("Radio").unwrap();
        assert!(matches!(
            live.select_hotbar(1),
            Err(DirectPlayError::WrongPhase)
        ));
        enter_fixture_play(&mut live);
        let motion = Movement {
            change: MovementChange::Position([3.0, 1.0, 3.0]),
            on_ground: true,
            horizontal_collision: false,
        };
        let replies = live.encode_and_record_movement(motion).unwrap();
        assert_eq!(
            (replies.len(), replies[0][0], replies[0].len()),
            (1, 0x1e, 26)
        );
        assert_eq!(
            live.session()
                .play_entry()
                .unwrap()
                .position
                .unwrap()
                .position,
            [3.0, 1.0, 3.0]
        );
        assert_eq!(live.select_hotbar(2).unwrap(), [vec![0x35, 0, 2]]);
        assert!(live.select_hotbar(2).unwrap().is_empty());

        let hit = BlockHit {
            position: BlockPosition { x: 3, y: 1, z: 3 },
            face: BlockFace::Up,
            cursor: [0.5, 1.0, 0.5],
            inside_block: false,
            world_border: false,
        };
        let replies = live.encode_block_action(hit, true).unwrap();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[0][0], 0x29);
        assert_eq!(replies[1], [0x3f, 0]);
        assert!(
            live.take_scene_updates().is_empty(),
            "no speculative block mutation"
        );
    }

    #[test]
    fn reports_only_an_immediate_exact_play_keep_alive_echo_once() {
        let mut live = DirectPlay::new_live("Radio").unwrap();
        enter_fixture_play(&mut live);
        let heartbeat = b"\x2c\x80\x01\x02\x03\x04\x05\x06\x07";
        let echo = b"\x1c\x80\x01\x02\x03\x04\x05\x06\x07";
        assert_eq!(live.receive(heartbeat).unwrap(), [echo.to_vec()]);
        assert!(live.take_play_keep_alive_reply());
        assert!(!live.take_play_keep_alive_reply());

        assert_eq!(live.receive(heartbeat).unwrap(), [echo.to_vec()]);
        assert!(live.receive(&[0xee, 0xa0, 0x7f]).unwrap().is_empty());
        assert!(!live.take_play_keep_alive_reply());

        assert!(live.receive(&[0]).unwrap().is_empty());
        assert!(live.receive(heartbeat).unwrap().is_empty());
        assert!(!live.take_play_keep_alive_reply());
        assert_eq!(live.receive(&[0]).unwrap(), [echo.to_vec()]);
        assert!(!live.take_play_keep_alive_reply());

        for malformed in [&heartbeat[..8], &b"\x2c\x80\x01\x02\x03\x04\x05\x06\x07\x00"[..]] {
            let mut live = DirectPlay::new_live("Radio").unwrap();
            enter_fixture_play(&mut live);
            assert_eq!(live.receive(heartbeat).unwrap(), [echo.to_vec()]);
            assert!(live.receive(malformed).is_err());
            assert!(!live.take_play_keep_alive_reply());
        }
    }

    #[test]
    fn live_bundle_replies_wait_for_close_and_partial_close_fails() {
        let mut live = DirectPlay::new_live("Radio").unwrap();
        enter_fixture_play(&mut live);
        let ping = [0x3d, 0x7f, 0, 0, 1];
        assert!(live.receive(&[0]).unwrap().is_empty());
        assert!(live.receive(&ping).unwrap().is_empty());
        assert_eq!(live.receive(&[0]).unwrap(), [vec![0x2d, 0x7f, 0, 0, 1]]);
        assert!(live.receive(&[0]).unwrap().is_empty());
        assert!(matches!(
            live.finish_play_input(),
            Err(DirectPlayError::Session(SessionError::PlayBundle(_)))
        ));
        assert!(matches!(
            live.receive(&[0]),
            Err(DirectPlayError::WrongPhase)
        ));
    }
}
