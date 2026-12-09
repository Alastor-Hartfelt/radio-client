//! Bounded horizontal AABB collision against preview solid voxels.
//! Not vanilla movement: no gravity, jumping, step height or partial shapes.
use crate::world::{World, AIR};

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

fn overlaps(world: &World, eye: [f32; 3]) -> bool {
    let [x, y, z] = eye;
    let min = [
        (x - BODY_RADIUS).floor(),
        (y - EYE_HEIGHT + EDGE_EPSILON).floor(),
        (z - BODY_RADIUS).floor(),
    ];
    let max = [
        (x + BODY_RADIUS - EDGE_EPSILON).floor(),
        (y + HEAD_ABOVE_EYES - EDGE_EPSILON).floor(),
        (z + BODY_RADIUS - EDGE_EPSILON).floor(),
    ];
    for wy in min[1] as i32..=max[1] as i32 {
        for wz in min[2] as i32..=max[2] as i32 {
            for wx in min[0] as i32..=max[0] as i32 {
                if world.block(wx, wy, wz) != AIR {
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
}
