//! Fixed monotonic lifetime for the exact disposable Dirt operator only.
pub(crate) const SETUP_MS: i32 = 15_000;
pub(crate) const OBSERVE_MS: i32 = 315_000;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Phase { Setup, Observing, Leaving }

pub(crate) struct Lease {
    phase: Phase,
    started: f64,
    deadline: f64,
}

impl Lease {
    pub(crate) fn new(now: f64) -> Option<Self> {
        (now.is_finite() && now >= 0.0).then_some(Self {
            phase: Phase::Setup,
            started: now,
            deadline: now + f64::from(SETUP_MS),
        })
    }

    pub(crate) fn phase(&self) -> Phase { self.phase }

    pub(crate) fn alive(&self, now: f64) -> bool {
        (self.started..self.deadline).contains(&now)
    }

    pub(crate) fn start_observing(&mut self, now: f64) -> bool {
        if self.phase != Phase::Setup || !self.alive(now) { return false; }
        self.phase = Phase::Observing;
        self.started = now;
        self.deadline = now + f64::from(OBSERVE_MS);
        true
    }

    pub(crate) fn begin_leave(&mut self, now: f64) -> bool {
        if self.phase != Phase::Observing || !self.alive(now) { return false; }
        self.phase = Phase::Leaving;
        true
    }
}

pub(crate) fn only_matched_heartbeat(received: &[u8], replies: &[Vec<u8>]) -> bool {
    match replies {
        [] => true,
        [one] => received.len() == 9 && one.len() == 9 && received[0] == 0x2c
            && one[0] == 0x1c && received[1..] == one[1..],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_setup_and_nonrenewable_absolute_observation() {
        assert!(Lease::new(f64::NAN).is_none());
        let mut lease = Lease::new(200.0).unwrap();
        assert!(!lease.begin_leave(3_000.0));
        assert!(!lease.start_observing(15_200.0));
        assert!(lease.start_observing(15_199.0));
        assert!(!lease.start_observing(22_000.0));
        assert!(lease.alive(330_198.9));
        assert!(!lease.alive(330_199.0));
        assert!(!lease.alive(15_198.0));
        assert!(lease.begin_leave(315_199.0));
        assert!(!lease.begin_leave(315_200.0));
        assert_eq!(lease.phase(), Phase::Leaving);
    }

    #[test]
    fn after_passage_only_accepts_one_exact_stock_signed_heartbeat_reply() {
        let mut packet = vec![0x2c];
        packet.extend((-0x0041_1020_3040_i64).to_be_bytes());
        let mut reply = packet.clone();
        reply[0] = 0x1c;
        assert!(only_matched_heartbeat(&packet, &[reply.clone()]));
        assert!(only_matched_heartbeat(&[0x68], &[]));
        assert!(!only_matched_heartbeat(&[0x48], &[vec![0, 1]]));
        assert!(!only_matched_heartbeat(&packet, &[reply.clone(), reply]));
        assert!(!only_matched_heartbeat(&packet, &[vec![0x1c; 9]]));
    }
}
