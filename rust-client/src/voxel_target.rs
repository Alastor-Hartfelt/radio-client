//! Bounded voxel traversal with exact intersection of verified preview outlines.
//! Waterlogged fluid and unverified outlines are not modeled.
use crate::{block_shapes::{dry_straight_oak_stair, lookup_block_shape, Aabb, ShapeLookup}, world::{BlockState, World}};

fn outline_bounds(state: BlockState, position: [i32; 3]) -> Option<Aabb> {
    match lookup_block_shape(state) {
        ShapeLookup::Solid(shape) => shape.outline_at(position),
        ShapeLookup::Empty | ShapeLookup::Water(_) => None,
        ShapeLookup::Unverified | ShapeLookup::InvalidState =>
            Aabb::new([0.0; 3], [1.0; 3])?.translated(position.map(f64::from)),
    }
}

fn outline_parts(state: BlockState, position: [i32; 3]) -> [Option<Aabb>; 2] {
    let Some(stair) = dry_straight_oak_stair(state) else {
        return [outline_bounds(state, position), None];
    };
    let [base, tread] = stair.boxes();
    let [min_x, _, min_z] = tread.min();
    let [max_x, _, max_z] = tread.max();
    let offset = position.map(f64::from);
    // Equivalent union, but the higher column is vertically continuous.
    // A tangent ray along the private seam y=.5 is therefore a valid hit
    // through the occupied footprint, never a hit in the missing quadrant.
    [
        base.translated(offset),
        Aabb::new([min_x, 0.0, min_z], [max_x, 1.0, max_z])
            .and_then(|part| part.translated(offset)),
    ]
}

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
    let origin = origin.map(f64::from);
    let direction = direction.map(f64::from);
    let length = direction.into_iter().map(|v| v * v).sum::<f64>().sqrt();
    if length < 1e-6 {
        return None;
    }
    let dir = direction.map(|v| v / length);
    let mut block = origin.map(|v| v.floor() as i32);
    // An origin exactly on a plane belongs to the cell entered by the ray.
    for (axis, value) in block.iter_mut().enumerate() {
        if dir[axis] < 0.0 && origin[axis] == f64::from(*value) {
            *value -= 1;
        }
    }
    let sign = dir.map(|value| {
        if value > 0.0 { 1 } else if value < 0.0 { -1 } else { 0 }
    });
    let step = dir.map(|value| {
        if value == 0.0 { f64::INFINITY } else { 1.0 / value.abs() }
    });
    let mut until = std::array::from_fn::<_, 3, _>(|axis| {
        if sign[axis] == 0 {
            f64::INFINITY
        } else {
            let boundary = block[axis] + i32::from(sign[axis] > 0);
            (f64::from(boundary) - origin[axis]) / dir[axis]
        }
    });
    for cell in 0..MAX_STEPS {
        let state = world.block(block[0], block[1], block[2]);
        let closest = outline_parts(state, block).into_iter().flatten()
            .filter_map(|part| enter_solid(part, block, origin, dir))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, face)) = closest {
            // No hit when starting in either volume of the solid. An origin
            // in its unoccupied quadrant may still hit a later external face.
            if cell == 0 && distance <= 0.0 {
                return None;
            }
            if distance >= 0.0 && distance <= f64::from(reach) {
                let cursor = std::array::from_fn(|i| {
                    (origin[i] + dir[i] * distance - f64::from(block[i])).clamp(0.0, 1.0) as f32
                });
                return Some(Hit { block, face, cursor, distance: distance as f32 });
            }
        }
        let next = until[0].min(until[1]).min(until[2]);
        if !next.is_finite() || next > f64::from(reach) {
            return None;
        }
        // Ties cross multiple planes, skipping cells touched for zero distance.
        for axis in 0..3 {
            if until[axis] == next {
                block[axis] += sign[axis];
                until[axis] += step[axis];
            }
        }
    }
    None
}

fn enter_solid(
    bounds: Aabb,
    block: [i32; 3],
    origin: [f64; 3],
    dir: [f64; 3],
) -> Option<(f64, Face)> {
    let min = bounds.min();
    let max = bounds.max();
    let mut enter = f64::NEG_INFINITY;
    let mut exit = f64::INFINITY;
    let mut face = None;
    for axis in 0..3 {
        if dir[axis] == 0.0 {
            // Retain the old cube grid convention: the low cell boundary is
            // inclusive. Internal slab faces grazed tangentially aren't hits.
            let low_cell_boundary = min[axis] == f64::from(block[axis]);
            if origin[axis] < min[axis]
                || origin[axis] >= max[axis]
                || (!low_cell_boundary && origin[axis] == min[axis])
            {
                return None;
            }
            continue;
        }
        let forward = dir[axis] > 0.0;
        let (near, far) = if forward { (min[axis], max[axis]) } else { (max[axis], min[axis]) };
        let near_distance = (near - origin[axis]) / dir[axis];
        let far_distance = (far - origin[axis]) / dir[axis];
        if near_distance > enter {
            enter = near_distance;
            face = Some(match (axis, forward) {
                (0, true) => Face::West,
                (0, false) => Face::East,
                (1, true) => Face::Down,
                (1, false) => Face::Up,
                (2, true) => Face::North,
                _ => Face::South,
            });
        }
        exit = exit.min(far_distance);
    }
    // Reject corner-only intersections and solids entirely behind the origin.
    if exit <= enter.max(0.0) {
        return None;
    }
    Some((enter, face?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_aim_and_motion_skip_water_but_still_hit_the_solid_behind() {
        use crate::voxel_collision::{move_horizontal_loaded, move_vertical, VerticalContact, EYE_HEIGHT};
        let mut world = World::default();
        world.set_block(0, 1, 0, 86);
        world.set_block(0, 1, -1, 93);
        world.set_block(0, 1, -2, 5);
        world.set_block(0, 0, 0, 5);
        let hit = target(&world, [0.5, 1.4, 2.5], [0.0, 0.0, -1.0], 5.0).unwrap();
        assert_eq!((hit.block, hit.face), ([0, 1, -2], Face::South));
        let motion = move_horizontal_loaded(&world, [0.5, 1.0 + EYE_HEIGHT, 2.5], [0.0, -4.0], |_| true);
        assert!(motion.horizontal_collision);
        assert!((motion.eye[2] - -0.7).abs() < 0.002);
        let vertical = move_vertical(&world, [0.5, 2.0 + EYE_HEIGHT, 0.5], -2.0, |_| true);
        assert_eq!(vertical.contact, VerticalContact::Floor);
        assert_eq!(vertical.eye[1], 1.0 + EYE_HEIGHT);
    }

    #[test]
    fn offset_flower_selects_the_shifted_box_without_blocking_player_movement() {
        use crate::voxel_collision::{move_horizontal_loaded, EYE_HEIGHT};
        let mut world = World::default();
        world.set_block(0, 0, 0, 2_321);
        world.set_block(0, 0, -1, 5);
        let shifted_hit = target(&world, [0.25, 0.3, 2.5], [0.0, 0.0, -1.0], 5.0).unwrap();
        assert_eq!((shifted_hit.block, shifted_hit.face), ([0, 0, 0], Face::South));
        assert_eq!(shifted_hit.cursor[2], 7.0 / 16.0);
        let centered_miss = target(&world, [0.5, 0.3, 2.5], [0.0, 0.0, -1.0], 5.0).unwrap();
        assert_eq!(centered_miss.block, [0, 0, -1]);
        let moved = move_horizontal_loaded(&world, [0.5, EYE_HEIGHT, 2.5], [0.0, -2.0], |_| true);
        assert!(!moved.horizontal_collision);
        assert!((moved.eye[2] - 0.5).abs() < 0.00001);
    }

    #[test]
    fn see_through_glass_is_selected_at_the_outer_face_and_stops_a_walk() {
        use crate::voxel_collision::{move_horizontal_loaded, EYE_HEIGHT};
        let mut world = World::default();
        for y in [0, 1] { world.set_block(0, y, 0, 562); }
        world.set_block(0, 1, -1, 5);
        let viewer = [0.5, EYE_HEIGHT, 2.5];
        let before = target(&world, viewer, [0.0, 0.0, -1.0], 5.0).unwrap();
        assert_eq!((before.block, before.face), ([0, 1, 0], Face::South));
        assert_eq!(before.cursor[2], 1.0);
        let hit = move_horizontal_loaded(&world, viewer, [0.0, -2.0], |_| true);
        assert!(hit.horizontal_collision);
        assert!((hit.eye[2] - 1.3).abs() < 0.002);
        world.set_block(0, 1, 0, 0);
        let after = target(&world, viewer, [0.0, 0.0, -1.0], 5.0).unwrap();
        assert_eq!((after.block, after.face), ([0, 1, -1], Face::South));
        assert!(move_horizontal_loaded(&world, viewer, [0.0, -2.0], |_| true).horizontal_collision);
    }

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

    #[test]
    fn straight_oak_stair_rays_select_near_tread_riser_and_exact_negative_coordinates() {
        let mut world = World::default();
        let stair = [-2, -2, -3];
        world.set_block(stair[0], stair[1], stair[2], 3978); // east bottom
        for (x, top) in [(-1.75, 0.5), (-1.25, 1.0)] {
            let hit = target(&world, [x, 0., -2.5], [0., -1., 0.], 3.).unwrap();
            assert_eq!((hit.block, hit.face), (stair, Face::Up));
            assert_eq!(hit.cursor, [x + 2.0, top, 0.5]);
        }
        let base = target(&world, [-2.5, -1.75, -2.5], [1., 0., 0.], 2.).unwrap();
        assert_eq!((base.block, base.face, base.cursor, base.distance),
            (stair, Face::West, [0.0, 0.25, 0.5], 0.5));
        let riser = target(&world, [-1.75, -1.25, -2.5], [1., 0., 0.], 2.).unwrap();
        assert_eq!((riser.block, riser.face, riser.cursor, riser.distance),
            (stair, Face::West, [0.5, 0.75, 0.5], 0.25));

        world.set_block(stair[0], stair[1], stair[2], 3968); // east top
        for (x, bottom) in [(-1.75, 0.5), (-1.25, 0.0)] {
            let hit = target(&world, [x, -3., -2.5], [0., 1., 0.], 3.).unwrap();
            assert_eq!((hit.block, hit.face), (stair, Face::Down));
            assert_eq!(hit.cursor, [x + 2.0, bottom, 0.5]);
        }
    }

    #[test]
    fn straight_oak_stair_outline_union_ignores_missing_volume_not_internal_join() {
        let mut world = World::default();
        let stair = [-2, -2, -3];
        let behind = [-2, -2, -4];
        world.set_block(behind[0], behind[1], behind[2], 5);
        for (raw, gap_y) in [(3978, -1.25), (3968, -1.75)] {
            world.set_block(stair[0], stair[1], stair[2], raw);
            for y in [gap_y, -1.5] { // exact seam is tangential in the missing quadrant
                let ray = target(&world, [-1.75, y, -1.5], [0., 0., -1.], 3.).unwrap();
                assert_eq!(ray.block, behind);
            }
            let through_join = target(&world, [-1.25, -1.5, -1.5], [0., 0., -1.], 3.).unwrap();
            assert_eq!((through_join.block, through_join.face, through_join.cursor),
                (stair, Face::South, [0.75, 0.5, 1.0]));
            assert_eq!(through_join.distance, 0.5);
            // Starting inside the full occupied column at y=.5 is not a ray hit.
            assert!(target(&world, [-1.25, -1.5, -2.75], [0., 0., -1.], 3.).is_none());
            assert!(target(&world, [-1.75, gap_y, -1.5], [0., 0., -1.], 1.).is_none());
        }
    }

    #[test]
    fn hits_the_actual_slab_faces_and_local_cursor_at_negative_positions() {
        let mut world = World::default();
        for lower_state in [13_332, 13_333, 13_398, 13_399] {
            world.set_block(-2, -2, -3, lower_state);
            // The origin is within the slab's cell but above its solid.
            let hit = target(&world, [-1.75, -1.1, -2.75], [0.0, -1.0, 0.0], 1.0).unwrap();
            assert_eq!(hit.block, [-2, -2, -3]);
            assert_eq!(hit.face, Face::Up);
            assert_eq!(hit.cursor, [0.25, 0.5, 0.25]);
            assert!((hit.distance - 0.4).abs() < 1e-6);
            assert!(target(&world, [-1.75, -1.75, -2.75], [0.0, -1.0, 0.0], 1.0).is_none());
        }
        world.set_block(-2, -2, -3, 13_396); // wet top
        let hit = target(&world, [-1.75, -1.75, -2.75], [0.0, 1.0, 0.0], 1.0).unwrap();
        assert_eq!(hit.face, Face::Down);
        assert_eq!(hit.cursor, [0.25, 0.5, 0.25]);
        assert_eq!(hit.distance, 0.25);
    }

    #[test]
    fn rays_skip_empty_or_tangent_slab_halves_but_not_full_fallback() {
        let mut world = World::default();
        world.set_block(2, 0, 0, 1);
        for (state, y, expected_x) in [
            (13_333, 0.75, 2),
            (13_332, 0.25, 1),
            (13_330, 0.25, 2),
            (13_331, 0.75, 1),
            (13_333, 0.5, 2),
            (13_331, 0.5, 2),
            (13_335, 0.75, 1),
            (200, 0.75, 1),
            (u32::MAX, 0.75, 1),
        ] {
            world.set_block(1, 0, 0, state);
            let hit = target(&world, [0.5, y, 0.5], [1.0, 0.0, 0.0], 3.0).unwrap();
            assert_eq!(hit.block, [expected_x, 0, 0], "state {state} at y {y}");
            assert_eq!(hit.face, Face::West);
            assert_eq!(hit.cursor, [0.0, y, 0.5]);
        }
        world.set_block(1, 0, 0, 13_333);
        assert!(target(&world, [0.5, 0.75, 0.5], [1.0, 0.0, 0.0], 1.0).is_none());
    }
    #[test]
    fn low_terrain_targets_use_exact_outline_and_leave_top_gap() {
        let mut world = World::default();
        for state in [5_319, 5_326, 14_815] {
            world.set_block(-2, -1, -2, state);
            let top = target(&world, [-1.5, 1.0, -1.5], [0.0, -1.0, 0.0], 4.0).unwrap();
            assert_eq!(top.block, [-2, -1, -2]);
            assert_eq!(top.face, Face::Up);
            assert_eq!(top.cursor[1], 15.0 / 16.0);
            assert!(target(&world, [-2.5, -0.03125, -1.5], [1.0, 0.0, 0.0], 3.0).is_none());
        }
    }

    #[test]
    fn snow_is_targeted_by_outline_even_when_baseline_collision_is_empty_or_shorter() {
        let mut world = World::default();
        for (state, height) in [(6_919, 2.0 / 16.0), (6_920, 4.0 / 16.0), (6_926, 1.0)] {
            world.set_block(-2, -1, -2, state);
            let top = target(&world, [-1.5, 1.5, -1.5], [0.0, -1.0, 0.0], 4.0).unwrap();
            assert_eq!(top.block, [-2, -1, -2]);
            assert_eq!(top.face, Face::Up);
            assert_eq!(top.cursor[1], height);
        }
    }

    #[test]
    fn oak_door_rays_follow_the_exact_closed_and_open_panels() {
        let mut world = World::default();
        let x = -2;
        let z = -1;
        for (y, closed, opened) in [(0, 5_666, 5_664), (1, 5_658, 5_656)] {
            let eye_y = y as f32 + 0.5;
            world.set_block(x, y, z - 1, 1);
            world.set_block(x, y, z, closed);
            let hit = target(&world, [-1.5, eye_y, 1.5], [0.0, 0.0, -1.0], 4.0).unwrap();
            assert_eq!((hit.block, hit.face, hit.cursor), ([x, y, z], Face::South, [0.5, 0.5, 1.0]));
            world.set_block(x, y, z, opened);
            let center = target(&world, [-1.5, eye_y, 1.5], [0.0, 0.0, -1.0], 4.0).unwrap();
            assert_eq!(center.block, [x, y, z - 1]);
            let side = target(&world, [-1.5, eye_y, -0.5], [-1.0, 0.0, 0.0], 1.0).unwrap();
            assert_eq!((side.block, side.face, side.cursor), ([x, y, z], Face::East, [3.0/16.0, 0.5, 0.5]));
        }
    }

}
