//! Wisp v1 codec and credit state for one logical TCP stream. This deliberately
//! does not implement WebSocket I/O, UDP, multiplexing, or Wisp v2.
//!
//! One call to `receive` accepts one complete binary WebSocket message, not a
//! TCP read or individual WebSocket frame. Reference:
//! <https://github.com/MercuryWorkshop/wisp-protocol/blob/v1/protocol.md>.

use std::net::Ipv6Addr;

const CONNECT: u8 = 1;
const DATA: u8 = 2;
const CONTINUE: u8 = 3;
const CLOSE: u8 = 4;
const HEADER_BYTES: usize = 5;
const MAX_HOST_BYTES: usize = 255;

/// Local per-message policy, not a Wisp protocol maximum. Split larger outbound
/// TCP writes before sending. A browser adapter must also limit queued bytes.
pub const MAX_DATA_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WispState {
    AwaitingGreeting,
    Ready,
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WispError {
    ZeroStreamId,
    InvalidHost,
    InvalidPort,
    InvalidState {
        expected: WispState,
        actual: WispState,
    },
    TruncatedHeader,
    UnsupportedServerPacket(u8),
    WrongStream {
        expected: u32,
        actual: u32,
    },
    InvalidPayloadLength {
        kind: u8,
        expected: usize,
        actual: usize,
    },
    DataTooLarge {
        actual: usize,
    },
    NoSendCredit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WispClientClose {
    Unspecified = 0x01,
    Voluntary = 0x02,
    NetworkError = 0x03,
    CannotReceive = 0x81,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WispServerClose {
    Unspecified,
    Voluntary,
    NetworkError,
    InvalidDestination,
    HostUnreachable,
    ConnectTimedOut,
    ConnectionRefused,
    TransferTimedOut,
    DestinationBlocked,
    Throttled,
    Unknown(u8),
}

impl From<u8> for WispServerClose {
    fn from(value: u8) -> Self {
        match value {
            0x01 => Self::Unspecified,
            0x02 => Self::Voluntary,
            0x03 => Self::NetworkError,
            0x41 => Self::InvalidDestination,
            0x42 => Self::HostUnreachable,
            0x43 => Self::ConnectTimedOut,
            0x44 => Self::ConnectionRefused,
            0x47 => Self::TransferTimedOut,
            0x48 => Self::DestinationBlocked,
            0x49 => Self::Throttled,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WispEvent<'a> {
    Greeting { credits: u32 },
    Credit { credits: u32 },
    Data(&'a [u8]),
    Closed(WispServerClose),
}

/// Exactly one TCP stream; create a new instance for a new WebSocket session.
#[derive(Debug)]
pub struct WispTcpStream {
    stream_id: u32,
    state: WispState,
    credits: u32,
}

impl WispTcpStream {
    pub fn new(stream_id: u32) -> Result<Self, WispError> {
        if stream_id == 0 {
            return Err(WispError::ZeroStreamId);
        }
        Ok(Self {
            stream_id,
            state: WispState::AwaitingGreeting,
            credits: 0,
        })
    }

    pub fn state(&self) -> WispState {
        self.state
    }

    pub fn credits(&self) -> u32 {
        self.credits
    }

    pub fn receive<'a>(&mut self, message: &'a [u8]) -> Result<WispEvent<'a>, WispError> {
        let (kind, id, payload) = header(message)?;
        if self.state == WispState::AwaitingGreeting {
            if kind != CONTINUE {
                return Err(WispError::UnsupportedServerPacket(kind));
            }
            require_stream(0, id)?;
            let credits = u32::from_le_bytes(exact::<4>(kind, payload)?);
            self.credits = credits;
            self.state = WispState::Ready;
            return Ok(WispEvent::Greeting { credits });
        }

        self.require_state(WispState::Open)?;
        require_stream(self.stream_id, id)?;
        match kind {
            DATA => {
                check_data_size(payload.len())?;
                // Only client-to-relay DATA uses the relay queue credit.
                Ok(WispEvent::Data(payload))
            }
            CONTINUE => {
                let credits = u32::from_le_bytes(exact::<4>(kind, payload)?);
                self.credits = credits;
                Ok(WispEvent::Credit { credits })
            }
            CLOSE => {
                let [reason] = exact::<1>(kind, payload)?;
                self.mark_closed();
                Ok(WispEvent::Closed(reason.into()))
            }
            other => Err(WispError::UnsupportedServerPacket(other)),
        }
    }

    /// Encodes CONNECT after the v1 greeting. Open means the CONNECT message
    /// was prepared, not that the relay confirmed upstream TCP connection.
    pub fn connect(&mut self, host: &str, port: u16) -> Result<Vec<u8>, WispError> {
        self.require_state(WispState::Ready)?;
        if port == 0 {
            return Err(WispError::InvalidPort);
        }
        if !valid_host(host) {
            return Err(WispError::InvalidHost);
        }

        let mut message = new_message(CONNECT, self.stream_id, 3 + host.len());
        message.push(1); // TCP
        message.extend_from_slice(&port.to_le_bytes());
        message.extend_from_slice(host.as_bytes());
        self.state = WispState::Open;
        Ok(message)
    }

    /// Encodes one DATA message and spends one credit. On transport send
    /// failure, discard this state along with the WebSocket.
    pub fn send(&mut self, data: &[u8]) -> Result<Vec<u8>, WispError> {
        self.require_state(WispState::Open)?;
        check_data_size(data.len())?;
        if self.credits == 0 {
            return Err(WispError::NoSendCredit);
        }

        let mut message = new_message(DATA, self.stream_id, data.len());
        message.extend_from_slice(data);
        self.credits -= 1;
        Ok(message)
    }

    /// CLOSE does not consume or require DATA credit.
    pub fn close(&mut self, reason: WispClientClose) -> Result<Vec<u8>, WispError> {
        self.require_state(WispState::Open)?;
        let mut message = new_message(CLOSE, self.stream_id, 1);
        message.push(reason as u8);
        self.mark_closed();
        Ok(message)
    }

    fn mark_closed(&mut self) {
        self.state = WispState::Closed;
        self.credits = 0;
    }

    fn require_state(&self, expected: WispState) -> Result<(), WispError> {
        if self.state != expected {
            return Err(WispError::InvalidState {
                expected,
                actual: self.state,
            });
        }
        Ok(())
    }
}

fn header(message: &[u8]) -> Result<(u8, u32, &[u8]), WispError> {
    let [kind, a, b, c, d, payload @ ..] = message else {
        return Err(WispError::TruncatedHeader);
    };
    Ok((*kind, u32::from_le_bytes([*a, *b, *c, *d]), payload))
}

fn exact<const SIZE: usize>(kind: u8, payload: &[u8]) -> Result<[u8; SIZE], WispError> {
    payload
        .try_into()
        .map_err(|_| WispError::InvalidPayloadLength {
            kind,
            expected: SIZE,
            actual: payload.len(),
        })
}

fn require_stream(expected: u32, actual: u32) -> Result<(), WispError> {
    if expected != actual {
        return Err(WispError::WrongStream { expected, actual });
    }
    Ok(())
}

fn check_data_size(actual: usize) -> Result<(), WispError> {
    if actual > MAX_DATA_BYTES {
        return Err(WispError::DataTooLarge { actual });
    }
    Ok(())
}

fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > MAX_HOST_BYTES {
        return false;
    }
    if host.contains(':') {
        return host.parse::<Ipv6Addr>().is_ok();
    }
    !host.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '/' | '\\' | '@' | '#' | '?' | '[' | ']' | '%')
    })
}

fn new_message(kind: u8, stream_id: u32, payload_bytes: usize) -> Vec<u8> {
    let mut message = Vec::with_capacity(HEADER_BYTES + payload_bytes);
    message.push(kind);
    message.extend_from_slice(&stream_id.to_le_bytes());
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: u32 = 0x3141_5926;
    const GREETING: [u8; 9] = [3, 0, 0, 0, 0, 2, 0, 0, 0];
    const CREDIT_ONE: [u8; 9] = [3, 0x26, 0x59, 0x41, 0x31, 1, 0, 0, 0];
    const INBOUND: [u8; 8] = [2, 0x26, 0x59, 0x41, 0x31, 9, 8, 7];
    const REFUSED: [u8; 6] = [4, 0x26, 0x59, 0x41, 0x31, 0x44];

    fn open() -> WispTcpStream {
        let mut stream = WispTcpStream::new(ID).unwrap();
        stream.receive(&GREETING).unwrap();
        stream.connect("fixture.invalid", 25565).unwrap();
        stream
    }

    #[test]
    fn exact_wire_images_and_one_credit_per_outbound_message() {
        let mut stream = WispTcpStream::new(ID).unwrap();
        assert_eq!(
            stream.receive(&GREETING),
            Ok(WispEvent::Greeting { credits: 2 })
        );
        assert_eq!(stream.state(), WispState::Ready);
        assert_eq!(
            stream.connect("fixture.invalid", 25565).unwrap(),
            b"\x01\x26\x59\x41\x31\x01\xdd\x63fixture.invalid",
        );
        assert_eq!(stream.state(), WispState::Open);
        assert_eq!(
            stream.send(&[4, 5]).unwrap(),
            [2, 0x26, 0x59, 0x41, 0x31, 4, 5]
        );
        assert_eq!(stream.credits(), 1);
        assert_eq!(stream.receive(&INBOUND), Ok(WispEvent::Data(&[9, 8, 7])));
        assert_eq!(stream.credits(), 1);
        stream.send(&[6]).unwrap();
        assert_eq!(stream.send(&[7]), Err(WispError::NoSendCredit));
        assert_eq!(stream.receive(&INBOUND), Ok(WispEvent::Data(&[9, 8, 7])));
        assert_eq!(stream.credits(), 0);
        assert_eq!(
            stream.receive(&CREDIT_ONE),
            Ok(WispEvent::Credit { credits: 1 })
        );
        assert_eq!(
            stream.receive(&CREDIT_ONE),
            Ok(WispEvent::Credit { credits: 1 })
        );
        assert_eq!(
            stream.credits(),
            1,
            "CONTINUE replaces, rather than adds credits"
        );
        stream.send(&[8]).unwrap();
        assert_eq!(
            stream.receive(&REFUSED),
            Ok(WispEvent::Closed(WispServerClose::ConnectionRefused))
        );
        assert_eq!(stream.state(), WispState::Closed);
        assert!(matches!(
            stream.send(&[9]),
            Err(WispError::InvalidState { .. })
        ));
    }

    #[test]
    fn malformed_or_wrong_stream_packets_do_not_mutate_state() {
        assert!(matches!(
            WispTcpStream::new(0),
            Err(WispError::ZeroStreamId)
        ));
        let mut stream = WispTcpStream::new(ID).unwrap();
        assert!(matches!(
            stream.connect("fixture.invalid", 25565),
            Err(WispError::InvalidState { .. })
        ));
        assert_eq!(
            stream.receive(&GREETING[..4]),
            Err(WispError::TruncatedHeader)
        );
        assert!(matches!(
            stream.receive(&GREETING[..8]),
            Err(WispError::InvalidPayloadLength { .. })
        ));
        assert_eq!(
            stream.receive(&CREDIT_ONE),
            Err(WispError::WrongStream {
                expected: 0,
                actual: ID
            })
        );
        assert_eq!(
            stream.receive(&INBOUND),
            Err(WispError::UnsupportedServerPacket(DATA))
        );
        assert_eq!(stream.state(), WispState::AwaitingGreeting);

        let mut stream = open();
        assert_eq!(
            stream.receive(&GREETING),
            Err(WispError::WrongStream {
                expected: ID,
                actual: 0
            })
        );
        for bad in [
            &REFUSED[..5],
            &[4, 0x26, 0x59, 0x41, 0x31, 0x44, 0][..],
            &CREDIT_ONE[..8],
        ] {
            assert!(matches!(
                stream.receive(bad),
                Err(WispError::InvalidPayloadLength { .. })
            ));
        }
        assert_eq!(
            stream.receive(&[1, 0x26, 0x59, 0x41, 0x31]),
            Err(WispError::UnsupportedServerPacket(CONNECT))
        );
        assert_eq!(stream.state(), WispState::Open);
        assert_eq!(stream.credits(), 2);
        assert_eq!(
            stream.receive(&[4, 0x26, 0x59, 0x41, 0x31, 0xfe]),
            Ok(WispEvent::Closed(WispServerClose::Unknown(0xfe))),
        );
        assert!(matches!(
            stream.receive(&CREDIT_ONE),
            Err(WispError::InvalidState { .. })
        ));
    }

    #[test]
    fn zero_credit_and_oversize_data_do_not_block_close() {
        let oversized = vec![0; MAX_DATA_BYTES + 1];
        let mut stream = open();
        assert_eq!(
            stream.send(&oversized),
            Err(WispError::DataTooLarge {
                actual: MAX_DATA_BYTES + 1
            })
        );
        let boundary = &oversized[..MAX_DATA_BYTES];
        let inbound = stream.send(boundary).unwrap();
        assert_eq!(stream.receive(&inbound), Ok(WispEvent::Data(boundary)));
        let mut too_long = inbound;
        too_long.push(0);
        assert_eq!(
            stream.receive(&too_long),
            Err(WispError::DataTooLarge {
                actual: MAX_DATA_BYTES + 1
            })
        );
        assert_eq!(stream.credits(), 1);
        stream
            .receive(&[3, 0x26, 0x59, 0x41, 0x31, 0, 0, 0, 0])
            .unwrap();
        assert_eq!(
            stream.close(WispClientClose::Voluntary).unwrap(),
            [4, 0x26, 0x59, 0x41, 0x31, 2]
        );
        assert_eq!(stream.state(), WispState::Closed);
    }

    #[test]
    fn validates_connect_destination_fields_before_changing_state() {
        let mut stream = WispTcpStream::new(ID).unwrap();
        stream.receive(&GREETING).unwrap();
        assert_eq!(
            stream.connect("fixture.invalid", 0),
            Err(WispError::InvalidPort)
        );
        for host in [
            "",
            "host/route",
            "host:25565",
            "user@host",
            "\n",
            "invalid\0host",
            &"h".repeat(256),
        ] {
            assert_eq!(stream.connect(host, 25565), Err(WispError::InvalidHost));
        }
        assert_eq!(stream.state(), WispState::Ready);
        assert!(stream.connect("::1", 25565).unwrap().ends_with(b"::1"));

        let mut stream = WispTcpStream::new(ID).unwrap();
        stream.receive(&GREETING).unwrap();
        assert!(stream
            .connect("例子.invalid", 25565)
            .unwrap()
            .ends_with("例子.invalid".as_bytes()));
    }
}
