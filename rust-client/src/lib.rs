pub mod camera;
pub mod geometry;
pub mod input;
pub mod mesh;
pub mod passengers_wire;
pub mod mob_effect_wire;
pub mod protocol;
#[cfg(any(test, target_arch = "wasm32"))]
mod scene;
pub mod world;

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
mod browser_fps;
#[cfg(any(test, target_arch = "wasm32"))]
mod fps_meter;
#[cfg(any(test, target_arch = "wasm32"))]
mod legacy_fps_options;
#[cfg(any(test, target_arch = "wasm32"))]
mod legacy_fps_draft;
#[cfg(any(test, target_arch = "wasm32"))]
mod legacy_resolution;
#[cfg(any(test, target_arch = "wasm32"))]
mod adaptive_resolution;
#[cfg(target_arch = "wasm32")]
mod browser_inventory;
#[cfg(target_arch = "wasm32")]
mod browser_player_presence;
#[cfg(target_arch = "wasm32")]
mod browser_readonly_inventory;
#[cfg(target_arch = "wasm32")]
mod browser_touch;
#[cfg(any(test, target_arch = "wasm32"))]
mod browser_craft;
#[cfg(any(test, target_arch = "wasm32"))]
mod craft_lifetime;
#[cfg(any(test, target_arch = "wasm32"))]
mod creative_roundtrip;

#[cfg(target_arch = "wasm32")]
mod status_web;
#[cfg(any(test, target_arch = "wasm32"))]
mod loopback_fixture;
#[cfg(any(target_arch = "wasm32", test))]
mod direct_observer_policy;
#[cfg(any(test, target_arch = "wasm32"))]
mod secure_profile;

pub mod login;

pub mod configuration;
pub mod network_nbt;

pub mod offline_session;

pub mod framing;

#[cfg(target_arch = "wasm32")]
mod login_web;

#[cfg(target_arch = "wasm32")]
mod browser_scoreboard;
#[cfg(target_arch = "wasm32")]
mod browser_preview_look;
#[cfg(target_arch = "wasm32")]
mod browser_system_chat;

pub mod registry_catalog;

pub mod dimension;

pub mod config_extras;

pub mod play;

pub mod wisp_v1;

pub mod chunk_palette;
pub mod chunk_sections;

pub mod voxel_collision;
pub mod fixture_vertical;
#[cfg(any(test, target_arch = "wasm32"))]
mod fixture_mining_timing;
pub mod fixture_placement;
pub mod fixture_held;

pub mod block_registry;

pub mod chunk_lighting;

pub mod terrain_view;

pub mod chunk_wire;

pub mod eagler_v5;

pub mod network_chunk;

pub mod eagler_config_fixture;

pub mod terrain_cache;

#[cfg(target_arch = "wasm32")]
mod direct_web;
pub mod wisp_outbox;

pub mod play_updates;

pub mod voxel_target;

pub mod block_updates;
pub mod chunk_flow;
pub mod interactions;
pub mod interaction_ack;

pub mod play_metadata;

pub mod config_safety;

pub mod light_cache;

pub mod inventory_wire;
pub mod inventory_swap;

pub mod client_inventory;

pub mod play_liveness;

pub mod entity_target;

pub mod entity_registry;

pub mod entity_combat_wire;

pub mod entity_interaction;

pub mod entity_cache;
pub mod entity_hurt_visual;
pub mod entity_mesh;

pub mod entity_wire;

pub mod play_bundle;

pub mod player_status;

pub mod sound_registry;

pub mod world_sounds;

pub mod sound_preview;


pub mod direct_transport;

pub mod eagler_sideband;

pub mod container_click;

pub mod advancement_wire;
pub mod block_entity_data_wire;
pub mod tracking_notice_wire;
pub mod block_event_wire;
pub mod level_event_wire;
pub mod item_cooldown_wire;
pub mod map_data_wire;
pub mod block_shapes;

pub mod direct_play;

pub mod crafting_wire;
mod craft_storage;
pub mod fixture_craft;

pub mod entity_visual;
pub mod scene_revisions;
#[cfg(any(test, target_arch = "wasm32"))]
mod live_mesh_cache;
#[cfg(any(test, target_arch = "wasm32"))]
mod mesh_upload;

pub mod server_links;

pub mod command_tree_wire;
pub mod player_info_wire;
#[cfg(any(target_arch = "wasm32", test))]
mod preview_dimension;
mod preview_player_presence;
mod preview_vitals;
#[cfg(any(target_arch = "wasm32", test))]
mod scoped_survival_dirt;
#[cfg(any(target_arch = "wasm32", test))]
mod dirt_lease;
#[cfg(any(target_arch = "wasm32", test))]
mod sandbox_action;
#[cfg(any(target_arch = "wasm32", test))]
mod survival_sandbox_action;
#[cfg(target_arch = "wasm32")]
mod survival_sandbox_surface;
#[cfg(any(target_arch = "wasm32", test))]
mod sandbox_cycle;
#[cfg(target_arch = "wasm32")]
mod sandbox_surface;
pub mod player_input_wire;
pub mod recipe_sync_wire;

pub mod play_startup_wire;
pub mod attribute_wire;
pub mod system_chat_wire;

pub mod entity_link_wire;
pub mod entity_metadata_wire;
pub mod equipment_wire;

pub mod boss_bar_wire;
pub mod scoreboard_wire;
pub mod teams_wire;

pub mod gameplay_notice_wire;
