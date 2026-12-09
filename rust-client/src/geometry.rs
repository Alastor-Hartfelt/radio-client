use crate::mesh::Quad;
#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub state: u32,
}
const CORNERS: [[[f32; 3]; 4]; 6] = [
    [[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
    [[0., 0., 1.], [0., 1., 1.], [0., 1., 0.], [0., 0., 0.]],
    [[0., 1., 1.], [1., 1., 1.], [1., 1., 0.], [0., 1., 0.]],
    [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]],
    [[1., 0., 1.], [1., 1., 1.], [0., 1., 1.], [0., 0., 1.]],
    [[0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]],
];
const NORMALS: [[f32; 3]; 6] = [
    [1., 0., 0.],
    [-1., 0., 0.],
    [0., 1., 0.],
    [0., -1., 0.],
    [0., 0., 1.],
    [0., 0., -1.],
];
/// Opaque frame rails are an asset-free cutout proxy. They do not claim
/// alpha blending, refraction, or vanilla texture coverage.
const FRAME_WIDTH: f32 = 1.0 / 16.0;
const INNER: f32 = 1.0 - FRAME_WIDTH;

pub(crate) fn quad_count(face: &impl Quad) -> usize {
    if face.framed() { 4 } else { 1 }
}

pub(crate) fn visit_quad_vertices(quad: &impl Quad, mut visit: impl FnMut(Vertex)) {
    let f = quad.face();
    let d = f.direction as usize;
    let Some(corners) = CORNERS.get(d) else { return; };
    let [min_y, max_y] = quad.y_span();
    let mut emit = |mut point: [f32; 3]| {
        point[1] = min_y + point[1] * (max_y - min_y);
        visit(Vertex {
            position: std::array::from_fn(|axis| f.position[axis] as f32 + point[axis]),
            normal: NORMALS[d],
            state: f.state,
        });
    };
    if !quad.framed() {
        for i in [0, 1, 2, 0, 2, 3] {
            emit(corners[i]);
        }
        return;
    }
    // Four disjoint strips; opposed strips own the corners once. Their
    // internal opening and front winding are consistent for all six normals.
    for [u0, u1, v0, v1] in [
        [0.0, FRAME_WIDTH, 0.0, 1.0],
        [INNER, 1.0, 0.0, 1.0],
        [FRAME_WIDTH, INNER, 0.0, FRAME_WIDTH],
        [FRAME_WIDTH, INNER, INNER, 1.0],
    ] {
        for [u, v] in [[u0,v0], [u1,v0], [u1,v1], [u0,v0], [u1,v1], [u0,v1]] {
            emit(std::array::from_fn(|axis| {
                corners[0][axis]
                    + u * (corners[1][axis] - corners[0][axis])
                    + v * (corners[3][axis] - corners[0][axis])
            }));
        }
    }
}

pub fn triangles(faces: &[impl Quad]) -> Vec<Vertex> {
    let count = faces.iter().map(quad_count).sum::<usize>();
    let mut out = Vec::with_capacity(count.saturating_mul(6));
    for quad in faces {
        visit_quad_vertices(quad, |vertex| out.push(vertex));
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Face;
    #[test]
    fn glass_frame_has_pinned_open_center_and_outward_non_overlapping_strips() {
        use crate::{mesh::mesh_section, world::World};
        let mut world = World::default();
        world.set_block(-1, 0, 0, 562);
        let faces = mesh_section(&world, [-1, 0, 0]);
        assert_eq!(faces.len(), 6);
        for face in faces {
            let axis = usize::from(face.face.direction) / 2;
            let yz = (0..3).filter(|other| *other != axis).collect::<Vec<_>>();
            let vertices = triangles(&[face]);
            assert_eq!(vertices.len(), 4 * 6);
            let base = [-1.0, 0.0, 0.0];
            let mut double_area = 0.0;
            for tri in vertices.chunks_exact(3) {
                for &i in &yz {
                    assert!(tri.iter().all(|v| (0.0..=1.0).contains(&(v.position[i] - base[i]))));
                }
                assert!(yz.iter().any(|&i| {
                    tri.iter().all(|v| v.position[i] - base[i] <= FRAME_WIDTH)
                        || tri.iter().all(|v| v.position[i] - base[i] >= INNER)
                }));
                let ab: [f32; 3] = std::array::from_fn(|i| tri[1].position[i] - tri[0].position[i]);
                let ac: [f32; 3] = std::array::from_fn(|i| tri[2].position[i] - tri[0].position[i]);
                let a = (axis + 1) % 3;
                let b = (axis + 2) % 3;
                let area = (ab[a] * ac[b] - ab[b] * ac[a]) * tri[0].normal[axis];
                assert!(area > 0.0);
                double_area += area;
            }
            assert_eq!(double_area, 2.0 * (1.0 - (INNER - FRAME_WIDTH).powi(2)));
        }
    }

    #[test]
    fn winding() {
        for direction in 0..6 {
            let v = triangles(&[Face {
                position: [0, 0, 0],
                direction,
                state: 1,
            }]);
            assert_eq!(v.len(), 6);
            let a: [f32; 3] = std::array::from_fn(|i| v[1].position[i] - v[0].position[i]);
            let b: [f32; 3] = std::array::from_fn(|i| v[2].position[i] - v[0].position[i]);
            let cross = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            assert_eq!(cross, v[0].normal);
        }
    }
}
