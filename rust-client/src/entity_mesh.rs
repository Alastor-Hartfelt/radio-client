//! Original low-poly entity markers for the voxel preview. They are neither
//! Minecraft assets nor a protocol entity registry, and carry no hitbox semantics.

use crate::{geometry, mesh::Face};

pub const MAX_ENTITY_PROXIES: usize = 128;
// f32 still gives enough fractional precision for the smallest model details
// at this distance. A later camera-relative renderer can extend the range.
pub const MAX_PROXY_COORDINATE: f64 = 262_144.0;
pub const PROXY_VERTEX_STRIDE: usize = 9;
const VERTICES_PER_BOX: usize = 36;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Player,
    Pig,
    Item,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityProxy {
    pub kind: ProxyKind,
    /// Base of the marker at the entity's world position.
    pub position: [f64; 3],
    /// Java yaw in degrees: 0 faces +Z, 90 faces -X.
    pub yaw: f32,
    /// Java pitch in degrees: positive tilts the head/front down.
    pub pitch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityMeshError {
    TooManyProxies { count: usize },
    NonFinitePose { index: usize },
    CoordinateOutOfRange { index: usize },
}

#[derive(Clone, Copy)]
struct Part {
    min: [f32; 3],
    max: [f32; 3],
    rgb: [f32; 3],
    pitch_pivot: Option<[f32; 3]>,
}

const fn body(min: [f32; 3], max: [f32; 3], rgb: [f32; 3]) -> Part {
    Part {
        min,
        max,
        rgb,
        pitch_pivot: None,
    }
}

const fn tilts(min: [f32; 3], max: [f32; 3], rgb: [f32; 3], pivot: [f32; 3]) -> Part {
    Part {
        min,
        max,
        rgb,
        pitch_pivot: Some(pivot),
    }
}

const BLUE: [f32; 3] = [0.14, 0.55, 0.93];
const CYAN: [f32; 3] = [0.31, 0.80, 0.98];
const NAVY: [f32; 3] = [0.07, 0.13, 0.26];
const PINK: [f32; 3] = [0.97, 0.34, 0.64];
const ROSE: [f32; 3] = [0.91, 0.18, 0.49];
const GOLD: [f32; 3] = [1.00, 0.70, 0.09];
const YELLOW: [f32; 3] = [1.00, 0.91, 0.34];
const VIOLET: [f32; 3] = [0.61, 0.42, 0.88];
const PLAYER_PIVOT: [f32; 3] = [0.0, 1.49, 0.0];
const PIG_PIVOT: [f32; 3] = [0.0, 0.72, 0.49];
const ITEM_PIVOT: [f32; 3] = [0.0, 0.23, 0.0];

const PLAYER: &[Part] = &[
    body([-0.10, 0.0, -0.11], [-0.03, 0.73, 0.13], NAVY),
    body([0.03, 0.0, -0.11], [0.10, 0.73, 0.13], NAVY),
    body([-0.23, 0.65, -0.14], [0.23, 1.36, 0.14], BLUE),
    body([-0.37, 0.68, -0.10], [-0.24, 1.27, 0.10], CYAN),
    body([0.24, 0.68, -0.10], [0.37, 1.27, 0.10], CYAN),
    tilts([-0.19, 1.32, -0.18], [0.19, 1.72, 0.18], CYAN, PLAYER_PIVOT),
    tilts([-0.15, 1.48, 0.18], [0.15, 1.62, 0.22], NAVY, PLAYER_PIVOT),
];

const PIG: &[Part] = &[
    body([-0.25, 0.0, -0.43], [-0.10, 0.43, -0.26], ROSE),
    body([0.10, 0.0, -0.43], [0.25, 0.43, -0.26], ROSE),
    body([-0.25, 0.0, 0.27], [-0.10, 0.43, 0.44], ROSE),
    body([0.10, 0.0, 0.27], [0.25, 0.43, 0.44], ROSE),
    body([-0.31, 0.35, -0.55], [0.31, 0.81, 0.51], PINK),
    tilts([-0.23, 0.43, 0.43], [0.23, 0.90, 0.79], PINK, PIG_PIVOT),
    tilts([-0.14, 0.53, 0.78], [0.14, 0.70, 0.94], ROSE, PIG_PIVOT),
];

const ITEM: &[Part] = &[
    tilts([-0.17, 0.11, -0.12], [0.17, 0.33, 0.12], GOLD, ITEM_PIVOT),
    tilts([-0.09, 0.32, -0.08], [0.09, 0.39, 0.08], YELLOW, ITEM_PIVOT),
];

const OTHER: &[Part] = &[
    body([-0.22, 0.02, -0.22], [0.22, 0.67, 0.22], VIOLET),
    body([-0.13, 0.67, -0.13], [0.13, 0.82, 0.13], NAVY),
];

fn parts(kind: ProxyKind) -> &'static [Part] {
    match kind {
        ProxyKind::Player => PLAYER,
        ProxyKind::Pig => PIG,
        ProxyKind::Item => ITEM,
        ProxyKind::Other => OTHER,
    }
}

/// Packed position, normal, RGB (nine floats per vertex), in input order.
/// Invalid input returns an error rather than uploading malformed coordinates.
pub fn entity_vertices(proxies: &[EntityProxy]) -> Result<Vec<f32>, EntityMeshError> {
    entity_vertices_with_hurt(proxies, None)
}

/// Render one uniquely selected, already-vetted proxy with an original
/// muted warm tint. Selection is an index into this frame's submitted
/// proxies; an absent or out-of-range index leaves all colors unchanged.
pub fn entity_vertices_with_hurt(
    proxies: &[EntityProxy],
    hurt_index: Option<usize>,
) -> Result<Vec<f32>, EntityMeshError> {
    entity_vertices_with_hurt_and_head(proxies, hurt_index, |_| None)
}

/// Optional absolute Java head yaw, indexed by the submitted proxy. The
/// head and its front detail share their existing pivot on Pig/Player only.
/// Body and pitch remain independently derived from the sampled body pose.
pub(crate) fn entity_vertices_with_hurt_and_head(
    proxies: &[EntityProxy],
    hurt_index: Option<usize>,
    mut head_yaw: impl FnMut(usize) -> Option<f32>,
) -> Result<Vec<f32>, EntityMeshError> {
    if proxies.len() > MAX_ENTITY_PROXIES {
        return Err(EntityMeshError::TooManyProxies {
            count: proxies.len(),
        });
    }
    let mut boxes = 0;
    for (index, proxy) in proxies.iter().enumerate() {
        if !proxy.position.iter().all(|v| v.is_finite())
            || !proxy.yaw.is_finite()
            || !proxy.pitch.is_finite()
        {
            return Err(EntityMeshError::NonFinitePose { index });
        }
        if proxy
            .position
            .iter()
            .any(|v| v.abs() > MAX_PROXY_COORDINATE)
        {
            return Err(EntityMeshError::CoordinateOutOfRange { index });
        }
        boxes += parts(proxy.kind).len();
    }
    let mut output = Vec::with_capacity(boxes * VERTICES_PER_BOX * PROXY_VERTEX_STRIDE);
    if proxies.is_empty() {
        return Ok(output);
    }

    // Reuse the same outward face windings and unit normals as terrain cubes.
    let faces: [Face; 6] = std::array::from_fn(|direction| Face {
        position: [0, 0, 0],
        direction: direction as u8,
        state: 0,
    });
    let unit = geometry::triangles(&faces);
    for (index, proxy) in proxies.iter().enumerate() {
        let body_yaw = proxy.yaw.rem_euclid(360.0);
        let yaw = body_yaw.to_radians().sin_cos();
        let override_yaw = head_yaw(index);
        if override_yaw.is_some_and(|value| !value.is_finite()) {
            return Err(EntityMeshError::NonFinitePose { index });
        }
        let relative_head = override_yaw
            .filter(|_| matches!(proxy.kind, ProxyKind::Player | ProxyKind::Pig))
            .map(|value| (value.rem_euclid(360.0) - body_yaw).rem_euclid(360.0))
            .filter(|value| *value != 0.0 && *value != 360.0)
            .map(|value| value.to_radians().sin_cos());
        // Handles both signed angles and packed rotations presented as 0..360.
        let pitch = ((proxy.pitch.rem_euclid(360.0) + 180.0).rem_euclid(360.0) - 180.0)
            .clamp(-90.0, 90.0)
            .to_radians()
            .sin_cos();
        for part in parts(proxy.kind) {
            let rgb = if hurt_index == Some(index) {
                muted_hurt_color(part.rgb)
            } else {
                part.rgb
            };
            for vertex in &unit {
                let mut local: [f32; 3] = std::array::from_fn(|i| {
                    part.min[i] + (part.max[i] - part.min[i]) * vertex.position[i]
                });
                let mut normal = vertex.normal;
                if let Some(pivot) = part.pitch_pivot {
                    let centered = std::array::from_fn(|i| local[i] - pivot[i]);
                    let mut tilted = rotate_pitch(centered, pitch);
                    normal = rotate_pitch(normal, pitch);
                    if let Some(head) = relative_head {
                        tilted = rotate_yaw(tilted, head);
                        normal = rotate_yaw(normal, head);
                    }
                    local = std::array::from_fn(|i| tilted[i] + pivot[i]);
                }
                let local = rotate_yaw(local, yaw);
                let position: [f32; 3] =
                    std::array::from_fn(|i| (proxy.position[i] + f64::from(local[i])) as f32);
                output.extend_from_slice(&position);
                output.extend_from_slice(&rotate_yaw(normal, yaw));
                output.extend_from_slice(&rgb);
            }
        }
    }
    Ok(output)
}

fn muted_hurt_color(base: [f32; 3]) -> [f32; 3] {
    let red = [0.78, 0.20, 0.12];
    std::array::from_fn(|channel| base[channel] * 0.20 + red[channel] * 0.80)
}

fn rotate_yaw([x, y, z]: [f32; 3], (sin, cos): (f32, f32)) -> [f32; 3] {
    [cos * x - sin * z, y, sin * x + cos * z]
}

fn rotate_pitch([x, y, z]: [f32; 3], (sin, cos): (f32, f32)) -> [f32; 3] {
    [x, cos * y - sin * z, sin * y + cos * z]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(kind: ProxyKind) -> EntityProxy {
        EntityProxy {
            kind,
            position: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    fn vertices(data: &[f32]) -> impl Iterator<Item = &[f32]> {
        data.chunks_exact(PROXY_VERTEX_STRIDE)
    }

    fn mean_position(data: &[f32]) -> [f32; 3] {
        let count = vertices(data).count() as f32;
        std::array::from_fn(|i| vertices(data).map(|v| v[i]).sum::<f32>() / count)
    }

    fn almost(a: f32, b: f32) -> bool {
        (a - b).abs() < 1.0e-4
    }

    #[test]
    fn absolute_head_yaw_moves_only_pig_head_and_its_normals() {
        let body = proxy(ProxyKind::Pig);
        let original = entity_vertices(&[body]).unwrap();
        let turned = entity_vertices_with_hurt_and_head(&[body], None, |_| Some(90.0)).unwrap();
        let head = 5 * VERTICES_PER_BOX * PROXY_VERTEX_STRIDE;
        assert_eq!(original.len(), turned.len());
        assert_eq!(&original[..head], &turned[..head]);
        let snout = head + VERTICES_PER_BOX * PROXY_VERTEX_STRIDE;
        assert!(mean_position(&turned[snout..])[0] < -0.25);
        assert!(almost(mean_position(&turned[snout..])[2], PIG_PIVOT[2]));
        assert!(vertices(&original[snout..]).zip(vertices(&turned[snout..]))
            .any(|(before, after)| almost(before[5], 1.0) && almost(after[3], -1.0)
                && almost(after[5], 0.0) && before[6..] == after[6..]));
        let item = proxy(ProxyKind::Item);
        assert_eq!(entity_vertices(&[item]).unwrap(),
            entity_vertices_with_hurt_and_head(&[item], None, |_| Some(90.0)).unwrap());
        assert_eq!(entity_vertices_with_hurt_and_head(&[body], None, |_| Some(f32::NAN)),
            Err(EntityMeshError::NonFinitePose { index: 0 }));
    }

    #[test]
    fn models_have_distinct_colors_and_silhouettes() {
        let mut maxima = Vec::new();
        for (kind, model, color) in [
            (ProxyKind::Player, PLAYER, BLUE),
            (ProxyKind::Pig, PIG, PINK),
            (ProxyKind::Item, ITEM, GOLD),
            (ProxyKind::Other, OTHER, VIOLET),
        ] {
            let data = entity_vertices(&[proxy(kind)]).unwrap();
            assert_eq!(
                data.len(),
                model.len() * VERTICES_PER_BOX * PROXY_VERTEX_STRIDE
            );
            assert!(vertices(&data).any(|v| v[6..9] == color));
            assert!(data.iter().all(|x| x.is_finite()));
            maxima.push(vertices(&data).map(|v| v[1]).fold(0.0, f32::max));
        }
        assert!(maxima[0] > maxima[1]);
        assert!(maxima[1] > maxima[3]);
        assert!(maxima[3] > maxima[2]);
    }

    #[test]
    fn pig_snout_tracks_java_yaw_and_pitch_while_legs_stay_upright() {
        let mut pig = proxy(ProxyKind::Pig);
        pig.position = [-4.0, -16.0, 8.0];
        let stride = VERTICES_PER_BOX * PROXY_VERTEX_STRIDE;
        let snout = (PIG.len() - 1) * stride;
        let standing = entity_vertices(&[pig]).unwrap();
        let a = mean_position(&standing[snout..]);
        assert!(almost(a[0], -4.0));
        assert!(a[2] > 8.8);

        pig.yaw = 90.0;
        let turned = entity_vertices(&[pig]).unwrap();
        let b = mean_position(&turned[snout..]);
        assert!(b[0] < -4.8);
        assert!(almost(b[2], 8.0));
        assert!(vertices(&turned[snout..]).any(|v| almost(v[3], -1.0)));

        pig.yaw = 0.0;
        pig.pitch = 45.0;
        let down = entity_vertices(&[pig]).unwrap();
        assert_eq!(&down[..stride * 5], &standing[..stride * 5]);
        assert!(mean_position(&down[snout..])[1] < a[1]);
        pig.pitch = 315.0;
        let up = entity_vertices(&[pig]).unwrap();
        assert!(mean_position(&up[snout..])[1] > a[1]);
    }

    #[test]
    fn transformed_faces_keep_outward_unit_normals_for_backface_culling() {
        let mut player = proxy(ProxyKind::Player);
        player.yaw = 39.0;
        player.pitch = 16.0;
        let data = entity_vertices(&[player]).unwrap();
        for tri in data.chunks_exact(3 * PROXY_VERTEX_STRIDE) {
            let [a, b, c] = [0, PROXY_VERTEX_STRIDE, 2 * PROXY_VERTEX_STRIDE];
            let edge: [f32; 3] = std::array::from_fn(|i| tri[b + i] - tri[a + i]);
            let other: [f32; 3] = std::array::from_fn(|i| tri[c + i] - tri[a + i]);
            let cross = [
                edge[1] * other[2] - edge[2] * other[1],
                edge[2] * other[0] - edge[0] * other[2],
                edge[0] * other[1] - edge[1] * other[0],
            ];
            let normal = &tri[3..6];
            assert!(almost(normal.iter().map(|v| v * v).sum(), 1.0));
            assert!(cross.iter().zip(normal).map(|(x, y)| x * y).sum::<f32>() > 0.0);
        }
    }

    #[test]
    fn rejects_bad_positions_rotations_and_oversized_batches() {
        let mut item = proxy(ProxyKind::Item);
        assert!(entity_vertices(&[]).unwrap().is_empty());
        assert_eq!(
            entity_vertices(&[item; MAX_ENTITY_PROXIES + 1]),
            Err(EntityMeshError::TooManyProxies {
                count: MAX_ENTITY_PROXIES + 1
            }),
        );
        item.position[0] = MAX_PROXY_COORDINATE;
        assert!(entity_vertices(&[item]).is_ok());
        item.position[0] += 1.0;
        assert_eq!(
            entity_vertices(&[item]),
            Err(EntityMeshError::CoordinateOutOfRange { index: 0 })
        );
        item.position = [0.0, f64::INFINITY, 0.0];
        assert_eq!(
            entity_vertices(&[proxy(ProxyKind::Other), item]),
            Err(EntityMeshError::NonFinitePose { index: 1 })
        );
        item.position = [0.0; 3];
        item.yaw = f32::NAN;
        assert_eq!(
            entity_vertices(&[item]),
            Err(EntityMeshError::NonFinitePose { index: 0 })
        );
        item.yaw = 0.0;
        item.pitch = f32::INFINITY;
        assert_eq!(
            entity_vertices(&[item]),
            Err(EntityMeshError::NonFinitePose { index: 0 })
        );
    }
    #[test]
    fn only_selected_proxy_changes_color_without_changing_pose_or_geometry() {
        let pigs = [
            EntityProxy {
                position: [1.0, -1.0, 2.0],
                ..proxy(ProxyKind::Pig)
            },
            EntityProxy {
                position: [4.0, -1.0, 3.0],
                ..proxy(ProxyKind::Pig)
            },
        ];
        let ordinary = entity_vertices(&pigs).unwrap();
        let tinted = entity_vertices_with_hurt(&pigs, Some(1)).unwrap();
        let first_end = PIG.len() * VERTICES_PER_BOX * PROXY_VERTEX_STRIDE;
        assert_eq!(tinted.len(), ordinary.len());
        assert_eq!(&ordinary[..first_end], &tinted[..first_end]);
        for (old, new) in vertices(&ordinary[first_end..]).zip(vertices(&tinted[first_end..])) {
            assert_eq!(old[..6], new[..6]);
            assert_eq!(new[6..9], muted_hurt_color([old[6], old[7], old[8]]));
            assert!(new[6] > new[7] + 0.35 && new[6] > new[8] + 0.35);
        }
        assert_eq!(entity_vertices_with_hurt(&pigs, None).unwrap(), ordinary);
        assert_eq!(entity_vertices_with_hurt(&pigs, Some(2)).unwrap(), ordinary);
    }
}
