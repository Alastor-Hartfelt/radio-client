//! One exact Local Sandbox document admits at most two manually started
//! socket owners. A successful first close is a local transport fact only.
pub(crate) const COOLDOWN_MS: u64 = 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ticket {
    First,
    Second,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
enum Phase {
    #[default]
    Fresh,
    Open {
        owner: Ticket,
        leave_requested: bool,
    },
    Cooling {
        ready_at: u64,
    },
    Terminal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AdmissionError {
    Busy,
    Cooling,
    Terminal,
    Clock,
}

impl AdmissionError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Busy => "Local Sandbox already has an active Join",
            Self::Cooling => "Local Sandbox rejoin is cooling down",
            Self::Terminal => "This Local Sandbox document cannot Join again",
            Self::Clock => "Local Sandbox rejoin clock did not advance",
        }
    }
}

#[derive(Default)]
pub(crate) struct DocumentCycle {
    phase: Phase,
    clock: Option<u64>,
}

impl DocumentCycle {
    /// A read-only observation for the UI, never claims a socket owner.
    pub(crate) fn rejoin_ready(&self, now_ms: u64) -> bool {
        matches!(self.phase, Phase::Cooling { ready_at } if now_ms >= ready_at)
            && self.clock.is_some_and(|seen| now_ms >= seen)
    }
    pub(crate) fn join(&mut self, now_ms: u64) -> Result<Ticket, AdmissionError> {
        // An invalid or stale caller must not age or change the owner.
        let owner = match self.phase {
            Phase::Fresh => Ticket::First,
            Phase::Cooling { ready_at } if now_ms >= ready_at => Ticket::Second,
            Phase::Cooling { .. } => return Err(AdmissionError::Cooling),
            Phase::Open { .. } => return Err(AdmissionError::Busy),
            Phase::Terminal => return Err(AdmissionError::Terminal),
        };
        if self.clock.is_some_and(|last| now_ms < last) {
            self.phase = Phase::Terminal;
            return Err(AdmissionError::Clock);
        }
        self.clock = Some(now_ms);
        self.phase = Phase::Open {
            owner,
            leave_requested: false,
        };
        Ok(owner)
    }

    pub(crate) fn request_leave(&mut self, ticket: Ticket, now_ms: u64) -> bool {
        if self.phase
            != (Phase::Open {
                owner: ticket,
                leave_requested: false,
            })
        {
            return false;
        }
        if self.clock.is_some_and(|last| now_ms < last) {
            self.phase = Phase::Terminal;
            return false;
        }
        self.clock = Some(now_ms);
        self.phase = Phase::Open {
            owner: ticket,
            leave_requested: true,
        };
        true
    }

    /// Called just once from the owned socket's terminal browser callback,
    /// after the corresponding Direct decoder verified input completeness.
    pub(crate) fn finish(
        &mut self,
        ticket: Ticket,
        now_ms: u64,
        clean: bool,
        code: u16,
        stream_complete: bool,
    ) -> bool {
        let Phase::Open {
            owner,
            leave_requested,
        } = self.phase
        else {
            return false;
        };
        if owner != ticket {
            return false;
        }
        self.phase = Phase::Terminal;
        if !leave_requested
            || !clean
            || code != 1000
            || !stream_complete
            || self.clock.is_some_and(|last| now_ms < last)
        {
            return false;
        }
        if ticket == Ticket::First {
            let Some(ready_at) = now_ms.checked_add(COOLDOWN_MS) else {
                return false;
            };
            self.phase = Phase::Cooling { ready_at };
        }
        self.clock = Some(now_ms);
        true
    }

    /// Errors/timeouts from older sockets may not retire a successor.
    pub(crate) fn fail(&mut self, ticket: Ticket) {
        if matches!(self.phase, Phase::Open { owner, .. } if owner == ticket) {
            self.phase = Phase::Terminal;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_observations_do_not_claim_or_advance_a_lease() {
        let mut gate = DocumentCycle::default();
        assert!(!gate.rejoin_ready(u64::MAX));
        let ticket = gate.join(1).unwrap();
        assert!(gate.request_leave(ticket, 2));
        assert!(!gate.rejoin_ready(u64::MAX));
        assert!(gate.finish(ticket, 3, true, 1000, true));
        assert!(!gate.rejoin_ready(1002));
        assert!(gate.rejoin_ready(u64::MAX));
        assert_eq!(gate.join(1003), Ok(Ticket::Second));
        assert!(!gate.rejoin_ready(1004));
    }

    #[test]
    fn manual_clean_first_leave_earns_one_fresh_owner_after_cooldown() {
        let mut gate = DocumentCycle::default();
        let first = gate.join(20).unwrap();
        assert_eq!(first, Ticket::First);
        assert_eq!(gate.join(21), Err(AdmissionError::Busy));
        assert!(gate.request_leave(first, 30));
        assert!(!gate.request_leave(first, 31));
        assert_eq!(gate.join(32), Err(AdmissionError::Busy));
        assert!(gate.finish(first, 35, true, 1000, true));
        assert_eq!(gate.join(1034), Err(AdmissionError::Cooling));
        let second = gate.join(1035).unwrap();
        assert_eq!(second, Ticket::Second);
        assert!(gate.request_leave(second, 1040));
        assert!(gate.finish(second, 1050, true, 1000, true));
        assert_eq!(gate.join(50_000), Err(AdmissionError::Terminal));
    }

    #[test]
    fn unsolicited_abnormal_and_incomplete_closes_never_grant_another_join() {
        for (request, clean, code, complete) in [
            (false, true, 1000, true),
            (true, false, 1000, true),
            (true, true, 1001, true),
            (true, false, 1006, true),
            (true, true, 1000, false),
        ] {
            let mut gate = DocumentCycle::default();
            let first = gate.join(100).unwrap();
            if request {
                assert!(gate.request_leave(first, 200));
            }
            assert!(!gate.finish(first, 300, clean, code, complete));
            assert_eq!(gate.join(10_000), Err(AdmissionError::Terminal));
        }
    }

    #[test]
    fn old_close_leave_and_timeout_never_affect_the_next_socket() {
        let mut gate = DocumentCycle::default();
        let first = gate.join(10).unwrap();
        assert!(gate.request_leave(first, 11));
        assert!(gate.finish(first, 12, true, 1000, true));
        gate.fail(first);
        assert!(!gate.finish(first, u64::MAX, false, 1006, false));
        let second = gate.join(1012).unwrap();
        gate.fail(first);
        assert!(!gate.request_leave(first, u64::MAX));
        assert!(!gate.finish(first, u64::MAX, true, 1000, true));
        assert!(gate.request_leave(second, 1013));
        assert!(gate.finish(second, 1014, true, 1000, true));
    }

    #[test]
    fn failed_open_and_requested_leave_timeout_are_terminal() {
        for requested in [false, true] {
            let mut gate = DocumentCycle::default();
            let first = gate.join(1).unwrap();
            if requested {
                assert!(gate.request_leave(first, 5));
            }
            gate.fail(first);
            assert!(!gate.finish(first, 7, true, 1000, true));
            assert_eq!(gate.join(2000), Err(AdmissionError::Terminal));
        }
    }

    #[test]
    fn backwards_or_overflowed_qualified_close_cannot_earn_rejoin() {
        let mut reversed = DocumentCycle::default();
        let first = reversed.join(100).unwrap();
        assert!(!reversed.request_leave(first, 95));
        assert_eq!(reversed.join(5000), Err(AdmissionError::Terminal));

        let mut overflowed = DocumentCycle::default();
        let first = overflowed.join(100).unwrap();
        assert!(overflowed.request_leave(first, 120));
        assert!(!overflowed.finish(first, u64::MAX, true, 1000, true));
        assert_eq!(overflowed.join(u64::MAX), Err(AdmissionError::Terminal));
    }
}
