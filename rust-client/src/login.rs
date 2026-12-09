//! Offline fixtures for the uncompressed Java 26.2 (776) Login state.
//! No I/O, authentication, compression, encryption, or Eaglercraft transport.
use crate::protocol::{decode_uncompressed_frame, decode_varint, encode_varint, StatusError};

const MAX_NAME_UNITS: usize = 16;
const MAX_DISCONNECT_UNITS: usize = 262_144;
const MAX_PROPERTIES: usize = 16;
// Local fixture ceilings for byte arrays; these do not establish wire limits.
const MAX_PUBLIC_KEY_BYTES: usize = 8192;
const MAX_CHALLENGE_BYTES: usize = 1024;

pub type WireUuid = [u8; 16];

#[derive(Debug, PartialEq, Eq)]
pub enum LoginError {
    Incomplete,
    Frame(StatusError),
    InvalidVarInt,
    InvalidLength,
    TruncatedField,
    InvalidUtf8,
    EmptyUsername,
    InvalidBoolean,
    TrailingBytes,
    UnexpectedPacket(i32),
    InvalidState,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Property<'a> {
    pub name: &'a str,
    pub value: &'a str,
    pub signature: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Finished<'a> {
    pub profile_id: WireUuid,
    pub username: &'a str,
    pub properties: Vec<Property<'a>>,
    /// Separate field from the profile UUID; the values need not differ.
    pub session_id: WireUuid,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClientboundLogin<'a> {
    /// Wire JSON text; syntax and component semantics are not checked here.
    Disconnect { reason_json: &'a str },
    EncryptionRequest {
        server_id: &'a str,
        public_key: &'a [u8],
        challenge: &'a [u8],
        should_authenticate: bool,
    },
    Finished(Finished<'a>),
    Compression { threshold: i32 },
}

pub fn encode_login_start(username: &str, profile_id: WireUuid) -> Result<Vec<u8>, LoginError> {
    if username.is_empty() {
        return Err(LoginError::EmptyUsername);
    }
    if username.len() > MAX_NAME_UNITS * 3 || username.encode_utf16().count() > MAX_NAME_UNITS {
        return Err(LoginError::InvalidLength);
    }

    // Packet ID and the bounded username length each fit in one byte.
    let mut bytes = Vec::with_capacity(1 + 2 + username.len() + profile_id.len());
    encode_varint((2 + username.len() + profile_id.len()) as i32, &mut bytes);
    bytes.push(0x00);
    encode_varint(username.len() as i32, &mut bytes);
    bytes.extend_from_slice(username.as_bytes());
    bytes.extend_from_slice(&profile_id);
    Ok(bytes)
}

pub const fn encode_login_acknowledgement() -> [u8; 2] {
    [1, 0x03]
}

pub fn decode_clientbound_login(input: &[u8]) -> Result<(ClientboundLogin<'_>, usize), LoginError> {
    let (body, consumed) = decode_uncompressed_frame(input).map_err(|err| match err {
        StatusError::Incomplete => LoginError::Incomplete,
        _ => LoginError::Frame(err),
    })?;
    let mut reader = Reader(body);
    let id = reader.varint()?;
    Ok((decode_clientbound_packet(id, reader.0)?, consumed))
}

/// Parse one decoded packet independently of its framing or compression mode.
pub(crate) fn decode_clientbound_packet(
    id: i32,
    payload: &[u8],
) -> Result<ClientboundLogin<'_>, LoginError> {
    let mut reader = Reader(payload);
    let packet = match id {
        0x00 => ClientboundLogin::Disconnect {
            reason_json: reader.string(MAX_DISCONNECT_UNITS)?,
        },
        0x01 => ClientboundLogin::EncryptionRequest {
            server_id: reader.string(20)?,
            public_key: reader.byte_array(MAX_PUBLIC_KEY_BYTES)?,
            challenge: reader.byte_array(MAX_CHALLENGE_BYTES)?,
            should_authenticate: reader.boolean()?,
        },
        0x02 => {
            let profile_id = reader.uuid()?;
            let username = reader.string(MAX_NAME_UNITS)?;
            if username.is_empty() {
                return Err(LoginError::EmptyUsername);
            }
            let property_count = reader.length(MAX_PROPERTIES)?;
            let mut properties = Vec::with_capacity(property_count);
            for _ in 0..property_count {
                let name = reader.string(64)?;
                let value = reader.string(32_767)?;
                let signature = if reader.boolean()? {
                    Some(reader.string(1024)?)
                } else {
                    None
                };
                properties.push(Property { name, value, signature });
            }
            let session_id = reader.uuid()?;
            ClientboundLogin::Finished(Finished {
                profile_id,
                username,
                properties,
                session_id,
            })
        }
        0x03 => ClientboundLogin::Compression { threshold: reader.varint()? },
        other => return Err(LoginError::UnexpectedPacket(other)),
    };
    if !reader.0.is_empty() {
        return Err(LoginError::TrailingBytes);
    }
    Ok(packet)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], LoginError> {
        if n > self.0.len() {
            return Err(LoginError::TruncatedField);
        }
        let (value, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(value)
    }

    fn varint(&mut self) -> Result<i32, LoginError> {
        use crate::protocol::DecodeError;
        let (value, used) = decode_varint(self.0).map_err(|err| match err {
            DecodeError::Incomplete => LoginError::TruncatedField,
            DecodeError::Overflow => LoginError::InvalidVarInt,
        })?;
        self.0 = &self.0[used..];
        Ok(value)
    }

    fn length(&mut self, max: usize) -> Result<usize, LoginError> {
        let length = usize::try_from(self.varint()?).map_err(|_| LoginError::InvalidLength)?;
        if length > max {
            return Err(LoginError::InvalidLength);
        }
        Ok(length)
    }

    fn byte_array(&mut self, max: usize) -> Result<&'a [u8], LoginError> {
        let length = self.length(max)?;
        self.take(length)
    }

    fn string(&mut self, max_units: usize) -> Result<&'a str, LoginError> {
        let bytes = self.byte_array(max_units * 3)?;
        let text = std::str::from_utf8(bytes).map_err(|_| LoginError::InvalidUtf8)?;
        if text.encode_utf16().count() > max_units {
            return Err(LoginError::InvalidLength);
        }
        Ok(text)
    }

    fn uuid(&mut self) -> Result<WireUuid, LoginError> {
        let mut uuid = [0; 16];
        uuid.copy_from_slice(self.take(16)?);
        Ok(uuid)
    }

    fn boolean(&mut self) -> Result<bool, LoginError> {
        match self.take(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(LoginError::InvalidBoolean),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum OfflineLogin {
    #[default]
    Ready,
    AwaitingServer,
    AwaitingAcknowledgement,
    Configuration,
    Disconnected,
    CompressionUnsupported,
    EncryptionUnsupported,
}

impl OfflineLogin {
    pub fn start(&mut self, username: &str, profile_id: WireUuid) -> Result<Vec<u8>, LoginError> {
        if *self != Self::Ready {
            return Err(LoginError::InvalidState);
        }
        let bytes = encode_login_start(username, profile_id)?;
        *self = Self::AwaitingServer;
        Ok(bytes)
    }

    pub fn receive<'a>(&mut self, input: &'a [u8]) -> Result<(ClientboundLogin<'a>, usize), LoginError> {
        if *self != Self::AwaitingServer {
            return Err(LoginError::InvalidState);
        }
        let (packet, consumed) = decode_clientbound_login(input)?;
        *self = match packet {
            ClientboundLogin::Finished(_) => Self::AwaitingAcknowledgement,
            ClientboundLogin::Disconnect { .. } => Self::Disconnected,
            ClientboundLogin::Compression { .. } => Self::CompressionUnsupported,
            ClientboundLogin::EncryptionRequest { .. } => Self::EncryptionUnsupported,
        };
        Ok((packet, consumed))
    }

    pub fn acknowledge(&mut self) -> Result<[u8; 2], LoginError> {
        if *self != Self::AwaitingAcknowledgement {
            return Err(LoginError::InvalidState);
        }
        *self = Self::Configuration;
        Ok(encode_login_acknowledgement())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: WireUuid = [0x11; 16];
    const SESSION: WireUuid = [0x22; 16];

    fn frame(body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        encode_varint(body.len() as i32, &mut out);
        out.extend_from_slice(body);
        out
    }

    fn append_string(body: &mut Vec<u8>, value: &str) {
        encode_varint(value.len() as i32, body);
        body.extend_from_slice(value.as_bytes());
    }

    fn finished_prefix() -> Vec<u8> {
        let mut body = vec![0x02];
        body.extend_from_slice(&PROFILE);
        append_string(&mut body, "Nova");
        body
    }

    #[test]
    fn login_start_wire_bytes_and_utf16_limit() {
        let mut fixture = vec![22, 0, 4, b'N', b'o', b'v', b'a'];
        fixture.extend_from_slice(&PROFILE);
        assert_eq!(encode_login_start("Nova", PROFILE), Ok(fixture));
        assert!(encode_login_start(&"😀".repeat(8), PROFILE).is_ok());
        assert_eq!(encode_login_start(&"😀".repeat(9), PROFILE), Err(LoginError::InvalidLength));
        assert_eq!(encode_login_start("", PROFILE), Err(LoginError::EmptyUsername));
        assert_eq!(encode_login_acknowledgement(), [1, 3]);
    }

    #[test]
    fn login_finished_properties_and_distinct_session_field() {
        let mut body = finished_prefix();
        body.push(2);
        append_string(&mut body, "textures");
        append_string(&mut body, "abc");
        body.push(1);
        append_string(&mut body, "sig");
        append_string(&mut body, "example");
        append_string(&mut body, "xyz");
        body.push(0);
        body.extend_from_slice(&SESSION);
        let mut input = frame(&body);
        let frame_length = input.len();
        input.extend_from_slice(&[1, 0x03]);

        let (packet, consumed) = decode_clientbound_login(&input).unwrap();
        assert_eq!(consumed, frame_length);
        let ClientboundLogin::Finished(data) = packet else { panic!("expected Login Finished") };
        assert_eq!(data.profile_id, PROFILE);
        assert_eq!(data.session_id, SESSION);
        assert_eq!(data.username, "Nova");
        assert_eq!(data.properties[0], Property { name: "textures", value: "abc", signature: Some("sig") });
        assert_eq!(data.properties[1].signature, None);
        assert_eq!(decode_clientbound_login(&input[..frame_length - 1]), Err(LoginError::Incomplete));
    }

    #[test]
    fn rejects_old_layout_trailing_bytes_and_invalid_lengths() {
        let mut body = finished_prefix();
        body.push(0);
        assert_eq!(decode_clientbound_login(&frame(&body)), Err(LoginError::TruncatedField));
        body.extend_from_slice(&SESSION);
        body.push(0);
        assert_eq!(decode_clientbound_login(&frame(&body)), Err(LoginError::TrailingBytes));

        let mut body = finished_prefix();
        body.push(17);
        assert_eq!(decode_clientbound_login(&frame(&body)), Err(LoginError::InvalidLength));
        let mut body = finished_prefix();
        body.push(1);
        append_string(&mut body, &"x".repeat(65));
        assert_eq!(decode_clientbound_login(&frame(&body)), Err(LoginError::InvalidLength));
        assert_eq!(decode_clientbound_login(&[3, 0, 1, 255]), Err(LoginError::InvalidUtf8));
        assert_eq!(decode_clientbound_login(&frame(&[0, 255, 255, 255, 255, 15])), Err(LoginError::InvalidLength));
    }

    #[test]
    fn offline_login_transitions_only_after_separate_ack() {
        let mut state = OfflineLogin::default();
        let mut body = finished_prefix();
        body.push(0);
        body.extend_from_slice(&SESSION);
        assert_eq!(state.acknowledge(), Err(LoginError::InvalidState));
        assert_eq!(state.receive(&frame(&body)), Err(LoginError::InvalidState));
        state.start("Nova", PROFILE).unwrap();
        assert_eq!(state.start("Nova", PROFILE), Err(LoginError::InvalidState));
        assert_eq!(state.receive(&[20, 2]), Err(LoginError::Incomplete));
        assert_eq!(state, OfflineLogin::AwaitingServer);
        let input = frame(&body);
        assert!(matches!(state.receive(&input), Ok((ClientboundLogin::Finished(_), _))));
        assert_eq!(state, OfflineLogin::AwaitingAcknowledgement);
        assert_eq!(state.receive(&input), Err(LoginError::InvalidState));
        assert_eq!(state.acknowledge(), Ok([1, 3]));
        assert_eq!(state, OfflineLogin::Configuration);
        assert_eq!(state.acknowledge(), Err(LoginError::InvalidState));
    }

    #[test]
    fn disconnect_compression_and_encryption_stop_without_ack() {
        let mut disconnect = vec![0];
        append_string(&mut disconnect, r#"{"text":"Fixture closed"}"#);
        let disconnect = frame(&disconnect);
        let compression = frame(&[3, 0x80, 0x02]);
        let encryption = frame(&[1, 0, 2, 0xaa, 0xbb, 1, 0xcc, 1]);
        assert_eq!(decode_clientbound_login(&disconnect).unwrap().0, ClientboundLogin::Disconnect { reason_json: r#"{"text":"Fixture closed"}"# });
        assert_eq!(decode_clientbound_login(&compression).unwrap().0, ClientboundLogin::Compression { threshold: 256 });
        assert_eq!(decode_clientbound_login(&encryption).unwrap().0, ClientboundLogin::EncryptionRequest {
            server_id: "",
            public_key: &[0xaa, 0xbb],
            challenge: &[0xcc],
            should_authenticate: true,
        });
        assert_eq!(decode_clientbound_login(&frame(&[1, 0, 0, 0, 2])), Err(LoginError::InvalidBoolean));
        for (bytes, end) in [
            (disconnect, OfflineLogin::Disconnected),
            (compression, OfflineLogin::CompressionUnsupported),
            (encryption, OfflineLogin::EncryptionUnsupported),
        ] {
            let mut state = OfflineLogin::default();
            state.start("Nova", PROFILE).unwrap();
            state.receive(&bytes).unwrap();
            assert_eq!(state, end);
            assert_eq!(state.acknowledge(), Err(LoginError::InvalidState));
        }
    }
}
