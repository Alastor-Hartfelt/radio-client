//! Ray traversal for the bounded opaque-voxel preview, not partial block models.
use crate::world::{World, AIR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub block: [i32; 3],
    pub face: Face,
    pub cursor: [f32; 3],
    pub distance: f32,
}

const MAX_REACH: f32 = 6.0;
const MAX_COORD: f32 = 1_000_000.0;
const MAX_STEPS: usize = 32;

pub fn target(world: &World, origin: [f32; 3], direction: [f32; 3], reach: f32) -> Option<Hit> {
    if !reach.is_finite()
        || reach <= 0.0
        || reach > MAX_REACH
        || origin
            .into_iter()
            .any(|v| !v.is_finite() || v.abs() > MAX_COORD)
        || direction
            .into_iter()
            .any(|v| !v.is_finite() || v.abs() > 1.0)
    {
        return None;
    }
    let length = direction.into_iter().map(|v| v * v).sum::<f32>().sqrt();
    if length < 1e-6 {
        return None;
    }
    let dir = direction.map(|v| v / length);
    let mut block = origin.map(|v| v.floor() as i32);
    // An origin exactly on a plane belongs to the cell entered by the ray.
    for (axis, value) in block.iter_mut().enumerate() {
        if dir[axis] < 0.0 && origin[axis] == *value as f32 {
            *value -= 1;
        }
    }
    // Don't manufacture an entering face for a player already inside a solid.
    if world.block(block[0], block[1], block[2]) != AIR {
        return None;
    }
    let sign = dir.map(|value| {
        if value > 0.0 {
            1
        } else if value < 0.0 {
            -1
        } else {
            0
        }
    });
    let step = dir.map(|value| {
        if value == 0.0 {
            f32::INFINITY
        } else {
            1.0 / value.abs()
        }
    });
    let mut until = [0.0; 3];
    for axis in 0..3 {
        until[axis] = if sign[axis] == 0 {
            f32::INFINITY
        } else {
            let boundary = block[axis] + i32::from(sign[axis] > 0);
            (boundary as f32 - origin[axis]) / dir[axis]
        };
    }
    for _ in 0..MAX_STEPS {
        let distance = until[0].min(until[1]).min(until[2]);
        if !distance.is_finite() || distance > reach {
            return None;
        }
        // Crossing a corner touches intermediate voxels for zero distance only.
        let mut entered = None;
        for axis in 0..3 {
            if until[axis] == distance {
                block[axis] += sign[axis];
                until[axis] += step[axis];
                if entered.is_none() {
                    entered = Some(match (axis, sign[axis] > 0) {
                        (0, true) => Face::West,
                        (0, false) => Face::East,
                        (1, true) => Face::Down,
                        (1, false) => Face::Up,
                        (2, true) => Face::North,
                        _ => Face::South,
                    });
                }
            }
        }
        if world.block(block[0], block[1], block[2]) != AIR {
            let cursor = std::array::from_fn(|i| {
                (origin[i] + dir[i] * distance - block[i] as f32).clamp(0.0, 1.0)
            });
            return Some(Hit {
                block,
                face: entered?,
                cursor,
                distance,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_front_face_and_local_coordinates_at_negative_positions() {
        let mut world = World::default();
        world.set_block(-2, 0, -3, 1);
        let hit = target(&world, [-1.25, 0.75, 0.0], [0.0, 0.0, -1.0], 5.0).unwrap();
        assert_eq!(hit.block, [-2, 0, -3]);
        assert_eq!(hit.face, Face::South);
        assert_eq!(hit.cursor, [0.75, 0.75, 1.0]);
        assert_eq!(hit.distance, 2.0);
        assert!(target(&world, [-1.25, 0.75, 0.0], [0.0, 0.0, -1.0], 1.9).is_none());
    }

    #[test]
    fn ignores_zero_width_corner_neighbors_and_nonfinite_inputs() {
        let mut world = World::default();
        world.set_block(1, 0, 0, 1);
        world.set_block(1, 0, 1, 1);
        let hit = target(&world, [0.5, 0.5, 0.5], [1.0, 0.0, 1.0], 6.0).unwrap();
        assert_eq!(hit.block, [1, 0, 1]);
        assert_eq!(hit.face, Face::West);
        assert!(target(&world, [f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], 5.0).is_none());
        assert!(target(&world, [0.0; 3], [0.0; 3], 5.0).is_none());
    }
}
