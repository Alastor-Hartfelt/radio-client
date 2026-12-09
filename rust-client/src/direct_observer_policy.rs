//! Receipt-only proof for the operator's five-minute Direct Play witness.

const REQUIRED_ELAPSED_MS: f64 = 300_000.0;
const REQUIRED_HEARTBEATS: u8 = 2;

#[derive(Default)]
pub(crate) struct DirectObservationProof {
    drawn: Option<(u64, f64)>,
    moved: bool,
    heartbeat_replies: u8,
    closing: bool,
}

impl DirectObservationProof {
    pub(crate) fn sync_draw(&mut self, drawn: Option<(u64, f64)>) {
        if self.closing {
            return;
        }
        let drawn = drawn.filter(|(_, first_at)| first_at.is_finite() && *first_at >= 0.0);
        if drawn != self.drawn {
            self.drawn = drawn;
            self.moved = false;
            self.heartbeat_replies = 0;
        }
    }

    pub(crate) fn motion_sent(&mut self, epoch: u64, trusted_directional: bool, displaced_or_collided: bool) {
        if !self.closing && self.current(epoch) && trusted_directional && displaced_or_collided {
            self.moved = true;
        }
    }

    /// The caller must have sent a typed matching Play heartbeat reply.
    pub(crate) fn heartbeat_sent(&mut self, epoch: u64) {
        if !self.closing && self.current(epoch) {
            self.heartbeat_replies = self.heartbeat_replies.saturating_add(1);
        }
    }

    fn current(&self, epoch: u64) -> bool {
        self.drawn.is_some_and(|(current, _)| epoch == current)
    }

    pub(crate) fn request_close(&mut self, epoch: u64, now_ms: f64) -> bool {
        let ready = !self.closing
            && self.moved
            && self.heartbeat_replies >= REQUIRED_HEARTBEATS
            && now_ms.is_finite()
            && self.drawn.is_some_and(|(current, first_at)| {
                current == epoch && now_ms - first_at >= REQUIRED_ELAPSED_MS
            });
        self.closing |= ready;
        ready
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing
    }

    pub(crate) fn clean_requested_close(&self, was_clean: bool, code: u16) -> bool {
        self.closing && was_clean && code == 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_actual_draw_matching_current_trusted_motion_and_heartbeats_are_all_required() {
        let mut proof = DirectObservationProof::default();
        proof.motion_sent(6, true, true);
        proof.heartbeat_sent(6);
        proof.heartbeat_sent(6);
        proof.sync_draw(Some((6, 125.0)));
        proof.heartbeat_sent(7);
        proof.heartbeat_sent(6);
        proof.motion_sent(6, false, true);
        proof.motion_sent(6, true, false);
        assert!(!proof.request_close(6, 400_000.0));
        proof.motion_sent(6, true, true);
        assert!(!proof.request_close(6, 400_000.0));
        proof.heartbeat_sent(6);
        assert!(!proof.request_close(7, 400_000.0));
        assert!(!proof.request_close(6, 300_124.99));
        assert!(!proof.request_close(6, f64::INFINITY));
        assert!(!proof.clean_requested_close(true, 1000));
        proof.sync_draw(Some((6, 125.0))); // Same draw mark does not restart the clock.
        assert!(proof.request_close(6, 300_125.0));
        assert!(proof.is_closing());
        assert!(!proof.request_close(6, 400_000.0));
        assert!(!proof.clean_requested_close(false, 1000));
        assert!(!proof.clean_requested_close(true, 1006));
        assert!(proof.clean_requested_close(true, 1000));
    }

    #[test]
    fn reset_or_disappearing_draw_cannot_reuse_previous_world_proof() {
        let mut proof = DirectObservationProof::default();
        proof.sync_draw(Some((1, 5.0)));
        proof.motion_sent(1, true, true);
        proof.heartbeat_sent(1);
        proof.heartbeat_sent(1);
        proof.sync_draw(None);
        assert!(!proof.request_close(1, 400_000.0));
        proof.sync_draw(Some((2, f64::NAN)));
        assert!(!proof.request_close(2, 600_000.0));
        proof.sync_draw(Some((2, 70_000.0)));
        proof.motion_sent(1, true, true);
        proof.heartbeat_sent(1);
        assert!(!proof.request_close(2, 600_000.0));
        proof.motion_sent(2, true, true);
        proof.heartbeat_sent(2);
        proof.heartbeat_sent(2);
        assert!(!proof.request_close(2, 369_999.0));
        assert!(proof.request_close(2, 370_000.0));
    }
}
