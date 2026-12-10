//! Read-only typed subset of Radio's legacy Video settings.
//! This module changes the drawing buffer, not layout or network input.

const MAX_WIDTH: f64 = 2048.0;
const MAX_HEIGHT: f64 = 1536.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyResolution {
    percentage: u8,
    high_dpi: bool,
}

impl Default for LegacyResolution {
    fn default() -> Self {
        Self { percentage: 100, high_dpi: true }
    }
}

impl LegacyResolution {
    pub(crate) fn read(percent_scale: Option<f64>, high_dpi: Option<bool>) -> Self {
        let percentage = match percent_scale {
            Some(0.5) => 50,
            Some(0.6) => 60,
            Some(0.75) => 75,
            Some(0.85) => 85,
            _ => 100,
        };
        Self { percentage, high_dpi: high_dpi.unwrap_or(true) }
    }

    pub(crate) fn scale(self) -> f64 { f64::from(self.percentage) / 100.0 }

    pub(crate) const fn high_dpi(self) -> bool { self.high_dpi }

    pub(crate) const fn percentage(self) -> u8 { self.percentage }

    pub(crate) fn with_effective_percentage(self, percentage: u8) -> Self {
        debug_assert!([50, 60, 75, 85, 100].contains(&percentage) && percentage <= self.percentage);
        Self { percentage, ..self }
    }

    /// Contain extreme aspect ratios without cropping or stretching. Only the
    /// explicitly scoped preview applies this; stock fixtures are unchanged.
    pub(crate) fn drawing_buffer(self, css: [i32; 2], device_ratio: f64) -> [u32; 2] {
        if css.into_iter().any(|n| n <= 0) {
            return [0, 0];
        }
        let [width, height] = css.map(f64::from);
        let dpr = if self.high_dpi && device_ratio.is_finite() {
            device_ratio.clamp(1.0, 2.0)
        } else {
            1.0
        };
        let allowed = (f64::from(self.percentage) * 0.01 * dpr)
            .min(MAX_WIDTH / width)
            .min(MAX_HEIGHT / height);
        [width, height].map(|dimension| (dimension * allowed).round().max(1.0) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::LegacyResolution;

    #[test]
    fn invalid_and_untyped_settings_keep_current_rust_default() {
        for factor in [None, Some(0.7), Some(f64::NAN), Some(f64::INFINITY), Some(-0.75)] {
            assert_eq!(LegacyResolution::read(factor, None), LegacyResolution::default());
        }
        assert_eq!(LegacyResolution::default().drawing_buffer([960, 540], f64::NAN), [960, 540]);
    }

    #[test]
    fn only_original_scale_choices_are_represented() {
        for (scalar, width) in [(0.5, 400), (0.6, 480), (0.75, 600), (0.85, 680), (1.0, 800)] {
            assert_eq!(LegacyResolution::read(Some(scalar), None).drawing_buffer([800, 400], 1.0), [width, width / 2]);
        }
    }

    #[test]
    fn hidpi_is_independent_of_the_scale_and_preserves_css_geometry() {
        let normal = LegacyResolution::read(Some(0.75), Some(true));
        let reduced = LegacyResolution::read(Some(0.75), Some(false));
        assert_eq!(normal.drawing_buffer([800, 400], 2.0), [1200, 600]);
        assert_eq!(reduced.drawing_buffer([800, 400], 2.0), [600, 300]);
        assert_eq!(normal.drawing_buffer([800, 400], 4.0), [1200, 600]);
    }

    #[test]
    fn aspect_ratio_respects_both_caps_and_retains_at_least_one_pixel() {
        let prefs = LegacyResolution::default();
        assert_eq!(prefs.drawing_buffer([4000, 2000], 2.0), [2048, 1024]);
        assert_eq!(prefs.drawing_buffer([1000, 2000], 1.0), [768, 1536]);
        assert_eq!(prefs.drawing_buffer([i32::MAX, 1], 1.0), [2048, 1]);
        assert_eq!(prefs.drawing_buffer([0, 800], 1.0), [0, 0]);
        assert_eq!(prefs.drawing_buffer([800, -1], 1.0), [0, 0]);
    }
}
