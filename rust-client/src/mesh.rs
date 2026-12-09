use crate::{
    block_registry::{full_terrain_material, glass_kind, leaf_state, oak_door_state, plant_kind, water_state},
    block_shapes::{dry_straight_oak_stair, lookup_block_shape, Aabb, ShapeLookup},
    terrain_view::unverified_raw_state,
    world::{BlockState, World},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Face {
    pub position: [i32; 3],
    pub direction: u8,
    pub state: BlockState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshFace {
    pub face: Face,
    // Local bounds in sixteenths of a block. Slab side coverage can be clipped
    // independently of the height of the underlying block.
    y: [u8; 2],
    surface: FaceSurface,
}

impl MeshFace {
    /// Lighting of an interior slab cut comes from its own cell; boundary
    /// faces use the adjacent cell if the coordinate is representable.
    pub fn light_position(self) -> [i32; 3] {
        let direction = self.face.direction;
        let position = self.face.position;
        let interior_cut = match (self.surface, direction) {
            (FaceSurface::OakDoor(bounds) | FaceSurface::OakStair(bounds), 0) => bounds[1] != CELL_Y,
            (FaceSurface::OakDoor(bounds) | FaceSurface::OakStair(bounds), 1) => bounds[0] != 0,
            (FaceSurface::OakDoor(bounds) | FaceSurface::OakStair(bounds), 4) => bounds[3] != CELL_Y,
            (FaceSurface::OakDoor(bounds) | FaceSurface::OakStair(bounds), 5) => bounds[2] != 0,
            _ => false,
        };
        if matches!(self.surface, FaceSurface::CrossedPlant | FaceSurface::WaterSurface(_)) ||
            interior_cut || (direction == 2 && self.y[1] != CELL_Y) || (direction == 3 && self.y[0] != 0)
        {
            position
        } else {
            NORMALS
                .get(direction as usize)
                .and_then(|&normal| adjacent(position, normal))
                .unwrap_or(position)
        }
    }
}

/// Render coverage only. Selection and physical bounds use the block shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceSurface {
    Opaque,
    GlassFrame,
    LeafCutout,
    CrossedPlant,
    WaterSurface(u8),
    /// An opaque thin leaf; unlike a full cube it contributes no whole-cell
    /// neighbor occlusion. X min/max then Z min/max in sixteenths.
    OakDoor([u8; 4]),
    /// A merged exterior rectangle of the exact two-box stair. Its normal
    /// axis is fixed at the encoded half-lattice coordinate.
    OakStair([u8; 4]),
}

impl FaceSurface {
    const fn is_cutout(self) -> bool {
        !matches!(self, Self::Opaque)
    }
}

pub trait Quad {
    fn face(&self) -> Face;
    fn y_span(&self) -> [f32; 2];
    fn surface(&self) -> FaceSurface { FaceSurface::Opaque }
    /// Render-only local X/Z shift; default keeps all existing voxel surfaces.
    fn plant_offset(&self) -> [f32; 3] { [0.0; 3] }
}

impl Quad for Face {
    fn face(&self) -> Face {
        *self
    }
    fn y_span(&self) -> [f32; 2] {
        [0.0, 1.0]
    }
}

impl Quad for MeshFace {
    fn face(&self) -> Face {
        self.face
    }
    fn y_span(&self) -> [f32; 2] {
        if let FaceSurface::WaterSurface(amount) = self.surface {
            return [f32::from(amount) / 9.0; 2];
        }
        self.y.map(|units| f32::from(units) / f32::from(CELL_Y))
    }
    fn surface(&self) -> FaceSurface { self.surface }
    fn plant_offset(&self) -> [f32; 3] {
        plant_kind(self.face.state).map_or([0.0; 3], |plant| plant.visual_offset(self.face.position).map(|v| v as f32))
    }
}

const CELL_Y: u8 = 16;

const NORMALS: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

fn adjacent([x, y, z]: [i32; 3], [dx, dy, dz]: [i32; 3]) -> Option<[i32; 3]> {
    Some([x.checked_add(dx)?, y.checked_add(dy)?, z.checked_add(dz)?])
}

fn solid_span(state: BlockState) -> Option<[u8; 2]> {
    match state {
        // Explicit local full-block preview material IDs, not raw registry IDs.
        1..=5 => Some([0, CELL_Y]),
        _ if full_terrain_material(state).is_some() => Some([0, CELL_Y]),
        _ if oak_door_state(state).is_some() || dry_straight_oak_stair(state).is_some() => None,
        // Explicit fallback storage policy, not a declaration about the raw
        // Minecraft state's real collision shape, opacity, or materials.
        _ if unverified_raw_state(state).is_some() => Some([0, CELL_Y]),
        _ => {
            let ShapeLookup::Solid(shape) = lookup_block_shape(state) else {
                return None;
            };
            if !shape.preserves_raw_state() {
                return None;
            }
            let visual = shape.visual_bounds();
            Some([
                (visual.min()[1] * f64::from(CELL_Y)) as u8,
                (visual.max()[1] * f64::from(CELL_Y)) as u8,
            ])
        }
    }
}

fn oak_door_bounds(state: BlockState) -> Option<[u8; 4]> {
    oak_door_state(state)?;
    let ShapeLookup::Solid(shape) = lookup_block_shape(state) else { return None; };
    let bounds = shape.visual_bounds();
    let min = bounds.min();
    let max = bounds.max();
    Some([min[0], max[0], min[2], max[2]].map(|coord| (coord * f64::from(CELL_Y)) as u8))
}

fn stair_cell_bit(cell: [i32; 3]) -> u8 {
    let [x, y, z] = cell;
    if cell.into_iter().all(|axis| (0..2).contains(&axis)) {
        1 << (x + 2 * y + 4 * z)
    } else {
        0
    }
}

fn emit_stair(faces: &mut Vec<MeshFace>, position: [i32; 3], state: BlockState, boxes: [Aabb; 2]) {
    // All supported boxes lie on the half-block lattice. Derive their union
    // from the shared shape, not a second raw state/orientation table.
    let boxes = boxes.map(|b| (b.min(), b.max()));
    let mut occupied = 0u8;
    for x in 0..2 {
        for y in 0..2 {
            for z in 0..2 {
                let cell = [x, y, z];
                let center = cell.map(|axis| 0.25 + 0.5 * f64::from(axis));
                if boxes.iter().any(|(lo, hi)| (0..3).all(|axis|
                    lo[axis] <= center[axis] && center[axis] < hi[axis]))
                {
                    occupied |= stair_cell_bit(cell);
                }
            }
        }
    }

    for (direction, normal) in NORMALS.into_iter().enumerate() {
        let axis = direction / 2;
        let u_axis = (axis + 1) % 3;
        let v_axis = (axis + 2) % 3;
        let step = normal[axis];
        for plane in 0..=2 {
            let mut rows = [0u8; 2];
            for (v, row) in rows.iter_mut().enumerate() {
                for u in 0..2 {
                    let mut cell = [0; 3];
                    cell[axis] = plane - if step > 0 { 1 } else { 0 };
                    cell[u_axis] = u;
                    cell[v_axis] = v as i32;
                    let mut other = cell;
                    other[axis] += step;
                    if occupied & stair_cell_bit(cell) != 0 && occupied & stair_cell_bit(other) == 0 {
                        *row |= 1 << u;
                    }
                }
            }
            // Deterministic disjoint rectangles for this one 2x2 face plane.
            // An isolated straight stair emits ten quads, never internal caps.
            for v in 0..2 {
                for u in 0..2 {
                    if rows[v] & (1 << u) == 0 {
                        continue;
                    }
                    let width = if u == 0 && rows[v] == 3 { 2 } else { 1 };
                    let mask = ((1 << width) - 1) << u;
                    let height = if v == 0 && rows[1] & mask == mask { 2 } else { 1 };
                    for row in &mut rows[v..v + height] {
                        *row &= !mask;
                    }
                    let mut bounds = [[0; 2]; 3];
                    bounds[axis] = [(plane * 8) as u8; 2];
                    bounds[u_axis] = [(u * 8) as u8, ((u + width) * 8) as u8];
                    bounds[v_axis] = [(v * 8) as u8, ((v + height) * 8) as u8];
                    faces.push(MeshFace {
                        face: Face { position, direction: direction as u8, state },
                        y: bounds[1],
                        surface: FaceSurface::OakStair([
                            bounds[0][0], bounds[0][1], bounds[2][0], bounds[2][1],
                        ]),
                    });
                }
            }
        }
    }
}

fn render_surface(state: BlockState) -> FaceSurface {
    if glass_kind(state).is_some() {
        FaceSurface::GlassFrame
    } else if leaf_state(state).is_some_and(|leaf| !leaf.waterlogged) {
        FaceSurface::LeafCutout
    } else if plant_kind(state).is_some() {
        FaceSurface::CrossedPlant
    } else {
        FaceSurface::Opaque
    }
}

fn exposed_span(own: [u8; 2], neighbor: Option<[u8; 2]>, direction: usize) -> Option<[u8; 2]> {
    let Some(other) = neighbor else {
        return Some(own);
    };
    match direction {
        // Only a vertical face at the block boundary can meet a neighboring box.
        2 => (own[1] != CELL_Y || other[0] != 0).then_some(own),
        3 => (own[0] != 0 || other[1] != CELL_Y).then_some(own),
        _ => {
            if other[1] <= own[0] || own[1] <= other[0] {
                Some(own)
            } else if other[0] <= own[0] && own[1] <= other[1] {
                None
            } else if other[0] <= own[0] {
                Some([other[1], own[1]])
            } else {
                // Each supported solid meets either the lower or upper
                // cell boundary, so subtraction cannot leave two strips.
                Some([own[0], other[0]])
            }
        }
    }
}

/// Mesh verified solid preview values and explicitly tagged fallback cubes.
/// Adjacent top/bottom/double slabs occlude only their occupied halves,
/// including across section and column boundaries. A tagged fallback cube
/// occludes as a complete solid only for this preview. No fluids, textures,
/// or real unverified block shapes are drawn.
pub fn mesh_section(world: &World, section: [i32; 3]) -> Vec<MeshFace> {
    let mut faces = Vec::new();
    let Some(own_section) = world.section(section) else {
        return faces;
    };
    let [sx, sy, sz] = section;
    let Some(ox) = sx.checked_mul(16) else {
        return faces;
    };
    let Some(oy) = sy.checked_mul(16) else {
        return faces;
    };
    let Some(oz) = sz.checked_mul(16) else {
        return faces;
    };
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let position = [ox + x, oy + y, oz + z];
                let state = own_section[(y * 256 + z * 16 + x) as usize];
                if let Some(water) = water_state(state) {
                    // Only the exposed top of a pure-water column is drawn
                    // in this preview. No neighbor slopes, fluid sides, or alpha.
                    let covered = adjacent(position, [0, 1, 0])
                        .is_some_and(|[x, y, z]| water_state(world.block(x, y, z)).is_some());
                    if !covered {
                        faces.push(MeshFace {
                            face: Face { position, direction: 2, state },
                            y: [0, CELL_Y],
                            surface: FaceSurface::WaterSurface(water.amount()),
                        });
                    }
                    continue;
                }
                if let Some(footprint) = oak_door_bounds(state) {
                    for (direction, normal) in NORMALS.into_iter().enumerate() {
                        // Matching vertical leaves share only their identical
                        // thin caps; never use the full-width slab rule.
                        if matches!(direction, 2 | 3) && adjacent(position, normal)
                            .is_some_and(|[nx, ny, nz]| oak_door_bounds(world.block(nx, ny, nz)) == Some(footprint))
                        {
                            continue;
                        }
                        faces.push(MeshFace {
                            face: Face { position, direction: direction as u8, state },
                            y: [0, CELL_Y],
                            surface: FaceSurface::OakDoor(footprint),
                        });
                    }
                    continue;
                }
                if let Some(stair) = dry_straight_oak_stair(state) {
                    emit_stair(&mut faces, position, state, stair.boxes());
                    continue;
                }
                let Some(own) = solid_span(state) else {
                    continue;
                };
                let surface = render_surface(state);
                if surface == FaceSurface::CrossedPlant {
                    faces.push(MeshFace { face: Face { position, direction: 0, state }, y: own, surface });
                    continue;
                }
                for (direction, normal) in NORMALS.into_iter().enumerate() {
                    let neighbor = adjacent(position, normal).and_then(|[nx, ny, nz]| {
                        let neighbor_state = world.block(nx, ny, nz);
                        let neighbor_surfaces = render_surface(neighbor_state);
                        // A solid behind a glass frame must still draw. Merge
                        // touching framed cells at their interior boundary,
                        // without creating a coincident back-to-back surface.
                        if neighbor_surfaces == FaceSurface::CrossedPlant ||
                            (neighbor_surfaces.is_cutout() && !surface.is_cutout())
                        {
                            None
                        } else {
                            solid_span(neighbor_state)
                        }
                    });
                    if let Some(y) = exposed_span(own, neighbor, direction) {
                        faces.push(MeshFace {
                            face: Face {
                                position,
                                direction: direction as u8,
                                state,
                            },
                            y,
                            surface,
                        });
                    }
                }
            }
        }
    }
    faces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::triangles;

    #[test]
    fn exact_stair_exterior_has_ten_wound_quads_and_no_internal_caps() {
        for (raw, axis, upper_half, high_side) in [
            (3908, 2usize, true, false), (3918, 2, false, false),
            (3928, 2, true, true), (3938, 2, false, true),
            (3948, 0, true, false), (3958, 0, false, false),
            (3968, 0, true, true), (3978, 0, false, true),
        ] {
            let mut world = World::default();
            world.set_block(0, 0, 0, raw);
            let faces = mesh_section(&world, [0; 3]);
            assert_eq!(faces.len(), 10, "raw {raw}");
            let vertices = triangles(&faces);
            assert_eq!(vertices.len(), 60);
            let step_normal = if upper_half { -1.0 } else { 1.0 };
            let mut tread_area = 0.0;
            let mut total_area = 0.0;
            let mut interior_riser = false;
            for triangle in vertices.chunks_exact(3) {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]];
                let ab = std::array::from_fn::<_, 3, _>(|i| b.position[i] - a.position[i]);
                let ac = std::array::from_fn::<_, 3, _>(|i| c.position[i] - a.position[i]);
                let cross = [ab[1] * ac[2] - ab[2] * ac[1], ab[2] * ac[0] - ab[0] * ac[2],
                    ab[0] * ac[1] - ab[1] * ac[0]];
                let dot = (0..3).map(|i| cross[i] * a.normal[i]).sum::<f32>();
                assert!(dot > 0.0 && triangle.iter().all(|v| v.normal == a.normal));
                total_area += dot * 0.5;
                if a.normal[1] == step_normal && triangle.iter().all(|v| v.position[1] == 0.5) {
                    tread_area += dot * 0.5;
                    assert!(triangle.iter().all(|v| if high_side { v.position[axis] <= 0.5 }
                        else { v.position[axis] >= 0.5 }));
                }
                if triangle.iter().all(|v| v.position[axis] == 0.5) {
                    assert_eq!(a.normal[axis], if high_side { -1.0 } else { 1.0 });
                    assert!(triangle.iter().all(|v| if upper_half { v.position[1] <= 0.5 }
                        else { v.position[1] >= 0.5 }));
                    interior_riser = true;
                }
            }
            assert_eq!(total_area, 5.5);
            assert_eq!(tread_area, 0.5);
            assert!(interior_riser);
            assert!(faces.iter().filter(|f| f.y == [8, 8]).all(|f| f.light_position() == [0; 3]));
        }
    }

    #[test]
    fn stair_cannot_hide_an_opaque_neighbor_or_enable_an_unverified_state() {
        let mut world = World::default();
        world.set_block(15, -1, 0, 3958); // west bottom straight oak
        world.set_block(16, -1, 0, 5); // local stone material across the section seam
        world.set_block(14, -1, 0, 3907); // not one of the supported dry straight states
        let stair = mesh_section(&world, [0, -1, 0]);
        assert_eq!(stair.len(), 10);
        assert!(stair.iter().all(|q| q.face.state == 3958));
        assert!(mesh_section(&world, [1, -1, 0]).iter().any(|q| q.face.direction == 1));
    }

    #[test]
    fn strict_oak_door_quads_follow_exact_local_footprint_and_light_planes() {
        use crate::block_registry::{OAK_DOOR_LOWER_CLOSED, OAK_DOOR_LOWER_OPEN,
            OAK_DOOR_UPPER_CLOSED, OAK_DOOR_UPPER_OPEN};
        for (raw, lo, hi, inner_dir, outer_dir, next) in [
            (OAK_DOOR_LOWER_CLOSED, [0.0, 0.0, 13.0 / 16.0], [1.0, 1.0, 1.0], 5, 4, [0, 0, 1]),
            (OAK_DOOR_UPPER_CLOSED, [0.0, 0.0, 13.0 / 16.0], [1.0, 1.0, 1.0], 5, 4, [0, 0, 1]),
            (OAK_DOOR_LOWER_OPEN, [0.0; 3], [3.0 / 16.0, 1.0, 1.0], 0, 1, [-1, 0, 0]),
            (OAK_DOOR_UPPER_OPEN, [0.0; 3], [3.0 / 16.0, 1.0, 1.0], 0, 1, [-1, 0, 0]),
        ] {
            let mut world = World::default();
            world.set_block(0, 0, 0, raw);
            let faces = mesh_section(&world, [0; 3]);
            assert_eq!(faces.len(), 6);
            assert_eq!(faces.iter().find(|q| q.face.direction == inner_dir).unwrap().light_position(), [0; 3]);
            assert_eq!(faces.iter().find(|q| q.face.direction == outer_dir).unwrap().light_position(), next);
            let vertices = triangles(&faces);
            assert_eq!(vertices.len(), 36);
            for axis in 0..3 {
                let low = vertices.iter().map(|v| v.position[axis]).fold(f32::INFINITY, f32::min);
                let high = vertices.iter().map(|v| v.position[axis]).fold(f32::NEG_INFINITY, f32::max);
                assert_eq!([low, high], [lo[axis], hi[axis]]);
            }
        }
    }

    #[test]
    fn oak_door_neighbor_does_not_cull_cube_and_only_matching_caps_merge() {
        use crate::block_registry::{OAK_DOOR_LOWER_CLOSED, OAK_DOOR_UPPER_CLOSED, OAK_DOOR_UPPER_OPEN};
        let mut world = World::default();
        world.set_block(15, 15, 0, OAK_DOOR_LOWER_CLOSED);
        world.set_block(15, 16, 0, OAK_DOOR_UPPER_CLOSED);
        world.set_block(16, 15, 0, 5); // Preview stone in adjacent column.
        let lower = mesh_section(&world, [0; 3]);
        let upper = mesh_section(&world, [0, 1, 0]);
        let adjacent = mesh_section(&world, [1, 0, 0]);
        assert_eq!(lower.len(), 5);
        assert_eq!(upper.len(), 5);
        assert!(adjacent.iter().any(|q| q.face.direction == 1));
        assert!(!lower.iter().any(|q| q.face.direction == 2));
        assert!(!upper.iter().any(|q| q.face.direction == 3));
        world.set_block(15, 16, 0, OAK_DOOR_UPPER_OPEN);
        assert!(mesh_section(&world, [0; 3]).iter().any(|q| q.face.direction == 2));
        assert!(mesh_section(&world, [0, 1, 0]).iter().any(|q| q.face.direction == 3));
    }

    #[test]
    fn water_surfaces_keep_local_heights_and_skip_covered_tops_across_sections() {
        let mut w = World::default();
        w.set_block(2, -1, 2, 86);
        w.set_block(2, 0, 2, 94);
        w.set_block(4, 0, 2, 87);
        w.set_block(6, 0, 2, 93);
        w.set_block(8, 0, 2, 101);
        assert!(mesh_section(&w, [0, -1, 0]).is_empty());
        let top = mesh_section(&w, [0, 0, 0]);
        assert_eq!(top.len(), 4);
        for (face, (raw, amount)) in top.iter().zip([(94, 8), (87, 7), (93, 1), (101, 8)]) {
            assert_eq!(face.face.state, raw);
            assert_eq!(face.face.direction, 2);
            assert_eq!(face.surface(), FaceSurface::WaterSurface(amount));
            assert_eq!(face.y_span(), [f32::from(amount) / 9.0; 2]);
            assert_eq!(face.light_position(), face.face.position);
        }
        w.set_block(2, 0, 2, 0);
        let uncovered = mesh_section(&w, [0, -1, 0]);
        assert_eq!(uncovered.len(), 1);
        assert_eq!(uncovered[0].face.state, 86);
        assert_eq!(uncovered[0].y_span(), [8.0 / 9.0; 2]);
    }

    #[test]
    fn foliage_keeps_a_cross_chunk_opaque_background_and_merges_cutout_seams() {
        let mut w = World::default();
        w.set_block(15, 1, 2, 5);
        w.set_block(16, 1, 2, 255);
        w.set_block(17, 1, 2, 395);
        let stone = mesh_section(&w, [0, 0, 0]);
        assert!(stone.iter().any(|face| face.face.direction == 0));
        let leaves = mesh_section(&w, [1, 0, 0]);
        assert_eq!(leaves.len(), 9);
        assert!(leaves.iter().all(|face| face.surface() == FaceSurface::LeafCutout));
        assert!(!leaves.iter().any(|face| face.face.position[0] == 16 && face.face.direction <= 1));
    }

    #[test]
    fn framed_glass_keeps_opaque_wall_faces_and_culls_internal_glass_faces() {
        let mut w = World::default();
        w.set_block(15, 2, 2, 5);
        w.set_block(16, 2, 2, 562);
        w.set_block(17, 2, 2, 7_112);
        let opaque = mesh_section(&w, [0, 0, 0]);
        assert_eq!(opaque.len(), 6);
        assert!(opaque.iter().any(|q| q.face.direction == 0 && q.surface() == FaceSurface::Opaque));
        let glass = mesh_section(&w, [1, 0, 0]);
        assert_eq!(glass.len(), 9);
        assert!(glass.iter().all(|q| q.surface() == FaceSurface::GlassFrame));
        assert!(glass.iter().any(|q| q.face.position[0] == 17 && q.face.direction == 0));
        assert!(!glass.iter().any(|q| q.face.position[0] == 16 && q.face.direction <= 1));
    }

    #[test]
    fn empty_high_sections_skip_scanning_without_changing_boundary_visibility() {
        let mut w = World::default();
        w.set_block(-1, -1, 15, 1);
        w.set_block(-1, 0, 15, 1);
        assert!(mesh_section(&w, [-1, 19, 0]).is_empty());
        assert!(mesh_section(&w, [-1, -4, 0]).is_empty());
        assert_eq!(mesh_section(&w, [-1, -1, 0]).len(), 5);
        assert_eq!(mesh_section(&w, [-1, 0, 0]).len(), 5);
        w.set_block(-1, 0, 15, 0);
        assert!(mesh_section(&w, [-1, 0, 0]).is_empty());
        assert_eq!(mesh_section(&w, [-1, -1, 0]).len(), 6);
    }

    #[test]
    fn culls_shared_faces() {
        let mut w = World::default();
        w.set_block(15, 0, 0, 1);
        assert_eq!(mesh_section(&w, [0, 0, 0]).len(), 6);
        w.set_block(16, 0, 0, 1);
        assert_eq!(mesh_section(&w, [0, 0, 0]).len(), 5);
        assert_eq!(mesh_section(&w, [1, 0, 0]).len(), 5);
    }

    #[test]
    fn wet_and_dry_slabs_share_solid_bounds_but_retain_raw_state() {
        for (dry, wet, ymin, ymax) in [
            (13_333, 13_332, -16.0, -15.5),
            (13_397, 13_396, -15.5, -15.0),
            (13_335, 13_334, -16.0, -15.0),
            (13_401, 13_400, -16.0, -15.0),
        ] {
            let mut w = World::default();
            w.set_block(-1, -16, -1, dry);
            let dry = triangles(&mesh_section(&w, [-1, -1, -1]));
            assert_eq!(dry.len(), 36);
            assert_eq!(
                dry.iter()
                    .map(|v| v.position[1])
                    .fold(f32::INFINITY, f32::min),
                ymin
            );
            assert_eq!(
                dry.iter()
                    .map(|v| v.position[1])
                    .fold(f32::NEG_INFINITY, f32::max),
                ymax
            );
            w.set_block(-1, -16, -1, wet);
            let wet_vertices = triangles(&mesh_section(&w, [-1, -1, -1]));
            for (a, b) in dry.iter().zip(&wet_vertices) {
                assert_eq!(a.position, b.position);
                assert_eq!(a.normal, b.normal);
                assert_eq!(b.state, wet);
            }
        }
    }

    #[test]
    fn horizontal_seams_same_half_opposite_half_and_partial_against_full() {
        let mut w = World::default();
        w.set_block(-1, 0, 0, 13_333); // oak lower
        w.set_block(0, 0, 0, 13_398); // stone lower wet
        assert_eq!(mesh_section(&w, [-1, 0, 0]).len(), 5);
        assert_eq!(mesh_section(&w, [0, 0, 0]).len(), 5);

        w.set_block(0, 0, 0, 13_397); // stone upper
        let left = mesh_section(&w, [-1, 0, 0]);
        let right = mesh_section(&w, [0, 0, 0]);
        assert_eq!(
            left.iter()
                .find(|q| q.face.direction == 0)
                .unwrap()
                .y_span(),
            [0.0, 0.5]
        );
        assert_eq!(
            right
                .iter()
                .find(|q| q.face.direction == 1)
                .unwrap()
                .y_span(),
            [0.5, 1.0]
        );

        w.set_block(0, 0, 0, 5); // full local stone
        assert_eq!(mesh_section(&w, [-1, 0, 0]).len(), 5);
        let right = mesh_section(&w, [0, 0, 0]);
        let seam = *right.iter().find(|q| q.face.direction == 1).unwrap();
        assert_eq!(seam.y_span(), [0.5, 1.0]);
        let seam_vertices = triangles(&[seam]);
        assert!(seam_vertices
            .iter()
            .all(|v| v.position[0] == 0.0 && v.position[1] >= 0.5));
        assert!(seam_vertices.iter().any(|v| v.position[1] == 0.5));
    }

    #[test]
    fn vertical_seams_hide_only_touching_boundaries_and_keep_interior_cuts() {
        let mut w = World::default();
        w.set_block(0, -1, 0, 13_331); // upper
        w.set_block(0, 0, 0, 13_333); // lower immediately above
        assert!(!mesh_section(&w, [0, -1, 0])
            .iter()
            .any(|q| q.face.direction == 2));
        assert!(!mesh_section(&w, [0, 0, 0])
            .iter()
            .any(|q| q.face.direction == 3));

        w.set_block(0, -1, 0, 13_333); // interior top now faces an air gap
        let lower = mesh_section(&w, [0, -1, 0]);
        let cut = *lower.iter().find(|q| q.face.direction == 2).unwrap();
        assert_eq!(cut.light_position(), [0, -1, 0]);
        assert!(triangles(&[cut]).iter().all(|v| v.position[1] == -0.5));
        let upper = mesh_section(&w, [0, 0, 0]);
        let floor = *upper.iter().find(|q| q.face.direction == 3).unwrap();
        assert_eq!(floor.light_position(), [0, -1, 0]);
    }

    #[test]
    fn unsupported_values_do_not_draw_or_occlude_verified_solids() {
        let mut w = World::default();
        w.set_block(0, 0, 0, 13_402); // unverified smooth stone slab
        w.set_block(1, 0, 0, 7); // unverified raw state, not a local material
        w.set_block(2, 0, 0, 13_399);
        let quads = mesh_section(&w, [0, 0, 0]);
        assert_eq!(quads.len(), 6);
        assert!(quads.iter().all(|q| q.face.state == 13_399));
    }

    #[test]
    fn tagged_unverified_cube_clips_against_verified_slab_across_column_boundary() {
        let mut w = World::default();
        let placeholder = 0x8000 | 7;
        w.set_block(-1, -16, 0, placeholder);
        w.set_block(0, -16, 0, 13_398); // verified wet bottom stone slab
        let left = mesh_section(&w, [-1, -1, 0]);
        let right = mesh_section(&w, [0, -1, 0]);
        assert_eq!((left.len(), right.len()), (6, 5));
        assert!(left.iter().all(|q| q.face.state == placeholder));
        assert!(!right.iter().any(|q| q.face.direction == 1));
        let seam = *left.iter().find(|q| q.face.direction == 0).unwrap();
        assert_eq!(seam.y_span(), [0.5, 1.0]);
        assert!(triangles(&[seam])
            .iter()
            .all(|v| { v.position[0] == 0.0 && (-15.5..=-15.0).contains(&v.position[1]) }));
        // Two explicit conservative solids cull their interface fully.
        w.set_block(0, -16, 0, 5);
        assert_eq!(mesh_section(&w, [-1, -1, 0]).len(), 5);
        assert_eq!(mesh_section(&w, [0, -1, 0]).len(), 5);
    }

    #[test]
    fn invalid_or_mistagged_storage_never_creates_placeholder_geometry() {
        let mut w = World::default();
        for (x, state) in [
            0,
            7,
            13_402,
            0x8000,
            0x8001,
            0x8000 | 2,
            0x8000 | 118,
            0x7fff,
            0x8000 | 13_333,
            0x8000 | 15_292,
            0x8000 | 32_366,
            0x1_8002,
            u32::MAX,
        ]
        .into_iter()
        .enumerate()
        {
            w.set_block(x as i32, 0, 0, state);
        }
        assert!(mesh_section(&w, [0, 0, 0]).is_empty());
        // Registry maximum remains a valid *unverified* state when tagged.
        w.set_block(12, 0, 0, 0x8000 | 32_365);
        let faces = mesh_section(&w, [0, 0, 0]);
        assert_eq!(faces.len(), 6);
        assert!(faces.iter().all(|q| q.face.state == (0x8000 | 32_365)));
    }
    #[test]
    fn low_terrain_culls_equal_seams_and_clips_the_exact_top_strip() {
        let mut world = World::default();
        world.set_block(-1, -16, 0, 14_815);
        world.set_block(0, -16, 0, 5_326);
        let left = mesh_section(&world, [-1, -1, 0]);
        let right = mesh_section(&world, [0, -1, 0]);
        assert_eq!((left.len(), right.len()), (5, 5));
        assert!(!left.iter().any(|face| face.face.direction == 0));
        assert!(!right.iter().any(|face| face.face.direction == 1));
        let top = *left.iter().find(|face| face.face.direction == 2).unwrap();
        assert_eq!(top.light_position(), [-1, -16, 0]);
        assert!(triangles(&[top])
            .iter()
            .all(|vertex| vertex.position[1] == -15.0625));

        world.set_block(0, -16, 0, 5);
        let right = mesh_section(&world, [0, -1, 0]);
        let strip = *right.iter().find(|face| face.face.direction == 1).unwrap();
        assert_eq!(strip.y_span(), [15.0 / 16.0, 1.0]);
        assert!(triangles(&[strip]).iter().all(|vertex| {
            vertex.position[0] == 0.0 && (-15.0625..=-15.0).contains(&vertex.position[1])
        }));
    }
    #[test]
    fn snow_edges_use_visual_height_not_physical_height() {
        let mut world = World::default();
        world.set_block(-1, -16, 0, 6_919);
        world.set_block(0, -16, 0, 6_926);
        let low = mesh_section(&world, [-1, -1, 0]);
        let high = mesh_section(&world, [0, -1, 0]);
        assert_eq!((low.len(), high.len()), (5, 6));
        assert!(!low.iter().any(|face| face.face.direction == 0));
        let low_top = *low.iter().find(|face| face.face.direction == 2).unwrap();
        assert_eq!(low_top.light_position(), [-1, -16, 0]);
        assert!(triangles(&[low_top])
            .iter()
            .all(|v| v.position[1] == -15.875));

        let seam = *high.iter().find(|face| face.face.direction == 1).unwrap();
        assert_eq!(seam.y_span(), [2.0 / 16.0, 1.0]);
        let high_top = *high.iter().find(|face| face.face.direction == 2).unwrap();
        assert_eq!(high_top.light_position(), [0, -15, 0]);
        assert!(triangles(&[high_top])
            .iter()
            .all(|v| v.position[1] == -15.0));
    }
}
