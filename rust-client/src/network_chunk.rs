//! A bounded one-column fixture path. Lighting is validated, not applied yet.
use crate::{
    block_registry::BLOCK_STATE_ID_LIMIT,
    chunk_lighting::{decode_chunk_lighting, ChunkLighting, LightError},
    chunk_palette::RegistryLimits,
    chunk_sections::{ChunkSections, ChunkSectionsError},
    chunk_wire::{decode_chunk_with_light, decode_light_update, ChunkError},
    dimension::DimensionLayout,
    terrain_view::{
        network_preview_voxel_with_policy, project_column, ProjectedColumn, ProjectionPolicy,
        TerrainViewError,
    },
    world::World,
};

#[derive(Debug, PartialEq, Eq)]
pub enum NetworkChunkError {
    Envelope(ChunkError),
    Lighting(LightError),
    TrailingLighting,
    LightSnapshotTooLarge,
    Sections(ChunkSectionsError),
    Projection(TerrainViewError),
}

/// One bounded, validated Play lighting delta. Values are decoded on demand by
/// the consumer; the session never holds a reference into a receive buffer.
pub struct NetworkLight {
    pub column: [i32; 2],
    pub layout: DimensionLayout,
    bytes: Vec<u8>,
}

impl NetworkLight {
    fn from_payload(
        column: [i32; 2],
        layout: DimensionLayout,
        payload: &[u8],
    ) -> Result<Self, NetworkChunkError> {
        if payload.len() > 256 * 1024 {
            return Err(NetworkChunkError::LightSnapshotTooLarge);
        }
        validate_light(payload, layout)?;
        Ok(Self {
            column,
            layout,
            bytes: payload.to_vec(),
        })
    }

    pub fn decode_standalone(
        packet: &[u8],
        layout: DimensionLayout,
    ) -> Result<Self, NetworkChunkError> {
        let update = decode_light_update(packet).map_err(NetworkChunkError::Envelope)?;
        Self::from_payload([update.x, update.z], layout, update.light_payload)
    }

    pub fn sections(&self) -> Result<ChunkLighting<'_>, NetworkChunkError> {
        validate_light(&self.bytes, self.layout)
    }
}

fn validate_light(
    payload: &[u8],
    layout: DimensionLayout,
) -> Result<ChunkLighting<'_>, NetworkChunkError> {
    let (lighting, used) = decode_chunk_lighting(payload, layout.section_count())
        .map_err(NetworkChunkError::Lighting)?;
    if used != payload.len() {
        return Err(NetworkChunkError::TrailingLighting);
    }
    Ok(lighting)
}

/// Raw origin-column cells, retained only for the isolated sandbox capability.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RawPlot {
    cells: [u32; 7 * 7 * 3],
}

impl RawPlot {
    const XZ_MIN: i32 = 5;
    const XZ_MAX: i32 = 11;
    const MAX_Y: i32 = 2;

    fn index([x, y, z]: [i32; 3]) -> Option<usize> {
        if !(Self::XZ_MIN..=Self::XZ_MAX).contains(&x)
            || !(Self::XZ_MIN..=Self::XZ_MAX).contains(&z)
            || !(0..=Self::MAX_Y).contains(&y)
        {
            return None;
        }
        Some((y * 49 + (z - Self::XZ_MIN) * 7 + x - Self::XZ_MIN) as usize)
    }

    fn decode(sections: &ChunkSections<'_>) -> Option<Self> {
        let mut plot = Self { cells: [0; 7 * 7 * 3] };
        for y in 0..=Self::MAX_Y {
            for z in Self::XZ_MIN..=Self::XZ_MAX {
                for x in Self::XZ_MIN..=Self::XZ_MAX {
                    let raw = sections.block_state(x as usize, y, z as usize)?;
                    plot.observe([x, y, z], raw);
                }
            }
        }
        Some(plot)
    }

    pub(crate) fn state(&self, cell: [i32; 3]) -> Option<u32> {
        Some(self.cells[Self::index(cell)?])
    }

    pub(crate) fn observe(&mut self, cell: [i32; 3], raw: u32) -> bool {
        let Some(index) = Self::index(cell) else { return false };
        if raw >= BLOCK_STATE_ID_LIMIT {
            return false;
        }
        self.cells[index] = raw;
        true
    }
}

pub struct NetworkChunk {
    pub column: [i32; 2],
    pub world: World,
    pub projected: ProjectedColumn,
}

impl NetworkChunk {
    pub fn decode(
        payload: &[u8],
        layout: DimensionLayout,
        biome_id_limit: u32,
    ) -> Result<Self, NetworkChunkError> {
        Self::decode_and_take_light(payload, layout, biome_id_limit).map(|(chunk, _)| chunk)
    }

    /// A fixture may preserve otherwise unverified but valid raw states.
    pub fn decode_with_policy(
        payload: &[u8],
        layout: DimensionLayout,
        biome_id_limit: u32,
        policy: ProjectionPolicy,
    ) -> Result<Self, NetworkChunkError> {
        Self::decode_and_take_light_with_policy(payload, layout, biome_id_limit, policy)
            .map(|(chunk, _)| chunk)
    }

    pub fn decode_and_take_light(
        payload: &[u8],
        layout: DimensionLayout,
        biome_id_limit: u32,
    ) -> Result<(Self, NetworkLight), NetworkChunkError> {
        Self::decode_and_take_light_with_policy(
            payload,
            layout,
            biome_id_limit,
            ProjectionPolicy::VerifiedOnly,
        )
    }

    pub fn decode_and_take_light_with_policy(
        payload: &[u8],
        layout: DimensionLayout,
        biome_id_limit: u32,
        policy: ProjectionPolicy,
    ) -> Result<(Self, NetworkLight), NetworkChunkError> {
        Self::decode_with_raw_plot(payload, layout, biome_id_limit, policy, false)
            .map(|(chunk, light, _)| (chunk, light))
    }

    pub(crate) fn decode_with_raw_plot(
        payload: &[u8],
        layout: DimensionLayout,
        biome_id_limit: u32,
        policy: ProjectionPolicy,
        retain_plot: bool,
    ) -> Result<(Self, NetworkLight, Option<RawPlot>), NetworkChunkError> {
        let chunk = decode_chunk_with_light(payload).map_err(NetworkChunkError::Envelope)?;
        let column = [chunk.x, chunk.z];
        let light = NetworkLight::from_payload(column, layout, chunk.light_payload)?;
        let sections = ChunkSections::decode(
            chunk.section_payload,
            layout,
            RegistryLimits {
                block_states: BLOCK_STATE_ID_LIMIT,
                biomes: biome_id_limit,
            },
        )
        .map_err(NetworkChunkError::Sections)?;
        let mut world = World::default();
        let projected = project_column(&mut world, column, layout, &sections, |state| {
            network_preview_voxel_with_policy(state, policy)
        })
        .map_err(NetworkChunkError::Projection)?;
        let raw_plot = if retain_plot && column == [0, 0] {
            RawPlot::decode(&sections)
        } else {
            None
        };
        Ok((
            Self {
                column,
                world,
                projected,
            },
            light,
            raw_plot,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{network_nbt::decode_prefix, terrain_view::PreviewMaterial};

    #[test]
    fn opted_in_chunk_and_raw_updates_share_projection_and_bounds() {
        use crate::{
            protocol::encode_varint,
            terrain_cache::{TerrainCache, TerrainCacheError},
            terrain_view::unverified_raw_state,
        };
        let wire = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(wire).unwrap().0).unwrap();
        let payload = |raw| {
            let mut payload = vec![0; 9]; // [0, 0] with no heightmaps
            let mut section = vec![0x10, 0, 0, 0, 0];
            encode_varint(raw as i32, &mut section);
            section.extend([0, 0]);
            encode_varint(section.len() as i32, &mut payload);
            payload.extend(section);
            payload.extend([0; 7]);
            payload
        };
        let policy = ProjectionPolicy::IncludeUnverified;
        let last = BLOCK_STATE_ID_LIMIT - 1;
        let initial = payload(last);
        assert!(matches!(
            NetworkChunk::decode(&initial, layout, 1),
            Err(NetworkChunkError::Projection(TerrainViewError::UnknownState {
                state, position: [0, 0, 0]
            })) if state == last
        ));
        assert!(matches!(
            NetworkChunk::decode_with_policy(&payload(BLOCK_STATE_ID_LIMIT), layout, 1, policy),
            Err(NetworkChunkError::Sections(_))
        ));

        let mut cache = TerrainCache::new(1).unwrap();
        let rejected = NetworkChunk::decode_with_policy(&initial, layout, 1, policy).unwrap();
        assert!(matches!(
            cache.insert(rejected),
            Err(TerrainCacheError::UnverifiedProjectionDisabled {
                section: [0, 0, 0],
                ..
            })
        ));
        let (chunk, _) =
            NetworkChunk::decode_and_take_light_with_policy(&initial, layout, 1, policy).unwrap();
        cache.insert_with_policy(chunk, policy).unwrap();
        let at = [0, 5, 8];
        let initial_state = cache.world().block(0, 5, 8);
        assert_eq!(unverified_raw_state(initial_state), Some(last));
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4096);
        assert_eq!(
            cache.apply_blocks(&[(at, 7)]),
            Err(TerrainCacheError::UnmappedBlockState {
                position: at,
                state: 7
            })
        );
        assert_eq!(
            cache
                .apply_blocks_with_policy(&[(at, 7)], policy)
                .unwrap()
                .changed,
            1
        );
        assert_eq!(unverified_raw_state(cache.world().block(0, 5, 8)), Some(7));
        assert_eq!(
            cache
                .apply_blocks_with_policy(&[(at, last)], policy)
                .unwrap()
                .changed,
            1
        );
        assert_eq!(cache.world().block(0, 5, 8), initial_state);
        let late_invalid = [([0, 5, 9], 1), (at, initial_state)];
        assert_eq!(
            cache.apply_blocks_with_policy(&late_invalid, policy),
            Err(TerrainCacheError::InvalidBlockState {
                position: at,
                state: initial_state
            })
        );
        assert_eq!(cache.world().block(0, 5, 9), initial_state);
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4096);
        assert_eq!(
            cache
                .apply_blocks_with_policy(&[(at, 15_293)], policy)
                .unwrap()
                .changed,
            1
        );
        assert_eq!(cache.world().block(0, 5, 8), 0);
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4095);
    }

    #[test]
    fn strict_natural_states_round_trip_from_palette_and_block_update_wire() {
        use crate::{
            block_registry::{full_terrain_material, FullTerrainMaterial as Material},
            block_updates::{decode_block_update, BlockUpdateError},
            protocol::encode_varint,
            terrain_cache::{TerrainCache, TerrainCacheError},
            terrain_view::{unverified_raw_state, UNVERIFIED_STATE_TAG},
        };
        let wire = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(wire).unwrap().0).unwrap();
        let chunk_payload = |raw: u32| {
            let mut payload = vec![0; 9]; // column (0, 0), no heightmaps
            let mut section = vec![0x10, 0, 0, 0, 0]; // nonair count, no fluids, singleton
            encode_varint(raw as i32, &mut section);
            section.extend([0, 0]); // singleton biome 0
            encode_varint(section.len() as i32, &mut payload);
            payload.extend(section);
            payload.extend([0; 7]); // no block entities, empty light masks/lists
            payload
        };
        let update_fields = |raw: u32| {
            let mut update = vec![0, 0, 0, 0xc0, 0, 0, 0x50, 4]; // x=3, y=4, z=5
            encode_varint(raw as i32, &mut update);
            update
        };
        // Literal raw state IDs from the pinned 26.2 block report independent
        // of the dispatch table. All deepslate axes share one preview material.
        let states = [
            (2, Material::Granite),
            (4, Material::Diorite),
            (6, Material::Andesite),
            (11, Material::CoarseDirt),
            (85, Material::Bedrock),
            (118, Material::Sand),
            (123, Material::RedSand),
            (124, Material::Gravel),
            (15, Material::OakPlanks),
            (16, Material::SprucePlanks),
            (17, Material::BirchPlanks),
            (136, Material::OakBark),
            (137, Material::OakBark),
            (138, Material::OakBark),
            (201, Material::OakBark),
            (202, Material::OakBark),
            (203, Material::OakBark),
            (139, Material::SpruceBark),
            (140, Material::SpruceBark),
            (141, Material::SpruceBark),
            (204, Material::SpruceBark),
            (205, Material::SpruceBark),
            (206, Material::SpruceBark),
            (142, Material::BirchBark),
            (143, Material::BirchBark),
            (144, Material::BirchBark),
            (207, Material::BirchBark),
            (208, Material::BirchBark),
            (209, Material::BirchBark),
            (578, Material::Sandstone),
            (579, Material::Sandstone),
            (580, Material::Sandstone),
            (6_928, Material::CompactSnow),
            (13_247, Material::RedSandstone),
            (13_248, Material::RedSandstone),
            (13_249, Material::RedSandstone),
            (13_481, Material::Sandstone),
            (13_483, Material::RedSandstone),
            (6_946, Material::Clay),
            (23_452, Material::Tuff),
            (27_160, Material::Calcite),
            (30_416, Material::Deepslate),
            (30_417, Material::Deepslate),
            (30_418, Material::Deepslate),
            (30_419, Material::CobbledDeepslate),
            (14, Material::Cobblestone),
            (3_368, Material::MossyCobblestone),
            (7_754, Material::StoneBricks),
            (7_755, Material::MossyStoneBricks),
            (7_756, Material::CrackedStoneBricks),
            (7_757, Material::ChiseledStoneBricks),
            (13_480, Material::SmoothStone),
            (18, Material::JunglePlanks),
            (19, Material::AcaciaPlanks),
            (20, Material::CherryPlanks),
            (21, Material::DarkOakPlanks),
            (25, Material::PaleOakPlanks),
            (26, Material::MangrovePlanks),
            (145, Material::JungleBark),
            (146, Material::JungleBark),
            (147, Material::JungleBark),
            (210, Material::JungleBark),
            (211, Material::JungleBark),
            (212, Material::JungleBark),
            (148, Material::AcaciaBark),
            (149, Material::AcaciaBark),
            (150, Material::AcaciaBark),
            (213, Material::AcaciaBark),
            (214, Material::AcaciaBark),
            (215, Material::AcaciaBark),
            (151, Material::CherryBark),
            (152, Material::CherryBark),
            (153, Material::CherryBark),
            (216, Material::CherryBark),
            (217, Material::CherryBark),
            (218, Material::CherryBark),
            (154, Material::DarkOakBark),
            (155, Material::DarkOakBark),
            (156, Material::DarkOakBark),
            (219, Material::DarkOakBark),
            (220, Material::DarkOakBark),
            (221, Material::DarkOakBark),
            (157, Material::PaleOakBark),
            (158, Material::PaleOakBark),
            (159, Material::PaleOakBark),
            (22, Material::PaleOakBark),
            (23, Material::PaleOakBark),
            (24, Material::PaleOakBark),
            (160, Material::MangroveBark),
            (161, Material::MangroveBark),
            (162, Material::MangroveBark),
            (222, Material::MangroveBark),
            (223, Material::MangroveBark),
            (224, Material::MangroveBark),
        ];
        for (raw, material) in states {
            let token = material.world_state();
            assert!((BLOCK_STATE_ID_LIMIT..UNVERIFIED_STATE_TAG).contains(&token));
            assert_eq!(full_terrain_material(token), Some(material));
            assert_eq!(full_terrain_material(raw), None);
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), None);

            let chunk = NetworkChunk::decode(&chunk_payload(raw), layout, 1).unwrap();
            assert_eq!(chunk.world.block(3, 4, 5), token);
            let mut cache = TerrainCache::new(1).unwrap();
            cache.insert(chunk).unwrap();
            let at = [3, 4, 5];
            assert_eq!(cache.apply_blocks(&[(at, 0)]).unwrap().changed, 1);
            let update = decode_block_update(&update_fields(raw)).unwrap();
            assert_eq!([update.x, update.y, update.z], at);
            assert_eq!(update.state_id, raw);
            assert_eq!(
                cache
                    .apply_blocks(&[(at, update.state_id)])
                    .unwrap()
                    .changed,
                1
            );
            assert_eq!(cache.world().block(3, 4, 5), token);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4096);

            for policy in [
                ProjectionPolicy::VerifiedOnly,
                ProjectionPolicy::IncludeUnverified,
            ] {
                assert!(matches!(
                    NetworkChunk::decode_with_policy(&chunk_payload(token), layout, 1, policy),
                    Err(NetworkChunkError::Sections(_))
                ));
                assert_eq!(
                    cache.apply_blocks_with_policy(&[(at, token)], policy),
                    Err(TerrainCacheError::InvalidBlockState {
                        position: at,
                        state: token
                    })
                );
                assert_eq!(cache.world().block(3, 4, 5), token);
            }
            assert_eq!(
                decode_block_update(&update_fields(token)),
                Err(BlockUpdateError::InvalidBlockState(u64::from(token)))
            );
        }
        // Keep nearby still-unverified materials as negative witnesses.
        for raw in [7, 27, 102, 163, 177, 192, 225, 252, 280, 308] {
            assert!(matches!(
                NetworkChunk::decode(&chunk_payload(raw), layout, 1),
                Err(NetworkChunkError::Projection(
                    TerrainViewError::UnknownState { state, .. }
                )) if state == raw
            ));
        }
    }

    #[test]
    fn strict_shape_states_survive_authoritative_raw_updates_and_reject_forged_tags() {
        use crate::{
            block_updates::{decode_block_update, BlockUpdateError},
            protocol::encode_varint,
            terrain_cache::{TerrainCache, TerrainCacheError},
            terrain_view::UNVERIFIED_STATE_TAG,
        };
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let column = |raw: u32| {
            let mut chunk = vec![0; 9];
            let mut section = vec![0x10, 0, 0, 0, 0];
            encode_varint(raw as i32, &mut section);
            section.extend([0, 0]);
            encode_varint(section.len() as i32, &mut chunk);
            chunk.extend(section);
            chunk.extend([0; 7]);
            chunk
        };
        let update = |raw: u32| {
            let mut bytes = vec![0, 0, 0, 0xc0, 0, 0, 0x50, 4]; // [3, 4, 5]
            encode_varint(raw as i32, &mut bytes);
            bytes
        };
        let mut cache = TerrainCache::new(1).unwrap();
        cache
            .insert(NetworkChunk::decode(&column(1), layout, 1).unwrap())
            .unwrap();
        let at = [3, 4, 5];
        for raw in (5_319..=5_326).chain([14_815, 562, 27_161])
            .chain(7_098..=7_113).chain((253..=503).step_by(2))
        {
            let mut chunk = NetworkChunk::decode(&column(raw), layout, 1).unwrap();
            assert_eq!(chunk.world.block(3, 4, 5), raw);
            let mutation = decode_block_update(&update(raw)).unwrap();
            assert_eq!([mutation.x, mutation.y, mutation.z], at);
            assert_eq!(mutation.state_id, raw);
            assert_eq!(
                cache
                    .apply_blocks(&[(at, mutation.state_id)])
                    .unwrap()
                    .changed,
                1
            );
            assert_eq!(cache.world().block(3, 4, 5), raw);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4096);

            let spoof = UNVERIFIED_STATE_TAG | raw;
            assert_eq!(
                decode_block_update(&update(spoof)),
                Err(BlockUpdateError::InvalidBlockState(u64::from(spoof)))
            );
            chunk.world.set_block(3, 4, 5, spoof);
            assert_eq!(
                cache.insert_with_policy(chunk, ProjectionPolicy::IncludeUnverified),
                Err(TerrainCacheError::InvalidProjectedBlockState {
                    section: [0, 0, 0],
                    state: spoof
                })
            );
            assert_eq!(cache.world().block(3, 4, 5), raw);
        }
        let prior_verified_block = cache.world().block(3, 4, 5);
        for raw in [102, 252, 502, 505, 533, 5_318, 5_327, 6_927, 8_300, 11_460, 14_814, 14_816] {
            assert!(matches!(
                NetworkChunk::decode(&column(raw), layout, 1),
                Err(NetworkChunkError::Projection(TerrainViewError::UnknownState { state, .. })) if state == raw
            ));
            let mutation = decode_block_update(&update(raw)).unwrap();
            assert_eq!(
                cache.apply_blocks(&[(at, mutation.state_id)]),
                Err(TerrainCacheError::UnmappedBlockState {
                    position: at,
                    state: raw
                })
            );
            assert_eq!(cache.world().block(3, 4, 5), prior_verified_block);
        }
    }

    #[test]
    fn strict_plants_retain_raw_chunks_without_counting_as_blocking() {
        use crate::protocol::encode_varint;
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let body = |raw| {
            let mut chunk = vec![0; 9];
            let mut section = vec![0x10, 0, 0, 0, 0];
            encode_varint(raw, &mut section);
            section.extend([0;2]);
            encode_varint(section.len() as i32, &mut chunk);
            chunk.extend(section);
            chunk.extend([0;7]);
            chunk
        };
        for raw in [2248, 2249, 2250, 2321, 2324, 2325, 2333] {
            let chunk = NetworkChunk::decode(&body(raw), layout, 1).unwrap();
            assert_eq!(chunk.world.block(0, 0, 0), raw as u32);
            assert_eq!(chunk.projected.solid_blocks, 0);
        }
        assert!(matches!(NetworkChunk::decode(&body(2322), layout, 1),
            Err(NetworkChunkError::Projection(TerrainViewError::UnknownState { state: 2322, .. }))));
    }

    #[test]
    fn water_states_survive_strict_chunk_updates_without_becoming_blockers() {
        use crate::{protocol::encode_varint, terrain_cache::TerrainCache};
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let packet = |raw| {
            let mut chunk = vec![0; 9];
            let mut section = vec![0x10, 0, 0, 0, 0];
            encode_varint(raw, &mut section);
            section.extend([0; 2]);
            encode_varint(section.len() as i32, &mut chunk);
            chunk.extend(section);
            chunk.extend([0; 7]);
            chunk
        };
        let column = NetworkChunk::decode(&packet(86), layout, 1).unwrap();
        assert_eq!(column.projected.solid_blocks, 0);
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(column).unwrap();
        let at = [8, 3, 8];
        for raw in 87..=101 {
            assert_eq!(cache.apply_blocks(&[(at, raw)]).unwrap().changed, 1);
            assert_eq!(cache.world().block(8, 3, 8), raw);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 0);
        }
        assert!(matches!(NetworkChunk::decode(&packet(102), layout, 1),
            Err(NetworkChunkError::Projection(TerrainViewError::UnknownState { state: 102, .. }))));
    }

    #[test]
    fn strict_crafting_table_chunk_and_block_update_are_visible_targetable_full_cubes() {
        use crate::{
            block_registry::{full_terrain_material, FullTerrainMaterial::CraftingTable, CRAFTING_TABLE_STATE},
            block_shapes::{lookup_block_shape, Aabb, ShapeLookup, ShapeMaterial, SolidOcclusion},
            block_updates::decode_block_update,
            terrain_cache::TerrainCache,
            terrain_view::{unverified_raw_state, UNVERIFIED_STATE_TAG},
            voxel_collision::{move_vertical, VerticalContact, EYE_HEIGHT},
            voxel_target::target,
        };
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let column = |section: &[u8]| {
            let mut data = vec![0; 9];
            data.push(section.len() as u8);
            data.extend_from_slice(section);
            data.extend([0; 7]); // no block entities and empty light
            data
        };
        // Pinned block_behaviour.json has shape 1 for both outline and collision;
        // the checksum-matched 26.2 client model inherits the full unit cube.
        let shape = lookup_block_shape(CRAFTING_TABLE_STATE);
        let ShapeLookup::Solid(shape) = shape else { panic!("known crafting table"); };
        let unit = Aabb::new([0.; 3], [1.; 3]).unwrap();
        assert_eq!(shape.material, ShapeMaterial::FullTerrain(CraftingTable));
        assert_eq!(shape.bounds, unit);
        assert_eq!(shape.visual_bounds(), unit);
        assert_eq!(shape.collision_bounds(), Some(unit));
        assert_eq!(shape.occlusion, SolidOcclusion::FullBlock);
        assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | CRAFTING_TABLE_STATE), None);

        let mut cache = TerrainCache::new(1).unwrap();
        let solid = NetworkChunk::decode(
            &column(&[0x10, 0, 0, 0, 0, 0xbe, 0x29, 0, 0]), layout, 1
        ).unwrap();
        assert_eq!(solid.projected.solid_blocks, 4096);
        assert_eq!(full_terrain_material(solid.world.block(3, 5, 5)), Some(CraftingTable));

        // Independent Block Update vector for [3,5,5], raw state 0xbe 0x29.
        cache.insert(NetworkChunk::decode(&column(&[0; 8]), layout, 1).unwrap()).unwrap();
        let change = decode_block_update(&[0, 0, 0, 0xc0, 0, 0, 0x50, 5, 0xbe, 0x29]).unwrap();
        assert_eq!(change.state_id, CRAFTING_TABLE_STATE);
        let at = [change.x, change.y, change.z];
        assert_eq!(at, [3, 5, 5]);
        assert_eq!(cache.apply_blocks(&[(at, change.state_id)]).unwrap().changed, 1);
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 1);
        let world = cache.world();
        assert_eq!(world.block(3, 5, 5), CraftingTable.world_state());
        let aim = target(world, [3.5, 7., 5.5], [0., -1., 0.], 2.).unwrap();
        assert_eq!(aim.block, at);
        assert_eq!(aim.cursor[1], 1.0);
        let rest = move_vertical(world, [3.5, 7.85, 5.5], -1., |_| true);
        assert_eq!(rest.contact, VerticalContact::Floor);
        assert!((rest.eye[1] - (6.0 + EYE_HEIGHT)).abs() < 0.0001);
        let mesh = crate::scene::network_vertices(world, None, [0, 0], 0, 1).unwrap();
        assert_eq!(mesh.len(), 36 * 9);
        assert!(mesh.chunks_exact(9).all(|vertex| vertex[6..9] == [0.88, 0.54, 0.20]));
    }


    #[test]
    fn strict_oak_door_preserves_exact_raw_chunk_and_section_update_states() {
        use crate::{block_updates::decode_section_blocks_update, terrain_cache::TerrainCache};
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let column = |section: &[u8]| {
            let mut data = vec![0; 9];
            data.push(section.len() as u8);
            data.extend_from_slice(section);
            data.extend([0; 7]);
            data
        };
        // Width-zero stock block-state containers are exactly state VarInt plus
        // the width-zero biome container. Each exact door ID must survive strict
        // network projection rather than alias to a cube or inferred material.
        for (raw, encoded) in [
            (5658, [0x9a, 0x2c]), (5666, [0xa2, 0x2c]),
            (5656, [0x98, 0x2c]), (5664, [0xa0, 0x2c]),
        ] {
            let section = [0x10, 0, 0, 0, 0, encoded[0], encoded[1], 0, 0];
            let chunk = NetworkChunk::decode(&column(&section), layout, 1).unwrap();
            assert_eq!(chunk.projected.solid_blocks, 4096);
            assert_eq!(chunk.world.block(8, 2, 8), raw);
            assert_eq!(chunk.world.block(8, 3, 8), raw);
        }
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(NetworkChunk::decode(&column(&[0; 8]), layout, 1).unwrap()).unwrap();
        // Section position (0,0,0), two VarLongs containing block state and
        // local [8,2,8]/[8,3,8]. Closed, open, then closed on the same column.
        let closed = &[0, 0, 0, 0, 0, 0, 0, 0, 2, 0x82, 0xd1, 0x88, 0x0b, 0x83, 0xd1, 0x86, 0x0b];
        let opened = &[0, 0, 0, 0, 0, 0, 0, 0, 2, 0x82, 0x91, 0x88, 0x0b, 0x83, 0x91, 0x86, 0x0b];
        for (wire, expected) in [(closed, [5666, 5658]), (opened, [5664, 5656]), (closed, [5666, 5658])] {
            let blocks = decode_section_blocks_update(wire).unwrap();
            let batch: Vec<_> = blocks.iter().map(|b| ([b.x, b.y, b.z], b.state_id)).collect();
            assert_eq!(batch, [([8, 2, 8], expected[0]), ([8, 3, 8], expected[1])]);
            assert_eq!(cache.apply_blocks(&batch).unwrap().changed, 2);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 2);
            assert_eq!(cache.world().block(8, 2, 8), expected[0]);
            assert_eq!(cache.world().block(8, 3, 8), expected[1]);
        }
    }

    #[test]
    fn strict_soul_sand_stays_raw_and_collides_below_its_full_selection() {
        use crate::{
            block_registry::FullTerrainMaterial,
            block_updates::decode_block_update,
            terrain_cache::TerrainCache,
            terrain_view::{unverified_raw_state, UNVERIFIED_STATE_TAG},
            voxel_collision::{move_vertical, VerticalContact, EYE_HEIGHT},
            voxel_target::target,
        };
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let column = |section: &[u8]| {
            let mut data = vec![0; 9];
            data.push(section.len() as u8);
            data.extend_from_slice(section);
            data.extend([0; 7]); // no block entities and empty lighting lists
            data
        };
        // Non-air count 4096, no fluids, singleton raw 6998 (d6 36), biome zero.
        let cols = &[0x10, 0, 0, 0, 0, 0xd6, 0x36, 0, 0];
        let sand = NetworkChunk::decode(&column(cols), layout, 1).unwrap();
        assert_eq!(sand.world.block(3, 5, 5), 6_998);
        assert_eq!(sand.projected.solid_blocks, 4096);
        assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | 6_998), None);

        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(NetworkChunk::decode(&column(&[0; 8]), layout, 1).unwrap()).unwrap();
        let at = [3, 5, 5];
        let update = |byte| [0, 0, 0, 0xc0, 0, 0, 0x50, 5, byte, 0x36];
        for (byte, raw, projected, collision_y) in [
            (0xd6, 6_998, 6_998, 5.875),
            (0xd7, 6_999, FullTerrainMaterial::SoulSoil.world_state(), 6.0),
        ] {
            let change = decode_block_update(&update(byte)).unwrap();
            assert_eq!([change.x, change.y, change.z], at);
            assert_eq!(change.state_id, raw);
            assert_eq!(cache.apply_blocks(&[(at, raw)]).unwrap().changed, 1);
            assert_eq!(cache.world().block(3, 5, 5), projected);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 1);
            let surface = target(cache.world(), [3.5, 7.0, 5.5], [0., -1., 0.], 2.).unwrap();
            assert_eq!(surface.block, at);
            assert_eq!(surface.cursor[1], 1.0);
            let high_side = target(cache.world(), [2.5, 5.95, 5.5], [1., 0., 0.], 2.).unwrap();
            assert_eq!(high_side.block, at);
            let rest = move_vertical(cache.world(), [3.5, 7.85, 5.5], -1.0, |_| true);
            assert_eq!(rest.contact, VerticalContact::Floor);
            assert!((rest.eye[1] - (collision_y + EYE_HEIGHT)).abs() < 0.0001);
        }
    }

    #[test]
    fn strict_wool_carpet_preserves_wire_state_target_and_thin_floor() {
        use crate::{
            block_updates::decode_block_update,
            protocol::encode_varint,
            terrain_cache::TerrainCache,
            terrain_view::{unverified_raw_state, UNVERIFIED_STATE_TAG},
            voxel_collision::{move_vertical, VerticalContact, EYE_HEIGHT},
            voxel_target::target,
        };
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let column = |raw: u32| {
            let mut data = vec![0; 9]; // x/z and no heightmaps
            let mut section = vec![if raw == 0 { 0 } else { 0x10 }, 0, 0, 0, 0];
            encode_varint(raw as i32, &mut section);
            section.extend([0, 0]); // singleton biome
            encode_varint(section.len() as i32, &mut data);
            data.extend(section);
            data.extend([0; 7]); // no block entities and empty light lists
            data
        };
        let red = NetworkChunk::decode(&column(12_910), layout, 1).unwrap();
        assert_eq!(red.world.block(3, 5, 5), 12_910);
        assert_eq!(red.projected.solid_blocks, 4096);
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(NetworkChunk::decode(&column(0), layout, 1).unwrap()).unwrap();
        let cell = [3, 5, 5];
        for raw in 12_896..=12_911 {
            let mut update = vec![0, 0, 0, 0xc0, 0, 0, 0x50, 5];
            encode_varint(raw as i32, &mut update);
            let changed = decode_block_update(&update).unwrap();
            assert_eq!([changed.x, changed.y, changed.z], cell);
            assert_eq!(changed.state_id, raw);
            assert_eq!(cache.apply_blocks(&[(cell, raw)]).unwrap().changed, 1);
            assert_eq!(cache.world().block(3, 5, 5), raw);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 1);
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), None);
        }
        let world = cache.world();
        let hit = target(world, [3.5, 6.7, 5.5], [0.0, -1.0, 0.0], 2.0).unwrap();
        assert_eq!(hit.block, cell);
        assert_eq!(hit.cursor[1], 0.0625);
        assert!(target(world, [2.5, 5.125, 5.5], [1.0, 0.0, 0.0], 2.0).is_none());
        let rest = move_vertical(world, [3.5, 7.2, 5.5], -0.75, |_| true);
        assert_eq!(rest.contact, VerticalContact::Floor);
        assert!((rest.eye[1] - (5.0625 + EYE_HEIGHT)).abs() < 0.0001);
    }

    #[test]
    fn visible_snow_only_first_column_has_no_physical_support() {
        use crate::{
            block_updates::{decode_block_update, BlockUpdateError},
            mesh::mesh_section,
            terrain_cache::{TerrainCache, TerrainCacheError},
            terrain_view::{unverified_raw_state, UNVERIFIED_STATE_TAG},
            voxel_collision::{move_vertical, VerticalContact},
            voxel_target::target,
        };
        let nbt = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(nbt).unwrap().0).unwrap();
        let column = |first_varint_byte: u8| {
            let mut payload = vec![0; 9];
            payload.extend([9, 0x10, 0, 0, 0, 0, first_varint_byte, 0x36, 0, 0]);
            payload.extend([0; 7]);
            payload
        };
        let wire_update = |first_varint_byte: u8| {
            // Packed block position [3, 5, 5] and exact VarInt suffix.
            [0, 0, 0, 0xc0, 0, 0, 0x50, 5, first_varint_byte, 0x36]
        };
        let initial = NetworkChunk::decode(&column(0x87), layout, 1).unwrap();
        assert_eq!(initial.projected.solid_blocks, 0);
        assert_eq!(initial.world.block(3, 5, 5), 6_919);
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(initial).unwrap();
        assert_eq!(cache.columns().len(), 1);
        assert!(mesh_section(cache.world(), [0, 0, 0])
            .iter()
            .any(|mesh| mesh.face.state == 6_919));
        let hit = target(cache.world(), [3.5, 5.7, 5.5], [0.0, -1.0, 0.0], 2.0).unwrap();
        assert_eq!(hit.block, [3, 5, 5]);
        assert_eq!(hit.cursor[1], 0.125);

        let loaded = |point: [i32; 3]| point.into_iter().all(|coord| (0..16).contains(&coord));
        let eye = [3.5, 6.82, 5.5];
        assert_eq!(
            move_vertical(cache.world(), eye, -0.35, loaded).contact,
            VerticalContact::Clear
        );
        let mut forged_count = NetworkChunk::decode(&column(0x87), layout, 1).unwrap();
        forged_count.projected.solid_blocks = 4096;
        assert_eq!(
            cache.insert(forged_count),
            Err(TerrainCacheError::SolidBlockCountMismatch {
                declared: 4096,
                actual: 0
            })
        );
        assert_eq!(cache.world().block(3, 5, 5), 6_919);

        for (byte, raw) in (0x88..=0x8e).zip(6_920..=6_926) {
            let full = NetworkChunk::decode(&column(byte), layout, 1).unwrap();
            assert_eq!(full.projected.solid_blocks, 4096);
            assert_eq!(full.world.block(3, 5, 5), raw);
            let mutation = decode_block_update(&wire_update(byte)).unwrap();
            assert_eq!([mutation.x, mutation.y, mutation.z], [3, 5, 5]);
            assert_eq!(mutation.state_id, raw);
            assert_eq!(
                cache
                    .apply_blocks(&[([3, 5, 5], mutation.state_id)])
                    .unwrap()
                    .changed,
                1
            );
            assert_eq!(cache.world().block(3, 5, 5), raw);
            assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 1);
            assert_eq!(unverified_raw_state(UNVERIFIED_STATE_TAG | raw), None);
            if raw == 6_920 {
                assert_eq!(
                    move_vertical(cache.world(), eye, -0.35, loaded).contact,
                    VerticalContact::Floor
                );
            }
        }
        let mutation = decode_block_update(&wire_update(0x87)).unwrap();
        assert_eq!(
            cache
                .apply_blocks(&[([3, 5, 5], mutation.state_id)])
                .unwrap()
                .changed,
            1
        );
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 0);
        assert_eq!(cache.world().block(3, 5, 5), 6_919);

        let spoof = UNVERIFIED_STATE_TAG | 6_919;
        assert_eq!(
            decode_block_update(&[0, 0, 0, 0xc0, 0, 0, 0x50, 5, 0x87, 0xb6, 2]),
            Err(BlockUpdateError::InvalidBlockState(u64::from(spoof)))
        );
        let mut forged_tag = NetworkChunk::decode(&column(0x87), layout, 1).unwrap();
        forged_tag.world.set_block(3, 5, 5, spoof);
        assert_eq!(
            cache.insert_with_policy(forged_tag, ProjectionPolicy::IncludeUnverified),
            Err(TerrainCacheError::InvalidProjectedBlockState {
                section: [0, 0, 0],
                state: spoof
            })
        );
        assert_eq!(cache.world().block(3, 5, 5), 6_919);
    }

    #[test]
    fn authoritative_palette_and_neighbor_updates_keep_all_slab_properties() {
        use crate::{protocol::encode_varint, terrain_cache::TerrainCache};
        let wire = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(wire).unwrap().0).unwrap();
        let mut payload = vec![0; 9];
        let mut section = vec![0x10, 0, 0, 0, 0];
        encode_varint(13_398, &mut section); // Waterlogged bottom stone slab
        section.extend([0, 0]); // single biome, palette ID 0
        encode_varint(section.len() as i32, &mut payload);
        payload.extend(section);
        payload.extend([0; 7]); // no entities or light
        let chunk = NetworkChunk::decode(&payload, layout, 1).unwrap();
        let mut cache = TerrainCache::new(1).unwrap();
        cache.insert(chunk).unwrap();
        assert_eq!(cache.world().block(0, 5, 8), 13_398);
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4096);
        let updates = [
            ([0, 5, 8], 13_397),
            ([1, 5, 8], 13_335),
            ([2, 5, 8], 15_293),
        ];
        assert_eq!(cache.apply_blocks(&updates).unwrap().changed, 3);
        assert_eq!(cache.world().block(0, 5, 8), 13_397);
        assert_eq!(cache.world().block(1, 5, 8), 13_335);
        assert_eq!(cache.world().block(2, 5, 8), 0);
        assert_eq!(cache.column([0, 0]).unwrap().solid_blocks, 4095);
    }

    #[test]
    fn packet_to_voxel_checks_biome_count_and_the_complete_light_tail() {
        let wire = b"\x0a\x03\x00\x05min_y\x00\x00\x00\x00\x03\x00\x06height\x00\x00\x00\x10\x01\x00\x0chas_skylight\x01\x00";
        let layout = DimensionLayout::decode(decode_prefix(wire).unwrap().0).unwrap();
        let mut payload = vec![0; 9]; // coords, empty heightmap
        payload.extend([8, 0x10, 0, 0, 0, 0, 9, 0, 0, 0]); // length, all grass/plains, no entities
        payload.extend([0; 6]); // all light masks and lists empty
        let projected = NetworkChunk::decode(&payload, layout, 1).unwrap();
        assert_eq!(
            projected.world.block(0, 0, 0),
            PreviewMaterial::Grass as u32
        );
        assert_eq!(
            projected.world.block(15, 15, 15),
            PreviewMaterial::Grass as u32
        );
        assert_eq!(projected.world.block(15, 16, 15), 0);
        assert!(matches!(
            NetworkChunk::decode(&payload, layout, 0),
            Err(NetworkChunkError::Sections(_))
        ));
        payload.push(1);
        assert!(matches!(
            NetworkChunk::decode(&payload, layout, 1),
            Err(NetworkChunkError::TrailingLighting)
        ));
    }
}
