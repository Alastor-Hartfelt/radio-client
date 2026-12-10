//! Samples submitted terrain draws, not scheduler ticks or GPU completion.
const WINDOW_MS: f64 = 500.0;
const LONG_PAUSE_MS: f64 = 2_000.0;
const DISPLAY_LIMIT: u16 = 999;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FpsUpdate {
    Unchanged,
    Clear,
    Rate(u16),
}

#[derive(Default)]
pub(crate) struct DrawRate {
    window: Option<(f64, f64, u16)>,
}

impl DrawRate {
    pub(crate) fn reset(&mut self) {
        self.window = None;
    }

    /// Supply the RAF timestamp and true only after this owner successfully
    /// submits a nonempty terrain draw. Observe skipped RAFs as false so
    /// an idle scene can accurately report zero without extra draw work.
    pub(crate) fn observe(&mut self, now_ms: f64, drew: bool) -> FpsUpdate {
        if !now_ms.is_finite() || now_ms < 0.0 {
            self.reset();
            return FpsUpdate::Clear;
        }
        let next = (now_ms, now_ms, u16::from(drew));
        let Some((start, last, count)) = self.window else {
            self.window = Some(next);
            return FpsUpdate::Unchanged;
        };
        if now_ms == last {
            return FpsUpdate::Unchanged;
        }
        if now_ms < last || now_ms - last > LONG_PAUSE_MS {
            self.window = Some(next);
            return FpsUpdate::Clear;
        }
        let elapsed = now_ms - start;
        if elapsed < WINDOW_MS {
            self.window = Some((start, now_ms, count.saturating_add(u16::from(drew))));
            return FpsUpdate::Unchanged;
        }
        // The tick at the boundary belongs to the next sampling interval.
        self.window = Some(next);
        let rate = (f64::from(count) * 1_000.0 / elapsed).round() as u16;
        FpsUpdate::Rate(rate.min(DISPLAY_LIMIT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_completed_draw_submissions_in_half_open_windows() {
        let mut meter = DrawRate::default();
        for i in 0..30 {
            let now = f64::from(i) * 500.0 / 30.0;
            assert_eq!(meter.observe(now, i % 3 == 0), FpsUpdate::Unchanged);
            assert_eq!(meter.observe(now, true), FpsUpdate::Unchanged);
        }
        assert_eq!(meter.observe(500.0, true), FpsUpdate::Rate(20));
        assert_eq!(meter.observe(1_000.0, false), FpsUpdate::Rate(2));
        assert_eq!(meter.observe(1_500.0, false), FpsUpdate::Rate(0));
    }

    #[test]
    fn drops_stale_history_on_invalid_time_or_long_pause() {
        let mut meter = DrawRate::default();
        assert_eq!(meter.observe(99.0, true), FpsUpdate::Unchanged);
        assert_eq!(meter.observe(98.0, true), FpsUpdate::Clear);
        assert_eq!(meter.observe(f64::NAN, false), FpsUpdate::Clear);
        assert_eq!(meter.observe(2_100.0, true), FpsUpdate::Unchanged);
        assert_eq!(meter.observe(4_101.0, true), FpsUpdate::Clear);
        meter.reset();
        assert_eq!(meter.observe(4_400.0, false), FpsUpdate::Unchanged);
        assert_eq!(meter.observe(4_900.0, false), FpsUpdate::Rate(0));
    }
}
