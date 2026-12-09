//! A synthetic uncompressed 26.2 Login → Configuration exchange.
//! Registry setup, authentication, Eagler transport and actual Play are not implemented here.
use crate::{
    configuration::{self, ConfigurationError, ConfigurationPacket},
    login::{ClientboundLogin, LoginError, OfflineLogin, WireUuid},
    protocol::{encode_login_handshake, StatusError},
};

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Fresh,
    Login,
    Configuration,
    ConfigurationFinished,
    Stopped,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionError {
    Handshake(StatusError),
    Login(LoginError),
    Configuration(ConfigurationError),
    WrongPhase,
    CompressionRequired,
    EncryptionRequired,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    pub consumed: usize,
    pub send: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct OfflineSession {
    pub phase: Phase,
    login: OfflineLogin,
}

impl OfflineSession {
    pub fn begin(
        &mut self,
        host: &str,
        port: u16,
        name: &str,
        uuid: WireUuid,
    ) -> Result<Vec<u8>, SessionError> {
        if self.phase != Phase::Fresh {
            return Err(SessionError::WrongPhase);
        }
        let mut bytes = encode_login_handshake(host, port).map_err(SessionError::Handshake)?;
        bytes.extend(self.login.start(name, uuid).map_err(SessionError::Login)?);
        self.phase = Phase::Login;
        Ok(bytes)
    }

    /// Handle only one frame. The caller retains any remainder; phase IDs can change
    /// at a boundary even when a relay coalesces the bytes in a single WebSocket message.
    pub fn step(&mut self, input: &[u8]) -> Result<Step, SessionError> {
        match self.phase {
            Phase::Login => {
                let (packet, consumed) = self.login.receive(input).map_err(SessionError::Login)?;
                let send = match packet {
                    ClientboundLogin::Finished(_) => {
                        let ack = self.login.acknowledge().map_err(SessionError::Login)?;
                        self.phase = Phase::Configuration;
                        ack.to_vec()
                    }
                    ClientboundLogin::Disconnect { .. } => {
                        self.phase = Phase::Stopped;
                        Vec::new()
                    }
                    ClientboundLogin::Compression { .. } => {
                        self.phase = Phase::Stopped;
                        return Err(SessionError::CompressionRequired);
                    }
                    ClientboundLogin::EncryptionRequest { .. } => {
                        self.phase = Phase::Stopped;
                        return Err(SessionError::EncryptionRequired);
                    }
                };
                Ok(Step { consumed, send })
            }
            Phase::Configuration => {
                let (packet, consumed) =
                    configuration::decode_clientbound_frame(input).map_err(SessionError::Configuration)?;
                let send = match packet {
                    ConfigurationPacket::KeepAlive(id) => configuration::encode_keep_alive(id).to_vec(),
                    ConfigurationPacket::Ping(id) => configuration::encode_pong(id).to_vec(),
                    ConfigurationPacket::KnownPacks(_) => configuration::encode_empty_pack_selection().to_vec(),
                    ConfigurationPacket::Finish => {
                        self.phase = Phase::ConfigurationFinished;
                        configuration::encode_finish_acknowledgment().to_vec()
                    }
                };
                Ok(Step { consumed, send })
            }
            _ => Err(SessionError::WrongPhase),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::decode_uncompressed_frame;

    const PROFILE: WireUuid = [0x11; 16];
    const SESSION: WireUuid = [0x22; 16];

    fn login_finished() -> Vec<u8> {
        let mut bytes = vec![40, 2];
        bytes.extend(PROFILE);
        bytes.extend([5, b'R', b'a', b'd', b'i', b'o', 0]);
        bytes.extend(SESSION);
        bytes
    }

    fn begin() -> OfflineSession {
        let mut state = OfflineSession::default();
        let open = state.begin("localhost", 25565, "Radio", PROFILE).unwrap();
        let (handshake, used) = decode_uncompressed_frame(&open).unwrap();
        assert_eq!(handshake, [0,0x88,6,9,b'l',b'o',b'c',b'a',b'l',b'h',b'o',b's',b't',0x63,0xdd,2]);
        let mut login = vec![0, 5, b'R', b'a', b'd', b'i', b'o'];
        login.extend(PROFILE);
        assert_eq!(decode_uncompressed_frame(&open[used..]).unwrap().0, login.as_slice());
        state
    }

    #[test]
    fn coalesced_login_and_configuration_are_processed_in_distinct_phases() {
        let mut state = begin();
        let mut bytes = login_finished();
        bytes.extend([2, 0x0e, 0, 1, 3]); // empty known pack offer, then finish
        let ack = state.step(&bytes).unwrap();
        assert_eq!(ack.send, [1, 3]);
        assert_eq!(state.phase, Phase::Configuration);
        let packs = state.step(&bytes[ack.consumed..]).unwrap();
        assert_eq!(packs.send, [2, 7, 0]);
        let finish = state.step(&bytes[ack.consumed + packs.consumed..]).unwrap();
        assert_eq!(finish.send, [1, 3]);
        assert_eq!(state.phase, Phase::ConfigurationFinished);
        assert_eq!(state.step(&[]), Err(SessionError::WrongPhase));
    }

    #[test]
    fn incomplete_login_does_not_advance_or_send_ack() {
        let mut state = begin();
        let finished = login_finished();
        assert!(state.step(&finished[..5]).is_err());
        assert_eq!(state.phase, Phase::Login);
        assert_eq!(state.step(&finished).unwrap().send, [1, 3]);
    }

    #[test]
    fn negotiation_cannot_be_mistaken_for_configuration_finish() {
        let mut state = begin();
        assert_eq!(state.step(&[2, 3, 0]), Err(SessionError::CompressionRequired));
        assert_eq!(state.phase, Phase::Stopped);
        assert_eq!(state.step(&[1, 3]), Err(SessionError::WrongPhase));
    }
}
