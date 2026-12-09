//! A synthetic Java 26.2 Login → Configuration exchange.
//! Implements the compression boundary, but not encryption, authentication,
//! Eagler transport, registry installation, or actual Play.
use crate::{
    config_extras::{self, ClientboundConfigExtra, ConfigExtraError},
    configuration::{self, ConfigurationError, ConfigurationPacket},
    dimension::{DimensionError, DimensionLayout},
    framing::{FrameCodec, FrameError, Packet},
    login::{self, ClientboundLogin, LoginError, WireUuid},
    protocol::{decode_uncompressed_frame, decode_varint, encode_login_handshake, StatusError},
    registry_catalog::{CatalogError, RegistryCatalog},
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
    ConfigExtra(ConfigExtraError),
    Framing(FrameError),
    Catalog(CatalogError),
    Dimension(DimensionError),
    TooManyDimensions,
    WrongPhase,
    RepeatedCompression,
    EncryptionRequired,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// Bytes consumed from this chunk, including partial data held by the session.
    pub consumed: usize,
    /// Whether this step processed a complete packet.
    pub packet_complete: bool,
    /// Reply for the caller to write before continuing with another packet.
    pub send: Vec<u8>,
}

#[derive(Default)]
pub struct OfflineSession {
    pub phase: Phase,
    framing: FrameCodec,
    compression_negotiated: bool,
    catalog: RegistryCatalog,
    dimensions: Vec<Option<DimensionLayout>>,
}

impl OfflineSession {
    /// Ordered identifiers received in this exchange, not installed game data.
    pub fn catalog(&self) -> &RegistryCatalog {
        &self.catalog
    }

    /// Numeric dimension-type IDs index the server's original registry order.
    pub fn dimension_layout(&self, id: i32) -> Option<DimensionLayout> {
        self.dimensions
            .get(usize::try_from(id).ok()?)
            .copied()
            .flatten()
    }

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
        bytes.extend(login::encode_login_start(name, uuid).map_err(SessionError::Login)?);
        self.phase = Phase::Login;
        Ok(bytes)
    }

    /// Consume at most one new frame, retaining partial input. Feed only the
    /// suffix after `consumed` on the next call; that next frame can use a new
    /// compression format and/or a different protocol phase.
    pub fn step(&mut self, input: &[u8]) -> Result<Step, SessionError> {
        if !matches!(self.phase, Phase::Login | Phase::Configuration) {
            return Err(SessionError::WrongPhase);
        }
        let result = self.step_active(input);
        if result.is_err() {
            self.phase = Phase::Stopped;
        }
        result
    }

    fn step_active(&mut self, input: &[u8]) -> Result<Step, SessionError> {
        let (consumed, packet) = self.framing.push(input).map_err(SessionError::Framing)?;
        let Some(packet) = packet else {
            return Ok(Step {
                consumed,
                packet_complete: false,
                send: Vec::new(),
            });
        };
        let send = match self.phase {
            Phase::Login => self.step_login(&packet)?,
            Phase::Configuration => self.step_configuration(&packet)?,
            _ => return Err(SessionError::WrongPhase),
        };
        Ok(Step {
            consumed,
            packet_complete: true,
            send,
        })
    }

    fn step_login(&mut self, packet: &Packet) -> Result<Vec<u8>, SessionError> {
        match login::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::Login)?
        {
            ClientboundLogin::Finished(_) => {
                let mut send = self.encode_reply(&login::encode_login_acknowledgement())?;
                let preferences = config_extras::ClientInformation::default()
                    .encode()
                    .map_err(SessionError::ConfigExtra)?;
                send.extend(self.encode_body(&preferences)?);
                self.phase = Phase::Configuration;
                Ok(send)
            }
            ClientboundLogin::Disconnect { .. } => {
                self.phase = Phase::Stopped;
                Ok(Vec::new())
            }
            ClientboundLogin::Compression { threshold } => {
                if self.compression_negotiated {
                    return Err(SessionError::RepeatedCompression);
                }
                // FrameCodec has completed this old-format frame. Only future
                // packets (including acknowledgements) see the new threshold.
                if !self.framing.set_compression(threshold) {
                    return Err(SessionError::Framing(FrameError::DecoderFailed));
                }
                self.compression_negotiated = true;
                Ok(Vec::new())
            }
            ClientboundLogin::EncryptionRequest { .. } => Err(SessionError::EncryptionRequired),
        }
    }

    fn step_configuration(&mut self, packet: &Packet) -> Result<Vec<u8>, SessionError> {
        match packet.id {
            config_extras::COOKIE_REQUEST_ID
            | config_extras::CUSTOM_PAYLOAD_ID
            | config_extras::STORE_COOKIE_ID
            | config_extras::UPDATE_TAGS_ID => {
                return match config_extras::decode_clientbound(packet.id, &packet.payload)
                    .map_err(SessionError::ConfigExtra)?
                {
                    ClientboundConfigExtra::CookieRequest { key } => {
                        let reply = config_extras::encode_empty_cookie_response(key)
                            .map_err(SessionError::ConfigExtra)?;
                        self.encode_body(&reply)
                    }
                    // The fixture never retains cookies or acts on arbitrary plugin messages.
                    ClientboundConfigExtra::CustomPayload { .. }
                    | ClientboundConfigExtra::StoreCookie { .. }
                    | ClientboundConfigExtra::UpdateTags(_) => Ok(Vec::new()),
                };
            }
            _ => {}
        }
        let packet = configuration::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::Configuration)?;
        match packet {
            ConfigurationPacket::KeepAlive(id) => {
                self.encode_reply(&configuration::encode_keep_alive(id))
            }
            ConfigurationPacket::Ping(id) => self.encode_reply(&configuration::encode_pong(id)),
            ConfigurationPacket::KnownPacks(_) => {
                self.encode_reply(&configuration::encode_empty_pack_selection())
            }
            ConfigurationPacket::RegistryData(data) => {
                let layouts = if matches!(
                    data.registry,
                    "minecraft:dimension_type" | ":dimension_type" | "dimension_type"
                ) {
                    // Cap the registry this client materializes; never synthesize unknown pack data.
                    if data.entries.len() > 1_024 {
                        return Err(SessionError::TooManyDimensions);
                    }
                    Some(
                        data.entries
                            .iter()
                            .map(|entry| entry.data.map(DimensionLayout::decode).transpose())
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(SessionError::Dimension)?,
                    )
                } else {
                    None
                };
                self.catalog
                    .record_registry(data)
                    .map_err(SessionError::Catalog)?;
                if let Some(layouts) = layouts {
                    self.dimensions = layouts;
                }
                Ok(Vec::new())
            }
            ConfigurationPacket::EnabledFeatures(features) => {
                self.catalog
                    .record_features(features)
                    .map_err(SessionError::Catalog)?;
                Ok(Vec::new())
            }
            ConfigurationPacket::Finish => {
                let send = self.encode_reply(&configuration::encode_finish_acknowledgment())?;
                self.phase = Phase::ConfigurationFinished;
                Ok(send)
            }
        }
    }

    fn encode_reply(&self, reply: &[u8]) -> Result<Vec<u8>, SessionError> {
        // State-specific encoders still return plain frames; reframe their
        // packet IDs and payloads under the negotiated transport mode.
        let (body, _) = decode_uncompressed_frame(reply).map_err(SessionError::Handshake)?;
        self.encode_body(body)
    }

    fn encode_body(&self, body: &[u8]) -> Result<Vec<u8>, SessionError> {
        let (id, offset) =
            decode_varint(body).map_err(|_| SessionError::Framing(FrameError::InvalidPacketId))?;
        self.framing
            .encode(id, &body[offset..])
            .map_err(SessionError::Framing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: WireUuid = [0x11; 16];
    const SESSION: WireUuid = [0x22; 16];
    // Precomputed independently with Python zlib.compress for the 40-byte
    // Login Finished body: id, profile UUID, "Radio", empty properties, session UUID.
    const COMPRESSED_LOGIN_FINISH: &[u8] = &[
        22, 40, 0x78, 0x9c, 0x63, 0x12, 0x44, 0x03, 0xac, 0x41, 0x89, 0x29, 0x99, 0xf9, 0x0c, 0x4a,
        0x68, 0x00, 0x00, 0x5a, 0xdd, 0x05, 0x27,
    ];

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
        assert_eq!(
            handshake,
            [0, 0x88, 6, 9, b'l', b'o', b'c', b'a', b'l', b'h', b'o', b's', b't', 0x63, 0xdd, 2]
        );
        let mut login = vec![0, 5, b'R', b'a', b'd', b'i', b'o'];
        login.extend(PROFILE);
        assert_eq!(
            decode_uncompressed_frame(&open[used..]).unwrap().0,
            login.as_slice()
        );
        state
    }

    fn assert_login_reply(bytes: &[u8], threshold: Option<i32>) {
        let mut reader = FrameCodec::new();
        if let Some(threshold) = threshold {
            assert!(reader.set_compression(threshold));
        }
        let (used, ack) = reader.push(bytes).unwrap();
        assert_eq!(
            ack,
            Some(Packet {
                id: 3,
                payload: Vec::new()
            })
        );
        let (length, preferences) = reader.push(&bytes[used..]).unwrap();
        assert_eq!(used + length, bytes.len());
        let expected = b"\x05en_us\x08\x00\x01\x7f\x01\x00\x00\x00";
        assert_eq!(
            preferences,
            Some(Packet {
                id: 0,
                payload: expected.to_vec()
            })
        );
    }

    #[test]
    fn answers_without_storing_cookies_and_accepts_empty_tag_map() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let frame = |id, body| FrameCodec::new().encode(id, body).unwrap();
        let key = b"\x0dminecraft:key";
        assert!(state
            .step(&frame(0x0a, b"\x0dminecraft:key\x01\x55"))
            .unwrap()
            .send
            .is_empty());
        let reply = state.step(&frame(0, key)).unwrap().send;
        assert_eq!(
            decode_uncompressed_frame(&reply).unwrap().0,
            b"\x01\x0dminecraft:key\x00"
        );
        assert!(state.step(&frame(0x0d, b"\x00")).unwrap().send.is_empty());
    }

    #[test]
    fn installs_dimension_layout_by_wire_index_without_guessing_missing_packs() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let payload = b"\x18minecraft:dimension_type\x02\x07missing\x00\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        let frame = FrameCodec::new().encode(7, payload).unwrap();
        state.step(&frame).unwrap();
        assert_eq!(state.dimension_layout(0), None);
        let layout = state.dimension_layout(1).unwrap();
        assert_eq!(layout.min_y(), -64);
        assert_eq!(layout.section_count(), 24);
        assert_eq!(state.dimension_layout(-1), None);
    }

    #[test]
    fn stores_registry_wire_order_and_rejects_duplicate_catalog_packets() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let registry = b"\x07\x04test\x02\x01z\x00\x01a\x01\x0a\x00";
        let frame = FrameCodec::new().encode(7, &registry[1..]).unwrap();
        assert!(state.step(&frame).unwrap().send.is_empty());
        let data = state.catalog().registry("minecraft:test").unwrap();
        assert_eq!(data.entries[0].id, "minecraft:z");
        assert_eq!(data.entries[1].id, "minecraft:a");
        assert!(!data.entries[0].data_present && data.entries[1].data_present);
        let flags = FrameCodec::new().encode(0x0c, b"\x01\x07vanilla").unwrap();
        assert!(state.step(&flags).unwrap().send.is_empty());
        assert_eq!(state.catalog().features().unwrap(), &["minecraft:vanilla"]);
        assert!(matches!(state.step(&frame), Err(SessionError::Catalog(_))));
        assert_eq!(state.phase, Phase::Stopped);
    }

    #[test]
    fn coalesced_login_and_configuration_are_processed_in_distinct_phases() {
        let mut state = begin();
        let mut bytes = login_finished();
        bytes.extend([2, 0x0e, 0, 1, 3]);
        let ack = state.step(&bytes).unwrap();
        assert!(ack.packet_complete);
        assert_login_reply(&ack.send, None);
        assert_eq!(state.phase, Phase::Configuration);
        let packs = state.step(&bytes[ack.consumed..]).unwrap();
        assert_eq!(packs.send, [2, 7, 0]);
        let finish = state.step(&bytes[ack.consumed + packs.consumed..]).unwrap();
        assert_eq!(finish.send, [1, 3]);
        assert_eq!(state.phase, Phase::ConfigurationFinished);
        assert_eq!(state.step(&[]), Err(SessionError::WrongPhase));
    }

    #[test]
    fn buffers_partial_frames_without_requiring_resubmission() {
        let mut state = begin();
        let finished = login_finished();
        assert_eq!(
            state.step(&finished[..5]).unwrap(),
            Step {
                consumed: 5,
                packet_complete: false,
                send: Vec::new()
            },
        );
        assert_eq!(state.phase, Phase::Login);
        assert_login_reply(&state.step(&finished[5..]).unwrap().send, None);
    }

    #[test]
    fn splits_old_and_new_framing_and_preserves_coalesced_suffixes() {
        let mut state = begin();
        assert!(!state.step(&[2]).unwrap().packet_complete); // split old-mode packet
        let mut chunk = vec![3, 10]; // compression threshold 10
        chunk.extend_from_slice(&COMPRESSED_LOGIN_FINISH[..5]);
        let negotiation = state.step(&chunk).unwrap();
        assert_eq!(
            negotiation,
            Step {
                consumed: 2,
                packet_complete: true,
                send: Vec::new()
            }
        );
        let partial = state.step(&chunk[negotiation.consumed..]).unwrap();
        assert_eq!(
            partial,
            Step {
                consumed: 5,
                packet_complete: false,
                send: Vec::new()
            }
        );
        assert_eq!(state.phase, Phase::Login);

        let mut chunk = COMPRESSED_LOGIN_FINISH[5..].to_vec();
        chunk.extend([3, 0, 0x0e, 0, 2, 0, 3]); // size-zero compression headers for small packets
        let ack = state.step(&chunk).unwrap();
        assert_eq!(ack.consumed, COMPRESSED_LOGIN_FINISH.len() - 5);
        assert_login_reply(&ack.send, Some(10));
        assert_eq!(state.phase, Phase::Configuration);
        let packs = state.step(&chunk[ack.consumed..]).unwrap();
        assert_eq!(packs.send, [3, 0, 7, 0]);
        let finish = state.step(&chunk[ack.consumed + packs.consumed..]).unwrap();
        assert_eq!(finish.send, [2, 0, 3]);
        assert_eq!(state.phase, Phase::ConfigurationFinished);
    }

    #[test]
    fn zero_threshold_compresses_even_the_single_byte_ack() {
        let mut state = begin();
        let mut chunk = vec![2, 3, 0];
        chunk.extend(COMPRESSED_LOGIN_FINISH);
        let negotiation = state.step(&chunk).unwrap();
        assert_eq!(negotiation.consumed, 3);
        let ack = state.step(&chunk[negotiation.consumed..]).unwrap();
        assert_eq!(&ack.send[..2], [10, 1]);
        assert_login_reply(&ack.send, Some(0));
    }

    #[test]
    fn encryption_and_repeated_negotiation_stop_the_exchange() {
        let mut state = begin();
        assert_eq!(
            state.step(&[5, 1, 0, 0, 0, 0]),
            Err(SessionError::EncryptionRequired)
        );
        assert_eq!(state.phase, Phase::Stopped);
        assert_eq!(state.step(&[1, 3]), Err(SessionError::WrongPhase));

        let mut state = begin();
        let negative_threshold = [6, 3, 0xff, 0xff, 0xff, 0xff, 0x0f];
        assert!(state.step(&negative_threshold).unwrap().send.is_empty());
        assert_eq!(
            state.step(&[2, 3, 0]),
            Err(SessionError::RepeatedCompression)
        );
        assert_eq!(state.phase, Phase::Stopped);

        let mut state = begin();
        assert!(state.step(&negative_threshold).unwrap().send.is_empty());
        assert_login_reply(&state.step(&login_finished()).unwrap().send, None);
    }
}
