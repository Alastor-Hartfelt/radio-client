//! Separate live owner for the admitted local Survival sandbox.
use crate::{
    camera::Camera, interactions::{DigAction},
    network_chunk::RawPlot,
    sandbox_action::{in_plot, LifetimeError, SandboxLifetime, View, PLOT_MAX, PLOT_MIN},
    sandbox_surface::{canonical_ground_camera, same_camera},
    survival_sandbox_action::{Aim, Status, SurvivalHold, DIRT},
    block_registry::{AIR, STONE},
    voxel_target::Hit,
};

#[derive(Clone, Copy)]
pub(crate) struct Command { pub(crate) hit: Hit, pub(crate) stage: DigAction, pub(crate) camera: Camera }
pub(crate) struct Surface {
    pub(crate) last_sent: Option<Camera>,
    lifetime: SandboxLifetime,
    model: SurvivalHold,
    raw: Option<RawPlot>,
    view: Option<View>,
    loaded: Option<u64>,
    admitted_plot: bool,
    hand: bool,
    invalid: bool,
    closing: bool,
    hold_pose: Option<Camera>,
    command: Option<Command>,
}

impl Surface {
    pub(crate) fn new(now: u64) -> Self {
        Self { last_sent: None, lifetime: SandboxLifetime::new(now), model: SurvivalHold::default(),
            raw: None, view: None, loaded: None, admitted_plot: false,
            hand: false, invalid: false, closing: false, hold_pose: None, command: None }
    }

    pub(crate) fn mark_loaded(&mut self, epoch: u64) {
        if self.loaded.is_some_and(|old| old != epoch) { self.invalidate(); }
        else if !self.invalid { self.loaded = Some(epoch); }
    }

    pub(crate) fn native(&mut self, view: View, raw: Option<RawPlot>, ready: bool, replace: bool,
        changes: &[([i32;3],u32)], ack: Option<(DigAction,u32)>, now: u64)
    {
        if self.closing || self.invalid { return; }
        if self.loaded.is_some_and(|old| old != view.epoch)
            || self.raw.is_some() && (replace || raw.is_none())
            || self.lifetime.admitted() && self.view.is_some_and(|old| old.pose_revision != view.pose_revision) {
            self.invalidate(); return;
        }
        self.view = Some(view);
        self.raw = raw;
        self.hand = ready;
        self.model.consume_view(view, changes, now);
        if let Some((action,seq)) = ack { self.model.ack(action, seq, now); }
        if self.model.holding() && !ready { self.model.retire(); }
    }

    pub(crate) fn motion_ready(&self) -> bool {
        !self.invalid && !self.closing && self.raw.is_some()
            && self.view.is_some_and(|view| Some(view.epoch) == self.loaded)
            && (self.admitted_plot || self.hand)
    }

    fn canonical_plot(&self) -> bool {
        let Some(raw) = self.raw.as_ref() else { return false; };
        (PLOT_MIN[0]..=PLOT_MAX[0]).all(|x| (PLOT_MIN[2]..=PLOT_MAX[2]).all(|z|
            raw.state([x,0,z]) == Some(STONE) && (1..=2).all(|y|
                matches!(raw.state([x,y,z]), Some(DIRT | AIR)))))
    }

    pub(crate) fn note_frame(&mut self, camera: Camera, primary: Option<(u64,Hit)>, now: u64)
        -> Option<Command>
    {
        if !self.motion_ready() || !canonical_ground_camera(camera) { self.release_contact(); return None; }
        let view = self.view?;
        self.model.draw(view, now);
        if !self.lifetime.admitted() {
            if !self.hand || !self.canonical_plot() || self.model.status()!=Status::Ready
                || self.lifetime.ready_draw(now).is_err() {
                return None;
            }
            self.admitted_plot = true;
        }
        let held = primary.filter(|(_, hit)| self.hand && hit.distance.is_finite()
            && (0.0..=3.0).contains(&hit.distance) && in_plot(hit.block));
        let aim = held.map(|(contact,hit)| Aim { view, cell: hit.block, face: hit.face, contact });
        let raw = held.and_then(|(_,hit)| self.raw.as_ref()?.state(hit.block));
        let stage = if self.model.holding() {
            let stable = self.hold_pose.is_some_and(|old| same_camera(camera, old));
            if self.model.continue_at(aim.filter(|_| stable),raw,now) { DigAction::Finish }
            else { return None; }
        } else if aim.is_some_and(|aim| self.model.begin(aim,raw,now)) {
            self.hold_pose = Some(camera);
            DigAction::Start
        } else { return None; };
        let (_, hit) = held?;
        let command = Command { hit, stage, camera };
        self.command = Some(command);
        Some(command)
    }

    pub(crate) fn take_command(&mut self) -> Option<Command> { self.command.take() }

    pub(crate) fn bind(&mut self, stage: DigAction, sequence: u32, now: u64) -> bool {
        self.model.bind(stage,sequence,now)
    }

    pub(crate) fn release_contact(&mut self) {
        self.command = None;
        if self.model.holding() { self.model.retire(); }
    }

    pub(crate) fn active_at(&mut self, now: u64) -> Result<bool,LifetimeError> {
        self.lifetime.active_at(now).map(|active| active && !self.closing)
    }

    pub(crate) fn remaining(&mut self, now: u64) -> Result<i32,LifetimeError> { self.lifetime.remaining(now) }
    pub(crate) fn closing(&self) -> bool { self.closing }
    pub(crate) fn retire_optional(&self) -> bool { self.model.status()==Status::Retired }
    pub(crate) fn begin_close(&mut self) { self.closing = true; self.invalidate(); }
    pub(crate) fn invalidate(&mut self) {
        self.invalid = true; self.command=None; self.model.retire();
    }
    pub(crate) fn phase(&self) -> Status {
        if self.invalid || self.closing { Status::Retired }
        else if !self.lifetime.admitted() { Status::Waiting }
        else { self.model.status() }
    }
    pub(crate) fn confirmed(&self) -> u8 { self.model.confirmed() }
}
