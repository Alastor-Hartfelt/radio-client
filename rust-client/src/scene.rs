//! A small synthetic terrain fixture, not a Minecraft world or a registry mapping.
use crate::camera::Camera;
use crate::{geometry, mesh, world::World};

/// Packed position, normal, and fixture RGB values for the browser renderer.
pub(crate) fn demo_vertices() -> Vec<f32> {
    let mut world = World::default();
    for z in -9_i32..=9 {
        for x in -9_i32..=9 {
            let height = 2 + ((x * 13 + z * 7 + x * z).rem_euclid(17) / 8);
            for y in 0..height {
                world.set_block(x, y, z, if y == height - 1 { 1 } else { 2 });
            }
        }
    }
    for (x, z, height) in [(-5, -4, 7), (-2, -5, 6), (3, 0, 8), (6, -6, 6)] {
        for y in 2..height {
            world.set_block(x, y, z, 3);
        }
        for dx in -1_i32..=1 {
            for dz in -1_i32..=1 {
                if dx.abs() + dz.abs() < 2 {
                    world.set_block(x + dx, height, z + dz, 4);
                }
            }
        }
    }

    let mut data = Vec::new();
    for sx in -1..=0 {
        for sz in -1..=0 {
            let faces = mesh::mesh_section(&world, [sx, 0, sz]);
            for vertex in geometry::triangles(&faces) {
                let color = match vertex.state {
                    1 => [0.37, 0.65, 0.32],
                    2 => [0.42, 0.30, 0.22],
                    3 => [0.58, 0.37, 0.23],
                    _ => [0.20, 0.49, 0.35],
                };
                data.extend_from_slice(&vertex.position);
                data.extend_from_slice(&vertex.normal);
                data.extend_from_slice(&color);
            }
        }
    }
    data
}

pub(crate) const MAX_PREVIEW_SECTIONS: usize = 8;
type LightDependency = ([i32; 3], Option<u8>);

fn face_light(lighting: Option<&crate::light_cache::LightCache>, [x,y,z]: [i32;3]) -> Option<u8> {
    lighting.and_then(|cache| {
        let sample = cache.light_at(x, y, z);
        sample.sky.into_iter().chain(sample.block).max()
    })
}

/// Generates a bounded mesh for one projected column. Each section sees the
/// same World, so boundaries shared with the next section cull correctly.
pub(crate) fn network_vertices(
    world: &World,
    lighting: Option<&crate::light_cache::LightCache>,
    column: [i32; 2],
    min_y: i32,
    section_count: usize,
) -> Option<Vec<f32>> {
    network_vertices_with_light(world, lighting, column, min_y, section_count, None)
}

fn network_vertices_with_light(
    world: &World,
    lighting: Option<&crate::light_cache::LightCache>,
    column: [i32; 2],
    min_y: i32,
    section_count: usize,
    mut dependencies: Option<&mut Vec<LightDependency>>,
) -> Option<Vec<f32>> {
    const MAX_PREVIEW_FACES: usize = 65_536;
    if section_count == 0 || section_count > MAX_PREVIEW_SECTIONS {
        return None;
    }
    if min_y.rem_euclid(16) != 0 {
        return None;
    }
    let base_y = min_y.div_euclid(16);
    let mut data = Vec::new();
    for layer in 0..section_count {
        let faces = mesh::mesh_section(world, [column[0], base_y + layer as i32, column[1]]);
        if faces.len() > MAX_PREVIEW_FACES - data.len() / 54 {
            return None;
        }
        let triangles = geometry::triangles(&faces);
        for (surface, vertices) in faces.iter().zip(triangles.chunks_exact(6)) {
            let color = network_color(surface.face.state);
            let position = surface.light_position();
            let light = face_light(lighting, position);
            if let Some(dependencies) = dependencies.as_deref_mut() {
                dependencies.push((position, light));
            }
            // Face-level preview only. No smooth lighting, occlusion, or time-of-day shaping yet.
            let shade = light.map_or(1.0, |level| 0.32 + 0.68 * f32::from(level) / 15.0);
            for vertex in vertices {
                data.extend_from_slice(&vertex.position);
                data.extend_from_slice(&vertex.normal);
                data.extend(color.iter().map(|value| value * shade));
            }
        }
    }
    Some(data)
}

/// Deliberately unmistakable missing-preview marker, not an inferred texture.
const UNVERIFIED_PREVIEW_COLOR: [f32; 3] = [0.90, 0.20, 0.72];

fn network_color(state: u32) -> [f32; 3] {
    use crate::block_shapes::{lookup_block_shape, ShapeLookup, ShapeMaterial};

    match state {
        5 => [0.58, 0.60, 0.64], // stone
        1 => [0.28, 0.68, 0.34], // grass
        2 => [0.44, 0.31, 0.22], // dirt
        _ if crate::terrain_view::unverified_raw_state(state).is_some() => UNVERIFIED_PREVIEW_COLOR,
        _ => match lookup_block_shape(state) {
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::OakSlab => {
                [0.69, 0.48, 0.23]
            }
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::StoneSlab => {
                [0.50, 0.62, 0.72]
            }
            _ => [0.75, 0.36, 0.75],
        },
    }
}

// Twelve uncapped edge rails (4 quads each) and eight corners (3 each).
// One quad has six packed {position, normal, RGB} vertices.
pub(crate) const PLACEMENT_OUTLINE_FLOATS: usize = (12 * 4 + 8 * 3) * 6 * 9;
const OUTLINE_COLOR: [f32; 3] = [0.12, 0.92, 0.99];
const OUTLINE_REACH: f32 = 1.0 / 32.0;
const MAX_OUTLINE_COORD: i32 = 1 << 18;

fn outline_edge(high: bool) -> [f32; 2] {
    if high {
        [1.0 - OUTLINE_REACH, 1.0 + OUTLINE_REACH]
    } else {
        [-OUTLINE_REACH, OUTLINE_REACH]
    }
}

/// Asset-free, wireframe-style visualization of one proposed placement cell.
/// It uses opaque triangle rails so both rendering backends can use their
/// existing pipelines. No face fills the middle, and no internal cap or
/// coincident face is emitted at a rail/corner joint.
pub(crate) fn placement_outline_vertices(block: [i32; 3]) -> Option<Vec<f32>> {
    if block
        .into_iter()
        .any(|axis| !(-MAX_OUTLINE_COORD..=MAX_OUTLINE_COORD).contains(&axis))
    {
        return None;
    }
    let origin = block.map(|coord| coord as f32);
    let faces: [mesh::Face; 6] = std::array::from_fn(|direction| mesh::Face {
        position: [0; 3],
        direction: direction as u8,
        state: 0,
    });
    let unit = geometry::triangles(&faces);
    let mut output = Vec::with_capacity(PLACEMENT_OUTLINE_FLOATS);
    let mut emit = |direction: usize, bounds: [[f32; 2]; 3]| {
        for vertex in &unit[direction * 6..(direction + 1) * 6] {
            let position: [f32; 3] = std::array::from_fn(|axis| {
                let endpoint = vertex.position[axis] as usize;
                origin[axis] + bounds[axis][endpoint]
            });
            output.extend_from_slice(&position);
            output.extend_from_slice(&vertex.normal);
            output.extend_from_slice(&OUTLINE_COLOR);
        }
    };

    for axis in 0..3 {
        for sides in 0..4 {
            let mut bounds = [[OUTLINE_REACH, 1.0 - OUTLINE_REACH]; 3];
            bounds[(axis + 1) % 3] = outline_edge(sides & 1 != 0);
            bounds[(axis + 2) % 3] = outline_edge(sides & 2 != 0);
            for direction in 0..6 {
                if direction / 2 != axis {
                    emit(direction, bounds);
                }
            }
        }
    }

    for corner in 0..8 {
        let high = |axis| corner & (1 << axis) != 0;
        let bounds = std::array::from_fn(|axis| outline_edge(high(axis)));
        for direction in 0..6 {
            if (direction % 2 == 0) == high(direction / 2) {
                emit(direction, bounds);
            }
        }
    }
    debug_assert_eq!(output.len(), PLACEMENT_OUTLINE_FLOATS);
    Some(output)
}

/// Column-major affine transform matching `Camera::view` (positive depth).
pub(crate) fn view_matrix(camera: &Camera) -> [f32; 16] {
    let origin = camera.view([0.0; 3]);
    let forward = camera.forward();
    let (sy, cy) = camera.yaw.sin_cos();
    let (sp, cp) = camera.pitch.sin_cos();
    [
        cy,
        -sy * sp,
        forward[0],
        0.0,
        0.0,
        cp,
        forward[1],
        0.0,
        sy,
        cy * sp,
        forward[2],
        0.0,
        origin[0],
        origin[1],
        origin[2],
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_has_colored_outward_faces_in_all_horizontal_quadrants() {
        let data = demo_vertices();
        assert!(data.len() > 9 * 6 * 100);
        assert_eq!(data.len() % (9 * 6), 0);
        assert!(data.iter().all(|v| v.is_finite()));
        for xs in [-1.0, 1.0] {
            for zs in [-1.0, 1.0] {
                assert!(data
                    .chunks_exact(9)
                    .any(|v| xs * v[0] > 1.0 && zs * v[2] > 1.0));
            }
        }
        assert!(data.chunks_exact(9).any(|v| v[1] > 8.0));
    }

    #[test]
    fn gpu_view_matches_the_existing_camera() {
        let camera = Camera {
            position: [12.0, 7.0, 18.0],
            yaw: -0.5,
            pitch: -0.3,
        };
        let matrix = view_matrix(&camera);
        for v in [[0.0; 3], [5.0, -3.0, -12.0], [-2.0, 13.0, 4.0]] {
            let expected = camera.view(v);
            for j in 0..3 {
                let actual =
                    matrix[j] * v[0] + matrix[j + 4] * v[1] + matrix[j + 8] * v[2] + matrix[j + 12];
                assert!((actual - expected[j]).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn network_vertex_stream_keeps_slab_cuts_and_distinct_preview_colors() {
        let mut world = World::default();
        world.set_block(2, 0, 2, 13_333);
        world.set_block(4, 0, 2, 13_397);
        let vertices = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(vertices.len(), 2 * 6 * 6 * 9);
        let contains = |color: [f32; 3], y: f32, normal_y: f32| {
            vertices
                .chunks_exact(9)
                .any(|v| v[1] == y && v[4] == normal_y && v[6..9] == color)
        };
        assert!(contains([0.69, 0.48, 0.23], 0.5, 1.0));
        assert!(contains([0.50, 0.62, 0.72], 0.5, -1.0));
        assert!(!contains([0.69, 0.48, 0.23], 1.0, 1.0));
        assert!(network_vertices(&world, None, [0, 0], 0, 9).is_none());
        assert!(network_vertices(&world, None, [0, 0], 1, 1).is_none());
    }

    #[test]
    fn network_vertex_stream_keeps_placeholder_identifiable_without_changing_palette() {
        let mut world = World::default();
        world.set_block(2, 0, 2, 2); // local soil, not raw 26.2 state 2
        world.set_block(4, 0, 2, 0x8000 | 2); // tagged raw state 2
        world.set_block(6, 0, 2, 0x8000 | 1); // erroneous tag of known stone
        let vertices = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(vertices.len(), 2 * 6 * 6 * 9);
        let inspect = |xmin: f32, color: [f32; 3]| {
            let matching = vertices
                .chunks_exact(9)
                .filter(|v| v[0] >= xmin && v[0] <= xmin + 1.0)
                .collect::<Vec<_>>();
            assert_eq!(matching.len(), 36);
            assert!(matching.iter().all(|v| v[6..9] == color));
            assert!(matching.iter().any(|v| v[1] == 0.0));
            assert!(matching.iter().any(|v| v[1] == 1.0));
        };
        inspect(2.0, [0.44, 0.31, 0.22]);
        inspect(4.0, UNVERIFIED_PREVIEW_COLOR);
    }

    #[test]
    fn placement_outline_has_exact_finite_bounds_and_no_filled_face_center() {
        let block = [-16, -32, 9];
        let mesh = placement_outline_vertices(block).unwrap();
        assert_eq!(mesh.len(), PLACEMENT_OUTLINE_FLOATS);
        assert!(mesh.iter().all(|v| v.is_finite()));
        let data: Vec<_> = mesh.chunks_exact(9).collect();
        for (axis, position) in block.into_iter().enumerate() {
            let min = data.iter().map(|v| v[axis]).fold(f32::INFINITY, f32::min);
            let max = data
                .iter()
                .map(|v| v[axis])
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!(min, position as f32 - OUTLINE_REACH);
            assert_eq!(max, position as f32 + 1.0 + OUTLINE_REACH);
        }
        for tri in mesh.chunks_exact(27) {
            assert_eq!(&tri[6..9], &OUTLINE_COLOR);
            let centered = |axis: usize| {
                let mid = (tri[axis] + tri[9 + axis] + tri[18 + axis]) / 3.0;
                (0.1..=0.9).contains(&(mid - block[axis] as f32))
            };
            // A rail has at most its long axis near the cell center; corners
            // have none. This rules out opaque face-filling polygons.
            assert!((0..3).filter(|&axis| centered(axis)).count() <= 1);
        }
    }

    #[test]
    fn placement_outline_has_watertight_joints_and_front_winding_from_all_axes() {
        use std::collections::HashMap;
        let mesh = placement_outline_vertices([0, 0, 0]).unwrap();
        let mut edges = HashMap::new();
        let mut front_faces = [0; 6];
        for tri in mesh.chunks_exact(27) {
            let a = &tri[..3];
            let b = &tri[9..12];
            let c = &tri[18..21];
            let n = &tri[3..6];
            let ab: [f32; 3] = std::array::from_fn(|axis| b[axis] - a[axis]);
            let ac: [f32; 3] = std::array::from_fn(|axis| c[axis] - a[axis]);
            let cross = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            let area = cross.into_iter().zip(n).map(|(a, b)| a * b).sum::<f32>();
            assert!(area > 0.0, "no backwards or collapsed triangle");
            let axis = n.iter().position(|&component| component != 0.0).unwrap();
            front_faces[axis * 2 + usize::from(n[axis] < 0.0)] += 1;
            for (start, end) in [(a, b), (b, c), (c, a)] {
                let p: [u32; 3] = std::array::from_fn(|axis| start[axis].to_bits());
                let q: [u32; 3] = std::array::from_fn(|axis| end[axis].to_bits());
                let edge = if p < q { (p, q) } else { (q, p) };
                *edges.entry(edge).or_insert(0) += 1;
            }
        }
        assert_eq!(front_faces, [24; 6]);
        assert!(
            edges.values().all(|&count| count == 2),
            "no open edges or overlapping caps"
        );
    }

    #[test]
    fn placement_outline_rejects_extreme_coordinates_and_preserves_fractional_width_at_cap() {
        for coord in [
            i32::MIN,
            i32::MAX,
            MAX_OUTLINE_COORD + 1,
            -MAX_OUTLINE_COORD - 1,
        ] {
            assert!(placement_outline_vertices([coord, 1, 0]).is_none());
        }
        let data = placement_outline_vertices([MAX_OUTLINE_COORD, -MAX_OUTLINE_COORD, 0]).unwrap();
        assert!(data
            .chunks_exact(9)
            .any(|v| v[0] == MAX_OUTLINE_COORD as f32 - OUTLINE_REACH));
        assert!(data
            .chunks_exact(9)
            .any(|v| v[1] == -MAX_OUTLINE_COORD as f32 + OUTLINE_REACH));
        assert_eq!(data.len(), PLACEMENT_OUTLINE_FLOATS);
    }
}
