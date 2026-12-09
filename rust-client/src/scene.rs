//! A small synthetic terrain fixture, not a Minecraft world or a registry mapping.
use crate::camera::Camera;
use crate::{geometry, mesh, world::World};

/// Packed position, normal, and fixture RGB values for the browser renderer.
pub(crate) fn demo_vertices() -> Vec<f32> {
    let mut world = World::default();
    for z in -9_i32..=9 {
        for x in -9_i32..=9 {
            let height = 2 + ((x * 13 + z * 7 + x * z).rem_euclid(17) / 8);
            for y in 0..height {
                world.set_block(x, y, z, if y == height - 1 { 1 } else { 2 });
            }
        }
    }
    for (x, z, height) in [(-5, -4, 7), (-2, -5, 6), (3, 0, 8), (6, -6, 6)] {
        for y in 2..height {
            world.set_block(x, y, z, 3);
        }
        for dx in -1_i32..=1 {
            for dz in -1_i32..=1 {
                if dx.abs() + dz.abs() < 2 {
                    world.set_block(x + dx, height, z + dz, 4);
                }
            }
        }
    }

    let mut data = Vec::new();
    for sx in -1..=0 {
        for sz in -1..=0 {
            let faces = mesh::mesh_section(&world, [sx, 0, sz]);
            for vertex in geometry::triangles(&faces) {
                let color = match vertex.state {
                    1 => [0.37, 0.65, 0.32],
                    2 => [0.42, 0.30, 0.22],
                    3 => [0.58, 0.37, 0.23],
                    _ => [0.20, 0.49, 0.35],
                };
                data.extend_from_slice(&vertex.position);
                data.extend_from_slice(&vertex.normal);
                data.extend_from_slice(&color);
            }
        }
    }
    data
}

use crate::terrain_view::MAX_PREVIEW_SECTIONS_PER_COLUMN;
type LightDependency = ([i32; 3], Option<u8>);

fn face_light(
    lighting: Option<&crate::light_cache::LightCache>,
    [x, y, z]: [i32; 3],
) -> Option<u8> {
    lighting.and_then(|cache| {
        let sample = cache.light_at(x, y, z);
        sample.sky.into_iter().chain(sample.block).max()
    })
}

/// Generates a bounded mesh for one projected column. Each section sees the
/// same World, so boundaries shared with the next section cull correctly.
pub(crate) fn network_vertices(
    world: &World,
    lighting: Option<&crate::light_cache::LightCache>,
    column: [i32; 2],
    min_y: i32,
    section_count: usize,
) -> Option<Vec<f32>> {
    network_vertices_with_light(world, lighting, column, min_y, section_count, None)
}

fn network_vertices_with_light(
    world: &World,
    lighting: Option<&crate::light_cache::LightCache>,
    column: [i32; 2],
    min_y: i32,
    section_count: usize,
    mut dependencies: Option<&mut Vec<LightDependency>>,
) -> Option<Vec<f32>> {
    const MAX_PREVIEW_FACES: usize = 65_536;
    if section_count == 0 || section_count > MAX_PREVIEW_SECTIONS_PER_COLUMN {
        return None;
    }
    if min_y.rem_euclid(16) != 0 {
        return None;
    }
    let base_y = min_y.div_euclid(16);
    let mut data = Vec::new();
    for layer in 0..section_count {
        let faces = mesh::mesh_section(world, [column[0], base_y + layer as i32, column[1]]);
        let expanded_quads = faces.iter().try_fold(0_usize, |sum, face| {
            sum.checked_add(geometry::quad_count(face))
        })?;
        if expanded_quads > MAX_PREVIEW_FACES - data.len() / 54 {
            return None;
        }
        for surface in &faces {
            let color = network_color(surface.face.state);
            let position = surface.light_position();
            let light = face_light(lighting, position);
            if let Some(dependencies) = dependencies.as_deref_mut() {
                dependencies.push((position, light));
            }
            // Face-level preview only. No smooth lighting, occlusion, or time-of-day shaping yet.
            let shade = light.map_or(1.0, |level| 0.32 + 0.68 * f32::from(level) / 15.0);
            geometry::visit_quad_vertices(surface, |vertex| {
                data.extend_from_slice(&vertex.position);
                data.extend_from_slice(&vertex.normal);
                data.extend(color.iter().map(|value| value * shade));
            });
        }
    }
    Some(data)
}

// Keep at most four MiB of per-column vertex copies; over that, continue
// rendering within the existing full-frame cap without keeping duplicate meshes.
const COLUMN_CACHE_FLOATS: usize = 1 << 20;
type Section = [u32; 4096];
type Sections<'a> = std::collections::BTreeMap<[i32; 3], &'a Section>;

struct CachedColumnMesh {
    first: i32,
    count: usize,
    vertices: Box<[f32]>,
    light: Box<[LightDependency]>,
}

#[derive(Default)]
pub(crate) struct ColumnMeshCache {
    meshes: std::collections::BTreeMap<[i32; 2], CachedColumnMesh>,
    blocks: std::collections::BTreeMap<[i32; 3], Box<Section>>,
    terrain_epoch: Option<u64>,
    build_count: u64,
    remesh_serial: u64,
    last_built: Vec<[i32; 2]>,
    full_fallback: bool,
}

impl ColumnMeshCache {
    pub(crate) fn build_count(&self) -> u64 {
        self.build_count
    }
    pub(crate) fn remesh_serial(&self) -> u64 {
        self.remesh_serial
    }
    pub(crate) fn last_built(&self) -> &[[i32; 2]] {
        &self.last_built
    }
    pub(crate) fn full_fallback(&self) -> bool {
        self.full_fallback
    }

    /// Reassemble the terrain prefix from validated resident columns. Old
    /// entries survive malformed input or a frame-budget failure unchanged.
    pub(crate) fn refresh(
        &mut self,
        terrain_epoch: u64,
        terrain: &crate::terrain_cache::TerrainCache,
        lighting: Option<&crate::light_cache::LightCache>,
        budget: usize,
    ) -> Option<Vec<f32>> {
        let budget = budget.min(crate::live_mesh_cache::MAX_LIVE_MESH_FLOATS);
        let terrain_changed = self.terrain_epoch != Some(terrain_epoch);
        let world = terrain.world();
        let sections: Sections<'_> = if terrain_changed {
            world.section_blocks().collect()
        } else {
            Sections::new()
        };
        let mut columns: Vec<_> = terrain.columns().collect();
        columns.sort_unstable_by_key(|entry| entry.0);
        let mut total = 0;
        let mut staged = Vec::with_capacity(columns.len());
        let mut built = Vec::new();
        for (column, projected) in columns {
            let first = projected.first_section_y;
            let count = projected.section_count;
            let min_y = first.checked_mul(16)?;
            if count == 0 || count > MAX_PREVIEW_SECTIONS_PER_COLUMN {
                return None;
            }
            let current = self.meshes.get(&column).filter(|mesh| {
                mesh.first == first
                    && mesh.count == count
                    && (!terrain_changed || self.same_region(&sections, column, first, count))
                    // Compare exact baked scalar samples, including both padding
                    // sections and other columns. Terrain unload can invalidate
                    // light without its producer bumping a standalone light key.
                    && mesh.light.iter().all(|&(position, value)| face_light(lighting, position) == value)
            });
            let entry = if current.is_none() {
                let mut light = Vec::new();
                let vertices = network_vertices_with_light(
                    world,
                    lighting,
                    column,
                    min_y,
                    count,
                    Some(&mut light),
                )?;
                built.push(column);
                Some(CachedColumnMesh {
                    first,
                    count,
                    vertices: vertices.into_boxed_slice(),
                    light: light.into_boxed_slice(),
                })
            } else {
                None
            };
            let count = entry.as_ref().or(current)?.vertices.len();
            if count > budget - total {
                return None;
            }
            total += count;
            staged.push((column, entry));
        }

        let mut assembled = Vec::new();
        assembled.try_reserve_exact(total).ok()?;
        for (column, candidate) in &staged {
            let mesh = candidate.as_ref().or_else(|| self.meshes.get(column))?;
            assembled.extend_from_slice(&mesh.vertices);
        }
        let full_fallback = total > COLUMN_CACHE_FLOATS;
        if full_fallback {
            self.meshes.clear();
            self.blocks.clear();
            self.terrain_epoch = None;
        } else {
            let mut meshes = std::collections::BTreeMap::new();
            for (column, candidate) in staged {
                let mesh = candidate
                    .or_else(|| self.meshes.remove(&column))
                    .expect("validated fresh candidate or retained mesh");
                meshes.insert(column, mesh);
            }
            self.meshes = meshes;
            if terrain_changed {
                self.blocks.retain(|key, _| sections.contains_key(key));
                // Copy only changed sections; absent sections are implicit air.
                for (key, values) in sections {
                    if self.blocks.get(&key).map(Box::as_ref) != Some(values) {
                        self.blocks.insert(key, Box::new(*values));
                    }
                }
            }
            self.terrain_epoch = Some(terrain_epoch);
        }
        self.build_count = self.build_count.saturating_add(built.len() as u64);
        self.remesh_serial = self.remesh_serial.saturating_add(1);
        self.last_built = built;
        self.full_fallback = full_fallback;
        Some(assembled)
    }

    fn same_region(&self, now: &Sections<'_>, [x, z]: [i32; 2], first: i32, count: usize) -> bool {
        for offset in 0..count {
            let Some(y) = first.checked_add(offset as i32) else {
                return false;
            };
            let previous = self.blocks.get(&[x, y, z]).map(Box::as_ref);
            let current = now.get(&[x, y, z]).copied();
            if previous != current {
                return false;
            }
            let Some(own) = current else { continue };
            // Every face sees only the immediately adjacent cells. Each
            // neighboring column contributes its edge where our voxel is solid.
            for (coord, axis, cell) in [
                (x.checked_sub(1).map(|nx| [nx, y, z]), 0, 15),
                (x.checked_add(1).map(|nx| [nx, y, z]), 0, 0),
                (z.checked_sub(1).map(|nz| [x, y, nz]), 2, 15),
                (z.checked_add(1).map(|nz| [x, y, nz]), 2, 0),
            ] {
                if let Some(coord) = coord {
                    let before = self.blocks.get(&coord).map(Box::as_ref);
                    let after = now.get(&coord).copied();
                    if !same_boundary(own, before, after, axis, cell) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

fn same_boundary(
    own: &Section,
    before: Option<&Section>,
    after: Option<&Section>,
    axis: usize,
    neighbor_edge: usize,
) -> bool {
    if before == after {
        return true;
    }
    let our_edge = 15 - neighbor_edge;
    let index = |y: usize, side: usize, edge: usize| {
        // World section storage is local y-major, z then x.
        y * 256
            + if axis == 0 {
                side * 16 + edge
            } else {
                edge * 16 + side
            }
    };
    (0..16).all(|y| {
        (0..16).all(|side| {
            if own[index(y, side, our_edge)] == crate::world::AIR {
                return true;
            }
            let at = index(y, side, neighbor_edge);
            before.map_or(crate::world::AIR, |blocks| blocks[at])
                == after.map_or(crate::world::AIR, |blocks| blocks[at])
        })
    })
}

/// Deliberately unmistakable missing-preview marker, not an inferred texture.
const UNVERIFIED_PREVIEW_COLOR: [f32; 3] = [0.90, 0.20, 0.72];

fn network_color(state: u32) -> [f32; 3] {
    use crate::block_registry::{full_terrain_material, FullTerrainMaterial::*};
    use crate::block_shapes::{lookup_block_shape, ShapeLookup, ShapeMaterial};

    // Original flat preview colors. No vanilla texture, axis appearance or
    // material simulation is implied by this solid display approximation.
    if let Some(material) = full_terrain_material(state) {
        return match material {
            Granite => [0.62, 0.38, 0.30],
            Diorite => [0.72, 0.72, 0.69],
            Andesite => [0.46, 0.49, 0.52],
            CoarseDirt => [0.54, 0.37, 0.24],
            Bedrock => [0.27, 0.28, 0.30],
            Sand => [0.88, 0.79, 0.51],
            RedSand => [0.84, 0.42, 0.20],
            Gravel => [0.48, 0.45, 0.43],
            Clay => [0.58, 0.64, 0.72],
            Tuff => [0.42, 0.48, 0.40],
            Calcite => [0.84, 0.83, 0.76],
            Deepslate => [0.30, 0.35, 0.41],
            CobbledDeepslate => [0.36, 0.37, 0.43],
            Sandstone => [0.77, 0.69, 0.50],
            RedSandstone => [0.71, 0.37, 0.19],
            CompactSnow => [0.89, 0.94, 0.98],
            OakPlanks => [0.71, 0.55, 0.33],
            SprucePlanks => [0.48, 0.34, 0.22],
            BirchPlanks => [0.84, 0.76, 0.56],
            OakBark => [0.40, 0.30, 0.19],
            SpruceBark => [0.29, 0.22, 0.16],
            BirchBark => [0.74, 0.73, 0.66],
            CoalOre => [0.37, 0.39, 0.41],
            DeepslateCoalOre => [0.23, 0.24, 0.27],
            IronOre => [0.66, 0.50, 0.43],
            DeepslateIronOre => [0.49, 0.36, 0.34],
            CopperOre => [0.70, 0.48, 0.32],
            DeepslateCopperOre => [0.53, 0.35, 0.26],
            GoldOre => [0.75, 0.64, 0.35],
            DeepslateGoldOre => [0.54, 0.47, 0.27],
            LapisOre => [0.35, 0.44, 0.68],
            DeepslateLapisOre => [0.26, 0.32, 0.53],
            EmeraldOre => [0.38, 0.64, 0.49],
            DeepslateEmeraldOre => [0.27, 0.47, 0.36],
            DiamondOre => [0.37, 0.70, 0.73],
            DeepslateDiamondOre => [0.27, 0.50, 0.56],
            RedstoneOre => [0.65, 0.35, 0.37],
            DeepslateRedstoneOre => [0.49, 0.27, 0.31],
            Netherrack => [0.63, 0.29, 0.29],
            SoulSoil => [0.42, 0.30, 0.22],
            Basalt => [0.29, 0.33, 0.39],
            SmoothBasalt => [0.52, 0.54, 0.61],
            Cobblestone => [0.48, 0.51, 0.56],
            MossyCobblestone => [0.34, 0.44, 0.26],
            StoneBricks => [0.68, 0.58, 0.46],
            MossyStoneBricks => [0.43, 0.54, 0.35],
            CrackedStoneBricks => [0.44, 0.45, 0.40],
            ChiseledStoneBricks => [0.53, 0.55, 0.62],
            SmoothStone => [0.76, 0.78, 0.81],
            JunglePlanks => [0.64, 0.45, 0.30],
            AcaciaPlanks => [0.77, 0.43, 0.22],
            CherryPlanks => [0.88, 0.64, 0.65],
            DarkOakPlanks => [0.33, 0.25, 0.16],
            PaleOakPlanks => [0.81, 0.79, 0.75],
            MangrovePlanks => [0.64, 0.32, 0.29],
            JungleBark => [0.45, 0.35, 0.22],
            AcaciaBark => [0.49, 0.47, 0.41],
            CherryBark => [0.36, 0.22, 0.30],
            DarkOakBark => [0.23, 0.19, 0.15],
            PaleOakBark => [0.53, 0.52, 0.50],
            MangroveBark => [0.35, 0.28, 0.22],
            CraftingTable => [0.88, 0.54, 0.20],
            MossBlock => [0.27, 0.48, 0.15],
            RootedDirt => [0.57, 0.32, 0.14],
            DripstoneBlock => [0.48, 0.36, 0.33],
        };
    }

    match state {
        5 => [0.58, 0.60, 0.64], // stone
        1 => [0.28, 0.68, 0.34], // grass
        2 => [0.44, 0.31, 0.22], // dirt
        _ if crate::block_shapes::dry_straight_oak_stair(state).is_some() => [0.72, 0.50, 0.25],
        _ if crate::terrain_view::unverified_raw_state(state).is_some() => UNVERIFIED_PREVIEW_COLOR,
        _ => match lookup_block_shape(state) {
            ShapeLookup::Water(_) => [0.16, 0.49, 0.79],
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::OakSlab => {
                [0.69, 0.48, 0.23]
            }
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::StoneSlab => {
                [0.50, 0.62, 0.72]
            }
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::Farmland => {
                [0.50, 0.31, 0.19]
            }
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::DirtPath => {
                [0.64, 0.49, 0.30]
            }
            ShapeLookup::Solid(shape) if shape.material == ShapeMaterial::SnowLayer => {
                [0.86, 0.92, 0.95]
            }
            ShapeLookup::Solid(shape) => match shape.material {
                ShapeMaterial::Glass(kind) => match kind {
                    crate::block_registry::GlassKind::Clear => [0.66, 0.87, 0.95],
                    crate::block_registry::GlassKind::Tinted => [0.43, 0.36, 0.56],
                    crate::block_registry::GlassKind::Stained(color) => color.preview_rgb(),
                },
                ShapeMaterial::WoolCarpet(color) => color.preview_rgb(),
                ShapeMaterial::Leaves(kind) => {
                    use crate::block_registry::LeafKind::*;
                    // Original swatches, not biome tint or client textures.
                    match kind {
                        Oak => [0.32, 0.57, 0.19],
                        Spruce => [0.17, 0.43, 0.36],
                        Birch => [0.55, 0.69, 0.22],
                        Jungle => [0.21, 0.64, 0.23],
                        Acacia => [0.47, 0.58, 0.20],
                        Cherry => [0.88, 0.48, 0.67],
                        DarkOak => [0.20, 0.39, 0.14],
                        PaleOak => [0.62, 0.67, 0.56],
                        Mangrove => [0.28, 0.50, 0.32],
                    }
                }
                ShapeMaterial::Plant(kind) => match kind {
                    crate::block_registry::PlantKind::ShortGrass => [0.52, 0.76, 0.21],
                    crate::block_registry::PlantKind::Fern => [0.17, 0.59, 0.40],
                    crate::block_registry::PlantKind::DeadBush => [0.73, 0.48, 0.25],
                    crate::block_registry::PlantKind::Dandelion => [0.88, 0.76, 0.18],
                    crate::block_registry::PlantKind::Poppy => [0.82, 0.19, 0.16],
                    crate::block_registry::PlantKind::BlueOrchid => [0.20, 0.55, 0.78],
                    crate::block_registry::PlantKind::Cornflower => [0.29, 0.39, 0.81],
                },
                ShapeMaterial::SoulSand => [0.47, 0.35, 0.30],
                ShapeMaterial::OakDoor => [0.79, 0.55, 0.29], // original, untextured oak
                _ => [0.75, 0.36, 0.75],
            },
            _ => [0.75, 0.36, 0.75],
        },
    }
}

// Twelve uncapped edge rails (4 quads each) and eight corners (3 each).
// One quad has six packed {position, normal, RGB} vertices.
pub(crate) const PLACEMENT_OUTLINE_FLOATS: usize = (12 * 4 + 8 * 3) * 6 * 9;
const OUTLINE_COLOR: [f32; 3] = [0.12, 0.92, 0.99];
const OUTLINE_REACH: f32 = 1.0 / 32.0;
const MAX_OUTLINE_COORD: i32 = 1 << 18;

fn outline_edge(high: bool) -> [f32; 2] {
    if high {
        [1.0 - OUTLINE_REACH, 1.0 + OUTLINE_REACH]
    } else {
        [-OUTLINE_REACH, OUTLINE_REACH]
    }
}

/// Asset-free, wireframe-style visualization of one proposed placement cell.
/// It uses opaque triangle rails so both rendering backends can use their
/// existing pipelines. No face fills the middle, and no internal cap or
/// coincident face is emitted at a rail/corner joint.
pub(crate) fn placement_outline_vertices(block: [i32; 3]) -> Option<Vec<f32>> {
    if block
        .into_iter()
        .any(|axis| !(-MAX_OUTLINE_COORD..=MAX_OUTLINE_COORD).contains(&axis))
    {
        return None;
    }
    let origin = block.map(|coord| coord as f32);
    let faces: [mesh::Face; 6] = std::array::from_fn(|direction| mesh::Face {
        position: [0; 3],
        direction: direction as u8,
        state: 0,
    });
    let unit = geometry::triangles(&faces);
    let mut output = Vec::with_capacity(PLACEMENT_OUTLINE_FLOATS);
    let mut emit = |direction: usize, bounds: [[f32; 2]; 3]| {
        for vertex in &unit[direction * 6..(direction + 1) * 6] {
            let position: [f32; 3] = std::array::from_fn(|axis| {
                let endpoint = vertex.position[axis] as usize;
                origin[axis] + bounds[axis][endpoint]
            });
            output.extend_from_slice(&position);
            output.extend_from_slice(&vertex.normal);
            output.extend_from_slice(&OUTLINE_COLOR);
        }
    };

    for axis in 0..3 {
        for sides in 0..4 {
            let mut bounds = [[OUTLINE_REACH, 1.0 - OUTLINE_REACH]; 3];
            bounds[(axis + 1) % 3] = outline_edge(sides & 1 != 0);
            bounds[(axis + 2) % 3] = outline_edge(sides & 2 != 0);
            for direction in 0..6 {
                if direction / 2 != axis {
                    emit(direction, bounds);
                }
            }
        }
    }

    for corner in 0..8 {
        let high = |axis| corner & (1 << axis) != 0;
        let bounds = std::array::from_fn(|axis| outline_edge(high(axis)));
        for direction in 0..6 {
            if (direction % 2 == 0) == high(direction / 2) {
                emit(direction, bounds);
            }
        }
    }
    debug_assert_eq!(output.len(), PLACEMENT_OUTLINE_FLOATS);
    Some(output)
}

/// Column-major affine transform matching `Camera::view` (positive depth).
pub(crate) fn view_matrix(camera: &Camera) -> [f32; 16] {
    let origin = camera.view([0.0; 3]);
    let forward = camera.forward();
    let (sy, cy) = camera.yaw.sin_cos();
    let (sp, cp) = camera.pitch.sin_cos();
    [
        cy,
        -sy * sp,
        forward[0],
        0.0,
        0.0,
        cp,
        forward[1],
        0.0,
        sy,
        cy * sp,
        forward[2],
        0.0,
        origin[0],
        origin[1],
        origin[2],
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_has_colored_outward_faces_in_all_horizontal_quadrants() {
        let data = demo_vertices();
        assert!(data.len() > 9 * 6 * 100);
        assert_eq!(data.len() % (9 * 6), 0);
        assert!(data.iter().all(|v| v.is_finite()));
        for xs in [-1.0, 1.0] {
            for zs in [-1.0, 1.0] {
                assert!(data
                    .chunks_exact(9)
                    .any(|v| xs * v[0] > 1.0 && zs * v[2] > 1.0));
            }
        }
        assert!(data.chunks_exact(9).any(|v| v[1] > 8.0));
    }

    #[test]
    fn gpu_view_matches_the_existing_camera() {
        let camera = Camera {
            position: [12.0, 7.0, 18.0],
            yaw: -0.5,
            pitch: -0.3,
        };
        let matrix = view_matrix(&camera);
        for v in [[0.0; 3], [5.0, -3.0, -12.0], [-2.0, 13.0, 4.0]] {
            let expected = camera.view(v);
            for j in 0..3 {
                let actual =
                    matrix[j] * v[0] + matrix[j + 4] * v[1] + matrix[j + 8] * v[2] + matrix[j + 12];
                assert!((actual - expected[j]).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn network_vertex_stream_keeps_slab_cuts_and_distinct_preview_colors() {
        let mut world = World::default();
        world.set_block(2, 0, 2, 13_333);
        world.set_block(4, 0, 2, 13_397);
        let vertices = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(vertices.len(), 2 * 6 * 6 * 9);
        let contains = |color: [f32; 3], y: f32, normal_y: f32| {
            vertices
                .chunks_exact(9)
                .any(|v| v[1] == y && v[4] == normal_y && v[6..9] == color)
        };
        assert!(contains([0.69, 0.48, 0.23], 0.5, 1.0));
        assert!(contains([0.50, 0.62, 0.72], 0.5, -1.0));
        assert!(!contains([0.69, 0.48, 0.23], 1.0, 1.0));
        assert!(network_vertices(&world, None, [0, 0], 0, 33).is_none());
        assert!(network_vertices(&world, None, [0, 0], 1, 1).is_none());
    }

    #[test]
    fn legal_tall_column_keeps_signed_low_and_top_section_vertices() {
        let mut world = World::default();
        for y in [-65, -64, -1, 0, 319, 320] {
            world.set_block(2, y, 2, 5);
        }
        let vertices = network_vertices(&world, None, [0, 0], -64, 24).unwrap();
        assert_eq!(vertices.len(), (5 + 5 + 5 + 5) * 6 * 9);
        let vertices: Vec<_> = vertices.chunks_exact(9).collect();
        assert!(vertices.iter().any(|v| v[1] == -64.0));
        assert!(vertices.iter().any(|v| v[1] == 320.0));
        assert!(vertices.iter().all(|v| (-64.0..=320.0).contains(&v[1])));
        assert!(network_vertices(&World::default(), None, [0, 0], -64, 32).unwrap().is_empty());
        assert!(network_vertices(&world, None, [0, 0], -64, 33).is_none());
    }

    #[test]
    fn frame_geometry_budget_uses_emitted_quads_not_solid_face_count() {
        let mut world = World::default();
        for y in 0..32 {
            for z in 0..16 {
                for x in 0..16 {
                    if (x + y + z) % 2 == 0 {
                        world.set_block(x, y, z, 562);
                    }
                }
            }
        }
        let one = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(one.len(), 2048 * 6 * 4 * 6 * 9);
        assert!(network_vertices(&world, None, [0, 0], 0, 2).is_none());
    }

    #[test]
    fn network_vertex_stream_keeps_placeholder_identifiable_without_changing_palette() {
        let mut world = World::default();
        world.set_block(2, 0, 2, 2); // local soil, not raw 26.2 state 2
        world.set_block(4, 0, 2, 0x8000 | 7); // tagged unverified raw state 7
        world.set_block(6, 0, 2, 0x8000 | 1); // erroneous tag of known stone
        let vertices = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(vertices.len(), 2 * 6 * 6 * 9);
        let inspect = |xmin: f32, color: [f32; 3]| {
            let matching = vertices
                .chunks_exact(9)
                .filter(|v| v[0] >= xmin && v[0] <= xmin + 1.0)
                .collect::<Vec<_>>();
            assert_eq!(matching.len(), 36);
            assert!(matching.iter().all(|v| v[6..9] == color));
            assert!(matching.iter().any(|v| v[1] == 0.0));
            assert!(matching.iter().any(|v| v[1] == 1.0));
        };
        inspect(2.0, [0.44, 0.31, 0.22]);
        inspect(4.0, UNVERIFIED_PREVIEW_COLOR);
    }

    #[test]
    fn placement_outline_has_exact_finite_bounds_and_no_filled_face_center() {
        let block = [-16, -32, 9];
        let mesh = placement_outline_vertices(block).unwrap();
        assert_eq!(mesh.len(), PLACEMENT_OUTLINE_FLOATS);
        assert!(mesh.iter().all(|v| v.is_finite()));
        let data: Vec<_> = mesh.chunks_exact(9).collect();
        for (axis, position) in block.into_iter().enumerate() {
            let min = data.iter().map(|v| v[axis]).fold(f32::INFINITY, f32::min);
            let max = data
                .iter()
                .map(|v| v[axis])
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!(min, position as f32 - OUTLINE_REACH);
            assert_eq!(max, position as f32 + 1.0 + OUTLINE_REACH);
        }
        for tri in mesh.chunks_exact(27) {
            assert_eq!(&tri[6..9], &OUTLINE_COLOR);
            let centered = |axis: usize| {
                let mid = (tri[axis] + tri[9 + axis] + tri[18 + axis]) / 3.0;
                (0.1..=0.9).contains(&(mid - block[axis] as f32))
            };
            // A rail has at most its long axis near the cell center; corners
            // have none. This rules out opaque face-filling polygons.
            assert!((0..3).filter(|&axis| centered(axis)).count() <= 1);
        }
    }

    #[test]
    fn placement_outline_has_watertight_joints_and_front_winding_from_all_axes() {
        use std::collections::HashMap;
        let mesh = placement_outline_vertices([0, 0, 0]).unwrap();
        let mut edges = HashMap::new();
        let mut front_faces = [0; 6];
        for tri in mesh.chunks_exact(27) {
            let a = &tri[..3];
            let b = &tri[9..12];
            let c = &tri[18..21];
            let n = &tri[3..6];
            let ab: [f32; 3] = std::array::from_fn(|axis| b[axis] - a[axis]);
            let ac: [f32; 3] = std::array::from_fn(|axis| c[axis] - a[axis]);
            let cross = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            let area = cross.into_iter().zip(n).map(|(a, b)| a * b).sum::<f32>();
            assert!(area > 0.0, "no backwards or collapsed triangle");
            let axis = n.iter().position(|&component| component != 0.0).unwrap();
            front_faces[axis * 2 + usize::from(n[axis] < 0.0)] += 1;
            for (start, end) in [(a, b), (b, c), (c, a)] {
                let p: [u32; 3] = std::array::from_fn(|axis| start[axis].to_bits());
                let q: [u32; 3] = std::array::from_fn(|axis| end[axis].to_bits());
                let edge = if p < q { (p, q) } else { (q, p) };
                *edges.entry(edge).or_insert(0) += 1;
            }
        }
        assert_eq!(front_faces, [24; 6]);
        assert!(
            edges.values().all(|&count| count == 2),
            "no open edges or overlapping caps"
        );
    }

    #[test]
    fn placement_outline_rejects_extreme_coordinates_and_preserves_fractional_width_at_cap() {
        for coord in [
            i32::MIN,
            i32::MAX,
            MAX_OUTLINE_COORD + 1,
            -MAX_OUTLINE_COORD - 1,
        ] {
            assert!(placement_outline_vertices([coord, 1, 0]).is_none());
        }
        let data = placement_outline_vertices([MAX_OUTLINE_COORD, -MAX_OUTLINE_COORD, 0]).unwrap();
        assert!(data
            .chunks_exact(9)
            .any(|v| v[0] == MAX_OUTLINE_COORD as f32 - OUTLINE_REACH));
        assert!(data
            .chunks_exact(9)
            .any(|v| v[1] == -MAX_OUTLINE_COORD as f32 + OUTLINE_REACH));
        assert_eq!(data.len(), PLACEMENT_OUTLINE_FLOATS);
    }

    fn column_chunk(
        column: [i32; 2],
        count: usize,
        blocks: &[[i32; 3]],
    ) -> crate::network_chunk::NetworkChunk {
        let mut world = World::default();
        for &[x, y, z] in blocks {
            world.set_block(x, y, z, 5);
        }
        crate::network_chunk::NetworkChunk {
            column,
            world,
            projected: crate::terrain_view::ProjectedColumn {
                first_section_y: 0,
                section_count: count,
                solid_blocks: blocks.len(),
            },
        }
    }

    fn expected_full(
        terrain: &crate::terrain_cache::TerrainCache,
        light: Option<&crate::light_cache::LightCache>,
    ) -> Vec<f32> {
        let mut columns: Vec<_> = terrain.columns().collect();
        columns.sort_unstable_by_key(|entry| entry.0);
        columns
            .into_iter()
            .flat_map(|(column, meta)| {
                network_vertices(
                    terrain.world(),
                    light,
                    column,
                    meta.first_section_y * 16,
                    meta.section_count,
                )
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn incremental_cache_culls_seams_and_remeshes_only_columns_whose_inputs_changed() {
        use crate::{live_mesh_cache::MAX_LIVE_MESH_FLOATS, terrain_cache::TerrainCache};
        let mut terrain = TerrainCache::new(3).unwrap();
        let left = [-1, 0];
        let right = [0, 0];
        terrain
            .insert(column_chunk(right, 1, &[[0, 0, 0], [3, 0, 3]]))
            .unwrap();
        terrain
            .insert(column_chunk(left, 1, &[[-1, 0, 0]]))
            .unwrap();
        let mut mesh = ColumnMeshCache::default();
        for (epoch, expected) in [
            (0, vec![left, right]),
            (1, vec![right]),
            (2, vec![left, right]),
            (3, vec![right]),
            (4, vec![left, right]),
        ] {
            match epoch {
                1 => {
                    terrain.apply_blocks(&[([3, 0, 3], 9)]).unwrap();
                }
                2 => {
                    terrain.apply_blocks(&[([-1, 0, 0], 0)]).unwrap();
                }
                3 => {
                    terrain.apply_blocks(&[([0, 0, 0], 0)]).unwrap();
                }
                4 => {
                    terrain
                        .apply_blocks(&[([-1, 0, 0], 1), ([0, 0, 0], 1)])
                        .unwrap();
                }
                _ => {}
            }
            let actual = mesh
                .refresh(epoch, &terrain, None, MAX_LIVE_MESH_FLOATS)
                .unwrap();
            assert_eq!(actual, expected_full(&terrain, None));
            assert_eq!(mesh.last_built(), expected);
        }
        assert!(terrain.unload(right));
        assert_eq!(
            mesh.refresh(5, &terrain, None, MAX_LIVE_MESH_FLOATS)
                .unwrap(),
            expected_full(&terrain, None)
        );
        assert_eq!(mesh.last_built(), [left]);
        assert!(!mesh.meshes.contains_key(&right));
        assert_eq!(mesh.build_count(), 9);
        assert_eq!(mesh.remesh_serial(), 6);
        assert!(!mesh.full_fallback());
    }

    #[test]
    fn tall_cache_tracks_both_light_pads_and_reloads_without_stale_meshes() {
        use crate::{
            chunk_lighting::{ChunkLighting, LightSection},
            dimension::DimensionLayout,
            light_cache::{LightCache, LightCacheError},
            live_mesh_cache::MAX_LIVE_MESH_FLOATS,
            network_nbt::decode_prefix,
            terrain_cache::TerrainCache,
        };
        let nbt = b"\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        assert_eq!((layout.min_y(), layout.section_count()), (-64, 24));
        let origin = [0, 0];
        let side = [1, 0];
        let tall = |column, blocks: &[[i32; 3]]| {
            let mut chunk = column_chunk(column, 24, blocks);
            chunk.projected.first_section_y = -4;
            chunk
        };
        let mut terrain = TerrainCache::new(2).unwrap();
        terrain.insert(tall(origin, &[[15, -64, 0], [15, 319, 0]])).unwrap();
        terrain.insert(tall(side, &[[17, 0, 3]])).unwrap();
        let mut lights = LightCache::new(layout, 2).unwrap();
        let mut mesh = ColumnMeshCache::default();
        let initial = mesh.refresh(0, &terrain, Some(&lights), MAX_LIVE_MESH_FLOATS).unwrap();
        assert_eq!(mesh.last_built(), [origin, side]);

        let mut change = ChunkLighting {
            sky: vec![LightSection::Unchanged; 26],
            block: vec![LightSection::Unchanged; 26],
        };
        change.sky[0] = LightSection::Empty; // lower padding -80..=-65
        change.sky[25] = LightSection::Empty; // upper padding 320..=335
        assert_eq!(lights.apply(origin, &change).unwrap(), 2);
        change.block.pop();
        assert!(matches!(lights.apply(origin, &change),
            Err(LightCacheError::InvalidLayerLength { expected: 26, actual: 25, .. })));
        let shaded = mesh.refresh(0, &terrain, Some(&lights), MAX_LIVE_MESH_FLOATS).unwrap();
        assert_eq!(mesh.last_built(), [origin]);
        let changed_vertices: Vec<_> = shaded.chunks_exact(9).zip(initial.chunks_exact(9))
            .filter_map(|(next, old)| (next[6..9] != old[6..9]).then_some(next[1]))
            .collect();
        assert_eq!(changed_vertices.len(), 12);
        assert_eq!(changed_vertices.iter().filter(|&&y| y == -64.0).count(), 6);
        assert_eq!(changed_vertices.iter().filter(|&&y| y == 320.0).count(), 6);

        assert!(terrain.unload(origin));
        assert!(lights.unload(origin));
        let survivor = mesh.refresh(1, &terrain, Some(&lights), MAX_LIVE_MESH_FLOATS).unwrap();
        assert_eq!(survivor.len(), 6 * 6 * 9);
        assert!(!mesh.meshes.contains_key(&origin));
        terrain.insert(tall(origin, &[[14, -64, 0]])).unwrap();
        let back = mesh.refresh(2, &terrain, Some(&lights), MAX_LIVE_MESH_FLOATS).unwrap();
        assert_eq!(back, expected_full(&terrain, Some(&lights)));
        assert!(back.chunks_exact(9).all(|v| v[1] < 319.0));
    }

    #[test]
    fn exact_light_samples_include_neighbor_columns_and_upper_padding() {
        use crate::{
            chunk_lighting::{ChunkLighting, LightSection, LIGHT_BYTES_PER_SECTION},
            dimension::DimensionLayout,
            light_cache::LightCache,
            live_mesh_cache::MAX_LIVE_MESH_FLOATS,
            network_nbt::decode_prefix,
            terrain_cache::TerrainCache,
        };
        let layout = DimensionLayout::decode(
            decode_prefix(
                b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00",
            )
            .unwrap()
            .0,
        )
        .unwrap();
        let mut light = LightCache::new(layout, 3).unwrap();
        let mut terrain = TerrainCache::new(3).unwrap();
        let lit = [0, 0];
        terrain
            .insert(column_chunk(lit, 1, &[[15, 15, 0]]))
            .unwrap();
        terrain.insert(column_chunk([1, 0], 1, &[])).unwrap();
        terrain
            .insert(column_chunk([2, 0], 1, &[[36, 0, 4]]))
            .unwrap();
        let mut mesh = ColumnMeshCache::default();
        let original = mesh
            .refresh(0, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();

        let dark = [0; LIGHT_BYTES_PER_SECTION];
        let mut delta = ChunkLighting {
            sky: vec![LightSection::Unchanged; 3],
            block: vec![LightSection::Unchanged; 3],
        };
        delta.sky[1] = LightSection::Data(&dark);
        light.apply([1, 0], &delta).unwrap();
        let shaded = mesh
            .refresh(0, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_ne!(shaded, original);
        assert_eq!(shaded, expected_full(&terrain, Some(&light)));
        assert_eq!(mesh.last_built(), [lit]);

        delta.sky[1] = LightSection::Unchanged;
        delta.sky[2] = LightSection::Empty;
        light.apply(lit, &delta).unwrap();
        let padded = mesh
            .refresh(0, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_ne!(padded, shaded);
        assert_eq!(padded, expected_full(&terrain, Some(&light)));
        assert_eq!(mesh.last_built(), [lit]);

        let unchanged = mesh
            .refresh(0, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_eq!(unchanged, padded);
        assert!(mesh.last_built().is_empty());
        assert!(terrain.unload([1, 0]));
        assert!(light.unload([1, 0]));
        let unlit_seam = mesh
            .refresh(1, &terrain, Some(&light), MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_ne!(unlit_seam, padded);
        assert_eq!(unlit_seam, expected_full(&terrain, Some(&light)));
        assert_eq!(mesh.last_built(), [lit]);
    }

    #[test]
    fn bounded_cache_falls_back_to_full_assembly_and_preserves_last_good_on_budget_failure() {
        use crate::{live_mesh_cache::MAX_LIVE_MESH_FLOATS, terrain_cache::TerrainCache};
        let mut terrain = TerrainCache::new(2).unwrap();
        let small = [0, 0];
        terrain
            .insert(column_chunk(small, 1, &[[0, 0, 0]]))
            .unwrap();
        let mut mesh = ColumnMeshCache::default();
        let initial = mesh
            .refresh(0, &terrain, None, MAX_LIVE_MESH_FLOATS)
            .unwrap();

        let dense = [1, 0];
        let mut blocks = Vec::new();
        for y in 0..32 {
            for z in 0..16 {
                for x in 0..16 {
                    if (x + y + z) % 2 == 0 {
                        blocks.push([16 + x, y, z]);
                    }
                }
            }
        }
        terrain.insert(column_chunk(dense, 2, &blocks)).unwrap();
        assert!(mesh.refresh(1, &terrain, None, 100).is_none());
        assert_eq!(mesh.last_built(), [small]);
        assert_eq!(mesh.remesh_serial(), 1);
        assert_eq!(mesh.meshes[&small].vertices.as_ref(), initial);

        let full = mesh
            .refresh(1, &terrain, None, MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert!(mesh.full_fallback());
        assert_eq!(mesh.last_built(), [dense]);
        assert!(mesh.meshes.is_empty());
        assert!(mesh.blocks.is_empty());
        assert_eq!(full, expected_full(&terrain, None));
        let again = mesh
            .refresh(2, &terrain, None, MAX_LIVE_MESH_FLOATS)
            .unwrap();
        assert_eq!(again, full);
        assert_eq!(mesh.last_built(), [small, dense]);
        assert!(terrain.unload(dense));
        assert_eq!(
            mesh.refresh(3, &terrain, None, MAX_LIVE_MESH_FLOATS)
                .unwrap(),
            initial
        );
        assert!(!mesh.full_fallback());
        assert_eq!(mesh.last_built(), [small]);
    }

    #[test]
    fn projected_full_terrain_uses_distinct_colors_and_culls_real_shared_seams() {
        use crate::{
            block_registry::FullTerrainMaterial::*,
            terrain_view::{
                network_preview_voxel, network_preview_voxel_with_policy, ProjectionPolicy,
            },
        };
        let mut world = World::default();
        let granite = network_preview_voxel(2).unwrap().world_state();
        let sand = network_preview_voxel(118).unwrap().world_state();
        let gravel = network_preview_voxel(124).unwrap().world_state();
        assert_eq!(
            [granite, sand, gravel],
            [
                Granite.world_state(),
                Sand.world_state(),
                Gravel.world_state()
            ]
        );
        assert_ne!(granite, 2, "raw granite cannot alias local soil");
        assert_eq!(
            network_preview_voxel_with_policy(7, ProjectionPolicy::IncludeUnverified)
                .unwrap()
                .world_state(),
            0x8000 | 7,
        );
        world.set_block(-1, 0, 0, granite);
        world.set_block(0, 0, 0, sand);
        world.set_block(1, 0, 0, gravel);
        let left = network_vertices(&world, None, [-1, 0], 0, 1).unwrap();
        let right = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(left.len(), 5 * 6 * 9);
        assert_eq!(right.len(), 9 * 6 * 9);
        assert!(left.chunks_exact(9).all(|v| v[6..9] == [0.62, 0.38, 0.30]));
        assert_eq!(
            right
                .chunks_exact(9)
                .filter(|v| v[6..9] == [0.88, 0.79, 0.51])
                .count(),
            24
        );
        assert_eq!(
            right
                .chunks_exact(9)
                .filter(|v| v[6..9] == [0.48, 0.45, 0.43])
                .count(),
            30
        );
        assert!(!left.chunks_exact(9).any(|v| v[3] == 1.0));
        assert!(!right.chunks_exact(9).any(|v| v[0] == 0.0 && v[3] == -1.0));
    }
    #[test]
    fn cave_substrate_swatches_keep_opaque_faces_at_a_column_boundary() {
        use crate::terrain_view::network_preview_voxel;
        let mut world = World::default();
        let materials = [30_355, 30_414, 30_208].map(|raw| network_preview_voxel(raw).unwrap().world_state());
        for (x, state) in (-1..=1).zip(materials) {
            world.set_block(x, 0, 0, state);
        }
        let left = network_vertices(&world, None, [-1, 0], 0, 1).unwrap();
        let right = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(left.len(), 5 * 6 * 9);
        assert_eq!(right.len(), 9 * 6 * 9);
        assert!(left.chunks_exact(9).all(|v| v[6..9] == [0.27, 0.48, 0.15]));
        assert_eq!(right.chunks_exact(9).filter(|v| v[6..9] == [0.57, 0.32, 0.14]).count(), 24);
        assert_eq!(right.chunks_exact(9).filter(|v| v[6..9] == [0.48, 0.36, 0.33]).count(), 30);
        assert!(!left.chunks_exact(9).any(|v| v[3] == 1.0));
        assert!(!right.chunks_exact(9).any(|v| v[0] == 0.0 && v[3] == -1.0));
    }

    #[test]
    fn compact_snow_and_sandstone_families_are_unit_cubes_at_a_column_seam() {
        use crate::terrain_view::network_preview_voxel;
        let mut world = World::default();
        for (x, raw) in [(-1, 6_928), (0, 580), (1, 13_483)] {
            world.set_block(x, 0, 0, network_preview_voxel(raw).unwrap().world_state());
        }
        let left = network_vertices(&world, None, [-1, 0], 0, 1).unwrap();
        let right = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(left.len(), 5 * 6 * 9);
        assert_eq!(right.len(), 9 * 6 * 9);
        assert!(left.chunks_exact(9).all(|v| v[6..9] == [0.89, 0.94, 0.98]));
        assert!(left.chunks_exact(9).any(|v| v[1] == 1.0 && v[4] == 1.0));
        assert!(!left.chunks_exact(9).any(|v| v[3] == 1.0));
        assert!(!right.chunks_exact(9).any(|v| v[0] == 0.0 && v[3] == -1.0));
        for (color, count) in [([0.77, 0.69, 0.50], 24), ([0.71, 0.37, 0.19], 30)] {
            assert_eq!(right.chunks_exact(9).filter(|v| v[6..9] == color).count(), count);
        }
    }

    #[test]
    fn projected_wood_species_are_solid_cubes_with_distinct_bark_and_planks() {
        use crate::terrain_view::network_preview_voxel;
        let mut world = World::default();
        for (x, raw) in [(-1, 137), (0, 206), (1, 17)] {
            world.set_block(x, 0, 0, network_preview_voxel(raw).unwrap().world_state());
        }
        let left = network_vertices(&world, None, [-1, 0], 0, 1).unwrap();
        let right = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(left.len(), 5 * 6 * 9);
        assert_eq!(right.len(), 9 * 6 * 9);
        assert!(left.chunks_exact(9).all(|v| v[6..9] == [0.40, 0.30, 0.19]));
        assert!(left.chunks_exact(9).any(|v| v[1] == 1.0 && v[4] == 1.0));
        assert!(!left.chunks_exact(9).any(|v| v[3] == 1.0));
        assert!(!right.chunks_exact(9).any(|v| v[0] == 0.0 && v[3] == -1.0));
        for (color, count) in [([0.29, 0.22, 0.16], 24), ([0.84, 0.76, 0.56], 30)] {
            assert_eq!(right.chunks_exact(9).filter(|v| v[6..9] == color).count(), count);
        }
        assert_eq!(network_preview_voxel(136), network_preview_voxel(203));
        assert_ne!(network_preview_voxel(136), network_preview_voxel(15));
    }

    #[test]
    fn soul_sand_mesh_is_full_height_and_culls_the_seam_with_soul_soil() {
        use crate::terrain_view::network_preview_voxel;
        let mut world = World::default();
        for (x, raw) in [(-1, 6_998), (0, 6_999)] {
            world.set_block(x, 0, 0, network_preview_voxel(raw).unwrap().world_state());
        }
        let sand = network_vertices(&world, None, [-1, 0], 0, 1).unwrap();
        let soil = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        for (data, rgb, inside_x) in [
            (&sand, [0.47, 0.35, 0.30], 1.0),
            (&soil, [0.42, 0.30, 0.22], -1.0),
        ] {
            assert_eq!(data.len(), 5 * 6 * 9);
            let verts = data.chunks_exact(9);
            assert!(verts.clone().all(|v| v[6..9] == rgb && (v[1] == 0.0 || v[1] == 1.0)));
            assert_eq!(verts.clone().filter(|v| v[4] == 1.0 && v[1] == 1.0).count(), 6);
            assert!(!verts.clone().any(|v| v[3] == inside_x));
        }
    }

    #[test]
    fn wool_carpet_mesh_at_a_column_seam_uses_thin_top_and_exact_swatches() {
        use crate::terrain_view::network_preview_voxel;
        let mut world = World::default();
        for (x, raw) in [(-1, 12_910), (0, 12_907)] {
            world.set_block(x, 0, 0, network_preview_voxel(raw).unwrap().world_state());
        }
        let left = network_vertices(&world, None, [-1, 0], 0, 1).unwrap();
        let right = network_vertices(&world, None, [0, 0], 0, 1).unwrap();
        for (data, rgb, inside_x) in [
            (&left, [0.72, 0.12, 0.15], 1.0),
            (&right, [0.18, 0.33, 0.76], -1.0),
        ] {
            assert_eq!(data.len(), 5 * 6 * 9);
            let verts = data.chunks_exact(9);
            assert!(verts.clone().all(|v| v[6..9] == rgb && (0.0..=0.0625).contains(&v[1])));
            assert_eq!(verts.clone().filter(|v| v[4] == 1.0 && v[1] == 0.0625).count(), 6);
            assert!(!verts.clone().any(|v| v[3] == inside_x));
        }
    }

    #[test]
    fn low_terrain_uses_verified_height_and_own_cell_light_on_its_top() {
        use crate::{
            chunk_lighting::{ChunkLighting, LightSection, LIGHT_BYTES_PER_SECTION},
            dimension::DimensionLayout,
            light_cache::LightCache,
            network_nbt::decode_prefix,
            terrain_view::network_preview_voxel,
        };
        let raw = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(raw).unwrap().0).unwrap();
        let mut lighting = LightCache::new(layout, 1).unwrap();
        let bright = [0xff; LIGHT_BYTES_PER_SECTION];
        lighting
            .apply(
                [0, 0],
                &ChunkLighting {
                    sky: vec![
                        LightSection::Empty,
                        LightSection::Empty,
                        LightSection::Data(&bright),
                    ],
                    block: vec![LightSection::Unchanged; 3],
                },
            )
            .unwrap();
        let mut world = World::default();
        for (x, state) in [(1, 5_319), (3, 5_326), (5, 14_815)] {
            assert_eq!(network_preview_voxel(state).unwrap().world_state(), state);
            world.set_block(x, 15, 2, state);
        }
        let got = network_vertices(&world, Some(&lighting), [0, 0], 0, 1).unwrap();
        let tops: Vec<_> = got
            .chunks_exact(9)
            .filter(|vertex| vertex[4] == 1.0)
            .collect();
        assert_eq!(tops.len(), 18);
        assert!(tops.iter().all(|vertex| vertex[1] == 15.9375));
        let farmland = [0.50, 0.31, 0.19].map(|v| v * 0.32);
        let path = [0.64, 0.49, 0.30].map(|v| v * 0.32);
        assert_eq!(tops.iter().filter(|v| v[6..9] == farmland).count(), 12);
        assert_eq!(tops.iter().filter(|v| v[6..9] == path).count(), 6);
    }
    #[test]
    fn snow_top_uses_exact_visual_height_for_local_vs_upper_section_light() {
        use crate::{
            chunk_lighting::{ChunkLighting, LightSection, LIGHT_BYTES_PER_SECTION},
            dimension::DimensionLayout,
            light_cache::LightCache,
            network_nbt::decode_prefix,
        };
        let raw = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(raw).unwrap().0).unwrap();
        let mut light = LightCache::new(layout, 1).unwrap();
        let bright = [0xff; LIGHT_BYTES_PER_SECTION];
        light
            .apply(
                [0, 0],
                &ChunkLighting {
                    sky: vec![
                        LightSection::Empty,
                        LightSection::Empty,
                        LightSection::Data(&bright),
                    ],
                    block: vec![LightSection::Unchanged; 3],
                },
            )
            .unwrap();
        let mut world = World::default();
        world.set_block(1, 15, 2, 6_919);
        world.set_block(3, 15, 2, 6_926);
        let mesh = network_vertices(&world, Some(&light), [0, 0], 0, 1).unwrap();
        let tops: Vec<_> = mesh
            .chunks_exact(9)
            .filter(|vertex| vertex[4] == 1.0)
            .collect();
        assert_eq!(tops.len(), 12);
        let snow = [0.86, 0.92, 0.95];
        let dim_snow = snow.map(|value| value * 0.32);
        assert_eq!(
            tops.iter()
                .filter(|v| v[1] == 15.125 && v[6..9] == dim_snow)
                .count(),
            6
        );
        assert_eq!(
            tops.iter()
                .filter(|v| v[1] == 16.0 && v[6..9] == snow)
                .count(),
            6
        );
    }
}
