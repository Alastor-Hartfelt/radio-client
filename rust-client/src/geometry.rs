use crate::mesh::{FaceSurface, Quad};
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
const LEAF_WIDTH: f32 = 1.0 / 4.0;

pub(crate) fn quad_count(face: &impl Quad) -> usize {
    match face.surface() {
        FaceSurface::Opaque | FaceSurface::OakDoor(_) | FaceSurface::OakStair(_) => 1,
        FaceSurface::WaterSurface(_) => 2,
        FaceSurface::GlassFrame | FaceSurface::LeafCutout | FaceSurface::CrossedPlant => 4,
    }
}

pub(crate) fn visit_quad_vertices(quad: &impl Quad, mut visit: impl FnMut(Vertex)) {
    let f = quad.face();
    if quad.surface() == FaceSurface::CrossedPlant {
        let [min_y, max_y] = quad.y_span();
        let [dx, dy, dz] = quad.plant_offset();
        // Original asset-free tapered blades rather than a filled unit cube.
        // Two crossed planes, explicitly double-sided for existing culling.
        const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
        for (slope, normal) in [(1.0_f32, [-DIAGONAL, 0.0, DIAGONAL]), (-1.0, [DIAGONAL, 0.0, DIAGONAL])] {
            let point = |u: f32, y: f32| [0.5 + u + dx, y + dy, 0.5 + slope * u + dz];
            let corners = [point(-0.38, min_y), point(0.38, min_y),
                point(0.14, max_y), point(-0.14, max_y)];
            for (winding, face_normal) in [
                ([0, 1, 2, 0, 2, 3], normal),
                ([0, 2, 1, 0, 3, 2], normal.map(|axis| -axis)),
            ] {
                for i in winding {
                    visit(Vertex {
                        position: std::array::from_fn(|axis| f.position[axis] as f32 + corners[i][axis]),
                        normal: face_normal,
                        state: f.state,
                    });
                }
            }
        }
        return;
    }
    let d = f.direction as usize;
    let Some(corners) = CORNERS.get(d) else { return; };
    let [min_y, max_y] = quad.y_span();
    let xz_bounds = match quad.surface() {
        FaceSurface::OakDoor([x_min, x_max, z_min, z_max])
            if x_min < x_max && x_max <= 16 && z_min < z_max && z_max <= 16 =>
                Some([x_min, x_max, z_min, z_max].map(|unit| f32::from(unit) / 16.0)),
        FaceSurface::OakStair([x_min, x_max, z_min, z_max])
            if x_max <= 16 && z_max <= 16
                && (if d / 2 == 0 { x_min == x_max } else { x_min < x_max })
                && (if d / 2 == 2 { z_min == z_max } else { z_min < z_max })
                && (if d / 2 == 1 { min_y == max_y } else { min_y < max_y }) =>
                Some([x_min, x_max, z_min, z_max].map(|unit| f32::from(unit) / 16.0)),
        FaceSurface::OakDoor(_) | FaceSurface::OakStair(_) => return,
        _ => None,
    };
    let mut emit = |mut point: [f32; 3]| {
        point[1] = min_y + point[1] * (max_y - min_y);
        if let Some([x_min, x_max, z_min, z_max]) = xz_bounds {
            point[0] = x_min + point[0] * (x_max - x_min);
            point[2] = z_min + point[2] * (z_max - z_min);
        }
        visit(Vertex {
            position: std::array::from_fn(|axis| f.position[axis] as f32 + point[axis]),
            normal: NORMALS[d],
            state: f.state,
        });
    };
    let width = match quad.surface() {
        FaceSurface::Opaque | FaceSurface::OakDoor(_) | FaceSurface::OakStair(_) => {
            for i in [0, 1, 2, 0, 2, 3] {
                emit(corners[i]);
            }
            return;
        }
        FaceSurface::GlassFrame => FRAME_WIDTH,
        FaceSurface::LeafCutout => LEAF_WIDTH,
        FaceSurface::CrossedPlant => unreachable!("crossed geometry handled separately"),
        FaceSurface::WaterSurface(_) => 0.0,
    };
    let inner = 1.0 - width;
    // Four disjoint strips; opposed strips own the corners once. Their
    // internal opening and front winding are consistent for all six normals.
    let frame = [
        [0.0, width, 0.0, 1.0],
        [inner, 1.0, 0.0, 1.0],
        [width, inner, 0.0, width],
        [width, inner, inner, 1.0],
    ];
    // Simple blue bands rather than claiming alpha blending or a water texture.
    let water_bands = [[0.0, 7.0 / 16.0, 0.0, 1.0], [9.0 / 16.0, 1.0, 0.0, 1.0]];
    let rectangles: &[[f32; 4]] = if matches!(quad.surface(), FaceSurface::WaterSurface(_)) {
        &water_bands
    } else { &frame };
    for &[u0, u1, v0, v1] in rectangles {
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
    fn water_bands_use_two_upward_quads_with_an_open_strip() {
        use crate::{mesh::mesh_section, world::World};
        let mut w = World::default();
        w.set_block(0, 0, 0, 87);
        let faces = mesh_section(&w, [0, 0, 0]);
        let vertices = triangles(&faces);
        assert_eq!(vertices.len(), 12);
        for tri in vertices.chunks_exact(3) {
            assert!(tri.iter().all(|v| v.position[1] == 7.0 / 9.0 && v.normal == [0.0, 1.0, 0.0]));
            assert!(tri.iter().all(|v| v.position[0] <= 7.0 / 16.0)
                || tri.iter().all(|v| v.position[0] >= 9.0 / 16.0));
        }
    }

    #[test]
    fn crossed_proxy_emits_four_well_wound_quads_with_signed_offset_and_height() {
        struct Plant;
        impl Quad for Plant {
            fn face(&self) -> Face { Face { position: [-2, -1, 8], direction: 0, state: 52 } }
            fn y_span(&self) -> [f32; 2] { [0.0, 0.5] }
            fn surface(&self) -> FaceSurface { FaceSurface::CrossedPlant }
            fn plant_offset(&self) -> [f32; 3] { [0.125, 0.0, -0.25] }
        }
        let vertices = triangles(&[Plant]);
        assert_eq!(vertices.len(), 24);
        assert_eq!(vertices.len(), quad_count(&Plant) * 6);
        for tri in vertices.chunks_exact(3) {
            let [a, b, c] = [tri[0].position, tri[1].position, tri[2].position];
            let ab: [f32; 3] = std::array::from_fn(|i| b[i] - a[i]);
            let ac: [f32; 3] = std::array::from_fn(|i| c[i] - a[i]);
            let cross = [ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2], ab[0] * ac[1] - ab[1] * ac[0]];
            assert!(cross.into_iter().zip(tri[0].normal).map(|(x, y)| x*y).sum::<f32>() > 0.0);
            assert!(tri.iter().all(|vertex| vertex.state == 52 && (-1.0..=-0.5).contains(&vertex.position[1])));
        }
        assert!(vertices.iter().any(|v| v.position[2] < 8.0));
        assert!(vertices.iter().all(|v| v.position[0] > -2.0));
    }

    #[test]
    fn leaf_cutout_has_three_quarters_coverage_with_no_extra_quad_budget() {
        struct Leaf;
        impl Quad for Leaf {
            fn face(&self) -> Face { Face { position: [0; 3], direction: 4, state: 0 } }
            fn y_span(&self) -> [f32; 2] { [0.0, 1.0] }
            fn surface(&self) -> FaceSurface { FaceSurface::LeafCutout }
        }
        let vertices = triangles(&[Leaf]);
        assert_eq!(quad_count(&Leaf), 4);
        assert_eq!(vertices.len(), 24);
        let total_area: f32 = vertices.chunks_exact(3).map(|v| {
            let [a, b, c] = [v[0].position, v[1].position, v[2].position];
            assert_eq!([a[2], b[2], c[2]], [1.0; 3]);
            let center_is_covered = (0..2).all(|axis| {
                let mid = (a[axis] + b[axis] + c[axis]) / 3.0;
                (0.25..0.75).contains(&mid)
            });
            assert!(!center_is_covered);
            ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) * 0.5
        }).sum();
        assert_eq!(total_area, 0.75);
    }

    #[test]
    fn glass_frame_has_pinned_open_center_and_outward_non_overlapping_strips() {
        use crate::{mesh::mesh_section, world::World};
        let mut world = World::default();
        world.set_block(-1, 0, 0, 562);
        let faces = mesh_section(&world, [-1, 0, 0]);
        assert_eq!(faces.len(), 6);
        let inner = 1.0 - FRAME_WIDTH;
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
                        || tri.iter().all(|v| v.position[i] - base[i] >= inner)
                }));
                let ab: [f32; 3] = std::array::from_fn(|i| tri[1].position[i] - tri[0].position[i]);
                let ac: [f32; 3] = std::array::from_fn(|i| tri[2].position[i] - tri[0].position[i]);
                let a = (axis + 1) % 3;
                let b = (axis + 2) % 3;
                let area = (ab[a] * ac[b] - ab[b] * ac[a]) * tri[0].normal[axis];
                assert!(area > 0.0);
                double_area += area;
            }
            assert_eq!(double_area, 2.0 * (1.0 - (inner - FRAME_WIDTH).powi(2)));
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
