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
pub fn triangles(faces: &[impl Quad]) -> Vec<Vertex> {
    let mut out = Vec::with_capacity(faces.len().saturating_mul(6));
    for quad in faces {
        let f = quad.face();
        let [min_y, max_y] = quad.y_span();
        let d = f.direction as usize;
        if d >= 6 {
            continue;
        }
        for i in [0, 1, 2, 0, 2, 3] {
            let mut c = CORNERS[d][i];
            c[1] = min_y + c[1] * (max_y - min_y);
            out.push(Vertex {
                position: std::array::from_fn(|j| f.position[j] as f32 + c[j]),
                normal: NORMALS[d],
                state: f.state,
            });
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Face;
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
