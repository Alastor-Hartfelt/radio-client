//! Bounded horizontal AABB collision against preview solid shapes.
//! No gravity, jumping, auto-step, or waterlogged-fluid simulation.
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
}
