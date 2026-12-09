//! Bounded horizontal AABB collision against preview solid shapes.
//! Separate bounded horizontal/vertical sweeps and opt-in fixture lifts for
//! dry slabs and straight oak stair treads. No gravity, jumping or fluid simulation.
use crate::{
    block_shapes::{dry_straight_oak_stair, lookup_block_shape, Aabb, ShapeLookup},
    world::{BlockState, World},
};

const BODY_RADIUS: f32 = 0.30;
pub const EYE_HEIGHT: f32 = 1.62;

impl PlayerStance {
    fn anchor_to_head(self) -> f32 {
        match self {
            Self::Standing => HEAD_ABOVE_EYES,
            Self::Crouching => self.body_height() - EYE_HEIGHT,
        }
    }
}
const HEAD_ABOVE_EYES: f32 = 0.18;
const MAX_AXIS_STEP: f32 = 0.20;
const MAX_MOVE: f32 = 4.0;
const EDGE_EPSILON: f32 = 0.001;
const SAFE_COORDINATE: f32 = 1_000_000.0;

/// Default unscaled 26.2 avatar stances. Mojang 26.2 client SHA-1
/// 2dc72797acbc1b63fc16a11c4ac393605f453754, Avatar.<clinit>:
/// STANDING_DIMENSIONS and Pose.CROUCHING in the POSES map.
/// This is not a pose selector or a movement implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerStance {
    Standing,
    Crouching,
}

impl PlayerStance {
    pub const fn body_height(self) -> f32 {
        match self {
            Self::Standing => 1.8,
            Self::Crouching => 1.5,
        }
    }

    pub const fn eye_height(self) -> f32 {
        match self {
            Self::Standing => 1.62,
            Self::Crouching => 1.27,
        }
    }

    /// Convert an authoritative, unchanged feet anchor for rendering only.
    /// Callers must not use the returned eye as a server feet coordinate.
    pub fn eye_from_feet(self, mut feet: [f64; 3]) -> Option<[f64; 3]> {
        if !valid_feet(feet) {
            return None;
        }
        feet[1] += f64::from(self.eye_height());
        Some(feet)
    }
}

fn valid_feet(feet: [f64; 3]) -> bool {
    feet.into_iter().all(|v| v.is_finite() && v.abs() <= f64::from(SAFE_COORDINATE))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StanceClearance {
    Fits,
    Obstructed,
    Unknown,
    Invalid,
}

/// Test only this stance at an authoritative feet anchor in the projected
/// world. Exact touching is not penetration. Never certify a stance through
/// unloaded cells or states whose collision has not been verified. Body
/// movement, pose requests, world transitions and scaling are separate.
pub fn stance_clearance(
    world: &World,
    feet: [f64; 3],
    stance: PlayerStance,
    loaded: impl FnMut([i32; 3]) -> bool,
) -> StanceClearance {
    stance_clearance_with_tolerance(world, feet, stance, 0.0, loaded)
}

fn stance_clearance_with_tolerance(
    world: &World,
    feet: [f64; 3],
    stance: PlayerStance,
    vertical_tolerance: f64,
    mut loaded: impl FnMut([i32; 3]) -> bool,
) -> StanceClearance {
    use StanceClearance::*;
    if !valid_feet(feet) {
        return Invalid;
    }
    let [x, y, z] = feet;
    let half_width = f64::from(0.6_f32) * 0.5;
    let min = [x - half_width, y + vertical_tolerance, z - half_width];
    let max = [x + half_width, y + f64::from(stance.body_height()) - vertical_tolerance, z + half_width];
    let Some(body) = Aabb::new(min, max) else { return Invalid; };
    let lo = min.map(|v| v.floor() as i32);
    // Upper bound is exclusive so unknown neighbors that only touch a face
    // cannot block this query. At most two cells per X/Z axis and three Y.
    let hi = max.map(|v| v.ceil() as i32 - 1);
    let mut unknown = false;
    for y in lo[1]..=hi[1] {
        for z in lo[2]..=hi[2] {
            for x in lo[0]..=hi[0] {
                let cell = [x, y, z];
                if !loaded(cell) {
                    unknown = true;
                    continue;
                }
                let state = world.block(x, y, z);
                if !crate::terrain_view::is_verified_projected_state(state) {
                    unknown = true;
                    continue;
                }
                if collision_parts(state, cell).into_iter().flatten().any(|shape| body.overlaps(shape)) {
                    return Obstructed;
                }
            }
        }
    }
    if unknown { Unknown } else { Fits }
}


/// Optional known-block preview stance, not vanilla's full pose authority.
/// An unverified space never certifies changing the body dimensions.
pub fn preview_stance(
    world: &World,
    anchor: [f32; 3],
    previous: PlayerStance,
    sneak: bool,
    mut loaded: impl FnMut([i32; 3]) -> bool,
) -> PlayerStance {
    use PlayerStance::*;
    use StanceClearance::*;
    // The legacy network/motion anchor is rounded to f32. Match the existing
    // sweep contact tolerance so a half-block landing stays against its floor.
    let feet = [f64::from(anchor[0]), f64::from(anchor[1] - EYE_HEIGHT), f64::from(anchor[2])];
    let mut clearance = |stance| {
        stance_clearance_with_tolerance(world, feet, stance, f64::from(EDGE_EPSILON), &mut loaded)
    };
    if sneak {
        if clearance(Crouching) == Fits { Crouching } else { previous }
    } else {
        match clearance(Standing) {
            Fits => Standing,
            Obstructed if clearance(Crouching) == Fits => Crouching,
            _ => previous,
        }
    }
}


pub fn move_horizontal(world: &World, eye: [f32; 3], delta: [f32; 2]) -> ([f32; 3], bool) {
    if eye
        .into_iter()
        .any(|v| !v.is_finite() || v.abs() > SAFE_COORDINATE)
        || delta
            .into_iter()
            .any(|v| !v.is_finite() || v.abs() > MAX_MOVE)
    {
        return (eye, true);
    }
    let steps = ((delta[0].abs().max(delta[1].abs()) / MAX_AXIS_STEP).ceil() as u32).max(1);
    let step = [delta[0] / steps as f32, delta[1] / steps as f32];
    let mut position = eye;
    let mut blocked = false;
    for _ in 0..steps {
        for (axis, amount) in [(0, step[0]), (2, step[1])] {
            if amount == 0.0 {
                continue;
            }
            let mut candidate = position;
            candidate[axis] += amount;
            if overlaps(world, candidate) {
                blocked = true;
            } else {
                position = candidate;
            }
        }
    }
    (position, blocked)
}

/// Result of a coverage-aware fixture sweep. Coverage stalls must never be
/// encoded as a physical horizontal collision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HorizontalMove {
    pub eye: [f32; 3],
    pub horizontal_collision: bool,
    pub blocked_by_unknown: bool,
    pub invalid: bool,
}

/// Sweep a bounded horizontal request against verified solid shapes and known
/// terrain. Like the preview's original movement, small interleaved X/Z steps
/// allow sliding; unlike it, each axis clips to the nearest safe contact.
///
/// `loaded` must certify network coverage including the dimension's Y limits.
/// A loaded air cell is clear. An unloaded cell or a loaded state without
/// verified geometry is conservatively non-enterable, but not a solid hit.
pub fn move_horizontal_loaded(
    world: &World,
    eye: [f32; 3],
    delta: [f32; 2],
    loaded: impl FnMut([i32; 3]) -> bool,
) -> HorizontalMove {
    move_horizontal_stance(world, eye, delta, PlayerStance::Standing, loaded)
}

/// Positions retain the standing-equivalent eye anchor even while the body
/// is shorter. They are not the crouched viewing position.
pub fn move_horizontal_stance(
    world: &World,
    eye: [f32; 3],
    delta: [f32; 2],
    stance: PlayerStance,
    mut loaded: impl FnMut([i32; 3]) -> bool,
) -> HorizontalMove {
    let mut out = HorizontalMove {
        eye,
        horizontal_collision: false,
        blocked_by_unknown: false,
        invalid: false,
    };
    if eye.into_iter().any(|v| !v.is_finite() || v.abs() > SAFE_COORDINATE)
        || delta.into_iter().any(|v| !v.is_finite() || v.abs() > MAX_MOVE)
        || (eye[0] + delta[0]).abs() > SAFE_COORDINATE
        || (eye[2] + delta[1]).abs() > SAFE_COORDINATE
    {
        out.invalid = true;
        return out;
    }
    if delta == [0.0; 2] {
        return out;
    }

    let steps = ((delta[0].abs().max(delta[1].abs()) / MAX_AXIS_STEP).ceil() as u32).max(1);
    let step = [delta[0] / steps as f32, delta[1] / steps as f32];
    for _ in 0..steps {
        for (axis, amount) in [(0, step[0]), (2, step[1])] {
            if amount == 0.0 {
                continue;
            }
            let body = horizontal_body(out.eye, stance);
            let min = body.min();
            let max = body.max();
            let current = f64::from(out.eye[axis]);
            let target = out.eye[axis] + amount;
            if target.abs() > SAFE_COORDINATE {
                out.invalid = true;
                return out;
            }
            let travel = f64::from(target) - current;
            if travel == 0.0 {
                continue;
            }
            let forward = travel > 0.0;
            let distance = travel.abs();
            let leading = if forward { max[axis] } else { min[axis] };
            let mut closest = distance;
            let mut hit = None;
            let mut start_unknown = false;
            let mut start_solid = false;
            let mut lower = min.map(|v| v.floor() as i32);
            let mut upper = max.map(|v| v.floor() as i32);
            if forward {
                upper[axis] = (max[axis] + travel).floor() as i32;
            } else {
                lower[axis] = (min[axis] + travel).floor() as i32;
            }
            for y in lower[1]..=upper[1] {
                for z in lower[2]..=upper[2] {
                    for x in lower[0]..=upper[0] {
                        let cell = [x, y, z];
                        for (bounds, reason) in loaded_collision_parts(world, cell, &mut loaded)
                            .into_iter().flatten()
                        {
                            let lo = bounds.min();
                            let hi = bounds.max();
                            if (0..3).any(|other| other != axis &&
                                (lo[other] >= max[other] || hi[other] <= min[other]))
                            {
                                continue;
                            }
                            if body.overlaps(bounds) {
                                match reason {
                                    HorizontalBlocker::Solid => start_solid = true,
                                    HorizontalBlocker::Unknown => start_unknown = true,
                                }
                                continue;
                            }
                            let gap = if forward { lo[axis] - leading } else { leading - hi[axis] };
                            if gap >= 0.0 && (gap < closest ||
                                (gap == closest && hit == Some(HorizontalBlocker::Unknown)
                                    && reason == HorizontalBlocker::Solid))
                            {
                                closest = gap;
                                hit = Some(reason);
                            }
                        }
                    }
                }
            }
            if start_unknown {
                out.blocked_by_unknown = true;
                return out;
            }
            if start_solid {
                out.horizontal_collision = true;
                return out;
            }
            if let Some(reason) = hit {
                match reason {
                    HorizontalBlocker::Solid => out.horizontal_collision = true,
                    HorizontalBlocker::Unknown => out.blocked_by_unknown = true,
                }
                let contact = current + if forward { closest } else { -closest };
                // Prevent conversion back to f32 from rounding into the blocker.
                let mut safe = contact as f32;
                if forward && f64::from(safe) > contact {
                    safe = safe.next_down();
                } else if !forward && f64::from(safe) < contact {
                    safe = safe.next_up();
                }
                out.eye[axis] = safe;
            } else {
                out.eye[axis] = target;
            }
        }
    }
    out
}

/// Try a dry half-slab step in a *standing, not-jumping* fixture frame.
/// The caller owns that input/vertical-mode gate; the solver independently
/// verifies actual floor contact and refuses all uncertain coverage. On
/// failure keep the original movement and its existing collision flags.
pub(crate) fn try_step_half_block(
    world: &World,
    eye: [f32; 3],
    delta: [f32; 2],
    mut loaded: impl FnMut([i32; 3]) -> bool,
) -> Option<HorizontalMove> {
    let mut verified = |cell| verified_movement_cell(world, cell, &mut loaded);
    let (_, landed) = sweep_fixture_half_step(world, eye, delta, &mut verified)?;
    verified_dry_half_slab_support(world, landed.eye, &mut verified).then_some(landed)
}

/// Separately armed preview path for a cardinal walk up the low face and
/// then the riser of an exact dry bottom straight oak stair. This function
/// is one same-frame, grounded lift; it stores no latent movement or stage.
/// Standing, focus and no-jump gates belong to the caller, as for slabs.
pub(crate) fn try_step_dry_oak_stair(
    world: &World,
    eye: [f32; 3],
    delta: [f32; 2],
    mut loaded: impl FnMut([i32; 3]) -> bool,
) -> Option<HorizontalMove> {
    // An arbitrarily small lateral residue from a cardinal camera direction
    // is tolerated (at most one millionth of a block, not a diagonal stride).
    const CARDINAL_RESIDUE: f32 = 0.000_001;
    let axis = match (delta[0].abs() > CARDINAL_RESIDUE, delta[1].abs() > CARDINAL_RESIDUE) {
        (true, false) => 0,
        (false, true) => 2,
        _ => return None,
    };
    let mut verified = |cell| verified_movement_cell(world, cell, &mut loaded);
    let (floor, landed) = sweep_fixture_half_step(world, eye, delta, &mut verified)?;
    verified_dry_oak_stair_support(
        world,
        floor,
        landed.eye,
        axis,
        delta[axis / 2] > 0.0,
        &mut verified,
    ).then_some(landed)
}

fn verified_movement_cell(
    world: &World,
    cell: [i32; 3],
    loaded: &mut impl FnMut([i32; 3]) -> bool,
) -> bool {
    loaded(cell)
        && crate::terrain_view::is_verified_projected_state(world.block(cell[0], cell[1], cell[2]))
}

fn sweep_fixture_half_step(
    world: &World,
    eye: [f32; 3],
    delta: [f32; 2],
    verified: &mut impl FnMut([i32; 3]) -> bool,
) -> Option<([f32; 3], HorizontalMove)> {
    const RISE: f32 = 0.5;
    // At most two interleaved horizontal sweep substeps in this preview.
    const MAX_STEP_TRAVEL: f32 = MAX_AXIS_STEP * 2.0;
    if delta.into_iter().any(|v| !v.is_finite() || v.abs() > MAX_STEP_TRAVEL) {
        return None;
    }

    let baseline = move_horizontal_loaded(world, eye, delta, &mut *verified);
    if baseline.invalid || baseline.blocked_by_unknown || !baseline.horizontal_collision {
        return None;
    }
    let floor = move_vertical(world, eye, -2.0 * EDGE_EPSILON, &mut *verified);
    if floor.contact != VerticalContact::Floor || (floor.eye[1] - eye[1]).abs() > EDGE_EPSILON {
        return None;
    }

    // Raise at the original X/Z through its overhead volume. Destination
    // headroom in isolation cannot certify this lifted path.
    let lifted = move_vertical(world, floor.eye, RISE, &mut *verified);
    if lifted.contact != VerticalContact::Clear {
        return None;
    }
    let retry = move_horizontal_loaded(world, lifted.eye, delta, &mut *verified);
    if retry.invalid || retry.blocked_by_unknown || retry.horizontal_collision {
        return None;
    }
    let distance = |end: [f32; 3]| {
        f64::from(end[0] - eye[0]).hypot(f64::from(end[2] - eye[2]))
    };
    if distance(retry.eye) <= distance(baseline.eye) + f64::from(EDGE_EPSILON) {
        return None;
    }

    let landed = move_vertical(world, retry.eye, -(RISE + EDGE_EPSILON), &mut *verified);
    let rise = landed.eye[1] - floor.eye[1];
    if landed.contact != VerticalContact::Floor || (rise - RISE).abs() > EDGE_EPSILON {
        return None;
    }
    Some((floor.eye, HorizontalMove { eye: landed.eye, ..retry }))
}

fn verified_dry_oak_stair_support(
    world: &World,
    from: [f32; 3],
    to: [f32; 3],
    axis: usize,
    positive: bool,
    loaded: &mut impl FnMut([i32; 3]) -> bool,
) -> bool {
    let source = horizontal_body(from, PlayerStance::Standing);
    let target = horizontal_body(to, PlayerStance::Standing);
    let [min_x, _, min_z] = target.min();
    let [max_x, _, max_z] = target.max();
    let from_feet = f64::from(from[1] - EYE_HEIGHT);
    let to_feet = f64::from(to[1] - EYE_HEIGHT);
    let epsilon = f64::from(EDGE_EPSILON);
    let landing_face = (to_feet * 2.0).round() * 0.5;
    if (to_feet - landing_face).abs() > epsilon || (from_feet - (landing_face - 0.5)).abs() > epsilon {
        return false;
    }
    // If the landing surface is integer Y, it still belongs to the block one
    // below that plane. floor(feet) would inspect the air on the upper tread.
    let stair_y = landing_face.ceil() as i32 - 1;
    let high = landing_face == f64::from(stair_y) + 1.0;
    let mut witnessed = false;
    for z in min_z.floor() as i32..=max_z.ceil() as i32 - 1 {
        for x in min_x.floor() as i32..=max_x.ceil() as i32 - 1 {
            let position = [x, stair_y, z];
            if !loaded(position) {
                return false;
            }
            let state = world.block(x, stair_y, z);
            if state == crate::world::AIR {
                continue;
            }
            // Refuse mixed unsupported support and all top/corner/wet stairs.
            let Some(stair) = dry_straight_oak_stair(state) else { return false; };
            let [base, tread] = stair.boxes();
            if base.min()[1] != 0.0 {
                return false;
            }
            let cuts_nominated_axis = if positive {
                tread.min()[axis] == 0.5 && tread.max()[axis] == 1.0
            } else {
                tread.min()[axis] == 0.0 && tread.max()[axis] == 0.5
            };
            if !cuts_nominated_axis {
                return false;
            }
            let offset = position.map(f64::from);
            let mut low_min = base.min();
            let mut low_max = base.max();
            if positive { low_max[axis] = 0.5; }
            else { low_min[axis] = 0.5; }
            let Some(low) = Aabb::new(low_min, low_max).and_then(|part| part.translated(offset)) else {
                return false;
            };
            let Some(tread) = tread.translated(offset) else { return false; };
            let destination = if high { tread } else { low };
            let in_plane = |body: Aabb, part: Aabb| {
                [0, 2].into_iter().all(|i| {
                    body.max()[i].min(part.max()[i]) - body.min()[i].max(part.min()[i]) > epsilon
                })
            };
            let edge = if positive { destination.min()[axis] } else { destination.max()[axis] };
            let crosses_front = if positive {
                source.max()[axis] <= edge + epsilon && target.max()[axis] > edge + epsilon
            } else {
                source.min()[axis] >= edge - epsilon && target.min()[axis] < edge - epsilon
            };
            if crosses_front && in_plane(target, destination)
                && (!high || in_plane(source, low))
            {
                // Real overlap on the low side of THIS stair before the high
                // lift, not ground beside or behind an otherwise matching box.
                witnessed = true;
            } else {
                return false;
            }
        }
    }
    witnessed
}

fn verified_dry_half_slab_support(
    world: &World,
    eye: [f32; 3],
    loaded: &mut impl FnMut([i32; 3]) -> bool,
) -> bool {
    use crate::block_shapes::SlabHalf;
    let body = horizontal_body(eye, PlayerStance::Standing);
    let [min_x, _, min_z] = body.min();
    let [max_x, _, max_z] = body.max();
    let feet = f64::from(eye[1] - EYE_HEIGHT);
    let y = feet.floor() as i32;
    let epsilon = f64::from(EDGE_EPSILON);
    if (feet - (f64::from(y) + 0.5)).abs() > epsilon {
        return false;
    }
    let mut support = false;
    for z in min_z.floor() as i32..=max_z.ceil() as i32 - 1 {
        for x in min_x.floor() as i32..=max_x.ceil() as i32 - 1 {
            if !loaded([x, y, z]) {
                return false;
            }
            let state = world.block(x, y, z);
            if state == crate::world::AIR {
                continue;
            }
            // Exact dry half-slab support (with optional air beside it) only.
            // Do not infer a valid landing from a fluid or different shape
            // intersecting the footprint, even if one other cell is a slab.
            let ShapeLookup::Solid(shape) = lookup_block_shape(state) else { return false; };
            if !shape.slab.is_some_and(|slab| slab.half == SlabHalf::Bottom && !slab.waterlogged) {
                return false;
            }
            let overlap_x = max_x.min(f64::from(x) + 1.0) - min_x.max(f64::from(x));
            let overlap_z = max_z.min(f64::from(z) + 1.0) - min_z.max(f64::from(z));
            support |= overlap_x > epsilon && overlap_z > epsilon;
        }
    }
    support
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HorizontalBlocker {
    Solid,
    Unknown,
}

fn horizontal_body([x, y, z]: [f32; 3], stance: PlayerStance) -> Aabb {
    let [x, y, z] = [x, y, z].map(f64::from);
    let radius = f64::from(BODY_RADIUS);
    let epsilon = f64::from(EDGE_EPSILON);
    Aabb::new(
        [x - radius, y - f64::from(EYE_HEIGHT) + epsilon, z - radius],
        [x + radius - epsilon, y + f64::from(stance.anchor_to_head()) - epsilon, z + radius - epsilon],
    )
    .expect("bounded, finite horizontal player body")
}

fn loaded_collision_parts(
    world: &World,
    pos: [i32; 3],
    loaded: &mut impl FnMut([i32; 3]) -> bool,
) -> [Option<(Aabb, HorizontalBlocker)>; 2] {
    let [x, y, z] = pos;
    let offset = pos.map(f64::from);
    if loaded(pos) {
        let state = world.block(x, y, z);
        if let Some(stair) = dry_straight_oak_stair(state) {
            return stair.boxes().map(|part| {
                part.translated(offset).map(|bounds| (bounds, HorizontalBlocker::Solid))
            });
        }
        // The projected World still has five legacy synthetic full-block
        // tokens. In particular 5 is projected stone, not raw polished diorite.
        if (1..=crate::terrain_view::PreviewMaterial::Stone as u32).contains(&state) {
            return [solid_bounds(state, pos).map(|b| (b, HorizontalBlocker::Solid)), None];
        }
        match lookup_block_shape(state) {
            ShapeLookup::Empty | ShapeLookup::Water(_) => return [None; 2],
            ShapeLookup::Solid(shape) => {
                let bounds = shape.collision_bounds().and_then(|part| part.translated(offset));
                return [bounds.map(|b| (b, HorizontalBlocker::Solid)), None];
            }
            ShapeLookup::Unverified | ShapeLookup::InvalidState => {}
        }
    }
    let unknown = Aabb::new([0.0; 3], [1.0; 3])
        .and_then(|cell| cell.translated(offset));
    [unknown.map(|b| (b, HorizontalBlocker::Unknown)), None]
}

fn collision_parts(state: BlockState, pos: [i32; 3]) -> [Option<Aabb>; 2] {
    match dry_straight_oak_stair(state) {
        Some(stair) => stair.boxes().map(|part| part.translated(pos.map(f64::from))),
        None => [solid_bounds(state, pos), None],
    }
}


/// Physical bounds for movement. Unknown
/// and invalid non-air states keep the preview's conservative cube fallback.
pub(crate) fn solid_bounds(state: BlockState, block: [i32; 3]) -> Option<Aabb> {
    let local = match lookup_block_shape(state) {
        ShapeLookup::Solid(shape) => shape.collision_bounds()?,
        ShapeLookup::Empty | ShapeLookup::Water(_) => return None,
        ShapeLookup::Unverified | ShapeLookup::InvalidState => Aabb::new([0.0; 3], [1.0; 3])?,
    };
    local.translated(block.map(f64::from))
}

fn overlaps(world: &World, eye: [f32; 3]) -> bool {
    let [x, y, z] = eye.map(f64::from);
    let radius = f64::from(BODY_RADIUS);
    let epsilon = f64::from(EDGE_EPSILON);
    // Retain the old contact tolerance, including floor contact at foot level.
    let min = [x - radius, y - f64::from(EYE_HEIGHT) + epsilon, z - radius];
    let max = [
        x + radius - epsilon,
        y + f64::from(HEAD_ABOVE_EYES) - epsilon,
        z + radius - epsilon,
    ];
    let Some(body) = Aabb::new(min, max) else { return true; };
    let lower = min.map(|v| v.floor() as i32);
    let upper = max.map(|v| v.floor() as i32);
    for wy in lower[1]..=upper[1] {
        for wz in lower[2]..=upper[2] {
            for wx in lower[0]..=upper[0] {
                if collision_parts(world.block(wx, wy, wz), [wx, wy, wz])
                    .into_iter().flatten().any(|bounds| body.overlaps(bounds))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Contact at the end of a single bounded vertical sweep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalContact {
    /// The whole displacement was applied without entering a solid or unknown cell.
    Clear,
    Floor,
    Ceiling,
    /// The sweep would enter terrain the caller cannot vouch for. Eye is unchanged.
    Unloaded,
    /// The starting body was already inside solid geometry. Eye is unchanged.
    Overlapping,
    /// Non-finite or out-of-range input. Eye is unchanged.
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerticalMove {
    pub eye: [f32; 3],
    pub contact: VerticalContact,
}

/// Sweep only vertically, at most four blocks, with no gravity or velocity.
///
/// The coverage callback says whether a block position is known even if its
/// value is air. On a network world it must account for both loaded columns and
/// dimension bounds; `World::block` alone cannot distinguish unknown from air.
/// Hitting an unloaded cell never reports Floor or Ceiling. If a verified solid
/// already stops the body before an unloaded cell, that solid wins.
pub fn move_vertical(
    world: &World,
    eye: [f32; 3],
    delta_y: f32,
    loaded: impl FnMut([i32; 3]) -> bool,
) -> VerticalMove {
    move_vertical_stance(world, eye, delta_y, PlayerStance::Standing, loaded)
}

/// Sweep vertically from the same standing-equivalent motion anchor used by
/// the horizontal solver. Only the top edge changes with stance.
pub fn move_vertical_stance(
    world: &World,
    eye: [f32; 3],
    delta_y: f32,
    stance: PlayerStance,
    mut loaded: impl FnMut([i32; 3]) -> bool,
) -> VerticalMove {
    let stopped = |contact| VerticalMove { eye, contact };
    let target_y = eye[1] + delta_y;
    if eye.into_iter().any(|coord| !coord.is_finite() || coord.abs() > SAFE_COORDINATE)
        || !delta_y.is_finite()
        || delta_y.abs() > MAX_MOVE
        || !target_y.is_finite()
        || target_y.abs() > SAFE_COORDINATE
    {
        return stopped(VerticalContact::Invalid);
    }

    let [x, _, z] = eye.map(f64::from);
    let radius = f64::from(BODY_RADIUS);
    let epsilon = f64::from(EDGE_EPSILON);
    // Compute vertical body edges with the same f32 coordinates used by the
    // caller, so a rounded landing position can be swept again next tick.
    let feet = f64::from(eye[1] - EYE_HEIGHT);
    let head = f64::from(eye[1] + stance.anchor_to_head());
    let min = [x - radius, feet + epsilon, z - radius];
    let max = [x + radius - epsilon, head - epsilon, z + radius - epsilon];
    let Some(body) = Aabb::new(min, max) else {
        return stopped(VerticalContact::Invalid);
    };
    let xs = min[0].floor() as i32..=max[0].floor() as i32;
    let zs = min[2].floor() as i32..=max[2].floor() as i32;

    // Verify the initial body footprint before processing swept contacts.
    for by in min[1].floor() as i32..=max[1].floor() as i32 {
        for bz in zs.clone() {
            for bx in xs.clone() {
                let block = [bx, by, bz];
                if !loaded(block) {
                    return stopped(VerticalContact::Unloaded);
                }
                if collision_parts(world.block(bx, by, bz), block)
                    .into_iter().flatten().any(|solid| body.overlaps(solid))
                {
                    return stopped(VerticalContact::Overlapping);
                }
            }
        }
    }
    if delta_y == 0.0 {
        return stopped(VerticalContact::Clear);
    }

    let moving_up = delta_y > 0.0;
    let edge = if moving_up { head } else { feet };
    let goal = edge + f64::from(delta_y);
    let budget = f64::from(delta_y.abs());
    let mut solid_hit = None::<(f64, f64)>;
    let mut unknown_distance = f64::INFINITY;
    // Include a bordering cell for contact exactly at a grid plane.
    for by in (edge.min(goal).floor() as i32 - 1)..=edge.max(goal).floor() as i32 {
        for bz in zs.clone() {
            for bx in xs.clone() {
                let block = [bx, by, bz];
                if !loaded(block) {
                    // Coverage barriers are never physical floors or ceilings.
                    let surface = f64::from(by) + if moving_up { 0.0 } else { 1.0 };
                    let offset = if moving_up { surface - edge } else { edge - surface };
                    if offset >= -epsilon && offset <= budget {
                        unknown_distance = unknown_distance.min(offset.max(0.0));
                    }
                    continue;
                }
                for shape in collision_parts(world.block(bx, by, bz), block).into_iter().flatten() {
                    let lo = shape.min();
                    let hi = shape.max();
                    if lo[0] >= max[0] || hi[0] <= min[0] || lo[2] >= max[2] || hi[2] <= min[2] {
                        continue;
                    }
                    let surface = if moving_up { lo[1] } else { hi[1] };
                    let offset = if moving_up { surface - edge } else { edge - surface };
                    if offset >= -epsilon && offset <= budget {
                        let distance = offset.max(0.0);
                        if solid_hit.is_none_or(|(best, _)| distance < best) {
                            solid_hit = Some((distance, surface));
                        }
                    }
                }
            }
        }
    }

    if let Some((distance, surface)) = solid_hit {
        // At equal distance both faces touch the player without crossing into
        // the unknown cell, so a known support face may report contact.
        if distance <= unknown_distance {
            let (eye_offset, contact) = if moving_up {
                (-f64::from(stance.anchor_to_head()), VerticalContact::Ceiling)
            } else {
                (f64::from(EYE_HEIGHT), VerticalContact::Floor)
            };
            return VerticalMove { eye: [eye[0], (surface + eye_offset) as f32, eye[2]], contact };
        }
    }
    if unknown_distance.is_finite() {
        return stopped(VerticalContact::Unloaded);
    }
    // A valid bounded request with no contact keeps X/Z exactly unchanged.
    VerticalMove { eye: [eye[0], target_y, eye[2]], contact: VerticalContact::Clear }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_oak_stairs_horizontal_respects_exact_riser_and_open_quadrant() {
        let mut world = World::default();
        let stair = [-2, -2, -3];
        world.set_block(stair[0], stair[1], stair[2], 3978); // east bottom
        let feet = -1.5;
        let hit = move_horizontal_loaded(&world, [-2.5, feet + EYE_HEIGHT, -2.5], [1.5, 0.0], |_| true);
        assert!(hit.horizontal_collision && !hit.blocked_by_unknown);
        assert!((hit.eye[0] - -1.8).abs() < 0.002);
        let unoccupied = [-1.9, -1.45 + EYE_HEIGHT, -3.5];
        let passed = move_horizontal_loaded(&world, unoccupied, [0.0, 2.0], |_| true);
        assert!(!passed.horizontal_collision && !passed.blocked_by_unknown);
        assert!((passed.eye[2] - -1.5).abs() < 0.002);
        let unknown = move_horizontal_loaded(&world, unoccupied, [0.0, 2.0], |cell| cell != stair);
        assert!(unknown.blocked_by_unknown && !unknown.horizontal_collision);
        let occupied = [-1.1, feet + EYE_HEIGHT, -2.5];
        let overlap = move_horizontal_loaded(&world, occupied, [0.1, 0.0], |_| true);
        assert_eq!(overlap.eye, occupied);
        assert!(overlap.horizontal_collision);
        assert_eq!(
            stance_clearance(&world, [-1.9, -1.45, -2.5], PlayerStance::Standing, |_| true),
            StanceClearance::Fits,
        );
        assert_eq!(
            stance_clearance(&world, [-1.1, -1.45, -2.5], PlayerStance::Standing, |_| true),
            StanceClearance::Obstructed,
        );
    }

    #[test]
    fn straight_oak_stairs_vertical_uses_nearest_exact_tread_and_ceiling_with_no_slab_step() {
        let mut world = World::default();
        world.set_block(-2, -2, -3, 3978); // east bottom
        for (x, foot) in [(-1.9, -1.5), (-1.1, -1.0)] {
            let floor = move_vertical(&world, [x, 0.25 + EYE_HEIGHT, -2.5], -2.5, |_| true);
            assert_eq!(floor.contact, VerticalContact::Floor);
            assert!((floor.eye[1] - (foot + EYE_HEIGHT)).abs() < 0.00001);
        }
        let overlap = move_vertical(&world, [-1.1, -1.25 + EYE_HEIGHT, -2.5], 0.5, |_| true);
        assert_eq!(overlap.contact, VerticalContact::Overlapping);
        world.set_block(-2, -2, -3, 3968); // east top
        for (x, head) in [(-1.9, -1.5), (-1.1, -2.0)] {
            let ceiling = move_vertical(&world, [x, -3.0, -2.5], 2.0, |_| true);
            assert_eq!(ceiling.contact, VerticalContact::Ceiling);
            assert!((ceiling.eye[1] - (head - HEAD_ABOVE_EYES)).abs() < 0.00001);
        }

        let mut world = step_floor();
        world.set_block(1, 1, 0, 3978);
        let start = [0.65, 1.0 + EYE_HEIGHT, 0.5];
        let delta = [0.2, 0.0];
        assert!(move_horizontal_loaded(&world, start, delta, |_| true).horizontal_collision);
        assert!(try_step_half_block(&world, start, delta, |_| true).is_none());
    }

    #[test]
    fn opt_in_stair_step_climbs_two_exact_treads_in_order_without_skipping() {
        let mut world = step_floor();
        world.set_block(1, 1, 0, 3978); // east bottom straight dry
        world.set_block(2, 1, 0, STEP_STONE); // level plateau at the upper tread
        let eye = [0.65, 1.0 + EYE_HEIGHT, 0.5];
        let delta = [0.2, 0.0];
        assert!(move_horizontal_loaded(&world, eye, delta, |_| true).horizontal_collision);
        assert!(try_step_dry_oak_stair(&world, eye, [0.6, 0.0], |_| true).is_none());
        let first = try_step_dry_oak_stair(&world, eye, delta, |_| true).unwrap();
        assert!((first.eye[1] - (1.5 + EYE_HEIGHT)).abs() < 0.00001);
        assert!(!first.horizontal_collision && !first.blocked_by_unknown && !first.invalid);
        assert!((first.eye[0] - 0.85).abs() < 0.00001);
        assert!(try_step_half_block(&world, eye, delta, |_| true).is_none());

        // In-between level movement can advance on the low tread without
        // claiming a lift. Then a separate, farther frame meets the riser.
        assert!(try_step_dry_oak_stair(&world, first.eye, delta, |_| true).is_none());
        let low = move_horizontal_loaded(&world, first.eye, delta, |_| true);
        assert!(!low.horizontal_collision);
        let baseline = move_horizontal_loaded(&world, low.eye, delta, |_| true);
        assert!(baseline.horizontal_collision);
        // A top slab above this cell leaves standing clearance on the lower
        // tread, but becomes a real ceiling during the second lift.
        world.set_block(1, 3, 0, 13_331);
        assert_eq!(
            stance_clearance(&world, [f64::from(low.eye[0]), 1.5, f64::from(low.eye[2])], PlayerStance::Standing, |_| true),
            StanceClearance::Fits,
        );
        assert!(try_step_dry_oak_stair(&world, low.eye, delta, |_| true).is_none());
        world.set_block(1, 3, 0, crate::world::AIR);
        let second = try_step_dry_oak_stair(&world, low.eye, delta, |_| true).unwrap();
        assert!((second.eye[1] - (2.0 + EYE_HEIGHT)).abs() < 0.00001);
        assert!(second.eye[0] > baseline.eye[0] + 0.01);
        assert!(!second.horizontal_collision && !second.blocked_by_unknown && !second.invalid);
        assert!(try_step_half_block(&world, low.eye, delta, |_| true).is_none());
        assert!(try_step_dry_oak_stair(&world, second.eye, delta, |_| true).is_none());
        let plateau = move_horizontal_loaded(&world, second.eye, [1.0, 0.0], |_| true);
        assert!(!plateau.horizontal_collision);
        assert_eq!(plateau.eye[1], second.eye[1]);
    }

    #[test]
    fn opt_in_stair_step_handles_true_north_motion_and_negative_integer_top_support() {
        let mut world = World::default();
        for z in -4..=0 {
            for x in -3..=-1 {
                world.set_block(x, -3, z, STEP_STONE);
            }
        }
        world.set_block(-2, -2, -3, 3918); // north bottom
        let eye = [-1.5, -2.0 + EYE_HEIGHT, -1.65];
        let north = [0.0, -0.2];
        let low = try_step_dry_oak_stair(&world, eye, north, |_| true).unwrap();
        assert!((low.eye[1] - (-1.5 + EYE_HEIGHT)).abs() < 0.00001);
        let along = move_horizontal_loaded(&world, low.eye, north, |_| true);
        assert!(!along.horizontal_collision);
        let up = try_step_dry_oak_stair(&world, along.eye, north, |_| true).unwrap();
        assert!((up.eye[1] - (-1.0 + EYE_HEIGHT)).abs() < 0.00001);
        assert!((up.eye[2] - -2.25).abs() < 0.00001);
        assert_eq!(up.eye[0], eye[0]);
        assert_eq!(try_step_dry_oak_stair(&world, along.eye, north, |p| p != [-2, -2, -3]), None);
    }

    #[test]
    fn opt_in_stair_step_also_certifies_south_and_west_cardinal_stairs() {
        for (raw, at, start, delta) in [
            (3938, [0, 1, 1], [0.5, 1.0 + EYE_HEIGHT, 0.65], [0.0, 0.2]),
            (3958, [1, 1, 0], [2.35, 1.0 + EYE_HEIGHT, 0.5], [-0.2, 0.0]),
        ] {
            let mut world = step_floor();
            world.set_block(at[0], at[1], at[2], raw);
            let low = try_step_dry_oak_stair(&world, start, delta, |_| true).unwrap();
            let next = move_horizontal_loaded(&world, low.eye, delta, |_| true);
            assert!(!next.horizontal_collision);
            let high = try_step_dry_oak_stair(&world, next.eye, delta, |_| true).unwrap();
            assert!((low.eye[1] - (1.5 + EYE_HEIGHT)).abs() < 0.00001);
            assert!((high.eye[1] - (2.0 + EYE_HEIGHT)).abs() < 0.00001);
            assert!(try_step_dry_oak_stair(&world, high.eye, delta, |_| true).is_none());
        }
    }

    #[test]
    fn opt_in_stair_step_rejects_wrong_face_diagonal_coverage_airborne_and_unverified_states() {
        let mut world = step_floor();
        let east = [0.2, 0.0];
        let from = [0.65, 1.0 + EYE_HEIGHT, 0.5];
        world.set_block(1, 1, 0, 3978);
        let back = [2.35, from[1], 0.5];
        let side = [1.15, from[1], -0.35];
        assert!(move_horizontal_loaded(&world, back, [-0.2, 0.0], |_| true).horizontal_collision);
        assert!(move_horizontal_loaded(&world, side, [0.0, 0.2], |_| true).horizontal_collision);
        assert!(try_step_dry_oak_stair(&world, back, [-0.2, 0.0], |_| true).is_none());
        assert!(try_step_dry_oak_stair(&world, side, [0.0, 0.2], |_| true).is_none());
        assert!(try_step_dry_oak_stair(&world, from, [0.2, 0.05], |_| true).is_none());
        assert!(try_step_dry_oak_stair(&world, [from[0], from[1] + 0.0625, from[2]], east, |_| true).is_none());
        for missing in [[0, 0, 0], [0, 3, 0], [1, 1, 0], [1, 3, 0]] {
            assert!(try_step_dry_oak_stair(&world, from, east, |cell| cell != missing).is_none(), "{missing:?}");
        }
        for ceiling in [[0, 3, 0], [1, 3, 0]] {
            world.set_block(ceiling[0], ceiling[1], ceiling[2], STEP_STONE);
            assert!(try_step_dry_oak_stair(&world, from, east, |_| true).is_none(), "{ceiling:?}");
            world.set_block(ceiling[0], ceiling[1], ceiling[2], crate::world::AIR);
        }
        for raw in [STEP_STONE, 3968, 3977, 3980, 13_399] {
            world.set_block(1, 1, 0, raw);
            assert!(try_step_dry_oak_stair(&world, from, east, |_| true).is_none(), "raw {raw}");
        }
        world.set_block(1, 1, 0, crate::terrain_view::UNVERIFIED_STATE_TAG | 3978);
        assert!(try_step_dry_oak_stair(&world, from, east, |_| true).is_none());
    }

    const STEP_STONE: u32 = crate::terrain_view::PreviewMaterial::Stone as u32;

    fn step_floor() -> World {
        let mut world = World::default();
        for x in -3..=3 {
            for z in -3..=3 {
                world.set_block(x, 0, z, STEP_STONE);
            }
        }
        world
    }

    #[test]
    fn opt_in_half_step_advances_grounded_dry_slab_on_both_axes_and_negative_cells() {
        for (eye, delta, cell, raw) in [
            ([0.65, 1.0 + EYE_HEIGHT, 0.5], [0.2, 0.0], [1, 1, 0], 13_399),
            ([-0.65, 1.0 + EYE_HEIGHT, -0.5], [-0.2, 0.0], [-2, 1, -1], 13_333),
            ([-0.5, 1.0 + EYE_HEIGHT, 0.65], [0.0, 0.2], [-1, 1, 1], 13_399),
            ([0.65, 1.0 + EYE_HEIGHT, 0.65], [0.2, 0.2], [1, 1, 1], 13_333),
        ] {
            let mut world = step_floor();
            world.set_block(cell[0], cell[1], cell[2], raw);
            let ordinary = move_horizontal_loaded(&world, eye, delta, |_| true);
            assert!(ordinary.horizontal_collision && !ordinary.blocked_by_unknown);
            let step = try_step_half_block(&world, eye, delta, |_| true).unwrap();
            assert!(!step.horizontal_collision && !step.blocked_by_unknown && !step.invalid);
            assert!((step.eye[1] - (1.5 + EYE_HEIGHT)).abs() < 0.00001);
            assert!((step.eye[0] - (eye[0] + delta[0])).abs() < 0.00001);
            assert!((step.eye[2] - (eye[2] + delta[1])).abs() < 0.00001);
        }
    }

    #[test]
    fn opt_in_half_step_requires_floor_lift_destination_headroom_and_dry_half_height() {
        let eye = [0.65, 1.0 + EYE_HEIGHT, 0.5];
        let delta = [0.2, 0.0];
        let mut world = step_floor();
        world.set_block(1, 1, 0, 13_399);
        for missing in [[0, 0, 0], [0, 3, 0], [1, 3, 0], [1, 1, 0]] {
            assert_eq!(try_step_half_block(&world, eye, delta, |cell| cell != missing), None, "{missing:?}");
        }
        for ceiling in [[0, 3, 0], [1, 3, 0]] {
            world.set_block(ceiling[0], ceiling[1], ceiling[2], STEP_STONE);
            assert_eq!(try_step_half_block(&world, eye, delta, |_| true), None, "{ceiling:?}");
            world.set_block(ceiling[0], ceiling[1], ceiling[2], crate::world::AIR);
        }
        let airborne = [eye[0], eye[1] + 0.0625, eye[2]];
        assert!(move_horizontal_loaded(&world, airborne, delta, |_| true).horizontal_collision);
        assert_eq!(try_step_half_block(&world, airborne, delta, |_| true), None);
        for incompatible in [STEP_STONE, 13_397, 13_398, 13_400, 6922] {
            world.set_block(1, 1, 0, incompatible);
            assert_eq!(try_step_half_block(&world, eye, delta, |_| true), None, "{incompatible}");
        }
        world.set_block(1, 1, 0, 13_399);
        assert_eq!(try_step_half_block(&world, eye, [0.4 + EDGE_EPSILON, 0.0], |_| true), None);
        assert_eq!(try_step_half_block(&world, eye, [f32::NAN, 0.0], |_| true), None);
    }

    #[test]
    fn opt_in_half_step_never_cuts_a_diagonal_solid_corner_or_returns_ordinary_air_motion() {
        let eye = [0.65, 1.0 + EYE_HEIGHT, 0.65];
        let delta = [0.2, 0.2];
        let mut world = step_floor();
        assert_eq!(try_step_half_block(&world, eye, delta, |_| true), None);
        world.set_block(1, 1, 1, 13_399);
        world.set_block(1, 1, 0, STEP_STONE);
        assert!(move_horizontal_loaded(&world, eye, delta, |_| true).horizontal_collision);
        assert_eq!(try_step_half_block(&world, eye, delta, |_| true), None);

        // Unverified source material may conservatively stop baseline motion,
        // but is never treated as a verified support or an auto-step trigger.
        world.set_block(1, 1, 0, crate::terrain_view::UNVERIFIED_STATE_TAG | 200);
        assert!(move_horizontal_loaded(&world, eye, delta, |_| true).blocked_by_unknown);
        assert_eq!(try_step_half_block(&world, eye, delta, |_| true), None);
    }

    #[test]
    fn projected_stone_is_physical_collision_not_residency_failure() {
        let mut world = World::default();
        world.set_block(0, 1, 0, crate::terrain_view::PreviewMaterial::Stone as u32);
        let hit = move_horizontal_loaded(&world, [0.5, 1.0 + EYE_HEIGHT, 2.5], [0.0, -3.0], |_| true);
        assert!(hit.horizontal_collision);
        assert!(!hit.blocked_by_unknown);
        assert!((hit.eye[2] - 1.3).abs() < 0.002);
    }

    #[test]
    fn crouch_sweep_enters_low_gap_without_changing_the_motion_anchor() {
        let mut world = World::default();
        // A full cube at y=2 leaves 1.5 blocks above feet on a half slab.
        world.set_block(1, 2, 0, 1);
        let anchor = [0.5, 0.5 + EYE_HEIGHT, 0.5];
        let stand = move_horizontal_loaded(&world, anchor, [1.0, 0.0], |_| true);
        assert!(stand.horizontal_collision);
        assert!((stand.eye[0] - 0.7).abs() < 0.002);
        let crouch = move_horizontal_stance(
            &world, anchor, [1.0, 0.0], PlayerStance::Crouching, |_| true,
        );
        assert!((crouch.eye[0] - 1.5).abs() < 0.00001);
        assert_eq!(crouch.eye[1..], anchor[1..]);
        assert!(!crouch.horizontal_collision);
        let unknown = move_horizontal_stance(
            &world, anchor, [1.0, 0.0], PlayerStance::Crouching, |[x, _, _]| x == 0,
        );
        assert!(unknown.blocked_by_unknown);
        assert!(!unknown.horizontal_collision);
    }

    #[test]
    fn crouch_ceiling_changes_head_contact_but_not_landing_height() {
        let mut world = World::default();
        world.set_block(0, -1, 0, 1);
        world.set_block(0, 2, 0, 1);
        let anchor = [0.5, EYE_HEIGHT, 0.5];
        let standing = move_vertical(&world, anchor, 0.75, |_| true);
        let crouched = move_vertical_stance(&world, anchor, 0.75, PlayerStance::Crouching, |_| true);
        assert_eq!(standing.contact, VerticalContact::Ceiling);
        assert_eq!(crouched.contact, VerticalContact::Ceiling);
        assert!((standing.eye[1] - EYE_HEIGHT - 0.2).abs() < 0.00001);
        assert!((crouched.eye[1] - EYE_HEIGHT - 0.5).abs() < 0.00001);
        let landed = move_vertical_stance(
            &world, crouched.eye, -1.0, PlayerStance::Crouching, |_| true,
        );
        assert_eq!(landed, VerticalMove { eye: anchor, contact: VerticalContact::Floor });
    }

    #[test]
    fn preview_stance_releases_only_into_known_clearance() {
        use PlayerStance::*;
        let mut world = World::default();
        world.set_block(1, 2, 0, 1);
        let open = [0.5, 0.5 + EYE_HEIGHT, 0.5];
        let low = [1.5, open[1], 0.5];
        assert_eq!(preview_stance(&world, open, Standing, true, |_| true), Crouching);
        assert_eq!(preview_stance(&world, low, Crouching, false, |_| true), Crouching);
        assert_eq!(preview_stance(&world, low, Standing, false, |_| true), Crouching);
        assert_eq!(preview_stance(&world, open, Crouching, false, |_| true), Standing);
        assert_eq!(preview_stance(&world, open, Crouching, false, |[_, y, _]| y != 2), Crouching);
        assert_eq!(preview_stance(&world, open, Standing, true, |_| false), Standing);
    }

    #[test]
    fn exact_low_ceiling_prevents_standing_but_crouch_fits_without_moving_feet() {
        let mut world = World::default();
        world.set_block(0, 1, 0, 13_331);
        world.set_block(0, -1, 0, 5);
        let feet = [0.5, 0.0, 0.5];
        let loaded_above_floor = |[_, y, _]: [i32; 3]| y >= 0;
        assert_eq!(stance_clearance(&world, feet, PlayerStance::Crouching, loaded_above_floor), StanceClearance::Fits);
        assert_eq!(stance_clearance(&world, feet, PlayerStance::Standing, loaded_above_floor), StanceClearance::Obstructed);
        assert_eq!(PlayerStance::Standing.eye_from_feet(feet), Some([0.5, f64::from(1.62_f32), 0.5]));
        assert_eq!(PlayerStance::Crouching.eye_from_feet(feet), Some([0.5, f64::from(1.27_f32), 0.5]));
        assert_eq!(stance_clearance(&world, [0.5, 0.001, 0.5], PlayerStance::Crouching, |_| true), StanceClearance::Obstructed);
        world.set_block(0, 1, 0, 0);
        assert_eq!(stance_clearance(&world, feet, PlayerStance::Standing, loaded_above_floor), StanceClearance::Fits);
        let server_feet = [-2.5, -17.25, 3.75];
        for stance in [PlayerStance::Standing, PlayerStance::Crouching] {
            let eye = stance.eye_from_feet(server_feet).unwrap();
            assert_eq!([eye[0], eye[1] - f64::from(stance.eye_height()), eye[2]], server_feet);
        }
    }

    #[test]
    fn stance_clearance_never_certifies_unknown_coverage_or_unverified_blocks() {
        let mut world = World::default();
        let feet = [0.1, 0.0, 0.5];
        assert_eq!(stance_clearance(&world, feet, PlayerStance::Crouching, |[x, _, _]| x >= 0), StanceClearance::Unknown);
        assert_eq!(stance_clearance(&world, feet, PlayerStance::Crouching, |_| true), StanceClearance::Fits);
        world.set_block(-1, 1, 0, 0x8000 | 86);
        assert_eq!(stance_clearance(&world, feet, PlayerStance::Standing, |_| true), StanceClearance::Unknown);
        assert_eq!(stance_clearance(&world, [0.0, f64::NAN, 0.0], PlayerStance::Standing, |_| panic!("invalid pose reads no world")), StanceClearance::Invalid);
        assert_eq!(PlayerStance::Standing.eye_from_feet([0.0, f64::INFINITY, 0.0]), None);
    }


    #[test]
    fn refuses_tunneling_and_slides_along_the_wall() {
        let mut world = World::default();
        for x in -2..=5 {
            world.set_block(x, 0, 0, 1);
            world.set_block(x, 1, 0, 1);
        }
        let (position, blocked) = move_horizontal(&world, [0.5, EYE_HEIGHT, 2.5], [2.0, -4.0]);
        assert!(blocked);
        assert!((position[0] - 2.5).abs() < 0.001);
        assert!((1.29..1.50).contains(&position[2]));
    }

    #[test]
    fn floor_contact_does_not_block_and_negative_coords_are_euclidean() {
        let mut world = World::default();
        world.set_block(-2, -2, -2, 1);
        for y in [-1, 0] {
            world.set_block(-2, y, -3, 1);
        }
        let eye = [-1.5, -1.0 + EYE_HEIGHT, -1.5];
        let (position, blocked) = move_horizontal(&world, eye, [0.0, -1.5]);
        assert!(blocked);
        assert!(position[2] > -2.72 && position[2] < -1.6);
        assert_eq!(move_horizontal(&world, eye, [5.0, 0.0]), (eye, true));
    }

    #[test]
    fn lower_slab_allows_existing_half_height_but_does_not_auto_step() {
        let mut world = World::default();
        for state in [13_332, 13_333, 13_398, 13_399] {
            world.set_block(1, 0, 0, state);
            let from_floor = [0.5, EYE_HEIGHT, 0.5];
            let (stopped, blocked) = move_horizontal(&world, from_floor, [1.0, 0.0]);
            assert!(blocked);
            assert!(stopped[0] < 0.71);
            assert_eq!(stopped[1], from_floor[1], "no automatic step climbing");

            let half_height = [0.5, EYE_HEIGHT + 0.5, 0.5];
            let (clear, blocked) = move_horizontal(&world, half_height, [1.0, 0.0]);
            assert!(!blocked);
            assert!((clear[0] - 1.5).abs() < 0.001);
            assert_eq!(clear[1], half_height[1]);
        }
    }

    #[test]
    fn top_slab_leaves_head_clearance_and_double_or_unknown_is_solid() {
        let mut world = World::default();
        let under_top = [0.5, 2.5 - HEAD_ABOVE_EYES, 0.5];
        for (state, expect_blocked) in [
            (13_330, false), // wet top
            (13_331, false), // dry top
            (13_333, true),  // bottom
            (13_335, true),  // double
            (200, true),     // unverified shape
            (u32::MAX, true),
        ] {
            world.set_block(1, 2, 0, state);
            let (end, blocked) = move_horizontal(&world, under_top, [1.0, 0.0]);
            assert_eq!(blocked, expect_blocked, "state {state}");
            assert_eq!(end[1], under_top[1]);
        }
    }

    fn expected_eye(surface: f32, contact: VerticalContact) -> f32 {
        match contact {
            VerticalContact::Floor => surface + EYE_HEIGHT,
            VerticalContact::Ceiling => surface - HEAD_ABOVE_EYES,
            _ => unreachable!(),
        }
    }

    #[test]
    fn vertical_sweep_lands_on_actual_slab_tops_and_stays_supported() {
        let mut world = World::default();
        let eye = [-1.5, 2.7, -1.5];
        for (state, surface) in [
            (13_332, -0.5), (13_333, -0.5), (13_398, -0.5), (13_399, -0.5),
            (13_330, 0.0), (13_331, 0.0), (13_400, 0.0), (1, 0.0), (u32::MAX, 0.0),
        ] {
            world.set_block(-2, -1, -2, state);
            let result = move_vertical(&world, eye, -4.0, |_| true);
            assert_eq!(result.contact, VerticalContact::Floor, "state {state}");
            assert_eq!(result.eye, [-1.5, expected_eye(surface, VerticalContact::Floor), -1.5]);
            assert_eq!(move_vertical(&world, result.eye, -0.01, |_| true), result);
            assert_eq!(move_vertical(&world, result.eye, 0.25, |_| true).contact, VerticalContact::Clear);
        }
    }

    #[test]
    fn swept_head_hits_undersides_without_tunneling_and_can_move_away() {
        let mut world = World::default();
        let eye = [0.5, EYE_HEIGHT, 0.5];
        for (state, underside) in [(13_396, 3.5), (13_397, 3.5), (13_398, 3.0), (13_401, 3.0)] {
            world.set_block(0, 3, 0, state);
            let result = move_vertical(&world, eye, 4.0, |_| true);
            assert_eq!(result.contact, VerticalContact::Ceiling);
            assert_eq!(result.eye[1], expected_eye(underside, VerticalContact::Ceiling));
            assert_eq!(move_vertical(&world, result.eye, 0.02, |_| true), result);
            assert_eq!(move_vertical(&world, result.eye, -0.25, |_| true).contact, VerticalContact::Clear);
        }
    }

    #[test]
    fn unloaded_cells_stop_without_grounding_unless_known_support_is_closer() {
        let mut world = World::default();
        let eye = [0.5, EYE_HEIGHT + 1.0, 0.5];
        let loaded = |[_, y, _]: [i32; 3]| y >= 0;
        assert_eq!(move_vertical(&world, eye, -4.0, loaded), VerticalMove { eye, contact: VerticalContact::Unloaded });
        assert_eq!(move_vertical(&world, eye, -0.25, loaded).contact, VerticalContact::Clear);
        world.set_block(0, -1, 0, 1); // stale voxel outside trusted coverage
        assert_eq!(move_vertical(&world, eye, -4.0, loaded).contact, VerticalContact::Unloaded);
        world.set_block(0, 0, 0, 13_333);
        assert_eq!(move_vertical(&world, eye, -4.0, loaded), VerticalMove {
            eye: [0.5, 0.5 + EYE_HEIGHT, 0.5],
            contact: VerticalContact::Floor,
        });
        assert_eq!(move_vertical(&world, eye, 0.0, |_| false).contact, VerticalContact::Unloaded);

        // Part of the player's footprint enters a neighboring unloaded column.
        let seam = [15.9, EYE_HEIGHT + 1.0, 0.5];
        assert_eq!(move_vertical(&world, seam, -0.25, |[x, _, _]| x < 16),
            VerticalMove { eye: seam, contact: VerticalContact::Unloaded });
    }

    #[test]
    fn rejects_nonfinite_oversized_and_initially_overlapping_movement() {
        let mut world = World::default();
        let eye = [0.5, 2.0, 0.5];
        for delta in [f32::NAN, f32::INFINITY, 4.1] {
            assert_eq!(move_vertical(&world, eye, delta, |_| panic!("invalid must not read terrain")),
                VerticalMove { eye, contact: VerticalContact::Invalid });
        }
        let limit = [0.5, SAFE_COORDINATE, 0.5];
        assert_eq!(move_vertical(&world, limit, 1.0, |_| true).contact, VerticalContact::Invalid);
        world.set_block(0, 1, 0, 1);
        assert_eq!(move_vertical(&world, eye, 1.0, |_| true),
            VerticalMove { eye, contact: VerticalContact::Overlapping });
    }

    #[test]
    fn loaded_air_is_clear_but_unloaded_holes_block_only_coverage() {
        let mut world = World::default();
        let eye = [14.5, EYE_HEIGHT, 0.5];
        let delta = [3.0, 2.0];
        let open = move_horizontal_loaded(&world, eye, delta, |_| true);
        assert!((open.eye[0] - 17.5).abs() < 0.001);
        assert!(!open.horizontal_collision && !open.blocked_by_unknown);

        world.set_block(16, 0, 0, 1); // untrusted stale data in the missing column
        let blocked = move_horizontal_loaded(&world, eye, delta, |[x, _, _]| x < 16);
        assert!((blocked.eye[0] - 15.701).abs() < 0.001);
        assert!((blocked.eye[2] - 2.5).abs() < 0.001, "orthogonal axis should slide");
        assert_eq!(blocked.eye[1], eye[1]);
        assert!(blocked.blocked_by_unknown && !blocked.horizontal_collision && !blocked.invalid);
        let repeat = move_horizontal_loaded(&world, blocked.eye, [0.2, 0.0], |[x, _, _]| x < 16);
        assert_eq!(repeat.eye, blocked.eye);
        assert!(repeat.blocked_by_unknown && !repeat.horizontal_collision);

        // Cross the same kind of boundary on the negative side without treating
        // floor/column dividers as truncation toward zero.
        let negative = move_horizontal_loaded(&world, [-14.5, EYE_HEIGHT, -0.5], [-3.0, -2.0], |[x, _, _]| x >= -16);
        assert!((negative.eye[0] + 15.70).abs() < 0.001);
        assert!((negative.eye[2] + 2.5).abs() < 0.001);
        assert!(negative.blocked_by_unknown && !negative.horizontal_collision);
    }

    #[test]
    fn nearest_verified_blocker_wins_and_represents_only_real_collision() {
        let mut world = World::default();
        let eye = [13.5, EYE_HEIGHT, 0.5];
        world.set_block(15, 0, 0, 1);
        let before_hole = move_horizontal_loaded(&world, eye, [4.0, 0.0], |[x, _, _]| x < 16);
        assert!((before_hole.eye[0] - 14.701).abs() < 0.001);
        assert!(before_hole.horizontal_collision && !before_hole.blocked_by_unknown);

        // A registry-valid but unverified state has no claim to a verified
        // collision shape. It prevents entry without wire collision flags.
        world.set_block(15, 0, 0, 200);
        let unknown_shape = move_horizontal_loaded(&world, eye, [4.0, 0.0], |_| true);
        assert_eq!(unknown_shape.eye, before_hole.eye);
        assert!(unknown_shape.blocked_by_unknown && !unknown_shape.horizontal_collision);
        assert!(move_horizontal(&world, eye, [4.0, 0.0]).1, "legacy policy stays unchanged");
    }

    #[test]
    fn loaded_slab_solids_clip_only_their_occupied_half() {
        let mut world = World::default();
        for state in [13_332, 13_333, 13_398, 13_399] {
            world.set_block(1, 0, 0, state);
            let floor = move_horizontal_loaded(&world, [0.5, EYE_HEIGHT, 0.5], [2.0, 0.0], |_| true);
            assert!((floor.eye[0] - 0.701).abs() < 0.001);
            assert!(floor.horizontal_collision && !floor.blocked_by_unknown);
            let raised = move_horizontal_loaded(&world, [0.5, EYE_HEIGHT + 0.5, 0.5], [2.0, 0.0], |_| true);
            assert!((raised.eye[0] - 2.5).abs() < 0.001);
            assert!(!raised.horizontal_collision && !raised.blocked_by_unknown);
        }
        assert!(move_horizontal_loaded(&world, [0.5, EYE_HEIGHT, 0.5], [5.0, 0.0], |_| panic!("invalid"))
            .invalid);
    }
    #[test]
    fn vertical_sweep_lands_on_verified_farmland_and_path_tops() {
        for state in [5_319, 5_326, 14_815] {
            let mut world = World::default();
            world.set_block(-2, -1, -2, state);
            let moved = move_vertical(&world, [-1.5, 2.0, -1.5], -1.5, |_| true);
            assert_eq!(moved.contact, VerticalContact::Floor);
            assert!((moved.eye[1] - (EYE_HEIGHT - 0.0625)).abs() < 0.001);
            let bounds = solid_bounds(state, [-2, -1, -2]).unwrap();
            assert_eq!(bounds.max()[1], -0.0625);
        }
    }

    #[test]
    fn snow_first_layer_does_not_act_as_floor_but_eighth_layer_stops_at_fourteen_sixteenths() {
        let mut world = World::default();
        let snow = [-2, -1, -2];
        world.set_block(-2, -2, -2, 5);
        world.set_block(-2, -1, -2, 6_919);
        assert_eq!(solid_bounds(6_919, snow), None);
        assert!(loaded_collision_parts(&world, snow, &mut |_| true).into_iter().all(|p| p.is_none()));
        let bottom = move_vertical(&world, [-1.5, 2.0, -1.5], -2.0, |_| true);
        assert_eq!(bottom.contact, VerticalContact::Floor);
        assert!((bottom.eye[1] - (EYE_HEIGHT - 1.0)).abs() < 0.001);

        world.set_block(-2, -1, -2, 6_926);
        let rest = move_vertical(&world, [-1.5, 2.0, -1.5], -2.0, |_| true);
        assert_eq!(rest.contact, VerticalContact::Floor);
        assert!((rest.eye[1] - (EYE_HEIGHT - 0.125)).abs() < 0.001);
    }

    #[test]
    fn oak_door_center_is_passable_only_after_both_halves_are_open() {
        let mut world = World::default();
        let walk = |world: &World, x| move_horizontal_loaded(world, [x, EYE_HEIGHT, 2.5], [0.0, -3.0], |_| true);
        for (lower, upper) in [(5_666, 5_658), (5_664, 5_658), (5_666, 5_656)] {
            world.set_block(0, 0, 0, lower);
            world.set_block(0, 1, 0, upper);
            let result = walk(&world, 0.5);
            assert!(result.horizontal_collision && !result.blocked_by_unknown, "{lower}/{upper}");
            assert!((result.eye[2] - 1.3).abs() < 0.002);
        }
        world.set_block(0, 0, 0, 5_664);
        world.set_block(0, 1, 0, 5_656);
        let through = walk(&world, 0.5);
        assert!(!through.horizontal_collision && !through.blocked_by_unknown);
        assert!((through.eye[2] + 0.5).abs() < 0.00001);
        let side = walk(&world, 0.46);
        assert!(side.horizontal_collision && !side.blocked_by_unknown);
        assert!((side.eye[2] - 1.3).abs() < 0.002);
    }

}
