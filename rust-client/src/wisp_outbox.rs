//! Bounded FIFO for writes to one Wisp v1 TCP stream.
//! WebSocket buffered bytes remain the responsibility of the transport adapter.

use std::collections::VecDeque;

use crate::wisp_v1::{WispError, WispTcpStream, MAX_DATA_BYTES};

pub const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PENDING_MESSAGES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WispOutboxFull;

/// Stores TCP data, not pre-encoded Wisp messages. Credits are spent only when
/// the caller pulls a packet for a WebSocket send.
#[derive(Debug, Default)]
pub struct WispOutbox {
    pending: VecDeque<Vec<u8>>,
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
        self.pending.front().map(Vec::len)
    }

    /// Append one TCP write, splitting before any Wisp encoding. Rejection
    /// leaves existing queue contents and accounting unchanged. An empty TCP
    /// write is a no-op and needs no credit or queue capacity.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), WispOutboxFull> {
        let needed = bytes.len().div_ceil(MAX_DATA_BYTES);
        if bytes.len() > MAX_PENDING_BYTES - self.bytes
            || needed > MAX_PENDING_MESSAGES - self.pending.len()
        {
            return Err(WispOutboxFull);
        }
        self.pending
            .extend(bytes.chunks(MAX_DATA_BYTES).map(<[u8]>::to_vec));
        self.bytes += bytes.len();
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
        let Some(payload) = self.pending.front() else {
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
