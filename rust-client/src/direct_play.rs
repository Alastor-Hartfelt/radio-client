//! Local v5 EaglerX → 26.2 Configuration → Play fixture. No auth or public endpoint.
use crate::{
    dimension::DimensionLayout,
    direct_transport, eagler_sideband,
    eagler_v5::{Handshake, HandshakeError, Phase as HandshakePhase},
    network_chunk::NetworkChunk,
    offline_session::{OfflineSession, Phase, SceneUpdate, SessionError},
    play::PlayerPosition,
};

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

pub struct DirectPlay {
    handshake: Handshake,
    session: OfflineSession,
    terrain: Option<DirectTerrain>,
    finished: bool,
}

impl DirectPlay {
    pub fn new(username: &str) -> Result<Self, DirectPlayError> {
        Ok(Self {
            handshake: Handshake::new(username).map_err(DirectPlayError::Handshake)?,
            session: OfflineSession::default(),
            terrain: None,
            finished: false,
        })
    }

    pub fn begin(&mut self) -> Result<Vec<u8>, DirectPlayError> {
        self.handshake
            .client_hello()
            .map_err(DirectPlayError::Handshake)
    }

    pub fn receive(&mut self, message: &[u8]) -> Result<Vec<Vec<u8>>, DirectPlayError> {
        if self.finished {
            return Err(DirectPlayError::WrongPhase);
        }
        let result = self.advance(message);
        if result.is_err() {
            self.finished = true;
        }
        result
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
        let replies = self
            .session
            .step_direct_packet(packet)
            .map_err(DirectPlayError::Session)?;
        // The shared packet reducer produces ordinary uncompressed Java frames;
        // a direct peer expects one raw packet per WebSocket binary message.
        let reply = direct_transport::split_plain_replies(&replies)
            .map_err(|err| DirectPlayError::Transport(format!("{err:?}")))?;
        if self.session.phase == Phase::ConfigurationFinished {
            self.session
                .enter_play()
                .map_err(DirectPlayError::Session)?;
        }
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
        Ok(reply)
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
        assert_eq!(fixture.receive(&[3]).unwrap(), [vec![3]]);
        assert_eq!(fixture.session.phase, Phase::AwaitingPlayLogin);
    }
}
