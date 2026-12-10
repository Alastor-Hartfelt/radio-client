//! Discrete drawing-buffer adjustment based on sustained foreground draw work.
//! No scene handles, network state, renderer resources, or storage ownership.

const STEPS: [u8; 5] = [50, 60, 75, 85, 100];
const WINDOW_MS: f64 = 1_000.0;
const MAX_GAP_MS: f64 = 1_500.0;
const DOWN_WINDOWS: u8 = 2;
const UP_WINDOWS: u8 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AdaptivePolicy {
    ceiling: u8,
    enabled: bool,
    target: u16,
}

impl AdaptivePolicy {
    pub(crate) fn read(ceiling: u8, enabled: Option<bool>, target: Option<f64>) -> Self {
        let valid = target.filter(|n| (20.0..=120.0).contains(n) && n % 5.0 == 0.0);
        Self {
            ceiling: if STEPS.contains(&ceiling) { ceiling } else { 100 },
            enabled: enabled == Some(true),
            target: valid.unwrap_or(50.0) as u16,
        }
    }

    pub(crate) const fn enabled(self) -> bool { self.enabled }
    pub(crate) const fn target(self) -> u16 { self.target }
}

#[derive(Clone, Copy)]
struct Window { start: f64, last: f64, draws: u16 }

pub(crate) struct AdaptiveResolution {
    policy: AdaptivePolicy,
    level: usize,
    window: Option<Window>,
    under: u8,
    over: u8,
}

impl AdaptiveResolution {
    pub(crate) fn new(policy: AdaptivePolicy) -> Self {
        let level = STEPS.iter().position(|&step| step == policy.ceiling).unwrap_or(STEPS.len() - 1);
        Self { policy, level, window: None, under: 0, over: 0 }
    }

    pub(crate) fn update_policy(&mut self, policy: AdaptivePolicy) {
        if policy != self.policy { *self = Self::new(policy); }
    }

    pub(crate) fn percentage(&self) -> u8 { STEPS[self.level] }

    fn reset_observation(&mut self) {
        self.window = None;
        self.under = 0;
        self.over = 0;
    }

    pub(crate) fn observe(&mut self, now: f64, active: bool, drew: bool) {
        if !self.policy.enabled() { return; }
        let target = self.policy.target();
        if !active || !now.is_finite() || now < 0.0 {
            self.reset_observation();
            return;
        }
        let next = Window { start: now, last: now, draws: u16::from(drew) };
        let Some(previous) = self.window else { self.window = Some(next); return; };
        if now == previous.last { return; }
        if now < previous.last || now - previous.last > MAX_GAP_MS {
            self.reset_observation();
            self.window = Some(next);
            return;
        }
        let elapsed = now - previous.start;
        if elapsed < WINDOW_MS {
            self.window = Some(Window { last: now, draws: previous.draws.saturating_add(u16::from(drew)), ..previous });
            return;
        }
        self.window = Some(next);
        let rate = f64::from(previous.draws) * WINDOW_MS / elapsed;
        // Lower quickly only on repeated misses. Raise more slowly, with
        // headroom, so a borderline browser does not resize on every window.
        if rate < f64::from(target) * 0.85 {
            self.under = self.under.saturating_add(1);
            self.over = 0;
            if self.under >= DOWN_WINDOWS {
                self.level = self.level.saturating_sub(1);
                self.under = 0;
            }
        } else if rate > f64::from(target) * 1.10 {
            self.over = self.over.saturating_add(1);
            self.under = 0;
            if self.over >= UP_WINDOWS {
                if STEPS.get(self.level + 1).is_some_and(|&step| step <= self.policy.ceiling) {
                    self.level += 1;
                }
                self.over = 0;
            }
        } else {
            self.under = 0;
            self.over = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(owner: &mut AdaptiveResolution, start: u32, end: u32, frame_period: u32) {
        // Observe RAF independently of whether a nonempty draw was submitted.
        for now in (start..=end).step_by(10) { owner.observe(f64::from(now), true, now % frame_period == 0); }
    }

    #[test]
    fn no_adjustments_without_typed_enabled_profile() {
        let mut owner = AdaptiveResolution::new(AdaptivePolicy::read(85, None, Some(120.0)));
        feed(&mut owner, 0, 10_000, 100);
        assert_eq!(owner.percentage(), 85);
        assert!(!owner.policy.enabled());
        assert_eq!(owner.policy.target(), 120);
    }

    #[test]
    fn two_low_windows_reduce_only_one_step_then_four_high_windows_restore_it() {
        let mut owner = AdaptiveResolution::new(AdaptivePolicy::read(85, Some(true), Some(50.0)));
        feed(&mut owner, 0, 1000, 50);
        assert_eq!(owner.percentage(), 85);
        feed(&mut owner, 1010, 2000, 50);
        assert_eq!(owner.percentage(), 75);
        owner.observe(2010., false, false);
        feed(&mut owner, 3000, 6000, 10);
        assert_eq!(owner.percentage(), 75);
        feed(&mut owner, 6010, 7000, 10);
        assert_eq!(owner.percentage(), 85);
        feed(&mut owner, 7010, 12_000, 10);
        assert_eq!(owner.percentage(), 85);
    }

    #[test]
    fn idle_backward_clock_long_gap_and_duplicate_frames_never_count_as_pressure() {
        let mut owner = AdaptiveResolution::new(AdaptivePolicy::read(100, Some(true), None));
        feed(&mut owner, 0, 1000, 100);
        for t in 1010..3000 { owner.observe(f64::from(t), false, false); }
        feed(&mut owner, 3000, 4000, 100);
        for _ in 0..1000 { owner.observe(4000., true, true); }
        owner.observe(2000., true, false);
        owner.observe(7000., true, false);
        owner.observe(f64::NAN, true, true);
        feed(&mut owner, 8000, 9000, 100);
        assert_eq!(owner.percentage(), 100);
    }

    #[test]
    fn caps_adjustments_at_floor_and_resets_policy_only_on_change() {
        let policy = AdaptivePolicy::read(100, Some(true), Some(56.0));
        assert_eq!(policy.target(), 50);
        let mut owner = AdaptiveResolution::new(policy);
        feed(&mut owner, 0, 20_000, 100);
        assert_eq!(owner.percentage(), 50);
        owner.update_policy(policy);
        assert_eq!(owner.percentage(), 50);
        owner.update_policy(AdaptivePolicy::read(60, Some(true), Some(20.0)));
        assert_eq!(owner.percentage(), 60);
        assert_eq!(owner.policy.target(), 20);
    }

    #[test]
    fn neutral_windows_require_fresh_consecutive_pressure() {
        let mut owner = AdaptiveResolution::new(AdaptivePolicy::read(100, Some(true), Some(50.0)));
        feed(&mut owner, 0, 1000, 50);
        feed(&mut owner, 1010, 2000, 20);
        feed(&mut owner, 2010, 3000, 50);
        assert_eq!(owner.percentage(), 100);
    }
}
