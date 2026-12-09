//! A bounded one-column fixture path. Lighting is validated, not applied yet.
use crate::{
    block_registry::{preview_block, PreviewBlock, BLOCK_STATE_ID_LIMIT},
    chunk_lighting::{decode_chunk_lighting, LightError},
    chunk_palette::RegistryLimits,
    chunk_sections::{ChunkSections, ChunkSectionsError},
    chunk_wire::{decode_chunk_with_light, ChunkError},
    dimension::DimensionLayout,
    terrain_view::{project_column, PreviewMaterial, ProjectedColumn, TerrainViewError},
    world::World,
};

#[derive(Debug, PartialEq, Eq)]
pub enum NetworkChunkError {
    Envelope(ChunkError),
    Lighting(LightError),
    TrailingLighting,
    Sections(ChunkSectionsError),
    Projection(TerrainViewError),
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
        let chunk = decode_chunk_with_light(payload).map_err(NetworkChunkError::Envelope)?;
        let (_, consumed) = decode_chunk_lighting(chunk.light_payload, layout.section_count())
            .map_err(NetworkChunkError::Lighting)?;
        if consumed != chunk.light_payload.len() {
            return Err(NetworkChunkError::TrailingLighting);
        }
        let sections = ChunkSections::decode(
            chunk.section_payload,
            layout,
            RegistryLimits {
                block_states: BLOCK_STATE_ID_LIMIT,
                biomes: biome_id_limit,
            },
        )
        .map_err(NetworkChunkError::Sections)?;
        let column = [chunk.x, chunk.z];
        let mut world = World::default();
        let projected = project_column(&mut world, column, layout, &sections, |id| {
            Some(match preview_block(id)? {
                PreviewBlock::Air => PreviewMaterial::Empty,
                PreviewBlock::Stone => PreviewMaterial::Stone,
                PreviewBlock::Grass { .. } => PreviewMaterial::Grass,
                PreviewBlock::Dirt => PreviewMaterial::Soil,
                PreviewBlock::Other => return None,
            })
        })
        .map_err(NetworkChunkError::Projection)?;
        Ok(Self {
            column,
            world,
            projected,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network_nbt::decode_prefix;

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
