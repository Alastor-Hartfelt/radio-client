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
