//! Ray hit detection for bounded entity previews. Only synthetic game entities.
#[derive(Clone, Copy, Debug)]
pub struct TargetBounds {
    pub id: i32,
    pub origin: [f64; 3],
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityHit {
    pub id: i32,
    pub distance: f64,
    pub relative_hit: [f64; 3],
}

pub fn nearest(
    origin: [f32; 3],
    forward: [f32; 3],
    reach: f32,
    candidates: impl IntoIterator<Item = TargetBounds>,
) -> Option<EntityHit> {
    if !reach.is_finite()
        || !(0.0..=6.0).contains(&reach)
        || reach == 0.0
        || origin.iter().chain(&forward).any(|v| !v.is_finite())
    {
        return None;
    }
    let eye = origin.map(f64::from);
    let vector = forward.map(f64::from);
    let norm = vector.into_iter().map(|v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm < 1e-6 {
        return None;
    }
    let ray = vector.map(|v| v / norm);
    candidates
        .into_iter()
        .take(256)
        .filter_map(|target| {
            if target.id < 0
                || target
                    .origin
                    .iter()
                    .any(|pos| !pos.is_finite() || pos.abs() > 1_000_000.0)
                || !(0.01..=8.0).contains(&target.width)
                || !(0.01..=8.0).contains(&target.height)
            {
                return None;
            }
            let radius = target.width / 2.0;
            let min = [
                target.origin[0] - radius,
                target.origin[1],
                target.origin[2] - radius,
            ];
            let max = [
                target.origin[0] + radius,
                target.origin[1] + target.height,
                target.origin[2] + radius,
            ];
            let mut near = 0.0_f64;
            let mut far = f64::from(reach);
            for i in 0..3 {
                if ray[i].abs() < 1e-10 {
                    if eye[i] < min[i] || eye[i] > max[i] {
                        return None;
                    }
                } else {
                    let a = (min[i] - eye[i]) / ray[i];
                    let b = (max[i] - eye[i]) / ray[i];
                    near = near.max(a.min(b));
                    far = far.min(a.max(b));
                    if near > far {
                        return None;
                    }
                }
            }
            let relative_hit = std::array::from_fn(|i| eye[i] + ray[i] * near - target.origin[i]);
            Some(EntityHit {
                id: target.id,
                distance: near,
                relative_hit,
            })
        })
        .min_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(&b.id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(id: i32, x: f64, z: f64) -> TargetBounds {
        TargetBounds {
            id,
            origin: [x, 1.0, z],
            width: 1.0,
            height: 2.0,
        }
    }

    #[test]
    fn selects_nearest_hit_and_returns_local_impact_position() {
        let result = nearest(
            [0.0, 2.6, 0.0],
            [0.0, 0.0, -1.0],
            5.0,
            [
                sample(2, 0.0, -4.0),
                sample(3, 0.0, -3.0),
                sample(1, 0.0, -3.0),
                sample(8, 3.0, -1.0),
            ],
        )
        .unwrap();
        assert_eq!(result.id, 1);
        assert_eq!(result.distance, 2.5);
        assert_eq!(result.relative_hit[2], 0.5);
        assert!((result.relative_hit[1] - 1.6).abs() < 1e-5);
    }

    #[test]
    fn caps_reach_rejects_bad_bounds_and_ignores_behind_ray() {
        let target = sample(1, 0.0, -4.0);
        assert!(nearest([0.0, 2.6, 0.0], [0.0, 0.0, -1.0], 3.4, [target]).is_none());
        assert!(nearest([0.0, 2.6, 0.0], [0.0, 0.0, 1.0], 5.0, [target]).is_none());
        assert!(nearest([f32::NAN, 2.6, 0.0], [0.0, 0.0, -1.0], 5.0, [target]).is_none());
        assert!(nearest(
            [0.0, 2.6, 0.0],
            [0.0, 0.0, -1.0],
            5.0,
            [TargetBounds {
                width: f64::NAN,
                ..target
            }]
        )
        .is_none());
    }
}
