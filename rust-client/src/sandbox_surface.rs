//! Live owner for the exact, opt-in Creative plot; no browser event or wire I/O.
use crate::{
    browser::FixtureAction,
    camera::Camera,
    network_chunk::RawPlot,
    sandbox_action::{
        canonical_setup_plot, LifetimeError, Permit, Phase, Request, SandboxAction,
        SandboxLifetime, View,
    },
    voxel_target::Hit,
};

#[derive(Clone, Copy)]
pub(crate) struct Queued {
    pub(crate) hit: Hit,
    pub(crate) action: FixtureAction,
    pub(crate) camera: Camera,
    pub(crate) permit: Permit,
}

pub(crate) struct SandboxSurface {
    action: SandboxAction,
    lifetime: SandboxLifetime,
    view: Option<View>,
    loaded: Option<u64>,
    raw: Option<RawPlot>,
    canonical_hand: bool,
    closing: bool,
    invalid: bool,
    drawn_camera: Option<Camera>,
    queued: Option<Queued>,
    pub(crate) last_sent: Option<Camera>,
}

pub(crate) fn canonical_ground_camera(camera: Camera) -> bool {
    let [x, y, z] = camera.position;
    [x, y, z, camera.yaw, camera.pitch].iter().all(|v| v.is_finite())
        && (2.0..=14.0).contains(&x)
        && (2.0..=14.0).contains(&z)
        && (y - crate::voxel_collision::EYE_HEIGHT - 1.0).abs() <= 0.03
}

pub(crate) fn same_camera(a: Camera, b: Camera) -> bool {
    a.position.map(f32::to_bits) == b.position.map(f32::to_bits)
        && a.yaw.to_bits() == b.yaw.to_bits()
        && a.pitch.to_bits() == b.pitch.to_bits()
}

impl SandboxSurface {
    pub(crate) fn new(now_ms: u64) -> Self {
        Self {
            action: SandboxAction::new(now_ms),
            lifetime: SandboxLifetime::new(now_ms),
            view: None,
            loaded: None,
            raw: None,
            canonical_hand: false,
            closing: false,
            invalid: false,
            drawn_camera: None,
            queued: None,
            last_sent: None,
        }
    }

    pub(crate) fn mark_loaded(&mut self, epoch: u64) {
        if self.loaded.is_some_and(|old| old != epoch) {
            self.invalidate();
        } else if !self.invalid && !self.closing {
            self.loaded = Some(epoch);
        }
    }

    pub(crate) fn commit_native_view(
        &mut self,
        view: View,
        raw: Option<RawPlot>,
        hand: bool,
        replacements: bool,
        changes: &[([i32; 3], u32)],
        accepted_ack: Option<u32>,
        now_ms: u64,
    ) {
        if self.closing || self.invalid {
            return;
        }
        let previous = self.view;
        if self.loaded.is_some_and(|epoch| epoch != view.epoch)
            || (self.raw.is_some() && (replacements || raw.is_none()))
            || (previous.is_some_and(|old| old.pose_revision != view.pose_revision)
                && self.drawn_camera.is_some())
        {
            self.invalidate();
            return;
        }
        if self.canonical_hand && !hand {
            self.action.invalidate();
        }
        if previous != Some(view) {
            self.drawn_camera = None;
            self.clear_click();
        }
        self.view = Some(view);
        self.raw = raw;
        self.canonical_hand = hand;
        if changes.is_empty() {
            self.action.observe_view(view, now_ms);
        } else {
            self.action.observe_mutations(view, changes, now_ms);
        }
        if let Some(ack) = accepted_ack {
            self.action.ack(ack, now_ms);
        }
    }

    pub(crate) fn active_at(&mut self, now_ms: u64) -> Result<bool, LifetimeError> {
        let result = self.lifetime.active_at(now_ms);
        if result.is_err() {
            self.invalidate();
        }
        result
    }

    pub(crate) fn remaining(&mut self, now_ms: u64) -> Result<i32, LifetimeError> {
        let result = self.lifetime.remaining(now_ms);
        if result.is_err() {
            self.invalidate();
        }
        result
    }

    /// Pre-draw eligibility, also used by the browser to produce the first
    /// verified frame. Wire movement requires the additional active latch.
    pub(crate) fn motion_ready(&self) -> bool {
        !self.closing && !self.invalid && self.raw.is_some()
            && self.view.is_some_and(|view| Some(view.epoch) == self.loaded)
            && (self.lifetime.admitted()
                || (self.has_stone() && canonical_setup_plot(|cell| self.raw_at(cell))))
    }

    pub(crate) fn has_stone(&self) -> bool {
        self.canonical_hand
    }

    pub(crate) fn raw_at(&self, cell: [i32; 3]) -> Option<u32> {
        self.raw.as_ref()?.state(cell)
    }

    pub(crate) fn invalidate(&mut self) {
        self.invalid = true;
        self.drawn_camera = None;
        self.clear_click();
        self.action.invalidate();
    }

    pub(crate) fn closing(&self) -> bool {
        self.closing
    }

    pub(crate) fn begin_close(&mut self) {
        self.closing = true;
        self.invalidate();
    }

    pub(crate) fn clear_click(&mut self) {
        self.queued = None;
    }

    pub(crate) fn note_draw(&mut self, camera: Camera, grounded: bool, now_ms: u64) {
        let active = self.active_at(now_ms);
        if active.is_err() || !self.motion_ready() || !grounded || !canonical_ground_camera(camera)
        {
            self.drawn_camera = None;
            self.clear_click();
            return;
        }
        if let Some(view) = self.view {
            self.action.drawn(view, now_ms);
            if active == Ok(false) {
                if !self.has_stone()
                    || self.action.phase() != Phase::Ready
                    || !canonical_setup_plot(|cell| self.raw_at(cell))
                {
                    self.drawn_camera = None;
                    self.clear_click();
                    return;
                }
                if self.lifetime.ready_draw(now_ms).is_err() {
                    self.invalidate();
                    return;
                }
            }
            self.drawn_camera = Some(camera);
        }
    }

    pub(crate) fn queue_click(
        &mut self,
        hit: Hit,
        command: FixtureAction,
        camera: Camera,
        now_ms: u64,
    ) -> bool {
        self.clear_click();
        if self.active_at(now_ms) != Ok(true)
            || !self.motion_ready() || !self.has_stone() || !canonical_ground_camera(camera)
            || !self.drawn_camera.is_some_and(|drawn| same_camera(camera, drawn))
            || !hit.distance.is_finite() || !(0.0..=4.5).contains(&hit.distance)
        {
            return false;
        }
        let Some(view) = self.view else { return false; };
        let Some(raw) = self.raw_at(hit.block) else { return false; };
        let request = match command {
            FixtureAction::Break => Request::Break { cell: hit.block, raw },
            FixtureAction::Use if hit.face == crate::voxel_target::Face::Up => {
                let [x, y, z] = hit.block;
                let Some(dest_raw) = y.checked_add(1).and_then(|y| self.raw_at([x, y, z])) else { return false; };
                Request::Place { support: hit.block, face: crate::interactions::BlockFace::Up,
                    support_raw: raw, dest_raw, has_stone: true }
            }
            _ => return false,
        };
        let Some(permit) = self.action.check(request, view, now_ms) else { return false; };
        self.queued = Some(Queued { hit, action: command, camera, permit });
        true
    }

    pub(crate) fn take_click(&mut self) -> Option<Queued> {
        self.queued.take()
    }

    pub(crate) fn bind_sequence(&mut self, permit: Permit, seq: u32, now_ms: u64) -> bool {
        self.active_at(now_ms) == Ok(true)
            && self.motion_ready()
            && self.action.commit(permit, seq, now_ms)
    }

    pub(crate) fn confirmed(&self) -> u8 {
        self.action.confirmed()
    }

    pub(crate) fn detail_label(&self) -> &'static str {
        match self.action.phase() {
            Phase::Retired => "retired",
            Phase::BudgetSpent => "budget-spent",
            _ if !self.motion_ready() || !self.has_stone() || self.drawn_camera.is_none() => "waiting",
            Phase::WaitingForDraw => "waiting",
            Phase::Ready => "ready",
            Phase::AwaitingAuthority => "awaiting-authority",
            Phase::AwaitingDraw => "awaiting-draw",
        }
    }

    pub(crate) fn phase_label(&self) -> &'static str {
        match self.detail_label() {
            "awaiting-authority" | "awaiting-draw" => "pending",
            "budget-spent" => "retired",
            status => status,
        }
    }
}
