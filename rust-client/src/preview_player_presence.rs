//! Bounded server-declared identities, only for the local read-only preview.
//! No remote lookup, display-name components, identity verification or writes.
use std::collections::BTreeMap;

type Uuid = [u8; 16];
const MAX_PROFILES: usize = 64;
const MAX_UNBOUND_RECEIPT_AGE: u64 = 128;

struct Profile {
    name: String,
    born: u64,
}
struct Actor {
    id: i32,
    generation: u64,
    uuid: Uuid,
    bound: bool,
}

#[derive(Default)]
pub(crate) struct Presence {
    local: Option<Uuid>,
    clock: u64,
    saturated_actors: bool,
    profiles: BTreeMap<Uuid, Profile>,
    actors: BTreeMap<i32, Actor>,
}

impl Presence {
    pub(crate) fn local_profile(&mut self, uuid: Uuid) {
        self.reset_world();
        self.local = Some(uuid);
    }

    pub(crate) fn reset_world(&mut self) {
        self.clock = 0;
        self.saturated_actors = false;
        self.profiles.clear();
        self.actors.clear();
    }

    fn receipt(&mut self) {
        self.clock = self.clock.saturating_add(1);
        self.profiles.retain(|uuid, profile| {
            self.clock - profile.born <= MAX_UNBOUND_RECEIPT_AGE
                || self
                    .actors
                    .values()
                    .any(|actor| actor.uuid == *uuid && actor.bound)
        });
    }

    pub(crate) fn profile(&mut self, uuid: Uuid, name: &str) {
        self.receipt();
        if self.saturated_actors || self.local.is_none_or(|local| local == uuid) || uuid == [0; 16]
        {
            return;
        }
        if name.is_empty()
            || name.len() > 16
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
        {
            self.remove_profile(uuid);
            return;
        }
        if self
            .profiles
            .get(&uuid)
            .is_some_and(|known| known.name != name)
        {
            // An in-place name change does not change a visible actor identity.
            self.remove_profile(uuid);
        }
        if self.profiles.contains_key(&uuid) || self.profiles.len() < MAX_PROFILES {
            self.profiles.insert(
                uuid,
                Profile {
                    name: name.to_owned(),
                    born: self.clock,
                },
            );
        }
    }

    pub(crate) fn spawn(&mut self, id: i32, generation: u64, uuid: Uuid) {
        self.receipt();
        if self.saturated_actors || self.local.is_none_or(|local| local == uuid) {
            return;
        }
        let duplicate = self.actors.values().any(|actor| actor.uuid == uuid);
        if duplicate {
            self.remove_profile(uuid);
        }
        if self.actors.len() < MAX_PROFILES {
            // Track even unnamed actors to retire a late profile at Remove.
            let bound = !duplicate && self.profiles.contains_key(&uuid);
            self.actors.insert(
                id,
                Actor {
                    id,
                    generation,
                    uuid,
                    bound,
                },
            );
        } else {
            // Cannot track every lifecycle; withhold all labels until reset.
            self.saturated_actors = true;
            self.actors.clear();
            self.profiles.clear();
        }
    }

    pub(crate) fn remove_profile(&mut self, uuid: Uuid) {
        self.receipt();
        self.profiles.remove(&uuid);
        for actor in self.actors.values_mut().filter(|actor| actor.uuid == uuid) {
            actor.bound = false;
        }
    }

    pub(crate) fn remove_actor(&mut self, id: i32) {
        self.receipt();
        if let Some(actor) = self.actors.remove(&id) {
            // A fresh actor generation needs a fresh server-owned profile.
            self.remove_profile(actor.uuid);
        }
    }

    pub(crate) fn rows(&self, generation: impl Fn(i32) -> Option<u64>) -> Vec<(i32, String)> {
        self.actors
            .values()
            .filter_map(|actor| {
                if !actor.bound || generation(actor.id) != Some(actor.generation) {
                    return None;
                }
                Some((actor.id, self.profiles.get(&actor.uuid)?.name.clone()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_needs_exact_uuid_first_and_same_actor_generation() {
        let mut p = Presence::default();
        p.local_profile([1; 16]);
        p.profile([1; 16], "OwnName");
        p.spawn(1, 1, [1; 16]);
        p.spawn(2, 2, [2; 16]);
        p.profile([2; 16], "TooLate");
        assert!(p.rows(|id| Some(id as u64)).is_empty());
        p.remove_actor(2);
        p.spawn(2, 3, [2; 16]);
        assert!(p.rows(|_| Some(3)).is_empty());
        p.profile([3; 16], "Radio_Peer");
        p.spawn(3, 4, [3; 16]);
        assert!(p.rows(|_| Some(3)).is_empty());
        assert_eq!(p.rows(|_| Some(4)), [(3, "Radio_Peer".into())]);
        p.remove_actor(3);
        p.spawn(3, 5, [3; 16]);
        assert!(p.rows(|_| Some(5)).is_empty());
        p.reset_world();
        assert!(p.rows(|_| Some(4)).is_empty());
    }

    #[test]
    fn never_display_markup_or_rebind_existing_actor_on_add_remove() {
        let mut p = Presence::default();
        p.local_profile([1; 16]);
        for name in [
            "",
            "bad<name",
            "Bad\u{200f}",
            "12345678901234567",
            "Bad Name",
        ] {
            p.profile([2; 16], name);
            p.spawn(2, 2, [2; 16]);
            assert!(p.rows(|_| Some(2)).is_empty());
        }
        p.profile([3; 16], "Name");
        p.spawn(3, 3, [3; 16]);
        p.remove_profile([3; 16]);
        p.profile([3; 16], "Again");
        assert!(p.rows(|_| Some(3)).is_empty());
        p.spawn(4, 4, [3; 16]);
        p.spawn(5, 5, [3; 16]);
        assert!(p.rows(|_| Some(4)).is_empty());
    }

    #[test]
    fn caps_unbound_profiles_and_never_adopts_expired_receipt() {
        let mut p = Presence::default();
        p.local_profile([254; 16]);
        for i in 1..=100 {
            p.profile([i; 16], "bounded");
        }
        assert_eq!(p.profiles.len(), MAX_PROFILES);
        for i in 0..=128 {
            p.remove_actor(i);
        }
        assert!(p.profiles.is_empty());
        p.spawn(9, 9, [2; 16]);
        assert!(p.rows(|_| Some(9)).is_empty());
    }
}

/// Conservative line of sight. Every traversed cell, including cells sharing
/// a face or corner along the ray, must be explicitly known resident air.
pub(crate) fn visible(
    camera: crate::camera::Camera,
    point: [f32; 3],
    width: u32,
    height: u32,
    mut known_air: impl FnMut([i32; 3]) -> bool,
) -> bool {
    if width == 0
        || height == 0
        || point
            .iter()
            .chain(camera.position.iter())
            .any(|p| !p.is_finite() || p.abs() > 1_000_000.0)
    {
        return false;
    }
    let [x, y, z] = camera.view(point);
    let limit = z * (65.0_f32.to_radians() / 2.0).tan();
    if !z.is_finite()
        || z <= 0.1
        || x.abs() >= limit * width as f32 / height as f32
        || y.abs() >= limit
    {
        return false;
    }
    let origin = camera.position.map(f64::from);
    let end = point.map(f64::from);
    let delta: [f64; 3] = std::array::from_fn(|axis| end[axis] - origin[axis]);
    if delta.iter().map(|d| d * d).sum::<f64>() > 64.0 {
        return false;
    }
    let mut cell = origin.map(|n| n.floor() as i32);
    let mut edge_mask = 0u8;
    let mut step = [0i32; 3];
    let mut until = [f64::INFINITY; 3];
    let mut increment = [f64::INFINITY; 3];
    for axis in 0..3 {
        if delta[axis] == 0.0 {
            if origin[axis].fract() == 0.0 {
                edge_mask |= 1 << axis;
            }
            continue;
        }
        step[axis] = if delta[axis] > 0.0 { 1 } else { -1 };
        until[axis] =
            (f64::from(cell[axis] + i32::from(step[axis] > 0)) - origin[axis]) / delta[axis];
        increment[axis] = 1.0 / delta[axis].abs();
    }
    let mut clear = |pos: [i32; 3]| {
        (0u8..8)
            .filter(|subset| subset & !edge_mask == 0)
            .all(|subset| {
                known_air(std::array::from_fn(|i| {
                    pos[i] - i32::from(subset & (1 << i) != 0)
                }))
            })
    };
    if !clear(cell) {
        return false;
    }
    for _ in 0..30 {
        let next = until[0].min(until[1]).min(until[2]);
        if next > 1.0 {
            return true;
        }
        let crossed = (0..3).fold(0u8, |mask, axis| {
            mask | (if (until[axis] - next).abs() <= 1e-10 {
                1 << axis
            } else {
                0
            })
        });
        if crossed == 0 {
            return false;
        }
        for subset in (1u8..8).filter(|subset| subset & !crossed == 0) {
            if !clear(std::array::from_fn(|axis| {
                cell[axis]
                    + if subset & (1 << axis) != 0 {
                        step[axis]
                    } else {
                        0
                    }
            })) {
                return false;
            }
        }
        for axis in 0..3 {
            if crossed & (1 << axis) != 0 {
                cell[axis] += step[axis];
                until[axis] += increment[axis];
            }
        }
    }
    false
}

#[cfg(test)]
mod sight_tests {
    use super::*;
    use crate::camera::Camera;

    #[test]
    fn current_view_refuses_hidden_behind_far_or_unknown_cells() {
        let cam = Camera {
            position: [8.5, 2.62, 12.5],
            yaw: 0.0,
            pitch: -0.24,
        };
        let actor = [8.5, 1.9, 8.5];
        assert!(visible(cam, actor, 900, 600, |_| true));
        assert!(!visible(cam, actor, 900, 600, |cell| cell[2] != 10));
        assert!(!visible(cam, [8.5, 1.9, 14.5], 900, 600, |_| true));
        assert!(!visible(cam, [8.5, 1.9, 3.0], 900, 600, |_| true));
        assert!(!visible(cam, [3.0, 1.9, 8.5], 900, 600, |_| true));
        assert!(!visible(cam, actor, 0, 600, |_| true));
    }
}
