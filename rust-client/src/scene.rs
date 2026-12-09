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
}
