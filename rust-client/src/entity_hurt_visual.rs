//! One bounded, render-only tint after a vetted server HurtAnimation.
//! This helper does not interpret packets, cause attacks, simulate damage, or
//! change authoritative entity state, geometry, terrain, or health.

/// Original-color tint duration in milliseconds from a monotonic browser clock.
pub const HURT_HIGHLIGHT_MS: f64 = 480.0;
/// Bound starts across all actors (not just one ID), including when an entity
/// disappears. Repeated server packets cannot extend the visible tint.
pub const HURT_GLOBAL_GAP_MS: f64 = 1500.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityLifetime {
    pub id: i32,
    /// Capture the cache's generation when the server observation is handled.
    /// It must not be assigned later from a potentially reused entity ID.
    pub generation: u64,
}

#[derive(Debug, Clone, Copy)]
struct Flash {
    actor: EntityLifetime,
    started_at: f64,
}

#[derive(Debug, Default)]
pub struct EntityHurtFlash {
    active: Option<Flash>,
    last_start: Option<f64>,
    last_time: Option<f64>,
}

impl EntityHurtFlash {
    /// Admit a server observation only when its exact lifetime is still in
    /// the selected render set. The caller passes None for absent, unsupported,
    /// local, or not-submitted actors. True requests an entity-only redraw.
    pub fn observe(
        &mut self,
        now_ms: f64,
        observed: EntityLifetime,
        rendered_generation: Option<u64>,
    ) -> bool {
        if observed.id < 0
            || observed.generation == 0
            || rendered_generation != Some(observed.generation)
            || !self.track_time(now_ms)
        {
            return false;
        }
        if self
            .last_start
            .is_some_and(|at| now_ms - at < HURT_GLOBAL_GAP_MS)
        {
            return false;
        }
        self.active = Some(Flash {
            actor: observed,
            started_at: now_ms,
        });
        self.last_start = Some(now_ms);
        true
    }

    /// Sample before submission. Returns true once when an active tint is
    /// removed or expires, so idle frames need no repeated mesh upload.
    /// Stale lifetimes are cleared even if the supplied clock is invalid.
    pub fn advance(
        &mut self,
        now_ms: f64,
        mut rendered_generation: impl FnMut(i32) -> Option<u64>,
    ) -> bool {
        let valid_time = self.track_time(now_ms);
        if self.active.is_some_and(|flash| {
            rendered_generation(flash.actor.id) != Some(flash.actor.generation)
                || (valid_time && now_ms - flash.started_at >= HURT_HIGHLIGHT_MS)
        }) {
            return self.clear();
        }
        false
    }

    pub fn active(&self) -> Option<EntityLifetime> {
        self.active.map(|flash| flash.actor)
    }

    /// Clear on world/reset/close while retaining the cooldown of this render
    /// clock. Construct a new state only for a genuinely new session/clock.
    pub fn clear(&mut self) -> bool {
        self.active.take().is_some()
    }

    fn track_time(&mut self, now_ms: f64) -> bool {
        if !now_ms.is_finite()
            || now_ms < 0.0
            || self.last_time.is_some_and(|previous| now_ms < previous)
        {
            return false;
        }
        self.last_time = Some(now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIG: EntityLifetime = EntityLifetime {
        id: 13,
        generation: 1,
    };
    const OTHER: EntityLifetime = EntityLifetime {
        id: 14,
        generation: 2,
    };

    #[test]
    fn duplicates_and_alternating_entities_cannot_extend_or_rapidly_restart() {
        let mut flash = EntityHurtFlash::default();
        assert!(flash.observe(100.0, PIG, Some(1)));
        for time in 101..580 {
            assert!(!flash.observe(f64::from(time), PIG, Some(1)));
            assert!(!flash.observe(f64::from(time), OTHER, Some(2)));
            assert!(!flash.advance(f64::from(time), |_| Some(1)));
            assert_eq!(flash.active(), Some(PIG));
        }
        assert!(flash.advance(580.0, |_| Some(1)));
        assert!(!flash.advance(581.0, |_| Some(1)));
        assert_eq!(flash.active(), None);
        assert!(!flash.observe(1599.0, OTHER, Some(2)));
        assert!(flash.observe(1600.0, OTHER, Some(2)));
        assert_eq!(flash.active(), Some(OTHER));
    }

    #[test]
    fn removal_id_reuse_or_clear_never_tints_a_replacement_or_resets_cooldown() {
        let mut flash = EntityHurtFlash::default();
        assert!(!flash.observe(100.0, PIG, None));
        assert!(flash.observe(101.0, PIG, Some(1)));
        assert!(flash.advance(102.0, |_| Some(3)));
        assert_eq!(flash.active(), None);
        assert!(!flash.observe(2000.0, PIG, Some(3)));

        let replacement = EntityLifetime {
            generation: 3,
            ..PIG
        };
        assert!(flash.observe(1601.0, replacement, Some(3)));
        assert!(flash.clear());
        assert!(!flash.clear());
        assert!(!flash.observe(1700.0, replacement, Some(3)));
        assert!(flash.observe(3101.0, replacement, Some(3)));
        assert!(flash.advance(f64::NAN, |_| None));
        assert_eq!(flash.active(), None);
    }

    #[test]
    fn malformed_or_backwards_inputs_do_not_admit_or_reschedule_a_flash() {
        let mut flash = EntityHurtFlash::default();
        assert!(!flash.observe(f64::NAN, PIG, Some(1)));
        assert!(!flash.observe(f64::INFINITY, PIG, Some(1)));
        assert!(!flash.observe(-0.1, PIG, Some(1)));
        assert!(!flash.observe(0.0, EntityLifetime { id: -1, ..PIG }, Some(1)));
        assert!(!flash.observe(
            0.0,
            EntityLifetime {
                generation: 0,
                ..PIG
            },
            Some(0)
        ));
        assert!(!flash.observe(0.0, PIG, Some(0)));

        assert!(!flash.advance(50.0, |_| None));
        assert!(!flash.observe(49.0, PIG, Some(1)));
        assert!(flash.observe(50.0, PIG, Some(1)));
        assert!(!flash.advance(49.0, |_| Some(1)));
        assert_eq!(flash.active(), Some(PIG));
        assert!(flash.advance(530.0, |_| Some(1)));
    }
}
