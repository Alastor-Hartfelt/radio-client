//! Minimal post-handshake direct EaglerX Configuration wire fixture.
//! WebSocket payloads are packet ID plus payload, not Java TCP frames.
use crate::{
    configuration::{self, ConfigurationError, ConfigurationPacket},
    eagler_v5::{Handshake, HandshakeError, Phase},
};

#[derive(Debug, PartialEq, Eq)]
pub enum DirectFixtureError {
    Handshake(HandshakeError),
    Configuration(ConfigurationError),
    Finished,
    UnsupportedConfigurationPacket,
}

pub struct DirectEaglerFixture {
    handshake: Handshake,
    complete: bool,
}

impl DirectEaglerFixture {
    pub fn new(name: &str) -> Result<Self, DirectFixtureError> {
        Ok(Self {
            handshake: Handshake::new(name).map_err(DirectFixtureError::Handshake)?,
            complete: false,
        })
    }

    pub fn first_message(&mut self) -> Result<Vec<u8>, DirectFixtureError> {
        self.handshake
            .client_hello()
            .map_err(DirectFixtureError::Handshake)
    }

    pub fn finished(&self) -> bool {
        self.complete
    }

    pub fn receive(&mut self, message: &[u8]) -> Result<Option<Vec<u8>>, DirectFixtureError> {
        if self.complete {
            return Err(DirectFixtureError::Finished);
        }
        if self.handshake.phase() != Phase::Complete {
            return self
                .handshake
                .receive(message)
                .map_err(DirectFixtureError::Handshake);
        }
        // The EaglerX server already sends the Java Login Acknowledgement to
        // its backend. Sending one here incorrectly acts like a configuration packet.
        let reply = match configuration::decode_clientbound_body(message)
            .map_err(DirectFixtureError::Configuration)?
        {
            ConfigurationPacket::Ping(number) => configuration::encode_pong(number)[1..].to_vec(),
            ConfigurationPacket::KeepAlive(number) => {
                configuration::encode_keep_alive(number)[1..].to_vec()
            }
            ConfigurationPacket::KnownPacks(_) => {
                configuration::encode_empty_pack_selection()[1..].to_vec()
            }
            ConfigurationPacket::Finish => {
                self.complete = true;
                configuration::encode_finish_acknowledgment()[1..].to_vec()
            }
            _ => return Err(DirectFixtureError::UnsupportedConfigurationPacket),
        };
        Ok(Some(reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handshaken() -> DirectEaglerFixture {
        let mut fixture = DirectEaglerFixture::new("Radio").unwrap();
        assert_eq!(
            fixture.first_message().unwrap(),
            b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x08\x05Radio\x04test\x00\x05Radio"
        );
        let offer = b"\x02\x00\x05\x03\x08\x07Fixture\x04test\x00\x00\x00\x00";
        assert_eq!(
            fixture.receive(offer).unwrap().unwrap(),
            b"\x04\x05Radio\x00\x00\x00\x00\x00\x00"
        );
        let mut allow = b"\x05\x05Radio".to_vec();
        allow.extend([0x11; 16]);
        allow.extend([0, 0]);
        assert_eq!(fixture.receive(&allow), Ok(Some(vec![8])));
        assert_eq!(fixture.receive(&[9]), Ok(None));
        assert!(!fixture.finished());
        fixture
    }

    #[test]
    fn no_java_login_ack_and_no_play_after_direct_configuration() {
        let mut fixture = handshaken();
        let ping = [5, 0, 0, 0x12, 0x34];
        assert_eq!(fixture.receive(&ping), Ok(Some(ping.to_vec())));
        assert_eq!(fixture.receive(&[3]), Ok(Some(vec![3])));
        assert!(fixture.finished());
        assert_eq!(fixture.receive(&[3]), Err(DirectFixtureError::Finished));
    }

    #[test]
    fn rejects_wrong_framing_and_multiple_packets_inside_one_message() {
        let mut fixture = handshaken();
        assert!(fixture.receive(&[5, 5, 0, 0, 0x12, 0x34]).is_err());
        assert!(fixture.receive(&[3, 3]).is_err());
    }
}
