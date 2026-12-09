//! Pure planning for a packed WebGL terrain prefix plus dynamic suffix.
//!
//! The caller must use the planner for exactly one GPU buffer, pass a prefix
//! identity only when it identifies these exact terrain bytes, and commit
//! only after the chosen GL command succeeds. A lost/replaced buffer needs a
//! fresh planner; a retained prefix is not a reconstruction of GPU contents.
use crate::live_mesh_cache::MAX_LIVE_MESH_FLOATS;

const FLOATS_PER_VERTEX: usize = 9;
const FLOATS_PER_TRIANGLE: usize = 3 * FLOATS_PER_VERTEX;
const FLOAT_BYTES: usize = size_of::<f32>();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerrainPrefix<K> {
    /// Include every revision capable of changing the authoritative terrain
    /// (for example both geometry and baked lighting revisions).
    pub identity: K,
    pub floats: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UploadKind {
    /// Allocate exactly the supplied packed byte range and populate it.
    Full,
    /// Copy only `data[from_float..]` into a previously committed allocation.
    Suffix { from_float: usize, byte_offset: i32 },
    /// Keep the resident bytes and update the draw vertex count only.
    DrawOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeshUploadError {
    PrefixExceedsMesh,
    IncompleteTriangle,
    MeshTooLarge,
    StalePlan,
    GenerationExhausted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Allocation<K> {
    capacity_floats: usize,
    prefix: Option<TerrainPrefix<K>>,
}

/// A validated command and its post-success allocation metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub struct UploadPlan<K> {
    kind: UploadKind,
    draw_vertices: i32,
    previous: Allocation<K>,
    next: Allocation<K>,
    generation: u64,
    committed_generation: u64,
}

impl<K> UploadPlan<K> {
    pub fn kind(&self) -> UploadKind {
        self.kind
    }

    pub fn draw_vertices(&self) -> i32 {
        self.draw_vertices
    }
}

#[derive(Debug)]
pub struct MeshUploadPlanner<K> {
    allocation: Allocation<K>,
    generation: u64,
}

impl<K> Default for MeshUploadPlanner<K> {
    fn default() -> Self {
        Self {
            allocation: Allocation {
                capacity_floats: 0,
                prefix: None,
            },
            generation: 0,
        }
    }
}

impl<K: Copy + Eq> MeshUploadPlanner<K> {
    pub fn capacity_floats(&self) -> usize {
        self.allocation.capacity_floats
    }

    /// The initial/static upload is not assumed to share a live prefix. Use
    /// None to force a full upload and to discard a previously verified key.
    pub fn plan(
        &self,
        prefix: Option<TerrainPrefix<K>>,
        packed_floats: usize,
    ) -> Result<UploadPlan<K>, MeshUploadError> {
        use MeshUploadError::*;
        if packed_floats > MAX_LIVE_MESH_FLOATS {
            return Err(MeshTooLarge);
        }
        if prefix.is_some_and(|p| p.floats > packed_floats) {
            return Err(PrefixExceedsMesh);
        }
        if !packed_floats.is_multiple_of(FLOATS_PER_TRIANGLE)
            || prefix.is_some_and(|p| !p.floats.is_multiple_of(FLOATS_PER_TRIANGLE))
        {
            return Err(IncompleteTriangle);
        }
        // Check the full byte range as well as the vertex count; the WebGL
        // binding used by the renderer accepts a signed i32 byte offset.
        byte_offset(packed_floats)?;
        let draw_vertices =
            i32::try_from(packed_floats / FLOATS_PER_VERTEX).map_err(|_| MeshTooLarge)?;
        let committed_generation = self.generation.checked_add(1).ok_or(GenerationExhausted)?;
        let can_reuse = prefix.filter(|current| {
            current.floats != 0
                && self.allocation.prefix == Some(*current)
                && self.capacity_floats() >= packed_floats
        });
        let (kind, capacity_floats) = if let Some(current) = can_reuse {
            let kind = if current.floats == packed_floats {
                UploadKind::DrawOnly
            } else {
                UploadKind::Suffix {
                    from_float: current.floats,
                    byte_offset: byte_offset(current.floats)?,
                }
            };
            (kind, self.capacity_floats())
        } else {
            (UploadKind::Full, packed_floats)
        };
        Ok(UploadPlan {
            kind,
            draw_vertices,
            previous: self.allocation,
            next: Allocation {
                capacity_floats,
                prefix,
            },
            generation: self.generation,
            committed_generation,
        })
    }

    /// Commit only this buffer's current plan after the GL command succeeds.
    /// Skip on GPU error; stale/duplicated commits never modify the planner.
    pub fn commit(&mut self, plan: UploadPlan<K>) -> Result<(), MeshUploadError> {
        if plan.generation != self.generation || plan.previous != self.allocation {
            return Err(MeshUploadError::StalePlan);
        }
        self.allocation = plan.next;
        self.generation = plan.committed_generation;
        Ok(())
    }
}

fn byte_offset(floats: usize) -> Result<i32, MeshUploadError> {
    floats
        .checked_mul(FLOAT_BYTES)
        .and_then(|bytes| i32::try_from(bytes).ok())
        .ok_or(MeshUploadError::MeshTooLarge)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIANGLE: usize = FLOATS_PER_TRIANGLE;
    const PREFIX: Option<TerrainPrefix<(u64, u64)>> = Some(TerrainPrefix {
        identity: (1, 1),
        floats: TRIANGLE * 2,
    });

    #[test]
    fn exact_gpu_simulation_preserves_prefix_and_draws_no_stale_tail() {
        let mut planner = MeshUploadPlanner::default();
        let mut gpu = Vec::new();
        let shape = |dynamic: &[f32]| {
            let mut result = vec![10.0; TRIANGLE * 2];
            for &value in dynamic {
                result.extend([value; TRIANGLE]);
            }
            result
        };
        let cases = [
            (shape(&[20.0, 30.0]), UploadKind::Full, TRIANGLE * 4),
            (
                shape(&[40.0]),
                UploadKind::Suffix {
                    from_float: TRIANGLE * 2,
                    byte_offset: (TRIANGLE * 2 * FLOAT_BYTES) as i32,
                },
                TRIANGLE * 4,
            ),
            (shape(&[]), UploadKind::DrawOnly, TRIANGLE * 4),
            (
                shape(&[50.0, 60.0]),
                UploadKind::Suffix {
                    from_float: TRIANGLE * 2,
                    byte_offset: (TRIANGLE * 2 * FLOAT_BYTES) as i32,
                },
                TRIANGLE * 4,
            ),
            (shape(&[70.0, 80.0, 90.0]), UploadKind::Full, TRIANGLE * 5),
        ];
        for (data, expected, allocation) in cases {
            let plan = planner.plan(PREFIX, data.len()).unwrap();
            assert_eq!(plan.kind(), expected);
            match plan.kind() {
                UploadKind::Full => gpu = data.clone(),
                UploadKind::Suffix {
                    from_float,
                    byte_offset,
                } => {
                    assert_eq!(byte_offset as usize, from_float * FLOAT_BYTES);
                    gpu[from_float..data.len()].copy_from_slice(&data[from_float..]);
                }
                UploadKind::DrawOnly => {}
            }
            assert_eq!(
                &gpu[..plan.draw_vertices() as usize * FLOATS_PER_VERTEX],
                &data
            );
            planner.commit(plan).unwrap();
            assert_eq!(planner.capacity_floats(), allocation);
        }
    }

    #[test]
    fn prefix_identity_length_or_unknown_requires_full_upload() {
        let mut planner = MeshUploadPlanner::default();
        let first = planner.plan(PREFIX, TRIANGLE * 4).unwrap();
        planner.commit(first).unwrap();
        for candidate in [
            None,
            Some(TerrainPrefix {
                identity: (2, 1),
                floats: TRIANGLE * 2,
            }),
            Some(TerrainPrefix {
                identity: (1, 2),
                floats: TRIANGLE * 2,
            }),
            Some(TerrainPrefix {
                identity: (1, 1),
                floats: TRIANGLE,
            }),
            Some(TerrainPrefix {
                identity: (1, 1),
                floats: 0,
            }),
        ] {
            assert_eq!(
                planner.plan(candidate, TRIANGLE * 4).unwrap().kind(),
                UploadKind::Full
            );
        }
        let unknown = planner.plan(None, TRIANGLE * 3).unwrap();
        planner.commit(unknown).unwrap();
        assert_eq!(
            planner.plan(PREFIX, TRIANGLE * 3).unwrap().kind(),
            UploadKind::Full
        );
        assert!(matches!(
            planner.plan(None, 0).unwrap().kind(),
            UploadKind::Full
        ));
    }

    #[test]
    fn failed_or_out_of_order_plans_leave_committed_state_unchanged() {
        let mut planner = MeshUploadPlanner::default();
        let first = planner.plan(PREFIX, TRIANGLE * 4).unwrap();
        let other = planner.plan(None, TRIANGLE * 6).unwrap();
        assert_eq!(planner.capacity_floats(), 0);
        planner.commit(first).unwrap();
        let failed = planner.plan(PREFIX, TRIANGLE * 8).unwrap();
        assert_eq!(failed.kind(), UploadKind::Full);
        // A driver failure means the caller does not commit this command.
        assert_eq!(planner.capacity_floats(), TRIANGLE * 4);
        assert_eq!(planner.commit(other), Err(MeshUploadError::StalePlan));
        assert_eq!(planner.commit(first), Err(MeshUploadError::StalePlan));
        assert_eq!(
            planner.plan(PREFIX, TRIANGLE * 2).unwrap().kind(),
            UploadKind::DrawOnly
        );
        assert_eq!(planner.capacity_floats(), TRIANGLE * 4);
    }

    #[test]
    fn checked_triangles_limits_and_byte_width() {
        use MeshUploadError::*;
        let planner: MeshUploadPlanner<(u64, u64)> = MeshUploadPlanner::default();
        assert_eq!(planner.plan(PREFIX, TRIANGLE), Err(PrefixExceedsMesh));
        assert_eq!(planner.plan(None, 9), Err(IncompleteTriangle));
        assert_eq!(
            planner.plan(
                Some(TerrainPrefix {
                    identity: (1, 1),
                    floats: 9
                }),
                TRIANGLE
            ),
            Err(IncompleteTriangle)
        );
        assert_eq!(planner.plan(None, usize::MAX), Err(MeshTooLarge));
        assert_eq!(
            planner.plan(None, MAX_LIVE_MESH_FLOATS + TRIANGLE),
            Err(MeshTooLarge)
        );
        assert_eq!(byte_offset(usize::MAX), Err(MeshTooLarge));
        assert_eq!(
            planner
                .plan(None, MAX_LIVE_MESH_FLOATS)
                .unwrap()
                .draw_vertices() as usize,
            MAX_LIVE_MESH_FLOATS / 9
        );
        let planner = MeshUploadPlanner {
            generation: u64::MAX,
            ..planner
        };
        assert_eq!(planner.plan(PREFIX, TRIANGLE * 2), Err(GenerationExhausted));
    }
}
