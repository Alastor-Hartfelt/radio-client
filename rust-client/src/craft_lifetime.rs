//! One nonrenewable time-budget extension for the fixed Local Craft page.
//! This policy never authorizes packets, a new socket, or close success.
pub(crate) const INITIAL_MS: i32 = 15_000;
const TOTAL_MS: i32 = 60_000;

pub(crate) struct CraftLifetime {
    started: f64,
    deadline: f64,
    evaluated: bool,
    earned_epoch: Option<u64>,
}

impl CraftLifetime {
    pub(crate) fn new(now: f64) -> Option<Self> {
        let deadline = now + f64::from(TOTAL_MS);
        (now.is_finite() && now >= 0.0 && deadline > now).then_some(Self {
            started: now,
            deadline,
            evaluated: false,
            earned_epoch: None,
        })
    }

    /// Called only by the normal initial timer. Even a refused evaluation
    /// consumes this one opportunity; a late callback never slides the cap.
    pub(crate) fn at_initial_timeout(&mut self, now: f64, drawn_epoch: Option<u64>) -> Option<i32> {
        if std::mem::replace(&mut self.evaluated, true) {
            return None;
        }
        let epoch = drawn_epoch?;
        if !now.is_finite() || now < self.started || now >= self.deadline {
            return None;
        }
        let remaining = (self.deadline - now)
            .min(f64::from(TOTAL_MS - INITIAL_MS))
            .ceil() as i32;
        self.earned_epoch = Some(epoch);
        Some(remaining)
    }

    pub(crate) fn extended(&self) -> bool {
        self.earned_epoch.is_some()
    }

    /// No authority is carried to another world, or past the original cap.
    pub(crate) fn allows_extended(&self, now: f64, active_epoch: Option<u64>) -> bool {
        self.earned_epoch.is_some()
            && self.earned_epoch == active_epoch
            && now.is_finite()
            && now >= self.started
            && now < self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_current_epoch_earns_only_one_extension_to_fixed_cap() {
        let mut lifetime = CraftLifetime::new(17.0).unwrap();
        assert_eq!(lifetime.at_initial_timeout(15_017.0, Some(4)), Some(45_000));
        assert!(lifetime.extended());
        assert!(lifetime.allows_extended(60_016.0, Some(4)));
        assert!(!lifetime.allows_extended(60_017.0, Some(4)));
        assert!(!lifetime.allows_extended(16_000.0, Some(5)));
        assert!(!lifetime.allows_extended(16_000.0, None));
        assert_eq!(lifetime.at_initial_timeout(16_000.0, Some(5)), None);
        assert!(!lifetime.allows_extended(16_000.0, Some(5)));
    }

    #[test]
    fn unreadiness_or_invalid_time_cannot_earn_a_later_extension() {
        let mut lifetime = CraftLifetime::new(2.0).unwrap();
        assert_eq!(lifetime.at_initial_timeout(15_002.0, None), None);
        assert_eq!(lifetime.at_initial_timeout(16_002.0, Some(0)), None);
        assert!(!lifetime.extended());
        assert!(CraftLifetime::new(f64::NAN).is_none());
        assert!(CraftLifetime::new(-1.0).is_none());
        for now in [f64::NAN, 0.0, 60_002.0, 61_002.0] {
            let mut lifetime = CraftLifetime::new(2.0).unwrap();
            assert_eq!(lifetime.at_initial_timeout(now, Some(0)), None);
            assert!(!lifetime.extended());
        }
    }

    #[test]
    fn delayed_initial_callback_gets_only_the_time_left_before_original_cap() {
        let mut lifetime = CraftLifetime::new(200.0).unwrap();
        assert_eq!(lifetime.at_initial_timeout(23_200.0, Some(0)), Some(37_000));
        assert!(!lifetime.allows_extended(f64::INFINITY, Some(0)));
        assert!(!lifetime.allows_extended(60_200.0, Some(0)));
    }
}
