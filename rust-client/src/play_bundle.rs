//! Bounded staging of clientbound Minecraft Java 26.2 (protocol 776) Play bundles.
//! The Play ID and empty delimiter schema come from mc26-data v0.262.2
//! `packets.json` and `packet_schema.json`:
//! <https://github.com/mj41/mc26-data/tree/v0.262.2>.
//! Only stages framed packet bodies; does not decode or apply their meaning.
use crate::framing::Packet;

pub const BUNDLE_DELIMITER_ID: i32 = 0;
/// Local preview ceilings, not the vanilla protocol's limits.
pub const MAX_BUNDLE_PACKETS: usize = 256;
pub const MAX_BUNDLE_BYTES: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum BundleEvent {
    Single(Packet),
    Pending,
    /// Ordered bundle contents, excluding both delimiters. Consumers wanting
    /// transactional application must validate all members before applying any.
    Complete(Vec<Packet>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleError {
    InvalidPacketId(i32),
    DelimiterPayload,
    TooManyPackets,
    TooManyBytes,
    Unterminated,
    Poisoned,
    StreamFinished,
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    Open {
        packets: Vec<Packet>,
        bytes: usize,
    },
    Finished,
    Failed,
}

/// A new accumulator per continuous Play stream. A valid empty delimiter toggles
/// the staging state, so consecutive delimiters represent an empty bundle.
#[derive(Debug, Default)]
pub struct PlayBundle {
    state: State,
}

impl PlayBundle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        matches!(self.state, State::Open { .. })
    }

    pub fn staged_packets(&self) -> usize {
        match &self.state {
            State::Open { packets, .. } => packets.len(),
            _ => 0,
        }
    }

    /// Logical packet-ID plus payload bytes; excludes framing and delimiters.
    pub fn staged_bytes(&self) -> usize {
        match self.state {
            State::Open { bytes, .. } => bytes,
            _ => 0,
        }
    }

    /// Accept a single complete framed packet. No member is released before the
    /// closing delimiter, and staging errors discard everything in the bundle.
    pub fn accept(&mut self, mut packet: Packet) -> Result<BundleEvent, BundleError> {
        match self.state {
            State::Failed => return Err(BundleError::Poisoned),
            State::Finished => return Err(BundleError::StreamFinished),
            _ => {}
        }

        if packet.id < 0 {
            return self.fail(BundleError::InvalidPacketId(packet.id));
        }
        if packet.id == BUNDLE_DELIMITER_ID {
            if !packet.payload.is_empty() {
                return self.fail(BundleError::DelimiterPayload);
            }
            return match std::mem::replace(&mut self.state, State::Idle) {
                State::Open { packets, .. } => Ok(BundleEvent::Complete(packets)),
                _ => {
                    self.state = State::Open {
                        packets: Vec::new(),
                        bytes: 0,
                    };
                    Ok(BundleEvent::Pending)
                }
            };
        }

        let State::Open { packets, bytes } = &mut self.state else {
            return Ok(BundleEvent::Single(packet));
        };
        if packets.len() >= MAX_BUNDLE_PACKETS {
            return self.fail(BundleError::TooManyPackets);
        }
        let id_bytes = (u32::BITS - (packet.id as u32).leading_zeros())
            .max(1)
            .div_ceil(7) as usize;
        let size = packet.payload.len().saturating_add(id_bytes);
        if size > MAX_BUNDLE_BYTES - *bytes {
            return self.fail(BundleError::TooManyBytes);
        }
        // Do not retain spare capacity supplied by an upstream builder.
        if packet.payload.capacity() > packet.payload.len() {
            packet.payload = packet.payload.into_boxed_slice().into_vec();
        }
        packets.push(packet);
        *bytes += size;
        Ok(BundleEvent::Pending)
    }

    /// Signal end of Play. No partial completion is emitted at EOF.
    pub fn finish_stream(&mut self) -> Result<(), BundleError> {
        match self.state {
            State::Open { .. } => self.fail(BundleError::Unterminated),
            State::Failed => Err(BundleError::Poisoned),
            State::Idle | State::Finished => {
                self.state = State::Finished;
                Ok(())
            }
        }
    }

    fn fail<T>(&mut self, error: BundleError) -> Result<T, BundleError> {
        self.state = State::Failed;
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::FrameCodec;

    fn packet(id: i32, data: &[u8]) -> Packet {
        Packet {
            id,
            payload: data.to_vec(),
        }
    }

    fn delimiter() -> Packet {
        packet(0, &[])
    }

    #[test]
    fn raw_frames_stage_without_releasing_until_second_empty_delimiter() {
        // Standalone ID 1, opening delimiter, members ID 2/300, close, standalone ID 3.
        let wire = [2, 1, 9, 1, 0, 2, 2, 7, 3, 0xac, 2, 5, 1, 0, 2, 3, 4];
        let mut framer = FrameCodec::new();
        let mut bundles = PlayBundle::new();
        let mut events = Vec::new();
        for byte in wire {
            if let Some(packet) = framer.push(&[byte]).unwrap().1 {
                events.push(bundles.accept(packet).unwrap());
            }
        }
        assert_eq!(
            events,
            vec![
                BundleEvent::Single(packet(1, &[9])),
                BundleEvent::Pending,
                BundleEvent::Pending,
                BundleEvent::Pending,
                BundleEvent::Complete(vec![packet(2, &[7]), packet(300, &[5])]),
                BundleEvent::Single(packet(3, &[4])),
            ]
        );
        assert!(!bundles.is_open());
        assert_eq!(bundles.staged_bytes(), 0);
        assert_eq!(bundles.finish_stream(), Ok(()));
    }

    #[test]
    fn exact_packet_limit_excludes_delimiters_and_one_extra_fails_terminally() {
        let mut bundles = PlayBundle::new();
        bundles.accept(delimiter()).unwrap();
        for _ in 0..MAX_BUNDLE_PACKETS {
            assert_eq!(bundles.accept(packet(1, &[])), Ok(BundleEvent::Pending));
        }
        assert_eq!(bundles.staged_packets(), MAX_BUNDLE_PACKETS);
        assert_eq!(bundles.staged_bytes(), MAX_BUNDLE_PACKETS);
        assert!(
            matches!(bundles.accept(delimiter()), Ok(BundleEvent::Complete(items)) if items.len() == MAX_BUNDLE_PACKETS)
        );

        bundles.accept(delimiter()).unwrap();
        for _ in 0..MAX_BUNDLE_PACKETS {
            bundles.accept(packet(1, &[])).unwrap();
        }
        assert_eq!(
            bundles.accept(packet(1, &[])),
            Err(BundleError::TooManyPackets)
        );
        assert_eq!(bundles.staged_packets(), 0);
        assert_eq!(bundles.accept(delimiter()), Err(BundleError::Poisoned));
    }

    #[test]
    fn exact_byte_limit_counts_the_id_width_and_one_extra_fails_terminally() {
        let mut bundles = PlayBundle::new();
        let maximal = vec![0u8; MAX_BUNDLE_BYTES - 3];
        bundles.accept(delimiter()).unwrap();
        bundles.accept(packet(300, &maximal)).unwrap(); // Two ID bytes.
        bundles.accept(packet(1, &[])).unwrap(); // One ID byte.
        assert_eq!(bundles.staged_bytes(), MAX_BUNDLE_BYTES);
        assert!(
            matches!(bundles.accept(delimiter()), Ok(BundleEvent::Complete(items)) if items.len() == 2)
        );

        bundles.accept(delimiter()).unwrap();
        bundles.accept(packet(300, &maximal)).unwrap();
        assert_eq!(
            bundles.accept(packet(1, &[0])),
            Err(BundleError::TooManyBytes)
        );
        assert_eq!(bundles.staged_bytes(), 0);
        assert_eq!(bundles.accept(delimiter()), Err(BundleError::Poisoned));
    }

    #[test]
    fn malformed_delimiters_poison_idle_and_open_receivers() {
        for open in [false, true] {
            let mut bundles = PlayBundle::new();
            if open {
                bundles.accept(delimiter()).unwrap();
                bundles.accept(packet(30, &[1, 2, 3])).unwrap();
            }
            assert_eq!(
                bundles.accept(packet(0, &[1])),
                Err(BundleError::DelimiterPayload)
            );
            assert!(!bundles.is_open());
            assert_eq!(bundles.staged_packets(), 0);
            assert_eq!(bundles.accept(packet(30, &[1])), Err(BundleError::Poisoned));
        }
        let mut bundles = PlayBundle::new();
        assert_eq!(
            bundles.accept(packet(-1, &[])),
            Err(BundleError::InvalidPacketId(-1))
        );
    }

    #[test]
    fn empty_bundles_and_clean_eof_are_distinct_from_unterminated_eof() {
        let mut bundles = PlayBundle::new();
        assert_eq!(bundles.accept(delimiter()), Ok(BundleEvent::Pending));
        assert_eq!(
            bundles.accept(delimiter()),
            Ok(BundleEvent::Complete(vec![]))
        );
        assert_eq!(bundles.finish_stream(), Ok(()));
        assert_eq!(bundles.finish_stream(), Ok(()));
        assert_eq!(
            bundles.accept(delimiter()),
            Err(BundleError::StreamFinished)
        );

        for include_member in [false, true] {
            let mut bundles = PlayBundle::new();
            bundles.accept(delimiter()).unwrap();
            if include_member {
                bundles.accept(packet(2, &[1])).unwrap();
            }
            assert_eq!(bundles.finish_stream(), Err(BundleError::Unterminated));
            assert_eq!(bundles.staged_packets(), 0);
            assert_eq!(bundles.finish_stream(), Err(BundleError::Poisoned));
        }
    }
}
