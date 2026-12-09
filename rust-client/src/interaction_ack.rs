//! One bounded fixture action in flight; updates remain server-authoritative.
//! Acknowledgement packet verified in mc26-data v0.262.2 (clientbound 0x04).
use crate::{interactions::MAX_SEQUENCE, protocol::decode_varint};

pub const BLOCK_CHANGED_ACK_ID: i32 = 0x04;

#[derive(Debug, PartialEq, Eq)]
pub enum AckError {
    InvalidSequence,
    FutureSequence,
    Exhausted,
}

#[derive(Default)]
pub struct InteractionAck {
    issued: u32,
    pending: Option<u32>,
}

impl InteractionAck {
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn idle(&self) -> bool {
        self.pending.is_none()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn pending(&self) -> Option<u32> { self.pending }

    pub fn issue(&mut self) -> Result<Option<u32>, AckError> {
        if self.pending.is_some() {
            return Ok(None);
        }
        if self.issued == MAX_SEQUENCE {
            return Err(AckError::Exhausted);
        }
        self.issued += 1;
        self.pending = Some(self.issued);
        Ok(self.pending)
    }

    pub fn observe(&mut self, payload: &[u8]) -> Result<(), AckError> {
        let (seq, used) = decode_varint(payload).map_err(|_| AckError::InvalidSequence)?;
        let seq = u32::try_from(seq).map_err(|_| AckError::InvalidSequence)?;
        if used != payload.len() {
            return Err(AckError::InvalidSequence);
        }
        if seq > self.issued {
            return Err(AckError::FutureSequence);
        }
        if self.pending == Some(seq) {
            self.pending = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_in_flight_and_stale_ack_does_not_release_new_action() {
        let mut state = InteractionAck::default();
        assert_eq!(state.issue(), Ok(Some(1)));
        assert_eq!(state.issue(), Ok(None));
        assert_eq!(state.observe(&[2]), Err(AckError::FutureSequence));
        assert_eq!(state.observe(&[1]), Ok(()));
        assert_eq!(state.issue(), Ok(Some(2)));
        assert_eq!(state.observe(&[1]), Ok(()));
        assert_eq!(state.issue(), Ok(None));
        assert_eq!(state.observe(&[2, 0]), Err(AckError::InvalidSequence));
        assert_eq!(state.observe(&[2]), Ok(()));
        assert_eq!(state.issue(), Ok(Some(3)));
    }
}
