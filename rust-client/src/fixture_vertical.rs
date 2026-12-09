//! Optional fixed-step vertical physics for the synthetic fixture only.
//! Uses verified collision shapes; not a replacement for vanilla movement,
//! prediction, gravity attributes, status effects, or terrain/server authority.
use crate::{
    voxel_collision::{move_vertical_stance, PlayerStance, VerticalContact},
    world::World,
};

pub const TICK_MS: f64 = 50.0;
pub const MAX_TICKS_PER_FRAME: u8 = 4;
const JUMP_SPEED: f32 = 0.42;
const GRAVITY: f32 = 0.08;
const AIR_DRAG: f32 = 0.98;
const MAX_FALL_SPEED: f32 = 3.92;
const SUPPORT_PROBE: f32 = 0.001;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VerticalInput {
    pub focused: bool,
    pub jump_held: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerticalFrame {
    pub eye: [f32; 3],
    pub on_ground: bool,
    /// Latest observed contact, or Clear while paused without a terrain query.
    pub contact: VerticalContact,
    pub ticks: u8,
    /// A sampled jump edge actually lifted the player off verified support.
    pub(crate) jump_started: bool,
}

impl VerticalFrame {
    /// This lower-floor correction can arrive entirely within one physics
    /// tick, without an airborne frame to announce a ground-state change.
    pub(crate) fn settled_on_lower_support(self, previous_y: f32, was_grounded: Option<bool>) -> bool {
        was_grounded == Some(true)
            && self.on_ground
            && self.contact == VerticalContact::Floor
            && previous_y.is_finite()
            && self.eye[1].is_finite()
            && self.eye[1] < previous_y
    }
}

#[derive(Debug)]
pub struct FixtureVertical {
    elapsed_ms: f64,
    velocity: f32,
    jump_armed: bool,
    jump_pending: bool,
    on_ground: bool,
    contact: VerticalContact,
}

impl Default for FixtureVertical {
    fn default() -> Self {
        Self {
            elapsed_ms: 0.0,
            velocity: 0.0,
            jump_armed: false,
            jump_pending: false,
            on_ground: false,
            contact: VerticalContact::Clear,
        }
    }
}

impl FixtureVertical {
    /// Reset on authoritative pose correction, respawn, and reconnect.
    /// A key already held across the reset cannot trigger a jump.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Grounded standing step-ups are invalid while a jump is queued.
    /// The collision sweep still verifies loaded support in this frame.
    pub(crate) fn ready_for_half_step(&self) -> bool {
        self.on_ground && self.velocity <= 0.0 && !self.jump_pending
    }

    /// Advance a bounded number of 50-ms ticks, discarding excess frame delay.
    /// `loaded` must certify both column residency and the position's dimension
    /// bounds. Unloaded/invalid/overlapping terrain suspends vertical velocity
    /// without asserting ground or queuing a jump. Focus loss pauses everything
    /// and requires an observed release before accepting another key press.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn cancel_pending_jump(&mut self) {
        self.jump_pending = false;
    }

    pub fn advance(
        &mut self,
        world: &World,
        eye: [f32; 3],
        elapsed_ms: f64,
        input: VerticalInput,
        loaded: impl FnMut([i32; 3]) -> bool,
    ) -> VerticalFrame {
        self.advance_stance(world, eye, elapsed_ms, input, PlayerStance::Standing, loaded)
    }

    pub fn advance_stance(
        &mut self,
        world: &World,
        mut eye: [f32; 3],
        elapsed_ms: f64,
        input: VerticalInput,
        stance: PlayerStance,
        mut loaded: impl FnMut([i32; 3]) -> bool,
    ) -> VerticalFrame {
        if !input.focused {
            self.reset();
            return self.frame(eye, 0, false);
        }
        if !elapsed_ms.is_finite() || elapsed_ms < 0.0 {
            self.reset();
            self.contact = VerticalContact::Invalid;
            return self.frame(eye, 0, false);
        }

        if input.jump_held {
            if self.jump_armed {
                self.jump_pending = true;
            }
            self.jump_armed = false;
        } else {
            self.jump_armed = true;
        }

        let max_elapsed = TICK_MS * f64::from(MAX_TICKS_PER_FRAME);
        self.elapsed_ms += elapsed_ms.min(max_elapsed);
        let mut ticks = 0;
        let mut jump_started = false;
        while ticks < MAX_TICKS_PER_FRAME && self.elapsed_ms >= TICK_MS {
            self.elapsed_ms -= TICK_MS;
            ticks += 1;
            let (next_eye, tick_jump_started) = self.tick(world, eye, stance, &mut loaded);
            eye = next_eye;
            jump_started |= tick_jump_started;
            if matches!(
                self.contact,
                VerticalContact::Unloaded | VerticalContact::Invalid | VerticalContact::Overlapping
            ) {
                // Don't consume backlogged steps through unknown terrain.
                self.elapsed_ms = 0.0;
                break;
            }
        }
        if ticks == 0 && self.on_ground {
            // X/Z may have moved horizontally, or the old supporting column may
            // have unloaded. Never advertise stale on_ground between ticks.
            let support = move_vertical_stance(world, eye, -SUPPORT_PROBE, stance, &mut loaded);
            self.contact = support.contact;
            self.on_ground = support.contact == VerticalContact::Floor;
            if matches!(self.contact, VerticalContact::Unloaded | VerticalContact::Invalid | VerticalContact::Overlapping) {
                self.stop();
            }
        }
        self.frame(eye, ticks, jump_started)
    }

    fn frame(&self, eye: [f32; 3], ticks: u8, jump_started: bool) -> VerticalFrame {
        VerticalFrame { eye, on_ground: self.on_ground, contact: self.contact, ticks, jump_started }
    }

    fn stop(&mut self) {
        self.velocity = 0.0;
        self.jump_pending = false;
        self.on_ground = false;
    }

    fn tick(
        &mut self,
        world: &World,
        mut eye: [f32; 3],
        stance: PlayerStance,
        loaded: &mut impl FnMut([i32; 3]) -> bool,
    ) -> ([f32; 3], bool) {
        // This is a single sampled edge, never a hold-to-repeat or jump buffer
        // that could trigger on a later landing.
        let jump = std::mem::take(&mut self.jump_pending);
        self.on_ground = false;
        let mut takeoff = false;
        if self.velocity <= 0.0 {
            let support = move_vertical_stance(world, eye, -SUPPORT_PROBE, stance, &mut *loaded);
            match support.contact {
                VerticalContact::Floor => {
                    eye = support.eye;
                    self.velocity = 0.0;
                    if jump {
                        self.velocity = JUMP_SPEED;
                        takeoff = true;
                    } else {
                        self.on_ground = true;
                        self.contact = VerticalContact::Floor;
                        return (eye, false);
                    }
                }
                VerticalContact::Clear => {
                    if self.velocity == 0.0 {
                        self.velocity = -GRAVITY * AIR_DRAG;
                    }
                }
                contact => {
                    self.contact = contact;
                    self.stop();
                    return (eye, false);
                }
            }
        }

        let moved = move_vertical_stance(world, eye, self.velocity, stance, loaded);
        self.contact = moved.contact;
        match moved.contact {
            VerticalContact::Clear => {
                self.velocity = ((self.velocity - GRAVITY) * AIR_DRAG).max(-MAX_FALL_SPEED);
            }
            VerticalContact::Floor => {
                self.velocity = 0.0;
                self.on_ground = true;
            }
            VerticalContact::Ceiling => self.velocity = 0.0,
            VerticalContact::Unloaded | VerticalContact::Invalid | VerticalContact::Overlapping => {
                self.stop();
            }
        }
        let jump_started = takeoff && moved.eye[1] > eye[1]
            && matches!(moved.contact, VerticalContact::Clear | VerticalContact::Ceiling);
        (moved.eye, jump_started)
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, Default)]
pub(crate) struct ScopedPreviewJump {
    ready: bool,
    grounded: bool,
    held: bool,
    queued: bool,
    cancel_pending: bool,
    active: bool,
    retired: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
impl ScopedPreviewJump {
    pub(crate) fn set_ready(&mut self, ready: bool, grounded: bool) -> bool {
        let ready = ready && !self.retired;
        if !ready {
            self.clear();
        }
        self.ready = ready;
        self.grounded = grounded && ready;
        ready
    }

    pub(crate) fn key(&mut self, pressed: bool, repeat: bool, plain: bool) -> bool {
        if !pressed {
            self.held = false;
            return self.ready && plain;
        }
        if !self.ready || !plain {
            return false;
        }
        if !repeat && !self.held {
            self.held = true;
            self.queued = self.grounded && !self.active;
        }
        true
    }

    /// Only the exact DOM gesture owner may offer a completed primary tap.
    pub(crate) fn touch_tap(&mut self) {
        if self.ready && self.grounded && !self.active {
            self.queued = true;
        }
    }

    pub(crate) fn cancel_unstarted(&mut self) {
        self.queued = false;
        self.cancel_pending = true;
    }

    pub(crate) fn clear(&mut self) {
        self.ready = false;
        self.grounded = false;
        self.held = false;
        self.queued = false;
        self.active = false;
        self.cancel_pending = true;
    }

    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.clear();
    }

    pub(crate) fn sample(&mut self, physics: &mut FixtureVertical) -> bool {
        if std::mem::take(&mut self.cancel_pending) {
            physics.cancel_pending_jump();
        }
        self.ready && std::mem::take(&mut self.queued)
    }

    pub(crate) fn observe(
        &mut self,
        frame: VerticalFrame,
        previous_height: f32,
        was_on_ground: Option<bool>,
    ) -> bool {
        if !self.ready || matches!(frame.contact,
            VerticalContact::Unloaded | VerticalContact::Invalid | VerticalContact::Overlapping)
        {
            self.clear();
            return false;
        }
        if frame.jump_started && frame.eye[1] > previous_height && !frame.on_ground {
            self.active = true;
        }
        let attributed = self.active && (frame.eye[1] != previous_height
            || was_on_ground != Some(frame.on_ground));
        if frame.on_ground {
            self.active = false;
        }
        self.grounded = frame.on_ground;
        attributed
    }

    pub(crate) fn active(&self) -> bool {
        self.active
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel_collision::EYE_HEIGHT;

    fn desktop_frame(
        input: &mut ScopedPreviewJump, physics: &mut FixtureVertical,
        world: &World, position: [f32; 3], on_ground: Option<bool>, elapsed: f64,
    ) -> (VerticalFrame, bool) {
        let held = input.sample(physics);
        let received = physics.advance(world, position, elapsed, VerticalInput {
            focused: true, jump_held: held,
        }, |_| true);
        let allowed = input.observe(received, position[1], on_ground);
        (received, allowed)
    }

    #[test]
    fn desktop_quick_tap_authorizes_one_real_flight_through_landing() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        let anchor = [0.5, EYE_HEIGHT + 1.0, 0.5];
        let mut physics = FixtureVertical::default();
        let mut jump = ScopedPreviewJump::default();
        jump.set_ready(true, false);
        let (mut frame, idle) = desktop_frame(&mut jump, &mut physics, &world, anchor, None, TICK_MS);
        assert!(frame.on_ground && !idle);
        assert!(jump.key(true, false, true));
        assert!(jump.key(false, false, true)); // released before the next RAF
        let (queued, wire) = desktop_frame(&mut jump, &mut physics, &world, anchor, Some(true), 7.0);
        assert!(!wire && !queued.jump_started && queued.on_ground);
        let (launch, wire) = desktop_frame(&mut jump, &mut physics, &world, anchor, Some(true), 43.0);
        assert!(wire && launch.jump_started && !launch.on_ground && jump.active());
        assert!((launch.eye[1] - anchor[1] - 0.42).abs() < 0.00001);
        frame = launch;
        // A fresh key pressed in midair and then held/repeated cannot buffer
        // a launch when support is reacquired.
        assert!(jump.key(true, false, true));
        let mut peak = launch.eye[1];
        let mut landed = false;
        for _ in 0..25 {
            assert!(jump.key(true, true, true));
            let (next, by_jump) = desktop_frame(&mut jump, &mut physics,
                &world, frame.eye, Some(frame.on_ground), TICK_MS);
            assert!(!next.jump_started);
            if !landed && next.on_ground {
                assert!(by_jump && !jump.active());
                landed = true;
            } else if landed {
                assert!(!by_jump && !jump.active());
            } else {
                assert!(by_jump && jump.active());
            }
            peak = peak.max(next.eye[1]);
            frame = next;
        }
        assert!(landed && peak > anchor[1] + 1.0);
        assert_eq!(frame.eye, anchor);
        assert!(jump.key(false, false, true));
        assert!(jump.key(true, false, true));
        let (fresh, wire) = desktop_frame(&mut jump, &mut physics, &world, anchor, Some(true), TICK_MS);
        assert!(wire && fresh.jump_started);
    }

    #[test]
    fn desktop_clears_pending_edge_even_if_focus_restores_before_the_next_tick() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        let anchor = [0.5, EYE_HEIGHT + 1.0, 0.5];
        let mut physics = FixtureVertical::default();
        let mut jump = ScopedPreviewJump::default();
        jump.set_ready(true, false);
        let (at_rest, _) = desktop_frame(&mut jump, &mut physics, &world, anchor, None, TICK_MS);
        assert!(at_rest.on_ground);
        assert!(!jump.key(true, false, false)); // modified press
        assert!(jump.key(true, true, true)); // orphan repeat
        let (still, wire) = desktop_frame(&mut jump, &mut physics, &world, anchor, Some(true), TICK_MS);
        assert!(still.on_ground && !wire);
        assert!(jump.key(true, false, true));
        let (delayed, wire) = desktop_frame(&mut jump, &mut physics, &world, anchor, Some(true), 12.0);
        assert!(delayed.on_ground && !wire);
        jump.clear(); // a trusted blur / absolute correction
        jump.set_ready(true, true);
        let (cleared, wire) = desktop_frame(&mut jump, &mut physics, &world, anchor, Some(true), 38.0);
        assert!(cleared.on_ground && !wire && !jump.active());
        jump.retire();
        assert!(!jump.set_ready(true, true));
        assert!(!jump.key(true, false, true));
    }

    #[test]
    fn completed_touch_tap_is_cancelable_before_launch_but_not_refired_midair() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        let anchor = [0.5, EYE_HEIGHT + 1.0, 0.5];
        let mut physics = FixtureVertical::default();
        let mut jump = ScopedPreviewJump::default();
        assert!(jump.set_ready(true, false));
        let (rest, _) = desktop_frame(&mut jump, &mut physics, &world, anchor, None, TICK_MS);
        assert!(rest.on_ground);
        jump.touch_tap();
        let (rest, emitted) = desktop_frame(&mut jump, &mut physics, &world, rest.eye, Some(true), 5.0);
        assert!(rest.on_ground && !emitted);
        jump.cancel_unstarted();
        let (rest, emitted) = desktop_frame(&mut jump, &mut physics, &world, rest.eye, Some(true), 45.0);
        assert!(rest.on_ground && !emitted);
        jump.touch_tap();
        let (launched, emitted) = desktop_frame(&mut jump, &mut physics, &world, rest.eye, Some(true), TICK_MS);
        assert!(emitted && launched.jump_started && !launched.on_ground);
        jump.cancel_unstarted();
        jump.touch_tap();
        let mut frame = launched;
        let mut landed = false;
        for _ in 0..25 {
            let (next, owned) = desktop_frame(&mut jump, &mut physics,
                &world, frame.eye, Some(frame.on_ground), TICK_MS);
            assert!(!next.jump_started);
            if landed {
                assert!(!owned);
            } else {
                assert!(owned);
            }
            landed |= next.on_ground;
            frame = next;
        }
        assert!(landed && frame.on_ground && !jump.active());
    }

    #[test]
    fn desktop_never_attributes_unrelated_fall_or_a_blocked_jump() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        world.set_block(0, 3, 0, 1);
        let anchor = [0.5, EYE_HEIGHT + 1.0, 0.5];
        let mut physics = FixtureVertical::default();
        let mut jump = ScopedPreviewJump::default();
        jump.set_ready(true, true);
        let (rest, _) = desktop_frame(&mut jump, &mut physics, &world, anchor, None, TICK_MS);
        assert!(rest.on_ground);
        assert!(jump.key(true, false, true));
        let held = jump.sample(&mut physics);
        let blocked = physics.advance(&world, rest.eye, TICK_MS, input(held), |cell| cell[1] <= 2); // upward sweep can not certify the missing upper layer
        assert!(!blocked.jump_started && !jump.observe(blocked, anchor[1], Some(true)));
        assert!(!jump.active());
        jump.set_ready(true, false);
        let airborne = [2.5, 4.0, 0.5];
        let previous = physics.advance(&world, airborne, TICK_MS, input(false), |_| true);
        assert!(!previous.on_ground && !previous.jump_started);
        assert!(!jump.observe(previous, airborne[1], None));
    }

    #[test]
    fn crouch_support_uses_the_smaller_body_without_fake_fall_or_motion() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        world.set_block(0, 3, 0, 1);
        let anchor = [0.5, EYE_HEIGHT + 1.0, 0.5];
        // The ceiling starts within standing height after a half-block rise.
        let mut physics = FixtureVertical::default();
        let mut eye = anchor;
        let ground = physics.advance_stance(
            &world, eye, TICK_MS, input(false), PlayerStance::Crouching, |_| true,
        );
        assert!(ground.on_ground);
        assert_eq!(ground.eye, anchor);
        let mut peak = ground.eye[1];
        let mut ceiling_hit = false;
        for tick in 0..16 {
            let frame = physics.advance_stance(
                &world, eye, TICK_MS, input(tick == 0), PlayerStance::Crouching, |_| true,
            );
            eye = frame.eye;
            peak = peak.max(eye[1]);
            ceiling_hit |= frame.contact == VerticalContact::Ceiling;
        }
        assert!(ceiling_hit);
        assert!((peak - anchor[1] - 0.5).abs() < 0.00001);
        assert_eq!(eye, anchor);
    }

    fn input(jump_held: bool) -> VerticalInput {
        VerticalInput { focused: true, jump_held }
    }

    #[test]
    fn deferred_jump_never_allows_automatic_step_before_launch_or_in_the_air() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        let anchor = [0.5, EYE_HEIGHT + 1.0, 0.5];
        let mut physics = FixtureVertical::default();
        assert!(!physics.ready_for_half_step());
        let grounded = physics.advance(&world, anchor, TICK_MS, input(false), |_| true);
        assert!(grounded.on_ground && physics.ready_for_half_step());
        let pending = physics.advance(&world, grounded.eye, 1.0, input(true), |_| true);
        assert!(pending.on_ground && pending.ticks == 0);
        assert!(!physics.ready_for_half_step());
        let released = physics.advance(&world, pending.eye, 1.0, input(false), |_| true);
        assert!(released.on_ground && released.ticks == 0);
        assert!(!physics.ready_for_half_step());
        let rising = physics.advance(&world, released.eye, TICK_MS - 2.0, input(false), |_| true);
        assert!(!rising.on_ground && rising.eye[1] > anchor[1]);
        assert!(!physics.ready_for_half_step());
        physics.reset();
        assert!(!physics.ready_for_half_step());
    }

    #[test]
    fn removing_a_carpet_can_drop_to_lower_floor_without_airborne_frame() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1); // preview grass
        world.set_block(0, 1, 0, 12910); // red wool carpet, exact 1/16 support
        let padded = [0.5, EYE_HEIGHT + 1.0625, 0.5];
        let mut physics = FixtureVertical::default();
        let before = physics.advance(&world, padded, TICK_MS, input(false), |_| true);
        assert!(before.on_ground);
        assert!(!before.settled_on_lower_support(padded[1], Some(true)));

        world.set_block(0, 1, 0, 0);
        let after = physics.advance(&world, before.eye, TICK_MS, input(false), |_| true);
        assert_eq!(after.ticks, 1);
        assert_eq!(after.eye, [0.5, EYE_HEIGHT + 1.0, 0.5]);
        assert!(after.settled_on_lower_support(before.eye[1], Some(before.on_ground)));
        assert!(!after.settled_on_lower_support(before.eye[1], Some(false)));
        assert!(!after.settled_on_lower_support(f32::INFINITY, Some(true)));

        let idle = physics.advance(&world, after.eye, TICK_MS, input(false), |_| true);
        assert!(!idle.settled_on_lower_support(after.eye[1], Some(true)));
        world.set_block(0, 0, 0, 0);
        let falling = physics.advance(&world, idle.eye, TICK_MS, input(false), |_| true);
        assert!(falling.eye[1] < idle.eye[1]);
        assert!(!falling.settled_on_lower_support(idle.eye[1], Some(true)));
    }

    #[test]
    fn sampled_jump_edge_rises_falls_and_does_not_repeat_while_held() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 13_333); // lower oak slab
        let ground = [0.5, 0.5 + EYE_HEIGHT, 0.5];
        let mut physics = FixtureVertical::default();
        assert!(physics.advance(&world, ground, TICK_MS, input(false), |_| true).on_ground);

        let pending = physics.advance(&world, ground, 20.0, input(true), |_| true);
        assert_eq!(pending.ticks, 0);
        assert_eq!(pending.eye, ground);
        let takeoff = physics.advance(&world, ground, 30.0, input(true), |_| true);
        assert_eq!(takeoff.ticks, 1);
        assert!((takeoff.eye[1] - ground[1] - JUMP_SPEED).abs() < 1e-5);
        assert!(!takeoff.on_ground);

        let mut eye = takeoff.eye;
        let mut peak = eye[1];
        let mut returned = false;
        for _ in 0..40 {
            let frame = physics.advance(&world, eye, TICK_MS, input(true), |_| true);
            if returned {
                assert_eq!(frame.eye, ground);
                assert!(frame.on_ground);
            }
            peak = peak.max(frame.eye[1]);
            returned |= frame.on_ground;
            eye = frame.eye;
        }
        assert!(returned);
        assert!(peak > ground[1] + 0.8);
        physics.advance(&world, eye, 0.0, input(false), |_| true);
        let again = physics.advance(&world, eye, TICK_MS, input(true), |_| true);
        assert!(again.eye[1] > ground[1]);
    }

    #[test]
    fn lands_on_upper_slab_and_stops_ascent_at_real_underside() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 13_396); // wet upper stone slab
        world.set_block(0, 3, 0, 13_399); // lower stone overhead
        let ground = [0.5, 1.0 + EYE_HEIGHT, 0.5];
        let mut physics = FixtureVertical::default();
        assert!(physics.advance(&world, ground, 50.0, input(false), |_| true).on_ground);
        let head_hit = physics.advance(&world, ground, 50.0, input(true), |_| true);
        assert_eq!(head_hit.contact, VerticalContact::Ceiling);
        assert!(!head_hit.on_ground);
        assert!(head_hit.eye[1] > ground[1] && head_hit.eye[1] < 3.0);
        let mut eye = head_hit.eye;
        let mut landed = false;
        for _ in 0..20 {
            let frame = physics.advance(&world, eye, 50.0, input(true), |_| true);
            eye = frame.eye;
            landed |= frame.on_ground;
        }
        assert!(landed);
        assert_eq!(eye, ground);
    }

    #[test]
    fn focus_loss_and_authoritative_reset_disarm_held_input_and_elapsed_time() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        let ground = [0.5, 1.0 + EYE_HEIGHT, 0.5];
        let mut physics = FixtureVertical::default();
        physics.advance(&world, ground, 50.0, input(false), |_| true);
        let pending = physics.advance(&world, ground, 49.0, input(true), |_| true);
        assert_eq!(pending.ticks, 0);
        let background = physics.advance(&world, ground, 10_000.0, VerticalInput::default(), |_| panic!("paused"));
        assert_eq!(background.ticks, 0);
        assert!(!background.on_ground);
        assert_eq!(physics.advance(&world, ground, 1.0, input(true), |_| true).ticks, 0);
        let restored = physics.advance(&world, ground, 49.0, input(true), |_| true);
        assert_eq!(restored.eye, ground);
        assert!(restored.on_ground);

        physics.advance(&world, ground, 0.0, input(false), |_| true);
        let jump = physics.advance(&world, ground, 50.0, input(true), |_| true);
        assert!(jump.eye[1] > ground[1]);
        physics.reset();
        let authoritative = physics.advance(&world, ground, 50.0, input(true), |_| true);
        assert_eq!(authoritative.eye, ground);
        assert!(authoritative.on_ground);
    }

    #[test]
    fn fixed_timing_caps_catchup_and_unloaded_terrain_never_grounds() {
        let world = World::default();
        let eye = [0.5, 20.0, 0.5];
        let mut long = FixtureVertical::default();
        let once = long.advance(&world, eye, 2_000.0, input(false), |_| true);
        assert_eq!(once.ticks, MAX_TICKS_PER_FRAME);
        assert!(once.eye[1] < eye[1]);
        let mut split = FixtureVertical::default();
        let mut stepped_eye = eye;
        for _ in 0..8 {
            stepped_eye = split.advance(&world, stepped_eye, 25.0, input(false), |_| true).eye;
        }
        assert_eq!(once.eye, stepped_eye);
        assert_eq!(long.advance(&world, once.eye, 1.0, input(false), |_| true).ticks, 0);

        let stopped = long.advance(&world, once.eye, 200.0, input(true), |_| false);
        assert_eq!(stopped.eye, once.eye);
        assert_eq!(stopped.ticks, 1);
        assert_eq!(stopped.contact, VerticalContact::Unloaded);
        assert!(!stopped.on_ground);
        let resumes = long.advance(&world, once.eye, 50.0, input(true), |_| true);
        assert!(resumes.eye[1] < once.eye[1]);
        assert!(!resumes.on_ground);
    }

    #[test]
    fn ground_is_not_stale_between_ticks_and_invalid_time_queries_nothing() {
        let mut world = World::default();
        world.set_block(0, 0, 0, 1);
        let ground = [0.5, 1.0 + EYE_HEIGHT, 0.5];
        let mut physics = FixtureVertical::default();
        assert!(physics.advance(&world, ground, 50.0, input(false), |_| true).on_ground);
        let expired = physics.advance(&world, ground, 1.0, input(false), |_| false);
        assert_eq!(expired.contact, VerticalContact::Unloaded);
        assert_eq!(expired.ticks, 0);
        assert!(!expired.on_ground);
        let invalid = physics.advance(&world, ground, f64::NAN, input(false), |_| panic!("invalid"));
        assert_eq!(invalid.contact, VerticalContact::Invalid);
        assert!(!invalid.on_ground);
    }
}
