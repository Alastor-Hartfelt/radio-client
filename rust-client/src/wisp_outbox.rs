//! Bounded FIFO for writes to one Wisp v1 TCP stream.
//! WebSocket buffered bytes remain the responsibility of the transport adapter.

use std::collections::VecDeque;

use crate::wisp_v1::{WispError, WispTcpStream, MAX_DATA_BYTES};

pub const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PENDING_MESSAGES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WispOutboxFull;

#[derive(Debug)]
enum PendingWrite {
    Tcp(Vec<u8>),
    PlayerLoaded(Vec<u8>),
    LocalMovement(Vec<u8>),
}

impl PendingWrite {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Tcp(bytes) | Self::PlayerLoaded(bytes) | Self::LocalMovement(bytes) => bytes,
        }
    }
}

/// Stores TCP data, not pre-encoded Wisp messages. Credits are spent only when
/// the caller pulls a packet for a WebSocket send.
#[derive(Debug, Default)]
pub struct WispOutbox {
    pending: VecDeque<PendingWrite>,
    bytes: usize,
}

impl WispOutbox {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_bytes(&self) -> usize {
        self.bytes
    }

    pub fn pending_messages(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Number of TCP payload bytes at the head, excluding Wisp's wire header.
    /// Use this to check the WebSocket's buffered-amount budget before pulling.
    pub fn next_payload_len(&self) -> Option<usize> {
        self.pending.front().map(|write| write.bytes().len())
    }

    /// Append one TCP write, splitting before any Wisp encoding. Rejection
    /// leaves existing queue contents and accounting unchanged. An empty TCP
    /// write is a no-op and needs no credit or queue capacity.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), WispOutboxFull> {
        self.check_capacity(bytes.len(), bytes.len().div_ceil(MAX_DATA_BYTES))?;
        self.pending.extend(
            bytes
                .chunks(MAX_DATA_BYTES)
                .map(|chunk| PendingWrite::Tcp(chunk.to_vec())),
        );
        self.bytes += bytes.len();
        Ok(())
    }

    /// Keep the framed readiness acknowledgement in one cancellable DATA
    /// payload. Its caller has already validated the render proof.
    pub fn push_player_loaded(&mut self, bytes: Vec<u8>) -> Result<(), WispOutboxFull> {
        self.push_complete(PendingWrite::PlayerLoaded(bytes))
    }

    /// Only for one complete session-framed tick movement. Do not tag an
    /// aggregate write or a teleport echo, even if it contains a movement ID.
    /// Keeping it in exactly one DATA payload makes cancellation all-or-nothing.
    pub(crate) fn push_local_movement(&mut self, bytes: Vec<u8>) -> Result<(), WispOutboxFull> {
        // Only inspect the outer length: framing stays identical whether its
        // payload is plain or negotiated-compressed. Reject fragments and
        // aggregates rather than accidentally making them cancellable.
        if !bytes.is_empty()
            && !crate::protocol::decode_varint(&bytes)
                .is_ok_and(|(len, used)| len > 0 && len as usize == bytes.len() - used)
        {
            return Err(WispOutboxFull);
        }
        self.push_complete(PendingWrite::LocalMovement(bytes))
    }

    fn push_complete(&mut self, write: PendingWrite) -> Result<(), WispOutboxFull> {
        let len = write.bytes().len();
        if len == 0 {
            return Ok(());
        }
        if len > MAX_DATA_BYTES {
            return Err(WispOutboxFull);
        }
        self.check_capacity(len, 1)?;
        self.bytes += len;
        self.pending.push_back(write);
        Ok(())
    }

    /// A committed scene reset invalidates readiness not yet pulled for send.
    pub fn discard_player_loaded(&mut self) {
        self.discard_unsent(|message| matches!(message, PendingWrite::PlayerLoaded(_)));
    }

    /// Retire old-world tick movement not yet pulled for send. Ordinary
    /// writes retain position and contents, including any split-TCP tail.
    pub fn discard_local_movement(&mut self) {
        self.discard_unsent(|message| matches!(message, PendingWrite::LocalMovement(_)));
    }

    fn discard_unsent(&mut self, stale: impl Fn(&PendingWrite) -> bool) {
        let mut discarded = 0;
        self.pending.retain(|write| {
            if stale(write) {
                discarded += write.bytes().len();
                false
            } else {
                true
            }
        });
        self.bytes -= discarded;
    }

    fn check_capacity(&self, incoming: usize, messages: usize) -> Result<(), WispOutboxFull> {
        if incoming > MAX_PENDING_BYTES - self.bytes
            || messages > MAX_PENDING_MESSAGES - self.pending.len()
        {
            return Err(WispOutboxFull);
        }
        Ok(())
    }

    /// Prepare at most one DATA message. If no credit is available, leave the
    /// whole queue untouched and retry after the stream receives CONTINUE.
    /// A successful return spends credit and removes the payload; discard
    /// this queue and the stream if WebSocket send subsequently fails.
    pub fn next_message(
        &mut self,
        stream: &mut WispTcpStream,
    ) -> Result<Option<Vec<u8>>, WispError> {
        let Some(payload) = self.pending.front().map(PendingWrite::bytes) else {
            return Ok(None);
        };
        match stream.send(payload) {
            Ok(message) => {
                self.bytes -= payload.len();
                self.pending.pop_front();
                Ok(Some(message))
            }
            Err(WispError::NoSendCredit) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wisp_v1::WispState;

    fn resume(stream: &mut WispTcpStream, credits: u32) {
        let id: u32 = if stream.state() == WispState::AwaitingGreeting {
            0
        } else {
            19
        };
        let mut message = vec![3];
        message.extend_from_slice(&id.to_le_bytes());
        message.extend_from_slice(&credits.to_le_bytes());
        stream.receive(&message).unwrap();
    }

    fn stream(credits: u32) -> WispTcpStream {
        let mut stream = WispTcpStream::new(19).unwrap();
        resume(&mut stream, credits);
        stream.connect("127.0.0.1", 25565).unwrap();
        stream
    }

    fn expect_message(queue: &mut WispOutbox, stream: &mut WispTcpStream, payload: &[u8]) {
        let packet = queue.next_message(stream).unwrap().unwrap();
        assert_eq!(&packet[..5], [2, 19, 0, 0, 0]); // DATA and stream ID.
        assert_eq!(&packet[5..], payload);
    }

    #[test]
    fn spends_one_credit_per_segment_and_recovers_fifo_after_continue() {
        let mut queue = WispOutbox::new();
        let mut stream = stream(1);
        let mut write = vec![0x4d; MAX_DATA_BYTES];
        write.extend_from_slice(b"split-tail");
        queue.push(&write).unwrap();
        queue.push(b"later-write").unwrap();
        assert_eq!(queue.pending_messages(), 3);
        assert_eq!(queue.next_payload_len(), Some(MAX_DATA_BYTES));

        expect_message(&mut queue, &mut stream, &write[..MAX_DATA_BYTES]);
        assert_eq!(stream.credits(), 0);
        assert_eq!(queue.pending_messages(), 2);
        assert_eq!(queue.pending_bytes(), b"split-taillater-write".len());

        for _ in 0..2 {
            let before = (
                queue.pending_messages(),
                queue.pending_bytes(),
                queue.next_payload_len(),
            );
            assert_eq!(queue.next_message(&mut stream), Ok(None));
            assert_eq!(
                before,
                (
                    queue.pending_messages(),
                    queue.pending_bytes(),
                    queue.next_payload_len()
                )
            );
        }

        resume(&mut stream, 2);
        expect_message(&mut queue, &mut stream, b"split-tail");
        expect_message(&mut queue, &mut stream, b"later-write");
        assert_eq!(stream.credits(), 0);
        assert!(queue.is_empty());
        assert_eq!(queue.pending_bytes(), 0);
    }

    #[test]
    fn a_zero_credit_greeting_or_continue_never_sends_a_queued_write() {
        let mut queue = WispOutbox::new();
        let mut stream = stream(0);
        queue.push(b"one").unwrap();
        resume(&mut stream, 4);
        resume(&mut stream, 0);
        assert_eq!(queue.next_message(&mut stream), Ok(None));
        assert_eq!(queue.pending_bytes(), 3);
        resume(&mut stream, 1);
        expect_message(&mut queue, &mut stream, b"one");
    }

    #[test]
    fn oversized_push_is_atomic_and_capacity_returns_when_messages_leave() {
        let mut queue = WispOutbox::new();
        let mut stream = stream(1);
        let almost_full = vec![7; MAX_PENDING_BYTES - 1];
        queue.push(&almost_full).unwrap();
        let count = queue.pending_messages();

        assert_eq!(queue.push(&[8, 9]), Err(WispOutboxFull));
        assert_eq!(queue.pending_bytes(), MAX_PENDING_BYTES - 1);
        assert_eq!(queue.pending_messages(), count);
        queue.push(&[10]).unwrap();
        assert_eq!(queue.push(&[11]), Err(WispOutboxFull));
        assert_eq!(queue.push(&[]), Ok(()));
        assert_eq!(queue.pending_bytes(), MAX_PENDING_BYTES);

        expect_message(&mut queue, &mut stream, &almost_full[..MAX_DATA_BYTES]);
        assert_eq!(queue.pending_bytes(), MAX_PENDING_BYTES - MAX_DATA_BYTES);
        queue.push(&vec![12; MAX_DATA_BYTES]).unwrap();
        assert_eq!(queue.pending_bytes(), MAX_PENDING_BYTES);
    }

    #[test]
    fn multi_segment_push_with_only_one_slot_free_leaves_no_partial_data() {
        let mut queue = WispOutbox::new();
        let mut stream = stream(1);
        for i in 0..MAX_PENDING_MESSAGES - 1 {
            queue.push(&[i as u8]).unwrap();
        }
        assert_eq!(
            queue.push(&vec![44; MAX_DATA_BYTES + 1]),
            Err(WispOutboxFull)
        );
        assert_eq!(queue.pending_messages(), MAX_PENDING_MESSAGES - 1);
        assert_eq!(queue.pending_bytes(), MAX_PENDING_MESSAGES - 1);

        assert_eq!(queue.push(&[200]), Ok(()));
        assert_eq!(queue.push(&[201]), Err(WispOutboxFull));
        expect_message(&mut queue, &mut stream, &[0]);
        assert_eq!(queue.push(&[202]), Ok(()));

        resume(&mut stream, MAX_PENDING_MESSAGES as u32);
        for i in 1..MAX_PENDING_MESSAGES - 1 {
            expect_message(&mut queue, &mut stream, &[i as u8]);
        }
        expect_message(&mut queue, &mut stream, &[200]);
        expect_message(&mut queue, &mut stream, &[202]);
        assert!(queue.is_empty());
    }

    #[test]
    fn scene_reset_discards_only_unsent_readiness_without_debit_and_allows_fresh() {
        let mut queue = WispOutbox::new();
        let mut stream = stream(1);
        let loaded = [1, 0x2c];
        queue.push_player_loaded(loaded.to_vec()).unwrap();
        expect_message(&mut queue, &mut stream, &loaded);
        queue.push(&loaded).unwrap(); // Same bytes through the ordinary path.
        queue.push_player_loaded(loaded.to_vec()).unwrap();
        queue.push(b"ordinary-tail").unwrap();

        assert_eq!(queue.next_message(&mut stream), Ok(None));
        queue.discard_player_loaded();
        queue.discard_player_loaded();
        assert_eq!(stream.credits(), 0);
        assert_eq!(queue.pending_messages(), 2);
        assert_eq!(queue.pending_bytes(), loaded.len() + b"ordinary-tail".len());

        queue.push_player_loaded(loaded.to_vec()).unwrap();
        resume(&mut stream, 4);
        expect_message(&mut queue, &mut stream, &loaded);
        expect_message(&mut queue, &mut stream, b"ordinary-tail");
        expect_message(&mut queue, &mut stream, &loaded);
        assert_eq!(stream.credits(), 1);
        assert_eq!(queue.pending_bytes(), 0);
        assert!(queue.is_empty());
    }

    fn movement_frame(x: f64, compression: bool) -> Vec<u8> {
        use crate::{
            framing::FrameCodec,
            play::{self, Movement, MovementChange, Rotation},
        };
        let mut framing = FrameCodec::new();
        if compression {
            assert!(framing.set_compression(8));
        }
        let (id, body) = play::encode_movement(Movement {
            change: MovementChange::PositionRotation(
                [x, 64.0, -4.5],
                Rotation {
                    yaw: 180.0,
                    pitch: 0.0,
                },
            ),
            on_ground: true,
            horizontal_collision: false,
        })
        .unwrap();
        assert_eq!(id, 0x1f);
        framing.encode(id, &body).unwrap()
    }

    #[test]
    fn world_reset_discards_zero_credit_tick_motion_but_not_sent_motion_or_mandatory_bytes() {
        for compression in [false, true] {
            let mut queue = WispOutbox::new();
            let mut stream = stream(2);
            let old_motion = movement_frame(2.0, compression);
            queue.push_local_movement(old_motion.clone()).unwrap();
            expect_message(&mut queue, &mut stream, &old_motion); // Already pulled, never retract.

            // One mandatory TCP write is only partially flushed. Its tail
            // must survive even though it cannot be parsed as a fresh frame.
            let mut ordinary = vec![0x4d; MAX_DATA_BYTES];
            ordinary.extend(b"mandatory-split-tail");
            queue.push(&ordinary).unwrap();
            expect_message(&mut queue, &mut stream, &ordinary[..MAX_DATA_BYTES]);
            assert_eq!(stream.credits(), 0);
            let loaded = [1, 0x2c];
            queue.push_player_loaded(loaded.to_vec()).unwrap();
            queue.push_local_movement(old_motion.clone()).unwrap();
            // A teleport acknowledgement+echo is ordinary, even where the
            // echo's bytes happen to be identical to a tagged movement.
            let ack_and_echo = [[2, 0, 4].as_slice(), old_motion.as_slice()].concat();
            queue.push(&ack_and_echo).unwrap();
            queue
                .push_local_movement(movement_frame(2.5, compression))
                .unwrap();
            let control = [2, 0x2d, 7];
            queue.push(&control).unwrap();
            assert_eq!(queue.next_message(&mut stream), Ok(None));
            queue.discard_player_loaded();
            queue.discard_local_movement();
            queue.discard_local_movement();
            assert_eq!(stream.credits(), 0);
            assert_eq!(queue.pending_messages(), 3);
            assert_eq!(
                queue.pending_bytes(),
                b"mandatory-split-tail".len() + ack_and_echo.len() + control.len()
            );

            let fresh_motion = movement_frame(5.0, compression);
            queue.push_local_movement(fresh_motion.clone()).unwrap();
            queue.push_player_loaded(loaded.to_vec()).unwrap();
            resume(&mut stream, 5);
            expect_message(&mut queue, &mut stream, b"mandatory-split-tail");
            expect_message(&mut queue, &mut stream, &ack_and_echo);
            expect_message(&mut queue, &mut stream, &control);
            expect_message(&mut queue, &mut stream, &fresh_motion);
            expect_message(&mut queue, &mut stream, &loaded);
            assert_eq!(stream.credits(), 0);
            assert!(queue.is_empty());
        }
    }

    #[test]
    fn local_motion_tag_requires_one_complete_bounded_frame_and_shares_caps() {
        let body = movement_frame(2.0, true);
        let mut queue = WispOutbox::new();
        queue.push_player_loaded(vec![1, 0x2c]).unwrap();
        assert_eq!(
            queue.push_local_movement(body[..body.len() - 1].to_vec()),
            Err(WispOutboxFull)
        );
        assert_eq!(
            queue.push_local_movement([body.as_slice(), body.as_slice()].concat()),
            Err(WispOutboxFull)
        );
        let mut oversize = Vec::new();
        crate::protocol::encode_varint(MAX_DATA_BYTES as i32, &mut oversize);
        oversize.extend(vec![0; MAX_DATA_BYTES]);
        assert_eq!(queue.push_local_movement(oversize), Err(WispOutboxFull));
        assert_eq!(queue.pending_messages(), 1);
        assert_eq!(queue.pending_bytes(), 2);
        for _ in 1..MAX_PENDING_MESSAGES {
            queue.push_local_movement(body.clone()).unwrap();
        }
        assert_eq!(queue.push_local_movement(body), Err(WispOutboxFull));
        queue.discard_local_movement();
        assert_eq!(queue.pending_messages(), 1);
        assert_eq!(queue.pending_bytes(), 2);
    }

    #[test]
    fn readiness_shares_both_limits_and_is_never_split() {
        let mut queue = WispOutbox::new();
        let loaded = [1, 0x2c];
        assert_eq!(
            queue.push_player_loaded(vec![0; MAX_DATA_BYTES + 1]),
            Err(WispOutboxFull)
        );
        assert!(queue.is_empty());
        queue.push(&vec![0; MAX_PENDING_BYTES - 1]).unwrap();
        assert_eq!(
            queue.push_player_loaded(loaded.to_vec()),
            Err(WispOutboxFull)
        );
        assert_eq!(queue.pending_bytes(), MAX_PENDING_BYTES - 1);

        let mut queue = WispOutbox::new();
        queue.push_player_loaded(loaded.to_vec()).unwrap();
        for _ in 1..MAX_PENDING_MESSAGES {
            queue.push(&[0]).unwrap();
        }
        assert_eq!(
            queue.push_player_loaded(loaded.to_vec()),
            Err(WispOutboxFull)
        );
        queue.discard_player_loaded();
        assert_eq!(queue.next_payload_len(), Some(1));
        assert_eq!(queue.pending_messages(), MAX_PENDING_MESSAGES - 1);
        queue.push_player_loaded(loaded.to_vec()).unwrap();
        assert_eq!(queue.pending_messages(), MAX_PENDING_MESSAGES);
        assert_eq!(queue.pending_bytes(), MAX_PENDING_MESSAGES + 1);
    }

    #[test]
    fn state_error_leaves_pending_bytes_unmodified() {
        let mut queue = WispOutbox::new();
        let mut stream = WispTcpStream::new(19).unwrap();
        assert_eq!(queue.next_message(&mut stream), Ok(None));
        queue.push(b"abc").unwrap();
        assert_eq!(
            queue.next_message(&mut stream),
            Err(WispError::InvalidState {
                expected: WispState::Open,
                actual: WispState::AwaitingGreeting
            })
        );
        assert_eq!(queue.next_payload_len(), Some(3));
        assert_eq!(queue.pending_messages(), 1);
        assert_eq!(queue.pending_bytes(), 3);
        assert_eq!(queue.push(&[]), Ok(()));
        resume(&mut stream, 2);
        stream.connect("127.0.0.1", 25565).unwrap();
        expect_message(&mut queue, &mut stream, b"abc");
        assert_eq!(queue.next_message(&mut stream), Ok(None));
        assert_eq!(stream.credits(), 1);
    }
}
