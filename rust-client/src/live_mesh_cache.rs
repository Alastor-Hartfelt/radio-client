//! Bounded composition of a revision-keyed terrain prefix and dynamic visuals.

use std::{collections::TryReserveError, fmt};

/// Same frame-wide preview cap as the renderer (six packed vertices per quad).
pub(crate) const MAX_LIVE_MESH_FLOATS: usize = 65_536 * 54;
const TRIANGLE_FLOATS: usize = 3 * 9;
const MAX_OVERLAYS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MeshPart {
    Terrain,
    Overlay(usize),
}

#[derive(Debug)]
pub(crate) enum LiveMeshError<E> {
    Terrain(E),
    TooManyOverlays { count: usize },
    IncompleteTriangle { part: MeshPart, floats: usize },
    NonFinite { part: MeshPart, at: usize },
    OverBudget { attempted: usize },
    Reserve(TryReserveError),
}

impl<E: fmt::Debug> fmt::Display for LiveMeshError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Terrain(error) => write!(f, "terrain build failed: {error:?}"),
            Self::TooManyOverlays { count } => write!(f, "too many mesh overlays: {count}"),
            Self::IncompleteTriangle { part, floats } => {
                write!(f, "{part:?} has {floats} floats, not complete triangles")
            }
            Self::NonFinite { part, at } => {
                write!(f, "{part:?} has non-finite mesh data at float {at}")
            }
            Self::OverBudget { attempted } => write!(
                f,
                "live mesh has {attempted} floats (limit {MAX_LIVE_MESH_FLOATS})"
            ),
            Self::Reserve(error) => write!(f, "live mesh allocation failed: {error}"),
        }
    }
}

/// The resident vector owns both cached terrain and current overlays, with
/// the terrain stored as the prefix. An unchanged revision updates only the
/// suffix; growth can reallocate, but no extra terrain copy is built. Include
/// all authoritative geometry and baked-light epochs in the revision key.
pub(crate) struct LiveMeshCache<K = u64> {
    terrain_revision: Option<K>,
    terrain_floats: usize,
    combined: Vec<f32>,
}

impl<K> Default for LiveMeshCache<K> {
    fn default() -> Self {
        Self {
            terrain_revision: None,
            terrain_floats: 0,
            combined: Vec::new(),
        }
    }
}

impl<K: Copy + Eq> LiveMeshCache<K> {
    pub(crate) fn terrain_revision(&self) -> Option<K> {
        self.terrain_revision
    }

    pub(crate) fn terrain_float_count(&self) -> usize {
        self.terrain_floats
    }

    pub(crate) fn vertices(&self) -> &[f32] {
        &self.combined
    }

    /// Compose terrain + overlays in order, producing a view of retained
    /// scratch storage. Reject invalid sizes/data before replacing any
    /// cached vertices or revision. The returned borrow lasts until the next
    /// mutable operation; a caller may upload it directly.
    pub(crate) fn compose<E>(
        &mut self,
        terrain_revision: K,
        build_terrain: impl FnOnce() -> Result<Vec<f32>, E>,
        overlays: &[&[f32]],
    ) -> Result<&[f32], LiveMeshError<E>> {
        if overlays.len() > MAX_OVERLAYS {
            return Err(LiveMeshError::TooManyOverlays {
                count: overlays.len(),
            });
        }
        let mut overlay_floats = 0;
        for (index, vertices) in overlays.iter().enumerate() {
            validate_alignment(vertices.len(), MeshPart::Overlay(index))?;
            overlay_floats = bounded_sum(overlay_floats, vertices.len())?;
        }

        let new_terrain = if self.terrain_revision() == Some(terrain_revision) {
            None
        } else {
            let terrain = build_terrain().map_err(LiveMeshError::Terrain)?;
            validate_alignment(terrain.len(), MeshPart::Terrain)?;
            Some(terrain)
        };
        let terrain_floats = new_terrain
            .as_ref()
            .map_or(self.terrain_float_count(), Vec::len);
        let wanted = bounded_sum(terrain_floats, overlay_floats)?;
        if let Some(terrain) = &new_terrain {
            validate_finite(terrain, MeshPart::Terrain)?;
        }
        for (index, vertices) in overlays.iter().enumerate() {
            validate_finite(vertices, MeshPart::Overlay(index))?;
        }

        if let Some(mut terrain) = new_terrain {
            // If resident scratch must grow, preferentially reuse the
            // staged builder allocation, when its capacity is safely bounded.
            if self.combined.capacity() < wanted && terrain.capacity() <= MAX_LIVE_MESH_FLOATS {
                reserve(&mut terrain, wanted)?;
                self.combined = terrain;
            } else {
                reserve(&mut self.combined, wanted)?;
                self.combined.clear();
                self.combined.extend_from_slice(&terrain);
            }
            self.terrain_revision = Some(terrain_revision);
            self.terrain_floats = terrain_floats;
        } else {
            reserve(&mut self.combined, wanted)?;
            self.combined.truncate(terrain_floats);
        }
        for vertices in overlays {
            self.combined.extend_from_slice(vertices);
        }

        debug_assert_eq!(self.combined.len(), wanted);
        Ok(self.vertices())
    }
}

fn reserve<E>(vertices: &mut Vec<f32>, wanted: usize) -> Result<(), LiveMeshError<E>> {
    if vertices.capacity() < wanted {
        // Keep capacity for dynamic frames, but do not use the normal
        // doubling allocation when that would exceed the logical cap.
        let capacity = wanted.next_power_of_two().min(MAX_LIVE_MESH_FLOATS);
        vertices
            .try_reserve_exact(capacity - vertices.len())
            .map_err(LiveMeshError::Reserve)?;
    }
    Ok(())
}

fn bounded_sum<E>(left: usize, right: usize) -> Result<usize, LiveMeshError<E>> {
    let attempted = left.saturating_add(right);
    if attempted > MAX_LIVE_MESH_FLOATS {
        return Err(LiveMeshError::OverBudget { attempted });
    }
    Ok(attempted)
}

fn validate_alignment<E>(floats: usize, part: MeshPart) -> Result<(), LiveMeshError<E>> {
    if floats % TRIANGLE_FLOATS != 0 {
        return Err(LiveMeshError::IncompleteTriangle { part, floats });
    }
    Ok(())
}

fn validate_finite<E>(vertices: &[f32], part: MeshPart) -> Result<(), LiveMeshError<E>> {
    if let Some(at) = vertices.iter().position(|value| !value.is_finite()) {
        return Err(LiveMeshError::NonFinite { part, at });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    type Key = (u64, u64);

    #[test]
    fn repeated_dynamic_frames_rebuild_terrain_only_on_key_change_and_reuse_allocation() {
        let mut cache = LiveMeshCache::<Key>::default();
        let builds = Cell::new(0);
        let mut terrain = Vec::with_capacity(256);
        terrain.extend([2.0; TRIANGLE_FLOATS]);
        let owned_pointer = terrain.as_ptr();
        let one_entity = [3.0; TRIANGLE_FLOATS];
        let outline = [4.0; TRIANGLE_FLOATS];

        let initial = cache
            .compose(
                (3, 1),
                || {
                    builds.set(builds.get() + 1);
                    Ok::<_, ()>(terrain)
                },
                &[&one_entity, &outline],
            )
            .unwrap();
        assert_eq!(
            initial.as_ptr(),
            owned_pointer,
            "cold assembly can adopt the owned base allocation"
        );
        assert_eq!(&initial[..TRIANGLE_FLOATS], &[2.0; TRIANGLE_FLOATS]);
        assert_eq!(&initial[TRIANGLE_FLOATS..2 * TRIANGLE_FLOATS], &one_entity);
        assert_eq!(&initial[2 * TRIANGLE_FLOATS..], &outline);

        for index in 0..200 {
            let payload = [index as f32; TRIANGLE_FLOATS];
            let overlay: &[f32] = if index % 3 == 0 { &[] } else { &payload };
            let combined = cache
                .compose::<()>(
                    (3, 1),
                    || panic!("unchanged key rebuilt terrain"),
                    &[overlay],
                )
                .unwrap();
            assert_eq!(
                combined.as_ptr(),
                owned_pointer,
                "small dynamic changes reuse scratch"
            );
            assert_eq!(&combined[..TRIANGLE_FLOATS], &[2.0; TRIANGLE_FLOATS]);
            assert_eq!(&combined[TRIANGLE_FLOATS..], overlay);
        }
        assert_eq!(builds.get(), 1);
        let relit = cache
            .compose(
                (3, 2),
                || {
                    builds.set(builds.get() + 1);
                    Ok::<_, ()>(vec![8.0; TRIANGLE_FLOATS])
                },
                &[],
            )
            .unwrap();
        assert_eq!(
            relit.as_ptr(),
            owned_pointer,
            "new same-sized base reuses adequate scratch"
        );
        assert_eq!(relit, [8.0; TRIANGLE_FLOATS]);
        assert_eq!(builds.get(), 2);
        assert_eq!(cache.terrain_revision(), Some((3, 2)));
        assert_eq!(cache.terrain_float_count(), TRIANGLE_FLOATS);

        cache
            .compose(
                (4, 2),
                || {
                    builds.set(builds.get() + 1);
                    Ok::<_, ()>(vec![])
                },
                &[],
            )
            .unwrap();
        assert!(cache.vertices().is_empty());
        assert_eq!(cache.terrain_revision(), Some((4, 2)));
        assert_eq!(builds.get(), 3);
    }

    #[test]
    fn invalid_or_over_budget_candidate_never_destroys_the_last_good_frame() {
        let mut cache = LiveMeshCache::<u64>::default();
        let overlay = [5.0; TRIANGLE_FLOATS];
        cache
            .compose(
                7,
                || Ok::<_, &'static str>(vec![3.0; TRIANGLE_FLOATS]),
                &[&overlay],
            )
            .unwrap();
        let last = cache.vertices().to_vec();
        let pointer = cache.vertices().as_ptr();
        assert!(matches!(
            cache.compose(8, || Err("broken terrain"), &[]),
            Err(LiveMeshError::Terrain("broken terrain"))
        ));
        assert!(matches!(
            cache.compose(8, || Ok::<_, ()>(vec![0.0; TRIANGLE_FLOATS + 1]), &[]),
            Err(LiveMeshError::IncompleteTriangle {
                part: MeshPart::Terrain,
                ..
            })
        ));
        assert!(matches!(
            cache.compose(8, || Ok::<_, ()>(vec![0.0; MAX_LIVE_MESH_FLOATS]), &[&overlay]),
            Err(LiveMeshError::OverBudget { attempted }) if attempted == MAX_LIVE_MESH_FLOATS + TRIANGLE_FLOATS
        ));
        let broken = [f32::NAN; TRIANGLE_FLOATS];
        assert!(matches!(
            cache.compose::<()>(7, || panic!("same revision"), &[&[], &broken]),
            Err(LiveMeshError::NonFinite {
                part: MeshPart::Overlay(1),
                at: 0
            })
        ));
        assert!(matches!(
            cache.compose::<()>(
                8,
                || panic!("bad overlay count should reject before building"),
                &[&[] as &[f32]; MAX_OVERLAYS + 1]
            ),
            Err(LiveMeshError::TooManyOverlays { .. })
        ));
        assert_eq!(cache.vertices(), last);
        assert_eq!(cache.vertices().as_ptr(), pointer);
        assert_eq!(cache.terrain_revision(), Some(7));
    }

    #[test]
    fn exact_global_cap_accepted_overflow_rejected_and_empty_overlay_clears() {
        let mut cache = LiveMeshCache::<u64>::default();
        let extra = [1.0; TRIANGLE_FLOATS];
        let wanted = MAX_LIVE_MESH_FLOATS - TRIANGLE_FLOATS;
        let result = cache
            .compose(0, || Ok::<_, ()>(vec![0.0; wanted]), &[&extra])
            .unwrap();
        assert_eq!(result.len(), MAX_LIVE_MESH_FLOATS);
        assert!(cache.combined.capacity() <= MAX_LIVE_MESH_FLOATS);
        assert!(matches!(
            cache.compose::<()>(0, || unreachable!(), &[&extra, &extra]),
            Err(LiveMeshError::OverBudget { .. })
        ));
        let cleared = cache.compose::<()>(0, || unreachable!(), &[]).unwrap();
        assert_eq!(cleared.len(), wanted);
        assert!(cleared.iter().all(|&v| v == 0.0));
    }
}
