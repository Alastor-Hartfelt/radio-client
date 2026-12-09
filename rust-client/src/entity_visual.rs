//! Bounded render-only entity smoothing for the synthetic preview.
//! Packet snapshots, collision/raycast caches, and server state are never changed.
use std::collections::BTreeMap;

use crate::entity_cache::{EntityCache, EntitySnapshot, MAX_TRACKED_ENTITIES, POSITION_LIMIT};

pub const INTERPOLATION_MS: f64 = 100.0;
pub const SNAP_DISTANCE: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateMode {
    Interpolate,
    Snap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityVisualError {
    InvalidTime,
    TimeWentBackwards,
    InvalidSnapshot,
    InvalidGeneration,
    StaleGeneration,
    Full,
}

#[derive(Debug)]
struct Track {
    target: EntitySnapshot,
    start: Option<(f64, EntitySnapshot)>,
    generation: u64,
}

impl Track {
    fn sample(&mut self, now_ms: f64) -> EntitySnapshot {
        let mut visual = self.target;
        let Some((since, from)) = self.start else {
            return visual;
        };
        let t = ((now_ms - since) / INTERPOLATION_MS).clamp(0.0, 1.0);
        if t == 1.0 {
            // Expire smoothing, not the authoritative entity. Stationary
            // entities remain visible until the cache removes them.
            self.start = None;
        } else {
            visual.position = std::array::from_fn(|i| {
                from.position[i] + (self.target.position[i] - from.position[i]) * t
            });
            let from_yaw = f64::from(from.yaw);
            let to_yaw = f64::from(self.target.yaw);
            let yaw_delta = (to_yaw - from_yaw + 180.0).rem_euclid(360.0) - 180.0;
            visual.yaw = (from_yaw + yaw_delta * t) as f32;
            let from_pitch = f64::from(from.pitch);
            visual.pitch = (from_pitch + (f64::from(self.target.pitch) - from_pitch) * t) as f32;
        }
        visual
    }
}

#[derive(Debug, Default)]
pub struct EntityVisual {
    tracks: BTreeMap<i32, Track>,
    last_ms: Option<f64>,
}

impl EntityVisual {
    /// Reset before changing worlds or using a different cache/time origin.
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.last_ms = None;
    }

    /// Treat this as the complete set of current authoritative entities.
    /// Existing entries absent from the cache disappear immediately.
    pub fn sync_authoritative(
        &mut self,
        cache: &EntityCache,
        now_ms: f64,
    ) -> Result<(), EntityVisualError> {
        self.sync_authoritative_with(cache, now_ms, |_| false)
    }

    /// Like `sync_authoritative`, with an explicit per-entity snap hook for
    /// teleport packets, including small teleports below the distance threshold.
    pub fn sync_authoritative_with(
        &mut self,
        cache: &EntityCache,
        now_ms: f64,
        mut snap: impl FnMut(i32) -> bool,
    ) -> Result<(), EntityVisualError> {
        self.check_time(now_ms)?;
        // Validate the complete update before mutating any visual track.
        for snapshot in cache.iter() {
            let generation = cache.generation(snapshot.id).ok_or(EntityVisualError::InvalidGeneration)?;
            self.validate_update(*snapshot, generation)?;
        }
        self.tracks.retain(|id, _| cache.get(*id).is_some());
        for snapshot in cache.iter() {
            let generation = cache.generation(snapshot.id).ok_or(EntityVisualError::InvalidGeneration)?;
            let mode = if snap(snapshot.id) { UpdateMode::Snap } else { UpdateMode::Interpolate };
            self.apply(*snapshot, generation, now_ms, mode);
        }
        self.last_ms = Some(now_ms);
        Ok(())
    }

    /// Optional incremental path. Tokens must have the lifetime semantics of
    /// the cache: unchanged for pose edits and increasing for entity-ID reuse.
    pub fn apply_authoritative(
        &mut self,
        snapshot: EntitySnapshot,
        generation: u64,
        now_ms: f64,
        mode: UpdateMode,
    ) -> Result<(), EntityVisualError> {
        self.check_time(now_ms)?;
        self.validate_update(snapshot, generation)?;
        if self.tracks.len() >= MAX_TRACKED_ENTITIES && !self.tracks.contains_key(&snapshot.id) {
            return Err(EntityVisualError::Full);
        }
        self.apply(snapshot, generation, now_ms, mode);
        self.last_ms = Some(now_ms);
        Ok(())
    }

    pub fn remove(&mut self, id: i32, now_ms: f64) -> Result<bool, EntityVisualError> {
        self.check_time(now_ms)?;
        if id < 0 {
            return Err(EntityVisualError::InvalidSnapshot);
        }
        self.last_ms = Some(now_ms);
        Ok(self.tracks.remove(&id).is_some())
    }

    /// Stable ID order, with the new target's identity/ground flag even while
    /// rendering a transitional pose. Use these copies only for rendering.
    pub fn sample(&mut self, now_ms: f64) -> Result<Vec<EntitySnapshot>, EntityVisualError> {
        self.check_time(now_ms)?;
        self.last_ms = Some(now_ms);
        Ok(self.tracks.values_mut().map(|track| track.sample(now_ms)).collect())
    }

    /// True until the final interpolated sample has emitted the exact target.
    /// In particular, a long frame still triggers one terminal render.
    pub fn is_animating(&self, now_ms: f64) -> bool {
        self.check_time(now_ms).is_ok() && self.tracks.values().any(|track| track.start.is_some())
    }

    fn check_time(&self, now_ms: f64) -> Result<(), EntityVisualError> {
        if !now_ms.is_finite() || now_ms < 0.0 {
            return Err(EntityVisualError::InvalidTime);
        }
        if self.last_ms.is_some_and(|last| now_ms < last) {
            return Err(EntityVisualError::TimeWentBackwards);
        }
        Ok(())
    }

    fn validate_update(&self, snapshot: EntitySnapshot, generation: u64) -> Result<(), EntityVisualError> {
        if snapshot.id < 0 || snapshot.kind < 0 || !snapshot.yaw.is_finite() || !snapshot.pitch.is_finite()
            || !snapshot.position.iter().all(|p| (-POSITION_LIMIT..=POSITION_LIMIT).contains(p))
        {
            return Err(EntityVisualError::InvalidSnapshot);
        }
        if generation == 0 {
            return Err(EntityVisualError::InvalidGeneration);
        }
        if self.tracks.get(&snapshot.id).is_some_and(|old| generation < old.generation) {
            return Err(EntityVisualError::StaleGeneration);
        }
        Ok(())
    }

    fn apply(&mut self, next: EntitySnapshot, generation: u64, now_ms: f64, mode: UpdateMode) {
        let Some(track) = self.tracks.get_mut(&next.id) else {
            self.tracks.insert(next.id, Track { target: next, start: None, generation });
            return;
        };
        if mode == UpdateMode::Snap
            || track.generation != generation
            || track.target.kind != next.kind
            || separation_squared(track.target.position, next.position) > SNAP_DISTANCE * SNAP_DISTANCE
        {
            *track = Track { target: next, start: None, generation };
            return;
        }
        if track.target.position == next.position
            && track.target.yaw == next.yaw
            && track.target.pitch == next.pitch
        {
            // A refresh or a ground-flag-only change must not restart blending.
            track.target = next;
            return;
        }
        let displayed = track.sample(now_ms);
        track.target = next;
        track.start = if separation_squared(displayed.position, next.position) > SNAP_DISTANCE * SNAP_DISTANCE {
            None
        } else {
            Some((now_ms, displayed))
        };
    }
}

fn separation_squared(left: [f64; 3], right: [f64; 3]) -> f64 {
    left.into_iter().zip(right).map(|(a, b)| (a - b) * (a - b)).sum()
}


#[cfg(test)]
mod tests {
    use super::*;

    fn entity(id: i32, x: f64, yaw: f32, pitch: f32) -> EntitySnapshot {
        EntitySnapshot { id, kind: 10, position: [x, 1.0, 2.0], yaw, pitch, on_ground: true }
    }

    #[test]
    fn smooths_authoritative_poses_and_wraps_yaw_by_shortest_arc() {
        let mut cache = EntityCache::new();
        let mut visual = EntityVisual::default();
        let initial = entity(4, -2.0, 170.0, -10.0);
        cache.insert(initial).unwrap();
        visual.sync_authoritative(&cache, 10.0).unwrap();
        assert_eq!(visual.sample(10.0).unwrap(), [initial]);

        cache.update_pose(4, Some([2.0, 1.0, -2.0]), Some([-170.0, 30.0]), false).unwrap();
        let authoritative = *cache.get(4).unwrap();
        visual.sync_authoritative(&cache, 20.0).unwrap();
        assert_eq!(visual.sample(70.0).unwrap(), [EntitySnapshot {
            position: [0.0, 1.0, 0.0], yaw: 180.0, pitch: 10.0, on_ground: false, ..initial
        }]);
        assert_eq!(*cache.get(4).unwrap(), authoritative);
        assert!(visual.is_animating(140.0), "terminal frame still needs one sample");
        assert_eq!(visual.sample(140.0).unwrap(), [authoritative]);
        assert!(!visual.is_animating(140.0));
        assert_eq!(visual.sample(10_000.0).unwrap(), [authoritative], "no extrapolation or entity TTL");
    }

    #[test]
    fn retargets_from_displayed_pose_and_ignores_unchanged_refresh() {
        let mut visual = EntityVisual::default();
        let apply = |visual: &mut EntityVisual, x, at| {
            visual.apply_authoritative(entity(1, x, 0.0, 0.0), 1, at, UpdateMode::Interpolate).unwrap();
        };
        apply(&mut visual, 0.0, 0.0);
        apply(&mut visual, 4.0, 10.0);
        apply(&mut visual, 4.0, 35.0);
        assert_eq!(visual.sample(60.0).unwrap()[0].position[0], 2.0);
        apply(&mut visual, 6.0, 60.0);
        assert_eq!(visual.sample(60.0).unwrap()[0].position[0], 2.0);
        assert_eq!(visual.sample(110.0).unwrap()[0].position[0], 4.0);
        assert_eq!(visual.sample(160.0).unwrap()[0].position[0], 6.0);
    }

    #[test]
    fn explicit_teleports_large_discrepancies_and_id_reuse_snap() {
        let mut cache = EntityCache::new();
        let mut visual = EntityVisual::default();
        cache.insert(entity(9, 0.0, 0.0, 0.0)).unwrap();
        visual.sync_authoritative(&cache, 0.0).unwrap();
        cache.set_position(9, [0.5, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_with(&cache, 1.0, |id| id == 9).unwrap();
        assert_eq!(visual.sample(1.0).unwrap()[0].position[0], 0.5);
        assert!(!visual.is_animating(1.0));

        cache.set_position(9, [8.6, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative(&cache, 2.0).unwrap();
        assert_eq!(visual.sample(2.0).unwrap()[0].position[0], 8.6);

        cache.remove(9).unwrap();
        cache.insert(entity(9, 9.1, 2.0, 0.0)).unwrap();
        visual.sync_authoritative(&cache, 3.0).unwrap();
        assert_eq!(visual.sample(3.0).unwrap(), [entity(9, 9.1, 2.0, 0.0)]);
        assert!(!visual.is_animating(3.0));
    }

    #[test]
    fn removes_missing_entities_immediately_and_reset_clears_time_base() {
        let mut cache = EntityCache::new();
        let mut visual = EntityVisual::default();
        cache.insert(entity(10, 2.0, 0.0, 0.0)).unwrap();
        cache.insert(entity(2, 1.0, 0.0, 0.0)).unwrap();
        visual.sync_authoritative(&cache, 40.0).unwrap();
        assert_eq!(visual.sample(40.0).unwrap().iter().map(|e| e.id).collect::<Vec<_>>(), [2, 10]);
        cache.remove(2).unwrap();
        visual.sync_authoritative(&cache, 50.0).unwrap();
        assert_eq!(visual.sample(50.0).unwrap(), [entity(10, 2.0, 0.0, 0.0)]);
        assert!(visual.remove(10, 50.0).unwrap());
        assert!(visual.sample(50.0).unwrap().is_empty());
        visual.reset();
        assert!(visual.sample(0.0).unwrap().is_empty());
    }

    #[test]
    fn rejects_bad_times_poses_generations_and_excess_entries_atomically() {
        let mut visual = EntityVisual::default();
        for n in 0..MAX_TRACKED_ENTITIES {
            visual.apply_authoritative(entity(n as i32, 0.0, 0.0, 0.0), 2, 1.0, UpdateMode::Interpolate).unwrap();
        }
        assert_eq!(visual.apply_authoritative(entity(0, f64::NAN, 0.0, 0.0), 2, 2.0, UpdateMode::Snap), Err(EntityVisualError::InvalidSnapshot));
        assert_eq!(visual.apply_authoritative(entity(0, 0.0, f32::INFINITY, 0.0), 2, 2.0, UpdateMode::Snap), Err(EntityVisualError::InvalidSnapshot));
        assert_eq!(visual.apply_authoritative(entity(0, 1.0, 0.0, 0.0), 0, 2.0, UpdateMode::Snap), Err(EntityVisualError::InvalidGeneration));
        assert_eq!(visual.apply_authoritative(entity(0, 1.0, 0.0, 0.0), 1, 2.0, UpdateMode::Snap), Err(EntityVisualError::StaleGeneration));
        assert_eq!(visual.apply_authoritative(entity(MAX_TRACKED_ENTITIES as i32, 0.0, 0.0, 0.0), 2, 2.0, UpdateMode::Snap), Err(EntityVisualError::Full));
        assert_eq!(visual.sample(0.5), Err(EntityVisualError::TimeWentBackwards));
        assert_eq!(visual.sample(f64::INFINITY), Err(EntityVisualError::InvalidTime));
        assert_eq!(visual.sample(1.0).unwrap().len(), MAX_TRACKED_ENTITIES);
        assert_eq!(visual.sample(1.0).unwrap()[0], entity(0, 0.0, 0.0, 0.0));

        // Full-set sync may replace every resident entity at once.
        let mut different = EntityCache::new();
        different.insert(entity(9999, 4.0, 0.0, 0.0)).unwrap();
        visual.sync_authoritative(&different, 3.0).unwrap();
        assert_eq!(visual.sample(3.0).unwrap(), [entity(9999, 4.0, 0.0, 0.0)]);
    }
}
