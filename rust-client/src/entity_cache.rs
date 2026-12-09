//! Bounded numeric entity snapshots for a preview. No packet interpretation,
//! local player ownership, entity behavior, simulation, or interpolation.

use std::collections::BTreeMap;

/// Local preview policies, not limits on a Minecraft server's world.
pub const MAX_TRACKED_ENTITIES: usize = 256;
pub const POSITION_LIMIT: f64 = 30_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntitySnapshot {
    pub id: i32,
    pub kind: i32,
    pub position: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityCacheError {
    InvalidEntityId(i32),
    InvalidKind(i32),
    InvalidPosition,
    InvalidRotation,
    DuplicateEntity(i32),
    UnknownEntity(i32),
    Full,
    GenerationExhausted,
}

#[derive(Debug)]
struct Entry {
    snapshot: EntitySnapshot,
    generation: u64,
}

/// Owns remote preview snapshots. Authoritative removal ends their lifetime;
/// stationary entities are not expired just because movement is infrequent.
#[derive(Debug, Default)]
pub struct EntityCache {
    entries: BTreeMap<i32, Entry>,
    generation: u64,
}

impl EntityCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: i32) -> Option<&EntitySnapshot> {
        self.entries.get(&id).map(|entry| &entry.snapshot)
    }

    /// A local lifetime token, stable for pose changes and different if an ID
    /// is removed and reused. Tokens are scoped to one cache instance.
    pub fn generation(&self, id: i32) -> Option<u64> {
        self.entries.get(&id).map(|entry| entry.generation)
    }

    /// Stable increasing ID order for downstream preview consumers.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &EntitySnapshot> + '_ {
        self.entries.values().map(|entry| &entry.snapshot)
    }

    pub fn insert(&mut self, snapshot: EntitySnapshot) -> Result<(), EntityCacheError> {
        validate_id(snapshot.id)?;
        if snapshot.kind < 0 {
            return Err(EntityCacheError::InvalidKind(snapshot.kind));
        }
        validate_pose(snapshot.position, snapshot.yaw, snapshot.pitch)?;
        if self.entries.contains_key(&snapshot.id) {
            return Err(EntityCacheError::DuplicateEntity(snapshot.id));
        }
        if self.entries.len() >= MAX_TRACKED_ENTITIES {
            return Err(EntityCacheError::Full);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(EntityCacheError::GenerationExhausted)?;
        self.entries.insert(
            snapshot.id,
            Entry {
                snapshot,
                generation,
            },
        );
        self.generation = generation;
        Ok(())
    }

    /// Removing an unknown ID is harmless because the cache only tracks a subset.
    pub fn remove(&mut self, id: i32) -> Option<EntitySnapshot> {
        self.entries.remove(&id).map(|entry| entry.snapshot)
    }

    /// Reset on world changes without recycling still-observable lifetime tokens.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn set_position(
        &mut self,
        id: i32,
        position: [f64; 3],
        on_ground: bool,
    ) -> Result<(), EntityCacheError> {
        self.update_pose(id, Some(position), None, on_ground)
    }

    /// Update any supplied pose fields together. Omitted fields retain their
    /// previous values, and invalid updates leave the entire snapshot unchanged.
    pub fn update_pose(
        &mut self,
        id: i32,
        position: Option<[f64; 3]>,
        rotation: Option<[f32; 2]>,
        on_ground: bool,
    ) -> Result<(), EntityCacheError> {
        validate_id(id)?;
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(EntityCacheError::UnknownEntity(id))?;
        let position = position.unwrap_or(entry.snapshot.position);
        let [yaw, pitch] = rotation.unwrap_or([entry.snapshot.yaw, entry.snapshot.pitch]);
        validate_pose(position, yaw, pitch)?;
        entry.snapshot.position = position;
        entry.snapshot.yaw = yaw;
        entry.snapshot.pitch = pitch;
        entry.snapshot.on_ground = on_ground;
        Ok(())
    }

    /// Apply a normalized world-space movement, not raw Minecraft wire deltas.
    /// For quantized network deltas first resolve against the current base using
    /// the appropriate wire codec, then apply its absolute result via update_pose.
    pub fn relative_move(
        &mut self,
        id: i32,
        delta: [f64; 3],
        rotation: Option<[f32; 2]>,
        on_ground: bool,
    ) -> Result<(), EntityCacheError> {
        validate_id(id)?;
        let entry = self.get(id).ok_or(EntityCacheError::UnknownEntity(id))?;
        let position = std::array::from_fn(|axis| {
            if delta[axis] == 0.0 {
                entry.position[axis]
            } else {
                entry.position[axis] + delta[axis]
            }
        });
        self.update_pose(id, Some(position), rotation, on_ground)
    }
}

fn validate_id(id: i32) -> Result<(), EntityCacheError> {
    if id < 0 {
        Err(EntityCacheError::InvalidEntityId(id))
    } else {
        Ok(())
    }
}

fn validate_pose(position: [f64; 3], yaw: f32, pitch: f32) -> Result<(), EntityCacheError> {
    if !position
        .iter()
        .all(|v| (-POSITION_LIMIT..=POSITION_LIMIT).contains(v))
    {
        return Err(EntityCacheError::InvalidPosition);
    }
    if !yaw.is_finite() || !pitch.is_finite() {
        return Err(EntityCacheError::InvalidRotation);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(id: i32) -> EntitySnapshot {
        EntitySnapshot {
            id,
            kind: 15,
            position: [1.125, 64.0, -1.25],
            yaw: 90.0,
            pitch: 0.0,
            on_ground: true,
        }
    }

    #[test]
    fn tracks_pose_changes_without_changing_lifetime() {
        let mut cache = EntityCache::new();
        cache.insert(entity(19)).unwrap();
        let lifetime = cache.generation(19).unwrap();
        cache
            .relative_move(19, [0.0, 0.5, -2.25], Some([-45.0f32, 12.0]), false)
            .unwrap();
        assert_eq!(
            cache.get(19),
            Some(&EntitySnapshot {
                position: [1.125, 64.5, -3.5],
                yaw: -45.0,
                pitch: 12.0,
                on_ground: false,
                ..entity(19)
            })
        );
        cache.set_position(19, [-120.0, 67.0, 325.0], true).unwrap();
        cache
            .update_pose(19, None, Some([120.0, -1.0]), true)
            .unwrap();
        assert_eq!(cache.get(19).unwrap().position, [-120.0, 67.0, 325.0]);
        assert_eq!(cache.get(19).unwrap().yaw, 120.0);
        assert_eq!(cache.get(19).unwrap().pitch, -1.0);
        assert!(cache.get(19).unwrap().on_ground);
        assert_eq!(cache.generation(19), Some(lifetime));
    }

    #[test]
    fn unknown_removal_is_harmless_and_reused_ids_begin_new_lifetimes() {
        let mut cache = EntityCache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.remove(0), None);
        assert_eq!(
            cache.set_position(0, [0.0; 3], true),
            Err(EntityCacheError::UnknownEntity(0))
        );
        cache.insert(entity(0)).unwrap();
        let first_generation = cache.generation(0).unwrap();
        assert_eq!(cache.remove(0), Some(entity(0)));
        assert_eq!(cache.generation(0), None);
        cache.insert(entity(0)).unwrap();
        let second_generation = cache.generation(0).unwrap();
        assert!(second_generation > first_generation);
        cache.clear();
        cache.insert(entity(0)).unwrap();
        assert!(cache.generation(0).unwrap() > second_generation);
    }

    #[test]
    fn capacity_and_duplicates_do_not_replace_other_entities() {
        let mut cache = EntityCache::new();
        for index in (0..MAX_TRACKED_ENTITIES as i32).rev() {
            cache.insert(entity(index)).unwrap();
        }
        assert_eq!(cache.len(), MAX_TRACKED_ENTITIES);
        assert_eq!(cache.iter().len(), MAX_TRACKED_ENTITIES);
        assert!(cache
            .iter()
            .enumerate()
            .all(|(index, entry)| entry.id == index as i32));
        assert_eq!(
            cache.insert(entity(0)),
            Err(EntityCacheError::DuplicateEntity(0))
        );
        assert_eq!(cache.insert(entity(i32::MAX)), Err(EntityCacheError::Full));
        assert_eq!(cache.get(0), Some(&entity(0)));
        assert_eq!(cache.remove(0), Some(entity(0)));
        cache.insert(entity(i32::MAX)).unwrap();
        assert_eq!(cache.iter().last().map(|entry| entry.id), Some(i32::MAX));
        assert_eq!(cache.len(), MAX_TRACKED_ENTITIES);
    }

    #[test]
    fn invalid_positions_rotations_and_ids_do_not_mutate_valid_entries() {
        let mut cache = EntityCache::new();
        let original = entity(11);
        cache.insert(original).unwrap();
        let lifetime = cache.generation(11);
        for position in [
            [f64::NAN, 0.0, 0.0],
            [0.0, f64::INFINITY, 0.0],
            [0.0, 0.0, -POSITION_LIMIT - 1.0],
        ] {
            assert_eq!(
                cache.set_position(11, position, false),
                Err(EntityCacheError::InvalidPosition)
            );
            assert_eq!(
                cache.insert(EntitySnapshot {
                    id: 12,
                    position,
                    ..original
                }),
                Err(EntityCacheError::InvalidPosition)
            );
        }
        assert_eq!(
            cache.relative_move(11, [POSITION_LIMIT, 0.0, 0.0], None, false),
            Err(EntityCacheError::InvalidPosition)
        );
        assert_eq!(
            cache.update_pose(11, Some([0.0; 3]), Some([0.0, f32::NAN]), false),
            Err(EntityCacheError::InvalidRotation)
        );
        assert_eq!(
            cache.insert(entity(-1)),
            Err(EntityCacheError::InvalidEntityId(-1))
        );
        assert_eq!(
            cache.insert(EntitySnapshot {
                id: 20,
                kind: -3,
                ..original
            }),
            Err(EntityCacheError::InvalidKind(-3))
        );
        assert_eq!(cache.get(11), Some(&original));
        assert_eq!(cache.generation(11), lifetime);
        assert_eq!(cache.len(), 1);
    }
}
