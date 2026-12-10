//! Bounded dual-dirt authority for the explicitly owned Survival Sandbox.
//! No I/O, player input listeners or optimistic terrain edits.
use crate::{
    block_registry::AIR, interactions::{DigAction, MAX_SEQUENCE},
    sandbox_action::{in_plot, View}, voxel_target::Face,
};

pub(crate) const DIRT: u32 = 10;
const HOLD_MS: u64 = 750;
const MAX_INTERVAL_MS: u64 = 200;
const ACTION_WINDOW_MS: u64 = 6_000;
const ACTIONS: u8 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status { Waiting, Ready, Holding, Pending, Retired }

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting", Self::Ready => "ready", Self::Holding => "holding",
            Self::Pending => "pending", Self::Retired => "retired",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Aim {
    pub(crate) view: View,
    pub(crate) cell: [i32; 3],
    pub(crate) face: Face,
    pub(crate) contact: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage { StartUnsent, Holding { sequence: u32, acked: bool }, FinishUnsent,
    Awaiting { sequence: u32, acked: bool, air: Option<u64> } }

struct Trial {
    aim: Aim,
    stage: Stage,
    until: u64,
    held: u64,
    prev_sample: u64,
    saw_ack_at_draw: bool,
}

#[derive(Default)]
pub(crate) struct SurvivalHold {
    view: Option<View>,
    drawn: Option<View>,
    last_time: Option<u64>,
    last_contact: u64,
    last_sequence: u32,
    trial: Option<Trial>,
    confirmed: u8,
    disabled: bool,
}

impl SurvivalHold {
    pub(crate) fn retire(&mut self) {
        self.disabled = true;
        self.trial = None;
        self.drawn = None;
    }

    fn checked_time(&mut self, now: u64) -> bool {
        if self.disabled { return false; }
        if self.last_time.is_some_and(|time| now < time)
            || self.trial.as_ref().is_some_and(|trial| now >= trial.until) {
            self.retire();
            return false;
        }
        self.last_time = Some(now);
        true
    }

    pub(crate) fn status(&self) -> Status {
        if self.disabled || self.confirmed >= ACTIONS { return Status::Retired; }
        match self.trial.as_ref().map(|t| t.stage) {
            Some(Stage::Holding { .. } | Stage::StartUnsent | Stage::FinishUnsent) => Status::Holding,
            Some(Stage::Awaiting { .. }) => Status::Pending,
            None if self.view.is_some() && self.view == self.drawn => Status::Ready,
            None => Status::Waiting,
        }
    }

    pub(crate) fn confirmed(&self) -> u8 { self.confirmed }

    pub(crate) fn consume_view(&mut self, view: View, changes: &[([i32; 3], u32)], now: u64) {
        if !self.checked_time(now) { return; }
        let previous = self.view;
        if previous.is_some_and(|old|
            old.epoch != view.epoch || old.terrain_revision > view.terrain_revision
            || (old.pose_revision != view.pose_revision && (self.drawn.is_some() || self.trial.is_some())))
            || changes.len() > 4096 {
            self.retire();
            return;
        }
        self.view = Some(view);
        let mut seen = false;
        for &(cell, raw) in changes {
            if !in_plot(cell) { continue; }
            let Some(trial) = self.trial.as_mut() else { self.retire(); return; };
            let Stage::Awaiting { air, .. } = &mut trial.stage else { self.retire(); return; };
            if seen || cell != trial.aim.cell || raw != AIR || air.is_some()
                || previous.is_none_or(|old| view.terrain_revision <= old.terrain_revision) {
                self.retire();
                return;
            }
            *air = Some(view.terrain_revision);
            seen = true;
        }
        self.confirm_if_drawn();
    }

    pub(crate) fn draw(&mut self, view: View, now: u64) {
        if self.checked_time(now) && self.view == Some(view) {
            self.drawn = Some(view);
            self.confirm_if_drawn();
        }
    }

    pub(crate) fn begin(&mut self, aim: Aim, raw: Option<u32>, now: u64) -> bool {
        if !self.checked_time(now) || self.status() != Status::Ready || self.drawn != Some(aim.view)
            || !in_plot(aim.cell) || raw != Some(DIRT) || aim.contact <= self.last_contact {
            return false;
        }
        self.last_contact = aim.contact;
        self.trial = Some(Trial { aim, stage: Stage::StartUnsent,
            until: now.saturating_add(ACTION_WINDOW_MS), held: 0,
            prev_sample: now, saw_ack_at_draw: false });
        true
    }

    pub(crate) fn bind(&mut self, action: DigAction, sequence: u32, now: u64) -> bool {
        if !self.checked_time(now) || sequence == 0 || sequence > MAX_SEQUENCE
            || self.last_sequence.checked_add(1) != Some(sequence) {
            self.retire(); return false;
        }
        let Some(trial) = self.trial.as_mut() else { self.retire(); return false; };
        trial.stage = match (trial.stage, action) {
            (Stage::StartUnsent, DigAction::Start) => Stage::Holding { sequence, acked: false },
            (Stage::FinishUnsent, DigAction::Finish) => Stage::Awaiting { sequence, acked: false, air: None },
            _ => { self.retire(); return false; }
        };
        self.last_sequence = sequence;
        true
    }

    pub(crate) fn ack(&mut self, action: DigAction, seq: u32, now: u64) {
        if !self.checked_time(now) { return; }
        if seq > self.last_sequence { self.retire(); return; }
        match self.trial.as_mut().map(|t| &mut t.stage) {
            Some(Stage::Holding { sequence, acked }) if *sequence == seq && action == DigAction::Start => *acked = true,
            Some(Stage::Awaiting { sequence, acked, .. }) if *sequence == seq && action == DigAction::Finish => *acked = true,
            _ => {}
        }
        self.confirm_if_drawn();
    }

    /// A qualifying sample is a live actual draw with the same captured
    /// contact and aim, empty hand, grounded body, and unchanged native pose.
    /// The caller must provide None on lost focus/contact/pose/plot.
    pub(crate) fn continue_at(&mut self, aim: Option<Aim>, raw: Option<u32>, now: u64) -> bool {
        if !self.checked_time(now) { return false; }
        let Some(trial) = self.trial.as_mut() else { return false; };
        let Stage::Holding { acked, .. } = trial.stage else { return false; };
        let step = now - trial.prev_sample;
        if step > MAX_INTERVAL_MS || raw != Some(DIRT) || aim != Some(trial.aim)
            || self.drawn != Some(trial.aim.view) {
            self.retire();
            return false;
        }
        if acked && trial.saw_ack_at_draw {
            trial.held = trial.held.saturating_add(step);
        }
        trial.saw_ack_at_draw = acked;
        trial.prev_sample = now;
        if trial.held < HOLD_MS { return false; }
        trial.stage = Stage::FinishUnsent;
        true
    }

    pub(crate) fn holding(&self) -> bool {
        self.trial.as_ref().is_some_and(|t| matches!(t.stage, Stage::Holding { .. }))
    }

    fn confirm_if_drawn(&mut self) {
        let ok = self.trial.as_ref().is_some_and(|t| matches!(t.stage,
            Stage::Awaiting { acked: true, air: Some(revision), .. }
            if self.view.is_some_and(|view| Some(view) == self.drawn
                && view.epoch == t.aim.view.epoch && view.terrain_revision >= revision)));
        if ok {
            self.confirmed += 1;
            self.trial = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const V: View = View { epoch: 1, pose_revision: 2, terrain_revision: 3 };
    fn aim(view: View, x: i32, contact: u64) -> Aim { Aim { view, cell: [x,1,8], face: Face::South, contact } }
    fn finish(scope: &mut SurvivalHold, a: Aim, t: u64, seq: u32) {
        scope.consume_view(a.view, &[], t);
        scope.draw(a.view, t);
        assert!(scope.begin(a, Some(DIRT), t));
        assert!(scope.bind(DigAction::Start, seq, t));
        for off in [50,100,150] { assert!(!scope.continue_at(Some(a), Some(DIRT), t+off)); }
        scope.ack(DigAction::Start, seq, t+160);
        for off in [200,350,500,650,800,949] { assert!(!scope.continue_at(Some(a), Some(DIRT), t+off)); }
        assert!(scope.continue_at(Some(a), Some(DIRT), t+950));
        assert!(scope.bind(DigAction::Finish, seq+1, t+951));
    }
    #[test]
    fn two_fresh_distinct_holds_require_both_receipts_and_draw() {
        let mut scope=SurvivalHold::default();
        let a=aim(V,8,1);
        finish(&mut scope,a,1,1);
        scope.ack(DigAction::Finish,2,955);
        scope.draw(V,956);
        assert_eq!(scope.confirmed(),0);
        let next=View { terrain_revision:4,..V };
        scope.consume_view(next,&[(a.cell,AIR)],957);
        assert_eq!(scope.confirmed(),0);
        scope.draw(next,958);
        assert_eq!(scope.confirmed(),1);
        assert!(!scope.begin(aim(next,10,1),Some(DIRT),959));
        let b=aim(next,10,2);
        finish(&mut scope,b,960,3);
        let final_view=View { terrain_revision:5,..V };
        scope.consume_view(final_view,&[(b.cell,AIR)],1920);
        scope.draw(final_view,1921);
        assert_eq!(scope.confirmed(),1);
        scope.ack(DigAction::Finish,4,1922);
        assert_eq!(scope.confirmed(),2);
        assert!(!scope.begin(aim(final_view,9,3),Some(DIRT),1923));
    }

    #[test]
    fn stale_ack_gap_release_and_pre_finish_mutation_never_complete() {
        for what in [0,1,2] {
            let mut scope=SurvivalHold::default();
            let a=aim(V,8,1);
            scope.consume_view(V,&[],1);
            scope.draw(V,1);
            assert!(scope.begin(a,Some(DIRT),1));
            assert!(scope.bind(DigAction::Start,1,2));
            scope.ack(DigAction::Start,0,3);
            match what {
                0=>assert!(!scope.continue_at(None,Some(DIRT),5)),
                1=>assert!(!scope.continue_at(Some(a),Some(DIRT),203)),
                _=>scope.consume_view(View{terrain_revision:4,..V},&[(a.cell,AIR)],4),
            }
            assert_eq!(scope.status(),Status::Retired);
            assert_eq!(scope.confirmed(),0);
        }
    }
}
