//! Narrow, synthetic EaglerX v5 handshake for Java protocol 776 (Minecraft 26.2).
//!
//! Wire layout independently implemented from the observable packet formats of
//! `lax1dude/eaglerxserver@3822c777a960a15e519372399ccfda9190ad73ae`:
//! WebSocketEaglerInitialHandler and HandshakerV5 / HandshakerV1.
//! Call once per complete binary WebSocket message. No vanilla frame length,
//! credentials, profile data, cookies or capability negotiation are supported.
//! Completion denotes only handshake success, not a verified multiplayer join.

const VERSION: u16 = 5;
const MINECRAFT_26_2: u16 = 776;
const CLIENT_HELLO: u8 = 0x01;
const SERVER_VERSION: u8 = 0x02;
const CLIENT_LOGIN: u8 = 0x04;
const SERVER_ALLOW: u8 = 0x05;
const SERVER_DENIED: u8 = 0x06;
const CLIENT_FINISH: u8 = 0x08;
const SERVER_FINISH: u8 = 0x09;
const SERVER_ERROR: u8 = 0xff;
const MAX_VERSION_BYTES: usize = 1 + 2 + 2 + (1 + 255) * 2 + 4;
const MAX_ALLOW_BYTES: usize = 1 + 1 + 16 + 16 + 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    New,
    AwaitVersion,
    AwaitAllow,
    AwaitFinish,
    Complete,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeError {
    InvalidUsername,
    WrongPhase,
    InvalidMessage,
    UnexpectedPacket(u8),
    Rejected,
    UnsupportedVersion { eagler: u16, minecraft: u16 },
    UnsupportedAuthentication,
    UnsupportedCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub username: String,
    pub uuid: [u8; 16],
}

#[derive(Debug)]
pub struct Handshake {
    username: String,
    phase: Phase,
    profile: Option<Profile>,
}

impl Handshake {
    pub fn new(username: &str) -> Result<Self, HandshakeError> {
        if username.len() < 3 || !valid_username(username) {
            return Err(HandshakeError::InvalidUsername);
        }
        Ok(Self {
            username: username.into(),
            phase: Phase::New,
            profile: None,
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn profile(&self) -> Option<&Profile> {
        (self.phase == Phase::Complete)
            .then_some(self.profile.as_ref())
            .flatten()
    }

    /// Start, explicitly proposing only EaglerX v5 and Minecraft 26.2, no auth.
    pub fn client_hello(&mut self) -> Result<Vec<u8>, HandshakeError> {
        if self.phase != Phase::New {
            return Err(HandshakeError::WrongPhase);
        }
        self.phase = Phase::AwaitVersion;
        let mut message = vec![CLIENT_HELLO, 2, 0, 1];
        message.extend_from_slice(&VERSION.to_be_bytes());
        message.extend_from_slice(&[0, 1]);
        message.extend_from_slice(&MINECRAFT_26_2.to_be_bytes());
        // The pinned EaglerXServer Handshaker validates the Init name before
        // RequestLogin, even for explicit no-auth. This is an ASCII identity
        // hint only: no authentication flag, password, cookie or credential.
        message.extend_from_slice(b"\x05Radio\x04test\x00");
        message.push(self.username.len() as u8);
        message.extend_from_slice(self.username.as_bytes());
        Ok(message)
    }

    /// Process one server handshake message, optionally returning the next client message.
    pub fn receive(&mut self, message: &[u8]) -> Result<Option<Vec<u8>>, HandshakeError> {
        if matches!(self.phase, Phase::New | Phase::Complete | Phase::Failed) {
            return Err(HandshakeError::WrongPhase);
        }
        let result = self.advance(message);
        if result.is_err() {
            self.phase = Phase::Failed;
            self.profile = None;
        }
        result
    }

    fn advance(&mut self, message: &[u8]) -> Result<Option<Vec<u8>>, HandshakeError> {
        let (&opcode, body) = message
            .split_first()
            .ok_or(HandshakeError::InvalidMessage)?;
        if matches!(opcode, SERVER_DENIED | SERVER_ERROR | 0x03) {
            return Err(HandshakeError::Rejected);
        }
        match (self.phase, opcode) {
            (Phase::AwaitVersion, SERVER_VERSION) => {
                if message.len() > MAX_VERSION_BYTES {
                    return Err(HandshakeError::InvalidMessage);
                }
                let mut fields = Fields(body);
                let eagler = fields.short()?;
                let minecraft = fields.short()?;
                if (eagler, minecraft) != (VERSION, MINECRAFT_26_2) {
                    return Err(HandshakeError::UnsupportedVersion { eagler, minecraft });
                }
                fields.ascii()?;
                fields.ascii()?;
                if fields.byte()? != 0 || fields.short()? != 0 || fields.byte()? != 0 {
                    return Err(HandshakeError::UnsupportedAuthentication);
                }
                fields.finish()?;
                let mut login = vec![CLIENT_LOGIN, self.username.len() as u8];
                login.extend_from_slice(self.username.as_bytes());
                // No requested server, password, cookie, or capability extensions.
                login.extend_from_slice(&[0; 6]);
                self.phase = Phase::AwaitAllow;
                Ok(Some(login))
            }
            (Phase::AwaitAllow, SERVER_ALLOW) => {
                if message.len() > MAX_ALLOW_BYTES {
                    return Err(HandshakeError::InvalidMessage);
                }
                let mut fields = Fields(body);
                let username = fields.ascii()?;
                if !valid_username(username) {
                    return Err(HandshakeError::InvalidUsername);
                }
                let uuid = fields.take(16)?.try_into().unwrap();
                // The canonical VarInt encoding of a zero standard mask is one byte.
                if fields.byte()? != 0 || fields.byte()? != 0 {
                    return Err(HandshakeError::UnsupportedCapabilities);
                }
                fields.finish()?;
                self.profile = Some(Profile {
                    username: username.into(),
                    uuid,
                });
                self.phase = Phase::AwaitFinish;
                Ok(Some(vec![CLIENT_FINISH]))
            }
            (Phase::AwaitFinish, SERVER_FINISH) if body.is_empty() => {
                self.phase = Phase::Complete;
                Ok(None)
            }
            (Phase::AwaitFinish, SERVER_FINISH) => Err(HandshakeError::InvalidMessage),
            _ => Err(HandshakeError::UnexpectedPacket(opcode)),
        }
    }
}

fn valid_username(value: &str) -> bool {
    (1..=16).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], HandshakeError> {
        let (field, remaining) = self
            .0
            .split_at_checked(len)
            .ok_or(HandshakeError::InvalidMessage)?;
        self.0 = remaining;
        Ok(field)
    }

    fn byte(&mut self) -> Result<u8, HandshakeError> {
        Ok(self.take(1)?[0])
    }

    fn short(&mut self) -> Result<u16, HandshakeError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn ascii(&mut self) -> Result<&'a str, HandshakeError> {
        let len = usize::from(self.byte()?);
        let bytes = self.take(len)?;
        if !bytes.is_ascii() {
            return Err(HandshakeError::InvalidMessage);
        }
        std::str::from_utf8(bytes).map_err(|_| HandshakeError::InvalidMessage)
    }

    fn finish(self) -> Result<(), HandshakeError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(HandshakeError::InvalidMessage)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &[u8] = b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x08\x05Radio\x04test\x00\x05Radio";
    const SELECTION: &[u8] = b"\x02\x00\x05\x03\x08\x07Fixture\x04test\x00\x00\x00\x00";
    const LOGIN: &[u8] = b"\x04\x05Radio\x00\x00\x00\x00\x00\x00";
    const ALLOW: &[u8] =
        b"\x05\x05Radio\x01\x23\x45\x67\x89\xab\xcd\xef\xfe\xdc\xba\x98\x76\x54\x32\x10\x00\x00";

    fn started() -> Handshake {
        let mut session = Handshake::new("Radio").unwrap();
        assert_eq!(session.client_hello().unwrap(), HELLO);
        session
    }

    #[test]
    fn exact_v5_no_auth_exchange() {
        let mut session = started();
        assert_eq!(session.receive(SELECTION).unwrap().unwrap(), LOGIN);
        assert_eq!(session.receive(ALLOW).unwrap().unwrap(), [0x08]);
        assert!(session.profile().is_none());
        assert_eq!(session.receive(&[0x09]), Ok(None));
        assert_eq!(session.phase(), Phase::Complete);
        let profile = session.profile().unwrap();
        assert_eq!(profile.username, "Radio");
        assert_eq!(
            profile.uuid,
            [
                0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
                0x32, 0x10
            ]
        );
        assert_eq!(session.receive(&[0x09]), Err(HandshakeError::WrongPhase));
    }

    #[test]
    fn all_proper_prefixes_and_trailing_bytes_fail_closed() {
        for (packet, accept_version) in [(SELECTION, false), (ALLOW, true)] {
            for candidate in (0..packet.len())
                .map(|len| packet[..len].to_vec())
                .chain([packet.iter().copied().chain([0]).collect()])
            {
                let mut session = started();
                if accept_version {
                    session.receive(SELECTION).unwrap();
                }
                assert!(session.receive(&candidate).is_err());
                assert_eq!(session.phase(), Phase::Failed);
                assert_eq!(session.receive(packet), Err(HandshakeError::WrongPhase));
            }
        }
    }

    #[test]
    fn checks_versions_auth_caps_order_and_message_boundaries() {
        let mut other = SELECTION.to_vec();
        other[4] = 0x09; // 777, not 776.
        assert_eq!(
            started().receive(&other),
            Err(HandshakeError::UnsupportedVersion {
                eagler: 5,
                minecraft: 777
            })
        );
        other[4] = 0x08;
        other[2] = 4;
        assert_eq!(
            started().receive(&other),
            Err(HandshakeError::UnsupportedVersion {
                eagler: 4,
                minecraft: 776
            })
        );

        for offset in 1..=4 {
            let mut auth = SELECTION.to_vec();
            let index = auth.len() - offset;
            auth[index] = 1;
            assert_eq!(
                started().receive(&auth),
                Err(HandshakeError::UnsupportedAuthentication)
            );
        }
        for offset in 1..=2 {
            let mut session = started();
            session.receive(SELECTION).unwrap();
            let mut caps = ALLOW.to_vec();
            let index = caps.len() - offset;
            caps[index] = 1;
            assert_eq!(
                session.receive(&caps),
                Err(HandshakeError::UnsupportedCapabilities)
            );
        }

        assert_eq!(
            started().receive(ALLOW),
            Err(HandshakeError::UnexpectedPacket(5))
        );
        assert_eq!(started().receive(&[0xff]), Err(HandshakeError::Rejected));
        let mut session = started();
        session.receive(SELECTION).unwrap();
        session.receive(ALLOW).unwrap();
        assert_eq!(
            session.receive(&[0x09, 0x05]),
            Err(HandshakeError::InvalidMessage)
        );
        assert!(session.profile().is_none());
    }

    #[test]
    fn init_and_login_carry_the_same_explicit_no_auth_identity() {
        const HELLO_PREFIX: &[u8] = b"\x01\x02\x00\x01\x00\x05\x00\x01\x03\x08\x05Radio\x04test\x00";
        for name in ["abc", "Radio_01", "MaxName_12345678"] {
            let mut session = Handshake::new(name).unwrap();
            assert_eq!(session.receive(SELECTION), Err(HandshakeError::WrongPhase));
            let hello = session.client_hello().unwrap();
            assert_eq!(&hello[..HELLO_PREFIX.len()], HELLO_PREFIX);
            assert_eq!(usize::from(hello[HELLO_PREFIX.len()]), name.len());
            assert_eq!(&hello[HELLO_PREFIX.len() + 1..], name.as_bytes());
            assert_eq!(session.client_hello(), Err(HandshakeError::WrongPhase));

            let login = session.receive(SELECTION).unwrap().unwrap();
            assert_eq!(&login[..2], &[CLIENT_LOGIN, name.len() as u8]);
            assert_eq!(&login[2..2 + name.len()], name.as_bytes());
            assert_eq!(&login[2 + name.len()..], &[0; 6]);
        }
    }

    #[test]
    fn requested_identity_validates_stock_ascii_length_and_shape() {
        for invalid in ["", "a", "a2", "invalid-name", "a b", "中文A", "abcdefghijklmnopq"] {
            assert!(matches!(
                Handshake::new(invalid),
                Err(HandshakeError::InvalidUsername)
            ), "{invalid:?}");
        }
    }

    #[test]
    fn chosen_identity_does_not_restrict_valid_server_alias() {
        let mut session = Handshake::new("Other_7").unwrap();
        session.client_hello().unwrap();
        session.receive(SELECTION).unwrap();
        assert_eq!(session.receive(ALLOW).unwrap().unwrap(), [0x08]);
        assert_eq!(session.receive(&[0x09]), Ok(None));
        assert_eq!(session.profile().unwrap().username, "Radio");
    }
}
