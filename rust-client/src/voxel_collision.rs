//! Bounded horizontal AABB collision against preview solid shapes.
//! Separate bounded horizontal and vertical sweeps, with no gravity, jumping,
//! auto-step, or waterlogged-fluid simulation.
use crate::{
    block_shapes::{lookup_block_shape, Aabb, ShapeLookup},
    world::{BlockState, World},
};

const BODY_RADIUS: f32 = 0.30;
pub const EYE_HEIGHT: f32 = 1.62;
const HEAD_ABOVE_EYES: f32 = 0.18;
const MAX_AXIS_STEP: f32 = 0.20;
const MAX_MOVE: f32 = 4.0;
const EDGE_EPSILON: f32 = 0.001;
const SAFE_COORDINATE: f32 = 1_000_000.0;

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

/// Shared solid bounds for horizontal collision and block targeting. Unknown
/// and invalid non-air states keep the preview's conservative cube fallback.
pub(crate) fn solid_bounds(state: BlockState, block: [i32; 3]) -> Option<Aabb> {
    let local = match lookup_block_shape(state) {
        ShapeLookup::Solid(shape) => shape.bounds,
        ShapeLookup::Empty => return None,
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
                if solid_bounds(world.block(wx, wy, wz), [wx, wy, wz])
                    .is_some_and(|bounds| body.overlaps(bounds))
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
    let head = f64::from(eye[1] + HEAD_ABOVE_EYES);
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
                if solid_bounds(world.block(bx, by, bz), block)
                    .is_some_and(|solid| body.overlaps(solid))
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
                let unknown = !loaded(block);
                let surface = if unknown {
                    // Treat unknown cells only as coverage barriers, never ground.
                    if moving_up { f64::from(by) } else { f64::from(by) + 1.0 }
                } else {
                    let Some(shape) = solid_bounds(world.block(bx, by, bz), block) else {
                        continue;
                    };
                    let lo = shape.min();
                    let hi = shape.max();
                    if lo[0] >= max[0] || hi[0] <= min[0] || lo[2] >= max[2] || hi[2] <= min[2] {
                        continue;
                    }
                    if moving_up { lo[1] } else { hi[1] }
                };
                let offset = if moving_up { surface - edge } else { edge - surface };
                if offset < -epsilon || offset > budget {
                    continue;
                }
                let distance = offset.max(0.0);
                if unknown {
                    unknown_distance = unknown_distance.min(distance);
                } else if solid_hit.is_none_or(|(best, _)| distance < best) {
                    solid_hit = Some((distance, surface));
                }
            }
        }
    }

    if let Some((distance, surface)) = solid_hit {
        // At equal distance both faces touch the player without crossing into
        // the unknown cell, so a known support face may report contact.
        if distance <= unknown_distance {
            let (eye_offset, contact) = if moving_up {
                (-f64::from(HEAD_ABOVE_EYES), VerticalContact::Ceiling)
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
}
