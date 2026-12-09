//! One explicitly armed local Survival dirt hold. No runtime target choices.
use crate::interactions::DigAction;

pub(crate) const BLOCK: [i32; 3] = [8, 1, 8];

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Stage {
    Waiting,
    Ready,
    Holding,
    AwaitingAuthority,
    Passage,
    GameplayVerified,
    Retired,
}

impl Stage {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Ready => "ready",
            Self::Holding => "holding",
            Self::AwaitingAuthority => "awaiting-authority",
            Self::Passage => "passage",
            Self::GameplayVerified => "gameplay-verified",
            Self::Retired => "retired",
        }
    }
}

pub(crate) fn exact_aim(position: [f64; 3], yaw: f32, pitch: f32) -> bool {
    let [x, y, z] = position;
    position.iter().all(|v| v.is_finite())
        && (x - 8.5).abs() <= 0.04 && (y - 1.0).abs() <= 0.02 && (z - 11.5).abs() <= 0.04
        && ((yaw - 180.0 + 180.0).rem_euclid(360.0) - 180.0).abs() <= 0.3
        && (pitch - 22.0).abs() <= 0.3
}

/// Only START and FINISH may be emitted. Releasing a spent hold retires
/// the scope; disconnect, not an extra block write, cancels the stock dig.
pub(crate) fn after_action(stage: Stage, action: DigAction, start_acked: bool) -> Option<Stage> {
    match (stage, action) {
        (Stage::Ready, DigAction::Start) => Some(Stage::Holding),
        (Stage::Holding, DigAction::Finish) if start_acked => Some(Stage::AwaitingAuthority),
        (Stage::Holding, DigAction::Abort) => Some(Stage::Retired),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strictly_one_ack_gated_hold_and_no_abort_retry_write() {
        assert_eq!(after_action(Stage::Waiting, DigAction::Start, true), None);
        assert_eq!(after_action(Stage::Ready, DigAction::Start, false), Some(Stage::Holding));
        assert_eq!(after_action(Stage::Holding, DigAction::Start, true), None);
        assert_eq!(after_action(Stage::Holding, DigAction::Finish, false), None);
        assert_eq!(after_action(Stage::Holding, DigAction::Finish, true), Some(Stage::AwaitingAuthority));
        assert_eq!(after_action(Stage::Holding, DigAction::Abort, false), Some(Stage::Retired));
        assert_eq!(after_action(Stage::Retired, DigAction::Start, true), None);
        assert_eq!(after_action(Stage::AwaitingAuthority, DigAction::Finish, true), None);
    }

    #[test]
    fn aim_is_fixed_to_exact_supported_world_lane() {
        assert!(exact_aim([8.5, 1., 11.5], -180., 22.));
        assert!(!exact_aim([8.5, 1., 11.3], -180., 22.));
        assert!(!exact_aim([8.5, 1., 11.5], -180., 23.));
        assert!(!exact_aim([8.5, 1., 11.5], f32::NAN, 22.));
        assert_eq!(Stage::Passage.label(), "passage");
        assert_eq!(Stage::GameplayVerified.label(), "gameplay-verified");
        assert_eq!(BLOCK, [8, 1, 8]);
    }
}
