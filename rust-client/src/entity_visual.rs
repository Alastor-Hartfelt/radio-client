//! Bounded render-only entity smoothing for the synthetic preview.
//! Packet snapshots, collision/raycast caches, and server state are never changed.
use std::collections::BTreeMap;

use crate::entity_cache::{EntityCache, EntitySnapshot, MAX_TRACKED_ENTITIES, POSITION_LIMIT};

use crate::{
    entity_hurt_visual::EntityLifetime,
    entity_registry::{entity_type, EntityKind, ITEM},
};

const PICKUP_MS: f64 = 300.0;
const PICKUP_COOLDOWN_MS: f64 = 600.0;
const PICKUP_RADIUS: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PickupNotice {
    pub item: EntityLifetime,
    pub collector: EntityLifetime,
}

#[derive(Debug)]
struct Pickup {
    notice: PickupNotice,
    since: f64,
    from: [f64; 3],
    target: [f64; 3],
    authority: [f64; 3],
}

pub const INTERPOLATION_MS: f64 = 100.0;
pub const SNAP_DISTANCE: f64 = 8.0;
const RELATIVE_POSITION_LIMIT: f64 = 2.0;
// A delayed render of an unfinished segment cannot be used as continuity.
// Long ordinary stationary intervals with no active segment are harmless.
const RELATIVE_ACTIVE_GAP_MS: f64 = 250.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelativeVisualHint {
    Relative,
    Snap,
}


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
    head_yaw: Option<f32>,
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
    pickup: Option<Pickup>,
    last_pickup_ms: Option<f64>,
}

impl EntityVisual {
    /// Reset before changing worlds or using a different cache/time origin.
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.last_ms = None;
        self.pickup = None;
        self.last_pickup_ms = None;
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
        self.invalidate_pickup();
        self.last_ms = Some(now_ms);
        Ok(())
    }

    /// Synchronize the observer without inferring continuity from coordinates.
    /// The caller supplies only committed same-epoch reducer hints, and resets
    /// the view at a world epoch change. Prefer an explicit Snap for teleports
    /// even when a packet puts the entity back on its unchanged target.
    pub(crate) fn sync_authoritative_relative_only(
        &mut self,
        cache: &EntityCache,
        now_ms: f64,
        mut hint: impl FnMut(i32) -> Option<(u64, RelativeVisualHint)>,
    ) -> Result<(), EntityVisualError> {
        for snapshot in cache.iter() {
            let generation = cache.generation(snapshot.id).ok_or(EntityVisualError::InvalidGeneration)?;
            self.validate_update(*snapshot, generation)?;
        }
        let timely = self.check_time(now_ms).is_ok();
        self.tracks.retain(|id, _| cache.get(*id).is_some());
        for &next in cache.iter() {
            let generation = cache.generation(next.id).ok_or(EntityVisualError::InvalidGeneration)?;
            let hint = hint(next.id).filter(|(lifetime, _)| *lifetime == generation).map(|(_, mode)| mode);
            let Some(track) = self.tracks.get_mut(&next.id) else {
                self.tracks.insert(next.id, Track { target: next, start: None, generation, head_yaw: None });
                continue;
            };
            let same_lifetime = track.generation == generation && track.target.kind == next.kind;
            let gap = track.start.is_some_and(|(since, _)| now_ms - since > RELATIVE_ACTIVE_GAP_MS);
            if !timely || !same_lifetime || gap || hint == Some(RelativeVisualHint::Snap) {
                let head_yaw = if same_lifetime { track.head_yaw } else { None };
                *track = Track { target: next, start: None, generation, head_yaw };
                continue;
            }
            if track.target.position == next.position {
                // Ground and absolute view changes are authoritative but
                // cannot re-time a position segment whose target is unchanged.
                track.target = next;
                if let Some((_, from)) = &mut track.start {
                    from.yaw = next.yaw;
                    from.pitch = next.pitch;
                }
                continue;
            }
            let limit_sq = RELATIVE_POSITION_LIMIT * RELATIVE_POSITION_LIMIT;
            let eligible = hint == Some(RelativeVisualHint::Relative)
                && separation_squared(track.target.position, next.position) <= limit_sq;
            if eligible {
                let mut displayed = track.sample(now_ms);
                displayed.yaw = next.yaw;
                displayed.pitch = next.pitch;
                track.start = (separation_squared(displayed.position, next.position) <= limit_sq)
                    .then_some((now_ms, displayed));
            } else {
                track.start = None;
            }
            track.target = next;
        }
        self.invalidate_pickup();
        // Bad clocks invalidate blending without poisoning the last good
        // timestamp. The authoritative snapshot still gets rendered.
        if timely {
            self.last_ms = Some(now_ms);
        }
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
        self.invalidate_pickup();
        self.last_ms = Some(now_ms);
        Ok(())
    }

    pub fn remove(&mut self, id: i32, now_ms: f64) -> Result<bool, EntityVisualError> {
        self.check_time(now_ms)?;
        if id < 0 {
            return Err(EntityVisualError::InvalidSnapshot);
        }
        self.last_ms = Some(now_ms);
        let removed = self.tracks.remove(&id).is_some();
        self.invalidate_pickup();
        Ok(removed)
    }

    /// Independently observe absolute head yaw for one already-tracked
    /// lifetime. No body pose, position, interpolation clock or pickup changes.
    pub(crate) fn observe_head_yaw(
        &mut self,
        lifetime: EntityLifetime,
        yaw: f32,
    ) -> Result<bool, EntityVisualError> {
        if !yaw.is_finite() {
            return Err(EntityVisualError::InvalidSnapshot);
        }
        let Some(track) = self.tracks.get_mut(&lifetime.id) else { return Ok(false) };
        if track.generation != lifetime.generation
            || !matches!(entity_type(track.target.kind), Some(EntityKind::Pig | EntityKind::Player))
        {
            return Ok(false);
        }
        let wrapped = yaw.rem_euclid(360.0);
        let wrapped = if wrapped == 360.0 || wrapped == 0.0 { 0.0 } else { wrapped };
        if track.head_yaw == Some(wrapped) {
            return Ok(false);
        }
        track.head_yaw = Some(wrapped);
        Ok(true)
    }

    pub(crate) fn head_yaw(&self, id: i32) -> Option<f32> {
        self.tracks.get(&id).and_then(|track| track.head_yaw)
    }

    /// Start one bounded presentation-only effect using authoritative lifetime
    /// tokens from packet receipt. This never rewrites the entity tracks.
    pub(crate) fn observe_pickup(
        &mut self,
        notice: PickupNotice,
        now_ms: f64,
    ) -> Result<bool, EntityVisualError> {
        self.check_time(now_ms)?;
        self.invalidate_pickup();
        if self.pickup.is_some()
            || self.last_pickup_ms.is_some_and(|last| now_ms - last < PICKUP_COOLDOWN_MS)
            || notice.item.id == notice.collector.id
        {
            return Ok(false);
        }
        let Some(item) = self.pickup_track(notice.item) else { return Ok(false) };
        let Some(collector) = self.pickup_track(notice.collector) else { return Ok(false) };
        let source = item.target.position;
        let mut target = collector.target.position;
        let Some(collector_kind @ (EntityKind::Player | EntityKind::Pig | EntityKind::Cow)) =
            entity_type(collector.target.kind)
        else { return Ok(false) };
        if item.target.kind != ITEM || separation_squared(source, target) > PICKUP_RADIUS * PICKUP_RADIUS {
            return Ok(false);
        }
        let Some(dimensions) = collector_kind.default_dimensions() else { return Ok(false) };
        target[1] += f64::from(dimensions.height) * 0.5;
        let from = self.tracks.get_mut(&notice.item.id)
            .ok_or(EntityVisualError::InvalidGeneration)?
            .sample(now_ms).position;
        if target.iter().any(|p| p.abs() > POSITION_LIMIT)
            || separation_squared(from, target) > PICKUP_RADIUS * PICKUP_RADIUS
        {
            return Ok(false);
        }
        self.pickup = Some(Pickup { notice, since: now_ms, from, target, authority: source });
        self.last_ms = Some(now_ms);
        self.last_pickup_ms = Some(now_ms);
        Ok(true)
    }

    pub(crate) fn active_pickup(&self) -> Option<i32> {
        self.pickup.as_ref().map(|pickup| pickup.notice.item.id)
    }

    fn pickup_track(&self, life: EntityLifetime) -> Option<&Track> {
        self.tracks.get(&life.id).filter(|track| track.generation == life.generation)
    }

    fn invalidate_pickup(&mut self) {
        if self.pickup.as_ref().is_some_and(|p| {
            self.pickup_track(p.notice.item).is_none_or(|t| t.target.kind != ITEM || t.target.position != p.authority)
                || self.pickup_track(p.notice.collector).is_none_or(|t| {
                    !matches!(entity_type(t.target.kind), Some(EntityKind::Player | EntityKind::Pig | EntityKind::Cow))
                        || separation_squared(t.target.position, p.target) > PICKUP_RADIUS * PICKUP_RADIUS
                })
        }) {
            self.pickup = None;
        }
    }

    /// Stable ID order, with the new target's identity/ground flag even while
    /// rendering a transitional pose. Use these copies only for rendering.
    pub fn sample(&mut self, now_ms: f64) -> Result<Vec<EntitySnapshot>, EntityVisualError> {
        self.check_time(now_ms)?;
        self.last_ms = Some(now_ms);
        self.invalidate_pickup();
        if self.pickup.as_ref().is_some_and(|p| now_ms - p.since >= PICKUP_MS) {
            // The server still owns the item. Without explicit removal, the
            // terminal frame restores its authoritative/smoothed pose.
            self.pickup = None;
        }
        Ok(self.tracks.values_mut().map(|track| {
            let mut visual = track.sample(now_ms);
            if let Some(pickup) = self.pickup.as_ref().filter(|p| p.notice.item.id == visual.id) {
                let ratio = ((now_ms - pickup.since) / PICKUP_MS).clamp(0.0, 1.0);
                visual.position = std::array::from_fn(|i| {
                    pickup.from[i] + (pickup.target[i] - pickup.from[i]) * ratio
                });
            }
            visual
        }).collect())
    }

    /// True until the final interpolated sample has emitted the exact target.
    /// In particular, a long frame still triggers one terminal render.
    pub fn is_animating(&self, now_ms: f64) -> bool {
        self.check_time(now_ms).is_ok()
            && (self.pickup.is_some() || self.tracks.values().any(|track| track.start.is_some()))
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
            self.tracks.insert(next.id, Track { target: next, start: None, generation, head_yaw: None });
            return;
        };
        let same_lifetime = track.generation == generation && track.target.kind == next.kind;
        if mode == UpdateMode::Snap
            || !same_lifetime
            || separation_squared(track.target.position, next.position) > SNAP_DISTANCE * SNAP_DISTANCE
        {
            let head_yaw = if same_lifetime { track.head_yaw } else { None };
            *track = Track { target: next, start: None, generation, head_yaw };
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
    fn observer_relative_track_survives_noop_sync_and_replaces_from_current_visual() {
        let mut cache = EntityCache::new();
        cache.insert(entity(5, 8.5, 180.0, 0.0)).unwrap();
        let generation = cache.generation(5).unwrap();
        let mut visual = EntityVisual::default();
        visual.sync_authoritative_relative_only(&cache, 0.0, |_| None).unwrap();
        cache.set_position(5, [9.875, 1.0, 2.0], true).unwrap();
        let hint = |_| Some((generation, RelativeVisualHint::Relative));
        visual.sync_authoritative_relative_only(&cache, 1_800.0, hint).unwrap();
        visual.sync_authoritative_relative_only(&cache, 1_820.0, |_| None).unwrap();
        assert_eq!(visual.sample(1_850.0).unwrap()[0].position[0], 9.1875);
        cache.set_position(5, [10.5, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 1_850.0, hint).unwrap();
        assert_eq!(visual.sample(1_850.0).unwrap()[0].position[0], 9.1875);
        assert_eq!(visual.sample(1_900.0).unwrap()[0].position[0], 9.84375);
        assert_eq!(visual.sample(1_950.0).unwrap()[0].position[0], 10.5);
    }

    #[test]
    fn observer_unqualified_motion_stale_hint_and_reused_id_never_blend() {
        let mut cache = EntityCache::new();
        cache.insert(entity(5, 8.5, 180.0, 0.0)).unwrap();
        let generation = cache.generation(5).unwrap();
        let mut visual = EntityVisual::default();
        visual.sync_authoritative_relative_only(&cache, 0.0, |_| None).unwrap();
        cache.set_position(5, [9.0, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 20.0, |_| None).unwrap();
        assert_eq!(visual.sample(20.0).unwrap()[0].position[0], 9.0);
        cache.set_position(5, [9.5, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 40.0,
            |_| Some((generation + 1, RelativeVisualHint::Relative))).unwrap();
        assert_eq!(visual.sample(40.0).unwrap()[0].position[0], 9.5);
        cache.remove(5);
        cache.insert(entity(5, 10.0, 180.0, 0.0)).unwrap();
        let new_generation = cache.generation(5).unwrap();
        visual.sync_authoritative_relative_only(&cache, 60.0,
            |_| Some((new_generation, RelativeVisualHint::Relative))).unwrap();
        assert_eq!(visual.sample(60.0).unwrap()[0].position[0], 10.0);
    }

    #[test]
    fn observer_explicit_snap_size_gap_and_invalid_clock_discard_segments() {
        let mut cache = EntityCache::new();
        cache.insert(entity(5, 8.5, 180.0, 0.0)).unwrap();
        let generation = cache.generation(5).unwrap();
        let relative = |_| Some((generation, RelativeVisualHint::Relative));
        let mut visual = EntityVisual::default();
        visual.sync_authoritative_relative_only(&cache, 0.0, |_| None).unwrap();
        cache.set_position(5, [9.875, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 20.0, relative).unwrap();
        visual.sync_authoritative_relative_only(&cache, 30.0,
            |_| Some((generation, RelativeVisualHint::Snap))).unwrap();
        assert_eq!(visual.sample(30.0).unwrap()[0].position[0], 9.875);
        cache.set_position(5, [13.0, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 40.0, relative).unwrap();
        assert_eq!(visual.sample(40.0).unwrap()[0].position[0], 13.0);
        cache.set_position(5, [14.0, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 60.0, relative).unwrap();
        cache.set_position(5, [15.0, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 400.0, relative).unwrap();
        assert_eq!(visual.sample(400.0).unwrap()[0].position[0], 15.0);
        cache.set_position(5, [16.0, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, f64::NAN, relative).unwrap();
        assert_eq!(visual.sample(400.0).unwrap()[0].position[0], 16.0);
        cache.set_position(5, [17.0, 1.0, 2.0], true).unwrap();
        visual.sync_authoritative_relative_only(&cache, 399.0, relative).unwrap();
        assert_eq!(visual.sample(400.0).unwrap()[0].position[0], 17.0);
    }

    fn pickup_scene() -> (EntityCache, EntityVisual, PickupNotice) {
        use crate::entity_registry::PIG;
        let mut cache = EntityCache::new();
        cache.insert(EntitySnapshot { kind: ITEM, ..entity(42, 1.0, 0.0, 0.0) }).unwrap();
        cache.insert(EntitySnapshot { kind: PIG, ..entity(43, 5.0, 0.0, 0.0) }).unwrap();
        let notice = PickupNotice {
            item: EntityLifetime { id: 42, generation: cache.generation(42).unwrap() },
            collector: EntityLifetime { id: 43, generation: cache.generation(43).unwrap() },
        };
        let mut visual = EntityVisual::default();
        visual.sync_authoritative(&cache, 0.0).unwrap();
        (cache, visual, notice)
    }

    #[test]
    fn head_notice_is_independent_of_body_interpolation_and_lifetime() {
        use crate::entity_registry::PIG;
        let mut visual = EntityVisual::default();
        let actor = EntityLifetime { id: 43, generation: 1 };
        let start = EntitySnapshot { kind: PIG, ..entity(43, 1.0, 0.0, 0.0) };
        let end = EntitySnapshot { position: [3.0, 1.0, 2.0], yaw: 30.0, ..start };
        visual.apply_authoritative(start, 1, 0.0, UpdateMode::Snap).unwrap();
        visual.apply_authoritative(end, 1, 0.0, UpdateMode::Interpolate).unwrap();
        assert_eq!(visual.observe_head_yaw(actor, -270.0), Ok(true));
        assert_eq!(visual.observe_head_yaw(actor, 90.0), Ok(false));
        assert_eq!(visual.head_yaw(43), Some(90.0));
        let sampled = visual.sample(INTERPOLATION_MS * 0.5).unwrap()[0];
        assert_eq!(sampled.position, [2.0, 1.0, 2.0]);
        assert_eq!(sampled.yaw, 15.0);
        assert_eq!(visual.sample(INTERPOLATION_MS).unwrap()[0], end);
        visual.apply_authoritative(end, 1, 150.0, UpdateMode::Snap).unwrap();
        assert_eq!(visual.head_yaw(43), Some(90.0));
        visual.apply_authoritative(end, 2, 160.0, UpdateMode::Snap).unwrap();
        assert_eq!(visual.head_yaw(43), None);
        assert_eq!(visual.observe_head_yaw(actor, 180.0), Ok(false));
        let current = EntityLifetime { generation: 2, ..actor };
        assert_eq!(visual.observe_head_yaw(current, f32::NAN), Err(EntityVisualError::InvalidSnapshot));
        assert_eq!(visual.observe_head_yaw(current, 180.0), Ok(true));
        assert!(visual.remove(43, 170.0).unwrap());
        assert_eq!(visual.head_yaw(43), None);
        let item = EntitySnapshot { kind: ITEM, ..end };
        visual.apply_authoritative(item, 3, 180.0, UpdateMode::Snap).unwrap();
        assert_eq!(visual.observe_head_yaw(EntityLifetime { generation: 3, ..actor }, 45.0), Ok(false));
    }

    #[test]
    fn pickup_is_short_visual_only_and_does_not_extend_on_duplicate() {
        let (cache, mut visual, notice) = pickup_scene();
        assert!(visual.observe_pickup(notice, 0.0).unwrap());
        assert_eq!(visual.active_pickup(), Some(42));
        assert_eq!(visual.sample(0.0).unwrap()[0].position, [1.0, 1.0, 2.0]);
        let copies = visual.sample(PICKUP_MS * 0.5).unwrap();
        assert_eq!(copies[0].position[0], 3.0);
        assert!(copies[0].position[1] > 1.1);
        assert_eq!(copies[1], *cache.get(43).unwrap());
        assert_eq!(cache.get(42).unwrap().position, [1.0, 1.0, 2.0]);
        assert!(!visual.observe_pickup(notice, PICKUP_MS * 0.6).unwrap());
        assert!(visual.is_animating(PICKUP_MS));
        assert_eq!(visual.sample(PICKUP_MS).unwrap()[0], *cache.get(42).unwrap());
        assert_eq!(visual.active_pickup(), None);
        assert!(!visual.is_animating(PICKUP_MS));
        assert!(!visual.observe_pickup(notice, PICKUP_MS + 1.0).unwrap());
    }

    #[test]
    fn pickup_rejects_wrong_kind_stale_token_bad_clock_and_far_target() {
        let (mut cache, mut visual, notice) = pickup_scene();
        assert_eq!(visual.observe_pickup(notice, f64::NAN), Err(EntityVisualError::InvalidTime));
        assert!(!visual.observe_pickup(PickupNotice { item: notice.collector, collector: notice.item }, 1.0).unwrap());
        assert!(!visual.observe_pickup(PickupNotice { item: EntityLifetime { generation: 999, ..notice.item }, ..notice }, 1.0).unwrap());
        cache.update_pose(43, Some([50.0, 1.0, 2.0]), None, false).unwrap();
        visual.sync_authoritative(&cache, 1.0).unwrap();
        assert!(!visual.observe_pickup(notice, 1.0).unwrap());
        assert_eq!(visual.active_pickup(), None);
    }

    #[test]
    fn pickup_stops_on_despawn_reuse_authoritative_correction_and_reset() {
        for removed in [42, 43] {
            let (mut cache, mut visual, notice) = pickup_scene();
            assert!(visual.observe_pickup(notice, 0.0).unwrap());
            let old = *cache.get(removed).unwrap();
            cache.remove(removed);
            visual.sync_authoritative(&cache, 12.0).unwrap();
            assert_eq!(visual.active_pickup(), None);
            assert!(visual.sample(13.0).unwrap().iter().all(|item| item.id != removed));
            cache.insert(old).unwrap();
            visual.sync_authoritative(&cache, 30.0).unwrap();
            assert!(!visual.observe_pickup(notice, 900.0).unwrap());
            assert_eq!(visual.sample(901.0).unwrap()[0], *cache.get(42).unwrap());
        }
        let (mut cache, mut visual, notice) = pickup_scene();
        assert!(visual.observe_pickup(notice, 0.0).unwrap());
        cache.update_pose(42, Some([2.0, 1.0, 2.0]), None, true).unwrap();
        visual.sync_authoritative_with(&cache, 20.0, |id| id == 42).unwrap();
        assert_eq!(visual.active_pickup(), None);
        assert_eq!(visual.sample(21.0).unwrap()[0], *cache.get(42).unwrap());
        visual.reset();
        assert!(visual.sample(0.0).unwrap().is_empty());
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
