//! Pure per-frame render invalidation for independently cached scene layers.
//! Counters represent content changes, never vertex count. The observer owns
//! no renderer resources and does not advance the caller's applied watermark.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SceneLayer {
    Terrain,
    Light,
    Entities,
    Preview,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SceneRevisions {
    pub terrain: u64,
    pub light: u64,
    pub entities: u64,
    pub preview: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SceneWork {
    /// Rebuild terrain geometry/colors. Lighting is baked into this layer.
    pub rebuild_terrain: bool,
    pub rebuild_entities: bool,
    pub rebuild_preview: bool,
}

impl SceneWork {
    /// Recompose and upload once if any cached layer changed. Compositing the
    /// cached terrain vertices is not rebuilding the terrain mesh itself.
    pub fn needs_upload(self) -> bool {
        self.rebuild_terrain || self.rebuild_entities || self.rebuild_preview
    }
}

impl SceneRevisions {
    /// Update only the source that actually changed. A successful authoritative
    /// update can change content while the corresponding mesh size stays fixed.
    pub fn bump(&mut self, layer: SceneLayer) {
        let revision = match layer {
            SceneLayer::Terrain => &mut self.terrain,
            SceneLayer::Light => &mut self.light,
            SceneLayer::Entities => &mut self.entities,
            SceneLayer::Preview => &mut self.preview,
        };
        *revision = revision.wrapping_add(1);
    }

    /// Store the resolved placement marker and mark the preview cache dirty
    /// only if its cell (including becoming present or absent) actually changes.
    pub fn update_preview_marker(
        &mut self,
        stored: &mut Option<[i32; 3]>,
        destination: Option<[i32; 3]>,
    ) -> bool {
        if *stored == destination {
            return false;
        }
        *stored = destination;
        self.bump(SceneLayer::Preview);
        true
    }

    /// Coalesce all source revisions since the last fully successful upload.
    /// Use `None` for a new or lost cache. Compare snapshots by equality:
    /// unlike ordering, it detects ordinary wrapping from MAX to zero.
    /// The caller should record `self` only after all requested work succeeds.
    pub fn plan_since(self, applied: Option<Self>) -> SceneWork {
        let Some(applied) = applied else {
            return SceneWork {
                rebuild_terrain: true,
                rebuild_entities: true,
                rebuild_preview: true,
            };
        };

        SceneWork {
            rebuild_terrain: self.terrain != applied.terrain || self.light != applied.light,
            rebuild_entities: self.entities != applied.entities,
            rebuild_preview: self.preview != applied.preview,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geometry::triangles, mesh::mesh_section, world::World};

    #[test]
    fn initial_rebuild_and_successful_watermark_make_idle_a_noop() {
        let current = SceneRevisions::default();
        assert_eq!(
            current.plan_since(None),
            SceneWork {
                rebuild_terrain: true,
                rebuild_entities: true,
                rebuild_preview: true
            }
        );
        let applied = Some(current);
        assert_eq!(current.plan_since(applied), SceneWork::default());
        assert!(!current.plan_since(applied).needs_upload());
    }

    #[test]
    fn repeated_entity_or_preview_changes_never_rebuild_terrain() {
        let applied = SceneRevisions::default();
        let mut current = applied;
        for _ in 0..5 {
            current.bump(SceneLayer::Entities);
        }
        assert_eq!(
            current.plan_since(Some(applied)),
            SceneWork {
                rebuild_entities: true,
                ..SceneWork::default()
            }
        );
        assert!(current.plan_since(Some(applied)).needs_upload());

        let applied = current;
        current.bump(SceneLayer::Preview);
        assert_eq!(
            current.plan_since(Some(applied)),
            SceneWork {
                rebuild_preview: true,
                ..SceneWork::default()
            }
        );
        assert!(current.plan_since(Some(applied)).needs_upload());
    }

    #[test]
    fn equal_preview_marker_does_not_trigger_work_but_add_move_and_clear_do() {
        let mut current = SceneRevisions::default();
        let mut marker = None;
        let mut applied = current;
        for destination in [Some([4, 6, 8]), Some([4, 7, 8]), None] {
            assert!(current.update_preview_marker(&mut marker, destination));
            assert_eq!(marker, destination);
            assert_eq!(
                current.plan_since(Some(applied)),
                SceneWork {
                    rebuild_preview: true,
                    ..SceneWork::default()
                }
            );
            applied = current;
            assert!(!current.update_preview_marker(&mut marker, destination));
            assert!(!current.plan_since(Some(applied)).needs_upload());
        }
        assert_eq!(current.preview, 3);
    }

    #[test]
    fn same_vertex_count_does_not_hide_changed_authoritative_material() {
        let mut world = World::default();
        world.set_block(4, 6, 8, 1); // fixture grass
        let before = triangles(&mesh_section(&world, [0, 0, 0]));
        let applied = SceneRevisions::default();

        // The authoritative update changes material without changing the shape.
        world.set_block(4, 6, 8, 5); // fixture stone
        let after = triangles(&mesh_section(&world, [0, 0, 0]));
        assert!(!before.is_empty());
        assert_eq!(before.len(), after.len());
        assert!(before.iter().all(|vertex| vertex.state == 1));
        assert!(after.iter().all(|vertex| vertex.state == 5));
        let mut current = applied;
        current.bump(SceneLayer::Terrain);
        assert_eq!(
            current.plan_since(Some(applied)),
            SceneWork {
                rebuild_terrain: true,
                ..SceneWork::default()
            }
        );
    }

    #[test]
    fn wrap_and_interleaved_sources_coalesce_without_consuming_a_plan() {
        let applied = SceneRevisions {
            terrain: u64::MAX,
            light: u64::MAX,
            entities: u64::MAX,
            preview: u64::MAX,
        };
        let mut current = applied;
        current.bump(SceneLayer::Light);
        assert_eq!(current.light, 0);
        assert_eq!(
            current.plan_since(Some(applied)),
            SceneWork {
                rebuild_terrain: true,
                ..SceneWork::default()
            }
        );

        for source in [
            SceneLayer::Terrain,
            SceneLayer::Preview,
            SceneLayer::Light,
            SceneLayer::Entities,
        ] {
            current.bump(source);
        }
        assert_eq!(current.terrain, 0);
        assert_eq!(current.entities, 0);
        assert_eq!(current.preview, 0);
        let work = current.plan_since(Some(applied));
        assert_eq!(
            work,
            SceneWork {
                rebuild_terrain: true,
                rebuild_entities: true,
                rebuild_preview: true
            }
        );
        assert!(work.needs_upload());
        // A failed upload does not consume the plan; a successful watermark does.
        assert_eq!(current.plan_since(Some(applied)), work);
        assert_eq!(current.plan_since(Some(current)), SceneWork::default());
    }
}
