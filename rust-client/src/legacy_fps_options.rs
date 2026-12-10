//! Read-only projection of the FPS preferences from Radio's legacy rise.mods.
//!
//! The browser adapter supplies only individually typed values. This layer
//! owns the defaults and corner version rule, not storage or JSON handling.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FpsCorner {
    #[default]
    Left,
    Right,
}

impl FpsCorner {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyFpsOptions {
    pub(crate) enabled: bool,
    pub(crate) corner: FpsCorner,
}

impl Default for LegacyFpsOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            corner: FpsCorner::Left,
        }
    }
}

impl LegacyFpsOptions {
    /// Compute an in-memory view; never request a writeback or version update.
    pub(crate) fn read(enabled: Option<bool>, corner: Option<&str>, version: Option<f64>) -> Self {
        let is_current = version.is_some_and(|v| v.is_finite() && v >= 3.0 && v.fract() == 0.0);
        Self {
            enabled: enabled.unwrap_or(true),
            corner: if is_current && corner == Some("right") {
                FpsCorner::Right
            } else {
                FpsCorner::Left
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_individually_untyped_fields_use_defaults() {
        assert_eq!(
            LegacyFpsOptions::read(None, None, None),
            LegacyFpsOptions::default()
        );
        assert_eq!(
            LegacyFpsOptions::read(None, Some("left"), Some(3.0)),
            LegacyFpsOptions::default()
        );
        assert_eq!(
            LegacyFpsOptions::read(None, None, Some(4.0)),
            LegacyFpsOptions::default()
        );
    }

    #[test]
    fn recognized_false_is_independent_of_corner_and_migration() {
        for version in [None, Some(2.0), Some(3.0), Some(9.0)] {
            let disabled = LegacyFpsOptions::read(Some(false), Some("right"), version);
            let enabled = LegacyFpsOptions::read(Some(true), Some("right"), version);
            assert!(!disabled.enabled);
            assert!(enabled.enabled);
            assert_eq!(disabled.corner, enabled.corner);
        }
    }

    #[test]
    fn missing_or_old_version_always_projects_left_even_if_legacy_right() {
        for version in [None, Some(-99.0), Some(0.0), Some(2.0)] {
            assert_eq!(
                LegacyFpsOptions::read(Some(true), Some("right"), version).corner,
                FpsCorner::Left
            );
        }
    }

    #[test]
    fn current_or_future_integer_version_respects_known_corner() {
        for version in [3.0, 4.0, 2_f64.powi(53)] {
            let right = LegacyFpsOptions::read(None, Some("right"), Some(version));
            assert!(right.enabled);
            assert_eq!(right.corner, FpsCorner::Right);
            assert_eq!(right.corner.as_str(), "right");
            let left = LegacyFpsOptions::read(None, Some("left"), Some(version));
            assert_eq!(left.corner, FpsCorner::Left);
            assert_eq!(left.corner.as_str(), "left");
        }
    }

    #[test]
    fn malformed_number_or_unknown_corner_never_enables_right() {
        for version in [2.999, 3.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                LegacyFpsOptions::read(None, Some("right"), Some(version)),
                LegacyFpsOptions::default()
            );
        }
        for corner in [
            None,
            Some(""),
            Some("RIGHT"),
            Some(" right"),
            Some("center"),
        ] {
            assert_eq!(
                LegacyFpsOptions::read(None, corner, Some(3.0)),
                LegacyFpsOptions::default()
            );
        }
    }
}
