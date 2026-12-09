//! No-wire policy for a single owned Creative laboratory round trip.
//! A future fixed-route bridge must provide actual renderer, protocol and
//! trusted input evidence. This module cannot create a socket or encode a packet.

pub(crate) const TARGET: [i32; 3] = [8, 1, 8];
pub(crate) const FLOOR: [i32; 3] = [8, 0, 8];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Anchor {
    pub epoch: u64,
    pub correction: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tile {
    Air,
    Stone,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct View {
    pub anchor: Anchor,
    pub terrain: u64,
    pub target: Tile,
    pub floor: Tile,
    pub exact_owned_lane: bool,
    pub creative_mode: bool,
    pub unbundled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    Forward,
    Back,
    Left,
    Right,
}

impl Direction {
    fn bit(self) -> u8 {
        1 << self as u8
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Click {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HitFace {
    South,
    Up,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Aim {
    pub block: [i32; 3],
    pub face: HitFace,
    pub cursor: [f32; 3],
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub exact_plain_stone_selected: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pose {
    pub x: f32,
    pub feet_y: f32,
    pub z: f32,
    pub grounded: bool,
    pub collided: bool,
}

impl Pose {
    fn in_lane(self) -> bool {
        self.x.is_finite()
            && self.feet_y.is_finite()
            && self.z.is_finite()
            && (self.x - 8.5).abs() <= 0.10
            && (self.feet_y - 1.0).abs() <= 0.02
            && (6.80..=12.74).contains(&self.z)
    }

    fn aim_lane(self) -> bool {
        self.in_lane() && self.grounded && !self.collided && (12.30..=12.65).contains(&self.z)
    }

    fn wall(self) -> bool {
        self.in_lane() && self.grounded && self.collided && (9.29..=9.70).contains(&self.z)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Request {
    Dig { sequence: i32 },
    Place { sequence: i32 },
}

impl Request {
    fn seq(self) -> i32 {
        match self {
            Self::Dig { sequence } | Self::Place { sequence } => sequence,
        }
    }
    fn material(self) -> Tile {
        match self {
            Self::Dig { .. } => Tile::Air,
            Self::Place { .. } => Tile::Stone,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Waiting {
    kind: Request,
    ack: bool,
    changed_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage {
    ClosedWall,
    Retreat,
    BreakAim,
    Breaking,
    North,
    South,
    PlaceAim,
    Placing,
    ReblockedWall,
    GameplayVerified,
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Press {
    direction: Direction,
    serial: u64,
    saw_center: bool,
}

pub(crate) struct Roundtrip {
    stage: Stage,
    anchor: Anchor,
    terrain: u64,
    material: Tile,
    last_pose: Pose,
    waiting: Option<Waiting>,
    held: u8,
    press: Option<Press>,
    serial: u64,
}

impl Roundtrip {
    /// Opening state is an actual current successful draw over the exact
    /// disposable world with a grounded anchor, not a default guessed block.
    pub(crate) fn new(view: View, pose: Pose, actual_current_draw: bool) -> Option<Self> {
        (actual_current_draw
            && view.exact_owned_lane
            && view.creative_mode
            && view.unbundled
            && view.target == Tile::Stone
            && view.floor == Tile::Stone
            && pose.aim_lane())
        .then_some(Self {
            stage: Stage::ClosedWall,
            anchor: view.anchor,
            terrain: view.terrain,
            material: view.target,
            last_pose: pose,
            waiting: None,
            held: 0,
            press: None,
            serial: 0,
        })
    }

    pub(crate) fn stage(&self) -> Stage {
        self.stage
    }

    pub(crate) fn retire(&mut self) {
        self.stage = Stage::Retired;
        self.waiting = None;
        self.clear_input();
    }

    /// Use on blur/visibility loss, stale render owner or pointer cancellation.
    /// Held OS repeats cannot create a new authorized press after this.
    pub(crate) fn clear_input(&mut self) {
        self.held = 0;
        self.press = None;
    }

    fn same_scope(&mut self, anchor: Anchor) -> bool {
        if self.stage == Stage::Retired {
            return false;
        }
        if self.anchor != anchor {
            self.retire();
            return false;
        }
        true
    }

    /// Authority validator must call on unknown targets, unloads, foreign
    /// games/worlds or mismatched ownership, not substitute default AIR.
    pub(crate) fn current_view(&mut self, view: View) -> bool {
        if !self.same_scope(view.anchor) {
            return false;
        }
        if !view.exact_owned_lane
            || !view.creative_mode
            || view.floor != Tile::Stone
            || view.target == Tile::Unknown
            || view.terrain != self.terrain
        {
            self.retire();
            return false;
        }
        if !view.unbundled {
            return false;
        }
        if view.target != self.material {
            self.retire();
            return false;
        }
        true
    }

    /// A single true key press, not a DOM repeat/click and not another
    /// simultaneous direction. Safe listeners must capture all four bits.
    pub(crate) fn key_down(
        &mut self,
        anchor: Anchor,
        direction: Direction,
        serial: u64,
        trusted: bool,
        repeat: bool,
        modified: bool,
    ) {
        if !self.same_scope(anchor)
            || !trusted
            || repeat
            || serial <= self.serial
            || self.held & direction.bit() != 0
        {
            return;
        }
        self.serial = serial;
        self.held |= direction.bit();
        self.press = None;
        if modified || self.held.count_ones() != 1 {
            return;
        }
        let origin_is_correct = match (self.stage, direction) {
            (Stage::ClosedWall | Stage::ReblockedWall, Direction::Forward) => {
                self.last_pose.aim_lane()
            }
            (Stage::Retreat, Direction::Back) => self.last_pose.wall(),
            (Stage::North, Direction::Forward) => self.last_pose.z >= 9.2,
            (Stage::South, Direction::Back) => self.last_pose.z < 7.76,
            _ => false,
        };
        if origin_is_correct {
            self.press = Some(Press {
                direction,
                serial,
                saw_center: false,
            });
        }
    }

    pub(crate) fn key_up(&mut self, direction: Direction, trusted: bool) {
        if !trusted {
            return;
        }
        self.held &= !direction.bit();
        if self.press.is_some_and(|press| press.direction == direction) {
            self.press = None;
        }
    }

    /// The renderer must consult this before moving, not merely before
    /// sending, so motion cannot creep during suppressed action/draw phases.
    pub(crate) fn active_direction(&self) -> Option<(Direction, u64)> {
        self.press.map(|press| (press.direction, press.serial))
    }

    /// Evidence must be the same accepted, actually submitted motion frame,
    /// identified by its live trusted key serial; neither local animation nor
    /// server-authored absolute correction grants traversal proof.
    pub(crate) fn observe_motion(&mut self, view: View, serial: u64, pose: Pose) {
        if !self.current_view(view) {
            return;
        }
        let Some(mut press) = self.press.filter(|p| p.serial == serial) else {
            return;
        };
        if !pose.in_lane() || !pose.grounded {
            self.retire();
            return;
        }
        let direction_wrong = match press.direction {
            Direction::Forward => pose.z > self.last_pose.z + 0.01,
            Direction::Back => pose.z < self.last_pose.z - 0.01,
            Direction::Left | Direction::Right => true,
        };
        if direction_wrong
            || (matches!(self.stage, Stage::ClosedWall | Stage::ReblockedWall)
                && (pose.z < 9.29 || (pose.collided && !pose.wall())))
        {
            self.retire();
            return;
        }
        self.last_pose = pose;
        let next = match self.stage {
            Stage::ClosedWall if pose.wall() => Some(Stage::Retreat),
            Stage::Retreat if pose.aim_lane() => Some(Stage::BreakAim),
            Stage::North | Stage::South => {
                if pose.collided {
                    self.retire();
                    return;
                }
                press.saw_center |= (8.15..=8.85).contains(&pose.z);
                if self.stage == Stage::North && pose.z < 7.76 {
                    if !press.saw_center {
                        self.retire();
                        return;
                    }
                    Some(Stage::South)
                } else if self.stage == Stage::South && pose.aim_lane() && pose.z >= 12.45 {
                    if !press.saw_center {
                        self.retire();
                        return;
                    }
                    Some(Stage::PlaceAim)
                } else {
                    None
                }
            }
            Stage::ReblockedWall if pose.wall() => Some(Stage::GameplayVerified),
            _ => None,
        };
        if let Some(next) = next {
            self.stage = next;
            // Keep held bits until actual keyup; do not stitch across a held
            // W, a second direction, or an offscreen focus reset.
            self.press = None;
        } else {
            self.press = Some(press);
        }
    }

    /// Claim one request only from the correct stage, latest exact draw and a
    /// fresh trusted primary-pointer press. An encode/send failure must call
    /// retire(); it may not retry the now-claimed sequence.
    pub(crate) fn request(
        &mut self,
        view: View,
        serial: u64,
        button: Click,
        trusted_solo_press: bool,
        actual_current_draw: bool,
        aim: Aim,
    ) -> Option<Request> {
        if !self.current_view(view)
            || !trusted_solo_press
            || !actual_current_draw
            || serial <= self.serial
            || self.held != 0
            || !self.last_pose.aim_lane()
            || !aim.distance.is_finite()
            || !(0.0..=4.5).contains(&aim.distance)
            || !aim.yaw.is_finite()
            || !aim.pitch.is_finite()
            || (aim.yaw.rem_euclid(360.0) - 180.0).abs() > 0.25
            || (aim.pitch - 22.0).abs() > 0.25
            || !(0.47..=0.53).contains(&aim.cursor[0])
        {
            return None;
        }
        let (kind, next) = match (self.stage, button, aim.block, aim.face) {
            (Stage::BreakAim, Click::Left, TARGET, HitFace::South)
                if (0.0..=1.0).contains(&aim.cursor[1])
                    && (aim.cursor[2] - 1.0).abs() <= 0.0001 =>
            {
                (Request::Dig { sequence: 1 }, Stage::Breaking)
            }
            (Stage::PlaceAim, Click::Right, FLOOR, HitFace::Up)
                if aim.exact_plain_stone_selected
                    && (aim.cursor[1] - 1.0).abs() <= 0.0001
                    && (0.41..=0.59).contains(&aim.cursor[2]) =>
            {
                (Request::Place { sequence: 2 }, Stage::Placing)
            }
            _ => return None,
        };
        self.serial = serial;
        self.stage = next;
        self.waiting = Some(Waiting {
            kind,
            ack: false,
            changed_at: None,
        });
        Some(kind)
    }

    /// Independently decoded authoritative normal ACK; duplicate or wrong
    /// sequence is not allowed to qualify another request.
    pub(crate) fn acknowledge(&mut self, anchor: Anchor, sequence: i32) {
        if !self.same_scope(anchor) {
            return;
        }
        let Some(wait) = self.waiting.as_mut() else {
            self.retire();
            return;
        };
        if wait.ack || wait.kind.seq() != sequence {
            self.retire();
            return;
        }
        wait.ack = true;
    }

    /// Require the exact single authoritative target mutation in the newest
    /// receipt. A cached color, disappearance, packed extra cells, or a
    /// predicted state is not an authoritative mutation.
    pub(crate) fn authoritative_change(&mut self, view: View, changes: &[[i32; 3]]) {
        if !self.same_scope(view.anchor) {
            return;
        }
        let Some(wait) = self.waiting.as_mut() else {
            self.retire();
            return;
        };
        if !view.unbundled
            || !view.creative_mode
            || !view.exact_owned_lane
            || view.floor != Tile::Stone
            || self.terrain.checked_add(1) != Some(view.terrain)
            || wait.changed_at.is_some()
            || view.target != wait.kind.material()
            || changes != [TARGET]
        {
            self.retire();
            return;
        }
        self.material = view.target;
        self.terrain = view.terrain;
        wait.changed_at = Some(view.terrain);
    }

    /// Mark only a nonempty successfully drawn, current applied mesh after
    /// both ACK and mutation. An earlier draw or stale stamp is inert.
    pub(crate) fn drawn(&mut self, view: View, actual_current_draw: bool) {
        if !self.same_scope(view.anchor) || !actual_current_draw || view.terrain != self.terrain {
            return;
        }
        if !self.current_view(view) {
            return;
        }
        let Some(wait) = self.waiting else {
            return;
        };
        if !wait.ack || wait.changed_at != Some(view.terrain) {
            return;
        }
        self.waiting = None;
        self.stage = match wait.kind {
            Request::Dig { .. } => Stage::North,
            Request::Place { .. } => Stage::ReblockedWall,
        };
        self.press = None;
    }
}

#[cfg(target_arch = "wasm32")]
impl Stage {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ClosedWall => "closed-wall",
            Self::Retreat => "retreat",
            Self::BreakAim => "break-aim",
            Self::Breaking => "breaking",
            Self::North => "north",
            Self::South => "south",
            Self::PlaceAim => "place-aim",
            Self::Placing => "placing",
            Self::ReblockedWall => "reblocked-wall",
            Self::GameplayVerified => "gameplay-verified",
            Self::Retired => "retired",
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(crate) struct Surface {
    pub view: Option<View>,
    pub trial: Option<Roundtrip>,
    pub retired: bool,
    pub draw: Option<crate::scene_revisions::SceneRevisions>,
    pub click: Option<(Click, u64, Aim)>,
}

#[cfg(target_arch = "wasm32")]
impl Surface {
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.draw = None;
        self.click = None;
        if let Some(trial) = self.trial.as_mut() {
            trial.retire();
        }
    }

    pub(crate) fn current_stage(&self) -> Option<Stage> {
        if self.retired {
            Some(Stage::Retired)
        } else {
            self.trial.as_ref().map(Roundtrip::stage)
        }
    }

    pub(crate) fn valid(&self) -> bool {
        !self.retired && self.current_stage() != Some(Stage::Retired)
    }

    pub(crate) fn input(&self) -> Option<(Direction, u64)> {
        self.trial.as_ref()?.active_direction()
    }

    pub(crate) fn needs_draw(&self, stamp: crate::scene_revisions::SceneRevisions) -> bool {
        self.valid()
            && self.view.is_some()
            && (self.draw != Some(stamp)
                || self
                    .trial
                    .as_ref()
                    .and_then(|trial| trial.waiting)
                    .is_some_and(|wait| wait.ack && wait.changed_at.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANCHOR: Anchor = Anchor {
        epoch: 2,
        correction: 9,
    };
    fn view(terrain: u64, target: Tile) -> View {
        View {
            anchor: ANCHOR,
            terrain,
            target,
            floor: Tile::Stone,
            exact_owned_lane: true,
            creative_mode: true,
            unbundled: true,
        }
    }
    fn pose(z: f32, collided: bool) -> Pose {
        Pose {
            x: 8.5,
            feet_y: 1.0,
            z,
            grounded: true,
            collided,
        }
    }
    fn break_aim() -> Aim {
        Aim {
            block: TARGET,
            face: HitFace::South,
            cursor: [0.5, 0.18, 1.0],
            distance: 3.7,
            yaw: 180.0,
            pitch: 22.0,
            exact_plain_stone_selected: false,
        }
    }
    fn place_aim() -> Aim {
        Aim {
            block: FLOOR,
            face: HitFace::Up,
            cursor: [0.5, 1.0, 0.49],
            distance: 4.4,
            yaw: -180.0,
            pitch: 22.0,
            exact_plain_stone_selected: true,
        }
    }
    fn press(t: &mut Roundtrip, direction: Direction, serial: u64) {
        t.key_down(ANCHOR, direction, serial, true, false, false);
    }
    fn start() -> Roundtrip {
        Roundtrip::new(view(1, Tile::Stone), pose(12.5, false), true).unwrap()
    }
    fn before_break() -> Roundtrip {
        let initial = view(1, Tile::Stone);
        let mut t = start();
        press(&mut t, Direction::Forward, 1);
        t.observe_motion(initial, 1, pose(9.32, true));
        assert_eq!(t.stage(), Stage::Retreat);
        t.key_up(Direction::Forward, true);
        press(&mut t, Direction::Back, 2);
        t.observe_motion(initial, 2, pose(12.48, false));
        assert_eq!(t.stage(), Stage::BreakAim);
        t.key_up(Direction::Back, true);
        t
    }
    fn breaking() -> Roundtrip {
        let mut t = before_break();
        assert_eq!(
            t.request(
                view(1, Tile::Stone),
                3,
                Click::Left,
                true,
                true,
                break_aim()
            ),
            Some(Request::Dig { sequence: 1 })
        );
        t
    }
    fn opened(t: &mut Roundtrip, ack_first: bool) -> View {
        let open = view(2, Tile::Air);
        if ack_first {
            t.acknowledge(ANCHOR, 1);
        }
        t.authoritative_change(open, &[TARGET]);
        if !ack_first {
            t.acknowledge(ANCHOR, 1);
        }
        t.drawn(open, true);
        assert_eq!(t.stage(), Stage::North);
        open
    }

    #[test]
    fn a_matching_owned_nonempty_creative_draw_is_required_to_start() {
        let own = view(1, Tile::Stone);
        assert!(Roundtrip::new(own, pose(12.5, false), false).is_none());
        assert!(Roundtrip::new(
            View {
                creative_mode: false,
                ..own
            },
            pose(12.5, false),
            true
        )
        .is_none());
        assert!(Roundtrip::new(
            View {
                floor: Tile::Unknown,
                ..own
            },
            pose(12.5, false),
            true
        )
        .is_none());
        assert!(Roundtrip::new(own, pose(9.31, true), true).is_none());
        let mut t = start();
        press(&mut t, Direction::Forward, 1);
        t.observe_motion(own, 1, pose(8.5, false));
        assert_eq!(
            t.stage(),
            Stage::Retired,
            "motion through an unmodified solid wall"
        );
    }

    #[test]
    fn full_roundtrip_both_receipt_orders_and_current_owned_draws() {
        for ack_first in [true, false] {
            let mut t = breaking();
            let open = opened(&mut t, ack_first);
            press(&mut t, Direction::Forward, 4);
            t.observe_motion(open, 4, pose(8.50, false));
            t.observe_motion(open, 4, pose(7.65, false));
            assert_eq!(t.stage(), Stage::South);
            t.key_up(Direction::Forward, true);
            press(&mut t, Direction::Back, 5);
            t.observe_motion(open, 5, pose(8.55, false));
            t.observe_motion(open, 5, pose(12.49, false));
            t.key_up(Direction::Back, true);
            assert_eq!(t.stage(), Stage::PlaceAim);
            assert_eq!(
                t.request(open, 6, Click::Right, true, true, place_aim()),
                Some(Request::Place { sequence: 2 })
            );
            let closed = view(3, Tile::Stone);
            if !ack_first {
                t.acknowledge(ANCHOR, 2);
            }
            t.authoritative_change(closed, &[TARGET]);
            if ack_first {
                t.acknowledge(ANCHOR, 2);
            }
            t.drawn(open, true);
            assert_eq!(t.stage(), Stage::Placing, "wrong drawn revision");
            t.drawn(closed, false);
            assert_eq!(t.stage(), Stage::Placing, "no actual draw");
            t.drawn(closed, true);
            assert_eq!(t.stage(), Stage::ReblockedWall);
            press(&mut t, Direction::Forward, 7);
            t.observe_motion(closed, 7, pose(9.32, true));
            assert_eq!(t.stage(), Stage::GameplayVerified);
            assert_eq!(t.active_direction(), None);
            assert_eq!(
                t.request(closed, 8, Click::Left, true, true, break_aim()),
                None
            );
        }
    }

    #[test]
    fn missing_or_stale_ack_mutation_and_draw_do_not_unlock_motion_or_extra_actions() {
        let mut t = breaking();
        let open = view(2, Tile::Air);
        t.authoritative_change(open, &[TARGET]);
        t.drawn(open, true);
        assert_eq!(t.stage(), Stage::Breaking);
        assert_eq!(
            t.request(open, 4, Click::Right, true, true, place_aim()),
            None
        );
        press(&mut t, Direction::Forward, 5);
        assert_eq!(t.active_direction(), None);
        t.acknowledge(ANCHOR, 1);
        assert_eq!(t.stage(), Stage::Breaking, "draw before ACK is not enough");
        t.drawn(view(1, Tile::Stone), true);
        assert_eq!(t.stage(), Stage::Breaking);
        t.drawn(open, true);
        assert_eq!(t.stage(), Stage::North);
        assert_eq!(t.active_direction(), None, "held input must retire");
        t.key_up(Direction::Forward, true);
        press(&mut t, Direction::Forward, 6);
        assert_eq!(t.active_direction(), Some((Direction::Forward, 6)));
    }

    #[test]
    fn conflicting_receipts_bad_epoch_and_unknown_state_are_terminal() {
        let open = view(2, Tile::Air);
        let mut t = breaking();
        t.acknowledge(ANCHOR, 2);
        assert_eq!(t.stage(), Stage::Retired);
        t.acknowledge(ANCHOR, 1);
        t.authoritative_change(open, &[TARGET]);
        t.drawn(open, true);
        assert_eq!(t.stage(), Stage::Retired);

        for (next, changes) in [
            (view(1, Tile::Air), vec![TARGET]),
            (view(2, Tile::Stone), vec![TARGET]),
            (open, vec![TARGET, FLOOR]),
            (open, vec![FLOOR]),
            (
                View {
                    unbundled: false,
                    ..open
                },
                vec![TARGET],
            ),
            (
                View {
                    anchor: Anchor {
                        correction: 10,
                        ..ANCHOR
                    },
                    ..open
                },
                vec![TARGET],
            ),
        ] {
            let mut t = breaking();
            t.authoritative_change(next, &changes);
            assert_eq!(t.stage(), Stage::Retired);
        }
        let mut t = breaking();
        t.acknowledge(ANCHOR, 1);
        t.acknowledge(ANCHOR, 1);
        assert_eq!(t.stage(), Stage::Retired);
        let mut t = start();
        assert!(!t.current_view(View {
            exact_owned_lane: false,
            target: Tile::Unknown,
            ..open
        }));
        assert_eq!(t.stage(), Stage::Retired);
        let mut t = start();
        assert!(!t.current_view(View {
            anchor: Anchor { epoch: 3, ..ANCHOR },
            ..view(1, Tile::Stone)
        }));
        assert_eq!(t.stage(), Stage::Retired);
    }

    #[test]
    fn wrong_gestures_remain_inert_and_exact_aim_or_item_cannot_be_inferred() {
        let initial = view(1, Tile::Stone);
        let mut t = start();
        t.key_down(ANCHOR, Direction::Forward, 1, false, false, false);
        t.observe_motion(initial, 1, pose(9.32, true));
        assert_eq!(t.stage(), Stage::ClosedWall);
        press(&mut t, Direction::Forward, 1);
        press(&mut t, Direction::Left, 2);
        press(&mut t, Direction::Right, 3);
        t.key_up(Direction::Right, true);
        assert_eq!(
            t.active_direction(),
            None,
            "second direction chord retires press"
        );
        t.key_up(Direction::Left, true);
        t.key_down(ANCHOR, Direction::Forward, 3, true, true, false);
        assert_eq!(
            t.active_direction(),
            None,
            "W repeat cannot resurrect interrupted input"
        );
        t.clear_input();
        t.key_down(ANCHOR, Direction::Forward, 4, true, true, false);
        assert_eq!(t.active_direction(), None);

        let mut t = before_break();
        for (click, trusted, actual_draw, aim) in [
            (Click::Left, false, true, break_aim()),
            (Click::Left, true, false, break_aim()),
            (Click::Right, true, true, break_aim()),
            (
                Click::Left,
                true,
                true,
                Aim {
                    face: HitFace::Other,
                    ..break_aim()
                },
            ),
            (
                Click::Left,
                true,
                true,
                Aim {
                    cursor: [0.5, f32::NAN, 1.0],
                    ..break_aim()
                },
            ),
        ] {
            assert_eq!(
                t.request(initial, 3, click, trusted, actual_draw, aim),
                None
            );
            assert_eq!(t.stage(), Stage::BreakAim);
        }

        let mut t = breaking();
        let open = opened(&mut t, true);
        press(&mut t, Direction::Forward, 4);
        t.observe_motion(open, 4, pose(8.5, false));
        t.observe_motion(open, 4, pose(7.65, false));
        t.key_up(Direction::Forward, true);
        press(&mut t, Direction::Back, 5);
        t.observe_motion(open, 5, pose(8.5, false));
        t.observe_motion(open, 5, pose(12.47, false));
        t.key_up(Direction::Back, true);
        let wrong = Aim {
            exact_plain_stone_selected: false,
            ..place_aim()
        };
        assert_eq!(t.request(open, 6, Click::Right, true, true, wrong), None);
        let wrong = Aim {
            cursor: [0.5, 1.0, 0.60],
            ..place_aim()
        };
        assert_eq!(t.request(open, 6, Click::Right, true, true, wrong), None);
        assert_eq!(t.stage(), Stage::PlaceAim);
    }

    #[test]
    fn passage_must_be_fresh_grounded_direction_through_center() {
        let mut t = breaking();
        let open = opened(&mut t, true);
        press(&mut t, Direction::Forward, 4);
        t.observe_motion(open, 4, pose(7.65, false));
        assert_eq!(
            t.stage(),
            Stage::Retired,
            "far-side pose without interior witness"
        );

        let mut t = breaking();
        let open = opened(&mut t, false);
        press(&mut t, Direction::Forward, 4);
        t.observe_motion(open, 4, pose(8.5, false));
        t.clear_input();
        t.key_down(ANCHOR, Direction::Forward, 5, true, true, false);
        t.observe_motion(open, 4, pose(7.65, false));
        assert_eq!(
            t.stage(),
            Stage::North,
            "focus reset cannot stitch across gestures"
        );

        let mut t = breaking();
        let open = opened(&mut t, true);
        press(&mut t, Direction::Forward, 4);
        t.observe_motion(
            open,
            4,
            Pose {
                grounded: false,
                ..pose(8.5, false)
            },
        );
        assert_eq!(t.stage(), Stage::Retired);
    }
}
