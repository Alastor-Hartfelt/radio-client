//! Session-only FPS selection with an explicit Apply boundary.
//! Importing and exporting storage preferences are not part of this state.

use crate::legacy_fps_options::{FpsCorner, LegacyFpsOptions};

#[derive(Debug)]
pub(crate) struct FpsDraft {
    applied: LegacyFpsOptions,
    pending: Option<LegacyFpsOptions>,
}

impl FpsDraft {
    pub(crate) fn new(applied: LegacyFpsOptions) -> Self {
        Self {
            applied,
            pending: None,
        }
    }

    pub(crate) fn applied(&self) -> LegacyFpsOptions {
        self.applied
    }

    pub(crate) fn draft(&self) -> Option<LegacyFpsOptions> {
        self.pending
    }

    /// Snapshot the current applied mode only on the transition to open.
    pub(crate) fn open(&mut self) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some(self.applied);
        true
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) -> bool {
        let Some(pending) = &mut self.pending else {
            return false;
        };
        pending.enabled = enabled;
        true
    }

    pub(crate) fn set_corner(&mut self, corner: FpsCorner) -> bool {
        let Some(pending) = &mut self.pending else {
            return false;
        };
        pending.corner = corner;
        true
    }

    /// Apply both fields as one in-memory mode and close the draft.
    pub(crate) fn apply(&mut self) -> Option<LegacyFpsOptions> {
        let next = self.pending.take()?;
        self.applied = next;
        Some(next)
    }

    /// Cancel and Escape are the same transition: discard without applying.
    pub(crate) fn cancel(&mut self) -> bool {
        self.pending.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(enabled: bool, corner: FpsCorner) -> LegacyFpsOptions {
        LegacyFpsOptions { enabled, corner }
    }

    #[test]
    fn opening_copies_current_mode_and_duplicate_open_preserves_changes() {
        let initial = options(false, FpsCorner::Right);
        let mut state = FpsDraft::new(initial);
        assert_eq!(state.applied(), initial);
        assert_eq!(state.draft(), None);

        assert!(state.open());
        assert_eq!(state.draft(), Some(initial));
        assert!(state.set_enabled(true));
        assert!(!state.open());
        assert_eq!(state.draft(), Some(options(true, FpsCorner::Right)));
        assert_eq!(state.applied(), initial);
    }

    #[test]
    fn editing_either_field_never_changes_display_until_explicit_apply() {
        let initial = options(true, FpsCorner::Left);
        let mut state = FpsDraft::new(initial);
        assert!(state.open());
        assert!(state.set_enabled(false));
        assert_eq!(state.draft(), Some(options(false, FpsCorner::Left)));
        assert_eq!(state.applied(), initial);
        assert!(state.set_corner(FpsCorner::Right));
        assert_eq!(state.draft(), Some(options(false, FpsCorner::Right)));
        assert_eq!(state.applied(), initial);

        let selected = options(false, FpsCorner::Right);
        assert_eq!(state.apply(), Some(selected));
        assert_eq!(state.applied(), selected);
        assert_eq!(state.draft(), None);
        assert_eq!(state.apply(), None);
        assert!(state.open());
        assert_eq!(state.draft(), Some(selected));
    }

    #[test]
    fn cancel_or_escape_does_not_revert_prior_apply_or_keep_new_edits() {
        let mut state = FpsDraft::new(LegacyFpsOptions::default());
        assert!(state.open());
        assert!(state.set_corner(FpsCorner::Right));
        let applied = options(true, FpsCorner::Right);
        assert_eq!(state.apply(), Some(applied));

        // The browser maps both its Cancel button and Escape here.
        assert!(state.open());
        assert!(state.set_enabled(false));
        assert!(state.set_corner(FpsCorner::Left));
        assert!(state.cancel());
        assert_eq!(state.applied(), applied);
        assert_eq!(state.draft(), None);
        assert!(!state.cancel());
        assert!(state.open());
        assert_eq!(state.draft(), Some(applied));
    }

    #[test]
    fn actions_on_closed_draft_leave_the_mode_untouched() {
        let initial = options(false, FpsCorner::Left);
        let mut state = FpsDraft::new(initial);
        assert!(!state.set_enabled(true));
        assert!(!state.set_corner(FpsCorner::Right));
        assert!(!state.cancel());
        assert_eq!(state.apply(), None);
        assert_eq!(state.applied(), initial);
        assert_eq!(state.draft(), None);
    }

    #[test]
    fn apply_without_a_change_is_a_valid_close() {
        let initial = options(true, FpsCorner::Right);
        let mut state = FpsDraft::new(initial);
        assert!(state.open());
        assert_eq!(state.apply(), Some(initial));
        assert_eq!(state.applied(), initial);
        assert_eq!(state.draft(), None);
    }
}
