//! Pure action authority for an explicitly owned, disposable Creative plot.
//! No I/O, browser trust, aim, movement, prediction, or packet emission here.
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    block_registry::{AIR, STONE},
    interactions::{BlockFace, MAX_SEQUENCE},
};

pub(crate) const MAX_ACTIONS: u8 = 8;
/// Both deadlines are measured from the one original local attempt.
pub(crate) const SETUP_MS: u64 = 15_000;
pub(crate) const SESSION_MS: u64 = 340_000;
pub(crate) const ACTION_MS: u64 = 6_000;
const MAX_MUTATIONS: usize = 4096;
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifetimeError {
    Clock,
    Setup,
    Absolute,
}

impl LifetimeError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Clock => "Local Sandbox monotonic clock failed",
            Self::Setup => "Local Sandbox did not reach a verified draw before the setup deadline",
            Self::Absolute => "Local Sandbox time limit reached",
        }
    }
}

/// Independent of the action quota and pending-action deadline: exhausting
/// writes must not turn normal movement into a post-game observation mode.
pub(crate) struct SandboxLifetime {
    setup_until: u64,
    absolute_until: u64,
    last_ms: u64,
    active: bool,
    expired: Option<LifetimeError>,
}

impl SandboxLifetime {
    pub(crate) fn new(now_ms: u64) -> Self {
        Self {
            setup_until: now_ms.saturating_add(SETUP_MS),
            absolute_until: now_ms.saturating_add(SESSION_MS),
            last_ms: now_ms,
            active: false,
            expired: None,
        }
    }

    /// Setup traffic may continue without permission for player intent.
    pub(crate) fn active_at(&mut self, now_ms: u64) -> Result<bool, LifetimeError> {
        if let Some(error) = self.expired {
            return Err(error);
        }
        let error = if now_ms < self.last_ms {
            Some(LifetimeError::Clock)
        } else if !self.active && now_ms >= self.setup_until {
            Some(LifetimeError::Setup)
        } else if now_ms >= self.absolute_until {
            Some(LifetimeError::Absolute)
        } else {
            None
        };
        if let Some(error) = error {
            self.expired = Some(error);
            return Err(error);
        }
        self.last_ms = now_ms;
        Ok(self.active)
    }

    /// The caller must supply the first current, healthy physical render of
    /// the scoped plot. No readiness/timeout traffic calls this function.
    pub(crate) fn ready_draw(&mut self, now_ms: u64) -> Result<(), LifetimeError> {
        self.active_at(now_ms)?;
        self.active = true;
        Ok(())
    }

    pub(crate) fn admitted(&self) -> bool {
        self.active && self.expired.is_none()
    }

    pub(crate) fn remaining(&mut self, now_ms: u64) -> Result<i32, LifetimeError> {
        let boundary = if self.active_at(now_ms)? {
            self.absolute_until
        } else {
            self.setup_until
        };
        // active_at requires now < boundary; caps fit in a JS timeout.
        Ok((boundary - now_ms) as i32)
    }
}

/// Canonical authored plot. The y=0 floor is outside the editable bounds
/// and can be verified as placement support.
pub(crate) const PLOT_MIN: [i32; 3] = [5, 1, 5];
pub(crate) const PLOT_MAX: [i32; 3] = [11, 2, 11];

pub(crate) fn in_plot(cell: [i32; 3]) -> bool {
    (0..3).all(|i| (PLOT_MIN[i]..=PLOT_MAX[i]).contains(&cell[i]))
}

/// Inspect only the dedicated local plot and its protected base. Proof must
/// come from resident native raw states, not projected renderer materials.
pub(crate) fn canonical_setup_plot(mut raw_at: impl FnMut([i32; 3]) -> Option<u32>) -> bool {
    (PLOT_MIN[0]..=PLOT_MAX[0]).all(|x| {
        (PLOT_MIN[2]..=PLOT_MAX[2]).all(|z| {
            raw_at([x, PLOT_MIN[1] - 1, z]) == Some(STONE)
                && (PLOT_MIN[1]..=PLOT_MAX[1])
                    .all(|y| matches!(raw_at([x, y, z]), Some(AIR | STONE)))
        })
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct View {
    pub(crate) epoch: u64,
    /// Authoritative pose corrections, not local WASD motion.
    pub(crate) pose_revision: u64,
    /// Monotonic stamp of the committed terrain renderer source.
    pub(crate) terrain_revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Break,
    Place,
}

/// Adapter has already verified a trusted aimed hit, range, resident exact
/// raw states and collision safety in the supplied View.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Request {
    Break {
        cell: [i32; 3],
        raw: u32,
    },
    Place {
        support: [i32; 3],
        face: BlockFace,
        support_raw: u32,
        dest_raw: u32,
        has_stone: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    WaitingForDraw,
    Ready,
    AwaitingAuthority,
    AwaitingDraw,
    BudgetSpent,
    Retired,
}

/// Opaque until the sole adapter binds it to the exact encoder's sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Permit {
    owner: u64,
    spend: u8,
    view: View,
    cell: [i32; 3],
    support: Option<[i32; 3]>,
    action: Action,
}

impl Permit {
    pub(crate) fn cell(self) -> [i32; 3] {
        self.cell
    }
    pub(crate) fn action(self) -> Action {
        self.action
    }
}

struct Pending {
    permit: Permit,
    sequence: u32,
    until: u64,
    acked: bool,
    mutation: Option<u64>,
}

pub(crate) struct SandboxAction {
    owner: Option<u64>,
    until: u64,
    time: u64,
    view: Option<View>,
    drawn: Option<View>,
    pending: Option<Pending>,
    issued: u8,
    confirmed: u8,
    last_sequence: u32,
    retired: bool,
}

impl SandboxAction {
    pub(crate) fn new(now_ms: u64) -> Self {
        let owner = NEXT_OWNER
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok();
        Self {
            owner,
            until: now_ms.saturating_add(SESSION_MS),
            time: now_ms,
            view: None,
            drawn: None,
            pending: None,
            issued: 0,
            confirmed: 0,
            last_sequence: 0,
            retired: owner.is_none(),
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.retired = true;
        self.pending = None;
        self.drawn = None;
        self.view = None;
    }

    pub(crate) fn tick(&mut self, now_ms: u64) -> bool {
        if self.retired {
            return false;
        }
        if now_ms < self.time
            || now_ms >= self.until
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| now_ms >= pending.until)
        {
            self.invalidate();
            return false;
        }
        self.time = now_ms;
        true
    }

    pub(crate) fn phase(&self) -> Phase {
        if self.retired {
            Phase::Retired
        } else if let Some(pending) = &self.pending {
            if pending.acked && pending.mutation.is_some() {
                Phase::AwaitingDraw
            } else {
                Phase::AwaitingAuthority
            }
        } else if self.issued == MAX_ACTIONS {
            Phase::BudgetSpent
        } else if self.view.is_some() && self.drawn == self.view {
            Phase::Ready
        } else {
            Phase::WaitingForDraw
        }
    }

    pub(crate) fn confirmed(&self) -> u8 {
        self.confirmed
    }

    pub(crate) fn target(&self) -> Option<[i32; 3]> {
        Some(self.pending.as_ref()?.permit.cell)
    }

    /// A normal view change cannot stand in for a committed block update.
    /// A stale pose/epoch or unclassified terrain replacement retires writes.
    pub(crate) fn observe_view(&mut self, view: View, now_ms: u64) {
        if !self.advance_view(view, now_ms, false) {
            return;
        }
        self.finish_if_seen();
    }

    /// Call only for a coherent, committed native raw-block batch. An
    /// unrelated change outside the plot never counts toward the action.
    pub(crate) fn observe_mutations(
        &mut self,
        view: View,
        changes: &[([i32; 3], u32)],
        now_ms: u64,
    ) {
        let previous = self.view;
        if !self.advance_view(view, now_ms, true) {
            return;
        }
        if changes.len() > MAX_MUTATIONS {
            self.invalidate();
            return;
        }

        let mut invalid = false;
        if let Some(pending) = self.pending.as_mut() {
            let expected = match pending.permit.action {
                Action::Break => AIR,
                Action::Place => STONE,
            };
            let mut target_seen = false;
            for &(cell, raw) in changes {
                if cell == pending.permit.cell {
                    // A duplicate or reversal in a packet isn't one exact mutation.
                    invalid |= target_seen || raw != expected;
                    target_seen = true;
                } else if Some(cell) == pending.permit.support {
                    invalid |= raw != STONE;
                } else if in_plot(cell) {
                    // Only one writer and one allowed target in this bounded plot.
                    invalid = true;
                }
            }
            if target_seen && pending.mutation.is_none() {
                invalid |= previous.is_none_or(|old| view.terrain_revision <= old.terrain_revision)
                    || view.terrain_revision <= pending.permit.view.terrain_revision;
                pending.mutation = Some(view.terrain_revision);
            }
        }
        // Scope initial/current edit authority to an immutable authored plot
        // except actions issued here. Unsolicited plot mutations are not a
        // valid initial state/prediction even if their raw IDs look familiar.
        else if changes.iter().any(|&(cell, _)| in_plot(cell)) {
            invalid = true;
        }
        if invalid {
            self.invalidate();
        } else {
            self.finish_if_seen();
        }
    }

    pub(crate) fn drawn(&mut self, view: View, now_ms: u64) {
        if !self.tick(now_ms) || self.view != Some(view) {
            return;
        }
        self.drawn = Some(view);
        self.finish_if_seen();
    }

    pub(crate) fn check(&mut self, request: Request, view: View, now_ms: u64) -> Option<Permit> {
        if !self.tick(now_ms) || self.phase() != Phase::Ready || self.view != Some(view) {
            return None;
        }
        let (cell, support, action) = match request {
            Request::Break { cell, raw: STONE } if in_plot(cell) => (cell, None, Action::Break),
            Request::Place {
                support,
                face: BlockFace::Up,
                support_raw: STONE,
                dest_raw: AIR,
                has_stone: true,
            } => {
                let cell = [support[0], support[1].checked_add(1)?, support[2]];
                if !in_plot(cell) {
                    return None;
                }
                (cell, Some(support), Action::Place)
            }
            _ => return None,
        };
        Some(Permit {
            owner: self.owner?,
            spend: self.issued,
            view,
            cell,
            support,
            action,
        })
    }

    pub(crate) fn commit(&mut self, permit: Permit, sequence: u32, now_ms: u64) -> bool {
        if !self.tick(now_ms)
            || self.phase() != Phase::Ready
            || self.view != Some(permit.view)
            || permit.spend != self.issued
            || self.owner != Some(permit.owner)
        {
            return false;
        }
        if sequence <= self.last_sequence || sequence > MAX_SEQUENCE {
            self.invalidate();
            return false;
        }
        self.issued += 1;
        self.last_sequence = sequence;
        self.pending = Some(Pending {
            permit,
            sequence,
            until: now_ms.saturating_add(ACTION_MS).min(self.until),
            acked: false,
            mutation: None,
        });
        true
    }

    pub(crate) fn ack(&mut self, sequence: u32, now_ms: u64) {
        if !self.tick(now_ms) {
            return;
        }
        if sequence > self.last_sequence {
            self.invalidate();
            return;
        }
        if let Some(pending) = self.pending.as_mut() {
            if pending.sequence == sequence {
                pending.acked = true;
            }
        }
        self.finish_if_seen();
    }

    fn advance_view(&mut self, view: View, now_ms: u64, classified_blocks: bool) -> bool {
        if !self.tick(now_ms) {
            return false;
        }
        if let Some(old) = self.view {
            let boot_correction =
                self.issued == 0 && self.drawn.is_none() && view.pose_revision >= old.pose_revision;
            if view.epoch != old.epoch
                || (view.pose_revision != old.pose_revision && !boot_correction)
                || view.terrain_revision < old.terrain_revision
                || (self.pending.is_some() && !classified_blocks && old != view)
            {
                self.invalidate();
                return false;
            }
        }
        self.view = Some(view);
        true
    }

    fn finish_if_seen(&mut self) {
        if self.pending.as_ref().is_some_and(|pending| {
            pending.acked
                && self.view.is_some_and(|view| {
                    pending.mutation.is_some_and(|stamp| {
                        view.terrain_revision >= stamp && self.drawn == Some(view)
                    })
                })
        }) {
            self.pending = None;
            self.confirmed += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: [i32; 3] = [5, 1, 5];
    const B: [i32; 3] = [10, 1, 10];
    const OUT: [i32; 3] = [4, 1, 5];
    const VIEW: View = View {
        epoch: 8,
        pose_revision: 1,
        terrain_revision: 12,
    };

    fn next(view: View) -> View {
        View {
            terrain_revision: view.terrain_revision + 1,
            ..view
        }
    }
    fn break_at(cell: [i32; 3]) -> Request {
        Request::Break { cell, raw: STONE }
    }
    fn place_at(cell: [i32; 3]) -> Request {
        Request::Place {
            support: [cell[0], cell[1] - 1, cell[2]],
            face: BlockFace::Up,
            support_raw: STONE,
            dest_raw: AIR,
            has_stone: true,
        }
    }
    fn ready() -> SandboxAction {
        let mut scope = SandboxAction::new(1000);
        scope.observe_view(VIEW, 1001);
        scope.drawn(VIEW, 1002);
        scope
    }
    fn issue(scope: &mut SandboxAction, request: Request, view: View, sequence: u32, now: u64) {
        let permit = scope
            .check(request, view, now)
            .expect("one authoritative current draw");
        assert!(scope.commit(permit, sequence, now));
    }

    #[test]
    fn setup_plot_does_not_infer_air_or_protected_floor_from_rendering() {
        let raw = |[x, y, z]: [i32; 3]| {
            if y == 0 || (x == 5 && y == 1 && z == 5) {
                Some(STONE)
            } else {
                Some(AIR)
            }
        };
        assert!(canonical_setup_plot(raw));
        assert!(!canonical_setup_plot(|cell| if cell == [11, 2, 11] {
            None
        } else {
            raw(cell)
        }));
        assert!(!canonical_setup_plot(|cell| if cell == [11, 2, 11] {
            Some(15_293)
        } else {
            raw(cell)
        }));
        assert!(!canonical_setup_plot(|cell| if cell == [5, 0, 11] {
            Some(AIR)
        } else {
            raw(cell)
        }));
    }

    #[test]
    fn lifetime_requires_real_setup_admission_before_fifteen_seconds() {
        let mut lifetime = SandboxLifetime::new(1_000);
        assert_eq!(lifetime.active_at(1_000), Ok(false));
        assert_eq!(lifetime.remaining(1_000), Ok(SETUP_MS as i32));
        assert_eq!(lifetime.active_at(15_999), Ok(false));
        assert_eq!(lifetime.ready_draw(16_000), Err(LifetimeError::Setup));
        assert_eq!(lifetime.active_at(20_000), Err(LifetimeError::Setup));
    }

    #[test]
    fn healthy_draw_earns_active_movement_but_never_moves_absolute_deadline() {
        let start = 1_000;
        let draw = start + SETUP_MS - 1;
        let mut lifetime = SandboxLifetime::new(start);
        assert_eq!(lifetime.remaining(draw), Ok(1));
        assert_eq!(lifetime.ready_draw(draw), Ok(()));
        assert_eq!(lifetime.remaining(start + SETUP_MS), Ok(325_000));
        assert_eq!(lifetime.active_at(draw + 305_000), Ok(true));
        assert_eq!(lifetime.ready_draw(draw + 305_001), Ok(()));
        assert_eq!(lifetime.remaining(start + SESSION_MS - 1), Ok(1));
        assert_eq!(
            lifetime.active_at(start + SESSION_MS),
            Err(LifetimeError::Absolute)
        );
        assert_eq!(
            lifetime.ready_draw(start + SESSION_MS + 50),
            Err(LifetimeError::Absolute)
        );
    }

    #[test]
    fn lifetime_cannot_resume_after_clock_reversal() {
        let mut lifetime = SandboxLifetime::new(1_000);
        assert_eq!(lifetime.ready_draw(1_100), Ok(()));
        assert_eq!(lifetime.active_at(1_099), Err(LifetimeError::Clock));
        assert_eq!(lifetime.remaining(1_101), Err(LifetimeError::Clock));
    }

    #[test]
    fn late_active_actions_keep_original_ack_draw_and_per_action_deadline() {
        let mut scope = ready();
        let mut lifetime = SandboxLifetime::new(1_000);
        assert_eq!(lifetime.ready_draw(1_002), Ok(()));
        let late = 306_000;
        assert_eq!(lifetime.active_at(late), Ok(true));
        issue(&mut scope, break_at(A), VIEW, 1, late);
        scope.ack(1, late + 100);
        let next = next(VIEW);
        scope.observe_mutations(next, &[(A, AIR)], late + 110);
        scope.drawn(next, late + 120);
        assert_eq!(scope.confirmed(), 1);
        issue(&mut scope, place_at(B), next, 2, late + 125);
        assert!(!scope.tick(late + 125 + ACTION_MS));
        assert_eq!(scope.phase(), Phase::Retired);
        assert_eq!(lifetime.active_at(late + 125 + ACTION_MS), Ok(true));
    }

    #[test]
    fn no_write_before_exact_draw_or_outside_verified_plot() {
        let mut scope = SandboxAction::new(1000);
        scope.observe_view(VIEW, 1001);
        assert_eq!(scope.phase(), Phase::WaitingForDraw);
        assert!(scope.check(break_at(A), VIEW, 1001).is_none());
        scope.drawn(next(VIEW), 1002);
        assert_eq!(scope.phase(), Phase::WaitingForDraw);
        scope.drawn(VIEW, 1003);
        for request in [
            break_at(OUT),
            Request::Break { cell: A, raw: AIR },
            Request::Break { cell: A, raw: 3 },
            place_at(OUT),
            Request::Place {
                support: [5, i32::MAX, 5],
                face: BlockFace::Up,
                support_raw: STONE,
                dest_raw: AIR,
                has_stone: true,
            },
            Request::Place {
                support: [5, 0, 5],
                face: BlockFace::North,
                support_raw: STONE,
                dest_raw: AIR,
                has_stone: true,
            },
            Request::Place {
                support: [5, 0, 5],
                face: BlockFace::Up,
                support_raw: AIR,
                dest_raw: AIR,
                has_stone: true,
            },
            Request::Place {
                support: [5, 0, 5],
                face: BlockFace::Up,
                support_raw: STONE,
                dest_raw: STONE,
                has_stone: true,
            },
            Request::Place {
                support: [5, 0, 5],
                face: BlockFace::Up,
                support_raw: STONE,
                dest_raw: AIR,
                has_stone: false,
            },
        ] {
            assert!(scope.check(request, VIEW, 1004).is_none());
        }
        assert_eq!(
            scope
                .check(place_at(B), VIEW, 1005)
                .map(|p| (p.cell(), p.action())),
            Some((B, Action::Place))
        );
    }

    #[test]
    fn two_different_cells_and_orders_on_one_scope_require_new_draw() {
        let mut scope = ready();
        issue(&mut scope, break_at(A), VIEW, 1, 1003);
        assert_eq!(scope.target(), Some(A));
        scope.ack(1, 1004);
        assert_eq!(scope.phase(), Phase::AwaitingAuthority);
        assert!(scope.check(place_at(B), VIEW, 1005).is_none());
        let second = next(VIEW);
        scope.observe_mutations(second, &[(A, AIR)], 1006);
        scope.drawn(VIEW, 1007);
        assert_eq!(scope.phase(), Phase::AwaitingDraw);
        assert_eq!(scope.confirmed(), 0);
        scope.drawn(second, 1008);
        assert_eq!(scope.phase(), Phase::Ready);
        assert_eq!(scope.confirmed(), 1);
        issue(&mut scope, place_at(B), second, 2, 1009);
        let third = next(second);
        scope.observe_mutations(third, &[(B, STONE)], 1010);
        scope.drawn(third, 1011);
        scope.ack(1, 1012);
        assert_eq!(scope.confirmed(), 1);
        assert_eq!(scope.phase(), Phase::AwaitingAuthority);
        scope.ack(2, 1013);
        assert_eq!(scope.confirmed(), 2);
        assert_eq!(scope.phase(), Phase::Ready);
        assert_eq!(scope.target(), None);
    }

    #[test]
    fn same_cell_wrong_or_unsequenced_plot_changes_retire() {
        for changes in [
            vec![(A, STONE)],
            vec![(A, AIR), (A, STONE)],
            vec![(A, AIR), (A, AIR)],
            vec![(B, AIR)],
        ] {
            let mut scope = ready();
            issue(&mut scope, break_at(A), VIEW, 1, 1003);
            scope.observe_mutations(next(VIEW), &changes, 1004);
            scope.ack(1, 1005);
            scope.drawn(next(VIEW), 1006);
            assert_eq!(scope.phase(), Phase::Retired);
            assert_eq!(scope.confirmed(), 0);
        }
        let mut scope = ready();
        scope.observe_mutations(next(VIEW), &[(A, AIR)], 1003);
        assert_eq!(scope.phase(), Phase::Retired);
        let mut scope = ready();
        issue(&mut scope, place_at(A), VIEW, 1, 1003);
        scope.observe_mutations(next(VIEW), &[([5, 0, 5], AIR)], 1004);
        assert_eq!(scope.phase(), Phase::Retired);
    }

    #[test]
    fn outside_update_never_matches_and_freshest_draw_is_required() {
        let mut scope = ready();
        issue(&mut scope, break_at(A), VIEW, 1, 1003);
        let first = next(VIEW);
        let second = next(first);
        let third = next(second);
        scope.observe_mutations(first, &[(OUT, AIR)], 1004);
        scope.ack(1, 1005);
        scope.drawn(first, 1006);
        assert_eq!(scope.confirmed(), 0);
        scope.observe_mutations(second, &[(A, AIR)], 1007);
        scope.observe_mutations(third, &[(OUT, STONE)], 1008);
        scope.drawn(second, 1009);
        assert_eq!(scope.confirmed(), 0);
        scope.drawn(third, 1010);
        assert_eq!(scope.confirmed(), 1);
    }

    #[test]
    fn snapshot_replacement_stale_revision_and_correction_cannot_complete() {
        for changed in [
            next(VIEW),
            View { epoch: 9, ..VIEW },
            View {
                pose_revision: 2,
                ..VIEW
            },
            View {
                terrain_revision: 11,
                ..VIEW
            },
        ] {
            let mut scope = ready();
            issue(&mut scope, break_at(A), VIEW, 1, 1003);
            scope.ack(1, 1004);
            scope.observe_view(changed, 1005);
            scope.drawn(changed, 1006);
            assert_eq!(scope.phase(), Phase::Retired);
            assert_eq!(scope.confirmed(), 0);
        }
        let mut scope = ready();
        issue(&mut scope, break_at(A), VIEW, 1, 1003);
        scope.observe_mutations(VIEW, &[(A, AIR)], 1004);
        assert_eq!(scope.phase(), Phase::Retired);
    }

    #[test]
    fn quota_and_clock_bound_writes_without_synthesizing_result() {
        let mut scope = ready();
        let mut view = VIEW;
        for offset in 0..MAX_ACTIONS {
            let (request, raw) = if offset % 2 == 0 {
                (break_at(A), AIR)
            } else {
                (place_at(A), STONE)
            };
            issue(
                &mut scope,
                request,
                view,
                u32::from(offset) + 1,
                1010 + u64::from(offset),
            );
            view = next(view);
            let now = 1010 + u64::from(offset);
            scope.observe_mutations(view, &[(A, raw)], now);
            scope.ack(u32::from(offset) + 1, now);
            scope.drawn(view, now);
        }
        assert_eq!(scope.confirmed(), MAX_ACTIONS);
        assert_eq!(scope.phase(), Phase::BudgetSpent);
        assert!(scope.check(place_at(B), view, 1040).is_none());
        let mut scope = ready();
        assert!(!scope.tick(1001)); // Monotonic time stepped backward.
        let mut scope = ready();
        issue(&mut scope, break_at(A), VIEW, 1, 1003);
        scope.ack(1, 1003 + ACTION_MS);
        assert_eq!(scope.phase(), Phase::Retired);
        let mut scope = ready();
        assert!(!scope.tick(1000 + SESSION_MS));
    }

    #[test]
    fn stale_permit_and_future_ack_are_not_replay_paths() {
        let mut scope = ready();
        let old = scope.check(break_at(A), VIEW, 1003).unwrap();
        let newest = next(VIEW);
        scope.observe_mutations(newest, &[(OUT, AIR)], 1004);
        scope.drawn(newest, 1005);
        assert!(!scope.commit(old, 1, 1005));
        issue(&mut scope, break_at(A), newest, 1, 1005);
        scope.ack(2, 1006);
        assert_eq!(scope.phase(), Phase::Retired);
        let mut fresh = SandboxAction::new(1000); // same timestamp, distinct exact owner
        fresh.observe_view(VIEW, 1007);
        fresh.drawn(VIEW, 1008);
        assert!(!fresh.commit(old, 1, 1008));
    }
}
