//! Synthetic Java 26.2 Login, Configuration and initial Play packet exchange.
//! Does not implement authentication, full registries, world updates or gameplay.
use crate::{
    system_chat_wire,
    block_registry::{OAK_DOOR_LOWER_CLOSED, OAK_DOOR_LOWER_OPEN, OAK_DOOR_UPPER_CLOSED, OAK_DOOR_UPPER_OPEN},
    block_updates::{self, BlockMutation, BlockUpdateError},
    chunk_flow::{self, ChunkFlowError, ChunkPacer},
    chunk_wire::{CLIENTBOUND_CHUNK_WITH_LIGHT, CLIENTBOUND_LIGHT_UPDATE},
    client_inventory::{ClientInventory, ClientInventoryError},
    config_extras::{self, ClientboundConfigExtra, ConfigExtraError},
    config_safety::{self, ConfigSafetyError, ConfigSafetyPacket, PackDecision},
    configuration::{self, ConfigurationError, ConfigurationPacket},
    container_click::{HotbarButton, PlayerMenuSlot},
    crafting_wire::{self, CraftingWireError},
    dimension::{DimensionError, DimensionLayout},
    entity_cache::{EntityCache, EntityCacheError, EntitySnapshot},
    player_info_wire,
    preview_player_presence::Presence,
    entity_combat_wire::{self, CombatPacket, CombatWireError},
    entity_interaction::{self, EntityInteractionError},
    entity_hurt_visual::EntityLifetime,
    entity_visual::PickupNotice,
    gameplay_notice_wire::{self, TAKE_ITEM_ENTITY_ID},
    entity_registry::is_valid_entity_type_id,
    entity_wire::{self, EntityPacket, EntityWireError},
    fixture_craft::{
        FixtureCraft, FixtureCraftAuthorization, FixtureCraftError, FixtureCraftStatus,
    },
    framing::{FrameCodec, FrameError, Packet},
    interaction_ack::{AckError, InteractionAck, BLOCK_CHANGED_ACK_ID},
    interactions::{self, BlockFace, BlockHit, BlockPosition, DigAction, Hand, InteractionError},
    inventory_swap::{InventorySwap, InventorySwapError},
    inventory_wire::{self, InventoryError, InventoryPacket, ItemStack, ReadonlyInventory, ReadonlyInventoryError},
    login::{self, ClientboundLogin, LoginError, WireUuid},
    network_chunk::{NetworkChunk, NetworkChunkError, NetworkLight, RawPlot},
    play::{self, Movement, MovementChange, PlayError, PlayPacket, PlayerPosition},
    play_bundle::{BundleError, BundleEvent, PlayBundle},
    play_liveness::{self, LivenessError, PlayLiveness},
    play_metadata::{self, PlayMetadataError},
    play_updates::{self, Transform, UpdateError},
    player_status::{
        self, ExperienceStatus, GameMode, HealthStatus, PlayerStatusError, PlayerStatusUpdate,
    },
    protocol::{decode_uncompressed_frame, decode_varint, encode_login_handshake, StatusError},
    recipe_sync_wire,
    registry_catalog::{CatalogError, RegistryCatalog},
    scoreboard_wire::{self, SidebarScoreboard},
    sound_preview::{self, PreviewCue},
    sound_registry::{sound_event, sound_event_by_identifier},
    terrain_view::ProjectionPolicy,
    world_sounds::{self, SoundEmitter, SoundError, SoundHolder},
};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

/// One committed presentation decision for a remote tracked lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScopedEntityPoseHint {
    Relative,
    Snap,
}

#[derive(Clone, Copy, Debug)]
struct ScopedEntityPosePending {
    generation: u64,
    hint: ScopedEntityPoseHint,
    origin: [f64; 3],
}

const SCOPED_ENTITY_BLEND_DISTANCE: f64 = 2.0;

fn scoped_entity_blend_distance(from: [f64; 3], to: [f64; 3]) -> bool {
    let distance_sq = from.into_iter().zip(to).map(|(a, b)| (a - b) * (a - b)).sum::<f64>();
    distance_sq <= SCOPED_ENTITY_BLEND_DISTANCE * SCOPED_ENTITY_BLEND_DISTANCE
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Fresh,
    Login,
    Configuration,
    ConfigurationFinished,
    AwaitingPlayLogin,
    Play,
    Stopped,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionError {
    Handshake(StatusError),
    Login(LoginError),
    Configuration(ConfigurationError),
    ConfigExtra(ConfigExtraError),
    InventoryWire(InventoryError),
    InventoryState(ClientInventoryError),
    InventorySwap(InventorySwapError),
    FixtureMenuUnsafe,
    ReadonlyInventory(ReadonlyInventoryError),
    FixtureInventoryReadonly,
    CraftingWire(CraftingWireError),
    FixtureCraft(FixtureCraftError),
    ConfigSafety(ConfigSafetyError),
    ConfigurationDisconnected,
    PlayDisconnected,
    RequiredResourcePackUnsupported,
    ConfigurationTransferBlocked,
    ConfigurationTermsPending,
    Framing(FrameError),
    Catalog(CatalogError),
    Dimension(DimensionError),
    TooManyDimensions,
    UnknownDimension(i32),
    MissingBiomeRegistry,
    NetworkChunk(NetworkChunkError),
    SceneUpdateLimit,
    BlockUpdate(BlockUpdateError),
    Interaction(InteractionError),
    ActionAck(AckError),
    ChunkFlow(ChunkFlowError),
    RelativePositionUnsupported(u32),
    Play(PlayError),
    EntityWire(EntityWireError),
    CombatWire(CombatWireError),
    EntityCache(EntityCacheError),
    EntityInteraction(EntityInteractionError),
    UnknownEntityType(i32),
    PlayUpdate(UpdateError),
    PlayMetadata(PlayMetadataError),
    PlayLiveness(LivenessError),
    PlayBundle(BundleError),
    PlayerStatus(PlayerStatusError),
    Sound(SoundError),
    WrongPhase,
    RepeatedCompression,
    EncryptionRequired,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// Bytes consumed from this chunk, including partial data held by the session.
    pub consumed: usize,
    /// Whether this step processed a complete packet.
    pub packet_complete: bool,
    /// Reply for the caller to write before continuing with another packet.
    pub send: Vec<u8>,
}

#[derive(Debug)]
pub struct PlayEntry {
    pub player_id: i32,
    pub dimension: String,
    pub layout: DimensionLayout,
    pub position: Option<PlayerPosition>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotbarSnapshot {
    pub selected: usize,
    pub slots: [Option<ItemStack>; 9],
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct StatusSnapshot {
    pub health: Option<HealthStatus>,
    pub xp: Option<ExperienceStatus>,
    pub mode: Option<GameMode>,
}

fn spawn_game_mode(value: u8) -> Option<GameMode> {
    match value {
        0 => Some(GameMode::Survival),
        1 => Some(GameMode::Creative),
        2 => Some(GameMode::Adventure),
        3 => Some(GameMode::Spectator),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SoundCue {
    pub sample: PreviewCue,
    pub position: [f64; 3],
    pub volume: f32,
    pub pitch: f32,
    pub range: f32,
}

/// Session-local identity captured when an observational packet arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombatVictim {
    LocalPlayer(i32),
    RemoteEntity { id: i32, generation: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CombatObservation {
    pub victim: CombatVictim,
    pub packet: CombatPacket,
}

// Optional presentation/debug observations must not grow when undrained.
// They are not damage counts, an attack acknowledgement, or a health source.
const MAX_COMBAT_OBSERVATIONS: usize = 32;

// Cap projected storage separately from wire size: a highly compressible
// flat column may still expand to many loaded voxel sections.
const MAX_PENDING_SCENE_EVENTS: usize = 32;
const MAX_PENDING_SCENE_COLUMNS: usize = 4;

// Java 26.2 Play, pinned mc26-data v0.262.2 packet IDs. A foreign
// screen or container close invalidates the fixture's menu-0 assumption.
const CLIENTBOUND_CONTAINER_CLOSE: i32 = 0x11;
const CLIENTBOUND_MOUNT_SCREEN_OPEN: i32 = 0x29;
const CLIENTBOUND_OPEN_BOOK: i32 = 0x3a;
const CLIENTBOUND_OPEN_SCREEN: i32 = 0x3b;
const CLIENTBOUND_OPEN_SIGN_EDITOR: i32 = 0x3c;

// Unique across simultaneously open sessions as well as successive worlds.
// Saturation fails closed rather than reusing an old renderer token.
static NEXT_PLAYER_LOAD: AtomicU64 = AtomicU64::new(1);

// 26.2 KEEP_ENTITY_DATA copies the old angles and delta movement into the
// new LocalPlayer, not its world position. Stock Nether portal transitions
// use relative angles and delta (including rotate-delta), but not relative XYZ.
const RESPAWN_KEEP_ENTITY_DATA: u8 = 0x02;
const RESPAWN_RELATIVE_ANGLES_AND_DELTA: u32 = play_updates::RELATIVE_YAW
    | play_updates::RELATIVE_PITCH
    | play_updates::RELATIVE_VELOCITY_X
    | play_updates::RELATIVE_VELOCITY_Y
    | play_updates::RELATIVE_VELOCITY_Z
    | play_updates::ROTATE_VELOCITY;

struct RespawnCorrection {
    rotation: play::Rotation,
    // Last tracked protocol velocity, not a prediction of vanilla momentum.
    velocity: [f64; 3],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PlayerLoadRequest {
    pub(crate) section: [i32; 3],
    generation: u64,
}

#[derive(Default)]
struct PlayerLoad {
    generation: Option<u64>,
    chunks_announced: bool,
    // Last successfully resolved inbound Player Position, not client prediction.
    anchor: Option<[f64; 3]>,
    sent: bool,
}

pub enum SceneUpdate {
    Column(NetworkChunk, NetworkLight),
    Light(NetworkLight),
    Unload([i32; 2]),
    Blocks(Vec<BlockMutation>),
    Reset,
}

#[derive(Default)]
struct FixtureSidebar {
    model: SidebarScoreboard,
    revision: u64,
}

#[derive(Default)]
struct FixtureMining {
    enabled: bool,
    readonly_authority: bool,
    menu_snapshot_seen: bool,
    active: Option<MiningAttempt>,
    wear_fence: Option<MiningWearFence>,
}

/// Hold timing uses tool class only; slot and wear are private authority
/// evidence, never editable stacks or preview durability predictions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FixtureMiningHand {
    Empty,
    WoodenPickaxe,
    StonePickaxe,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MiningHandEvidence {
    slot: usize,
    hand: FixtureMiningHand,
    damage: u32,
}

impl From<inventory_wire::VerifiedMiningHand> for MiningHandEvidence {
    fn from(proof: inventory_wire::VerifiedMiningHand) -> Self {
        use inventory_wire::VerifiedMiningTool;
        Self {
            slot: usize::from(proof.selected),
            hand: match proof.tool {
                VerifiedMiningTool::Empty => FixtureMiningHand::Empty,
                VerifiedMiningTool::WoodenPickaxe => FixtureMiningHand::WoodenPickaxe,
                VerifiedMiningTool::StonePickaxe => FixtureMiningHand::StonePickaxe,
            },
            damage: proof.damage,
        }
    }
}

struct MiningAttempt {
    target: BlockPosition,
    evidence: MiningHandEvidence,
    interrupted: bool,
}

struct MiningWearFence {
    before: MiningHandEvidence,
    updated: Option<MiningHandEvidence>,
    contradicted: bool,
}

pub(crate) const FIXTURE_CHAT_MAX_LINES: usize = 8;

#[derive(Default)]
struct FixtureSystemChat {
    revision: u64,
    lines: VecDeque<String>,
    overlay: Option<String>,
}

impl FixtureSystemChat {
    fn apply(&mut self, line: system_chat_wire::LiteralChatLine) {
        match line.surface {
            system_chat_wire::ChatSurface::Chat => {
                if line.text.is_empty() {
                    return;
                }
                if self.lines.len() == FIXTURE_CHAT_MAX_LINES {
                    self.lines.pop_front();
                }
                self.lines.push_back(line.text);
            }
            system_chat_wire::ChatSurface::ActionBar => {
                let next = (!line.text.is_empty()).then_some(line.text);
                if self.overlay == next {
                    return;
                }
                self.overlay = next;
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn reset(&mut self) {
        self.lines.clear();
        self.overlay = None;
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Borrowed committed view, never logged or persisted. The consumer must use
/// text nodes, not interpret any string as a component or markup.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) struct FixtureChatSnapshot<'a> {
    pub revision: u64,
    pub lines: &'a VecDeque<String>,
    pub overlay: Option<&'a str>,
}

/// One separately armed local Direct table use. Interaction ACKs are transport
/// bookkeeping; only a matching authority packet can bind the craft menu.
#[derive(Default, Clone, Copy, Eq, PartialEq)]
enum FixtureTableAcquisition {
    #[default]
    Disabled,
    Available,
    Pending,
    Terminal,
}

/// The single-writer local fixture is the only place where an ACK and this
/// exact scoped server update can witness acceptance together. Neither signal
/// attributes a world mutation to this client on a real multiplayer server.
#[derive(Default)]
enum FixtureDoorUse {
    #[default]
    Disabled,
    Available(DoorHandSource),
    Pending(DoorUseAttempt),
    Terminal,
}

enum DoorHandSource {
    LegacyEditable,
    VerifiedReadonly,
}

struct DoorUseAttempt {
    lower: BlockPosition,
    sequence: u32,
    acknowledged: bool,
    open: [bool; 2],
}

impl DoorUseAttempt {
    fn column(&self) -> [i32; 2] {
        [self.lower.x.div_euclid(16), self.lower.z.div_euclid(16)]
    }

    fn observe_blocks(&mut self, changes: &[BlockMutation]) -> bool {
        let x = self.lower.x;
        let y = self.lower.y;
        let z = self.lower.z;
        for (half, closed, open) in [
            (0, OAK_DOOR_LOWER_CLOSED, OAK_DOOR_LOWER_OPEN),
            (1, OAK_DOOR_UPPER_CLOSED, OAK_DOOR_UPPER_OPEN),
        ] {
            // The cache applies a whole packet; a repeated position's final
            // value wins, not a transient matching value in the same packet.
            if let Some(change) = changes.iter().rev().find(|change| {
                (change.x, change.y, change.z) == (x, y + half as i32, z)
            }) {
                if change.state_id == open {
                    self.open[half] = true;
                } else if change.state_id != closed || self.open[half] {
                    return false;
                }
            }
        }
        true
    }
}

#[derive(Clone, Copy)]
struct SandboxSurvivalAttempt {
    cell: [i32; 3],
    face: BlockFace,
    start: u32,
    finish: Option<u32>,
    saw_air: bool,
}

#[derive(Default)]
struct SandboxSurvivalWire {
    retired: bool,
    active: Option<SandboxSurvivalAttempt>,
    ack: Option<(DigAction, u32)>,
    completed: [Option<[i32; 3]>; 2],
}

impl SandboxSurvivalWire {
    fn retire(&mut self) {
        self.retired = true;
        self.active = None;
        self.ack = None;
    }

    fn complete_if_proven(&mut self) {
        let Some(attempt) = self.active else { return };
        if !attempt.saw_air || self.ack != attempt.finish.map(|seq| (DigAction::Finish, seq)) {
            return;
        }
        if let Some(slot) = self.completed.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(attempt.cell);
            self.active = None;
        } else {
            self.retire();
        }
    }

    fn acknowledge(&mut self, sequence: u32) {
        if self.retired { return; }
        let Some(attempt) = self.active else { return };
        if attempt.start == sequence {
            self.ack = Some((DigAction::Start, sequence));
        } else if attempt.finish == Some(sequence) {
            self.ack = Some((DigAction::Finish, sequence));
            self.complete_if_proven();
        }
    }

    fn observe(&mut self, cell: [i32; 3], before: u32, next: u32) {
        use crate::block_registry::{AIR, DIRT};
        if self.retired || before == next { return; }
        if let Some(attempt) = self.active.as_mut() {
            if cell == attempt.cell && before == DIRT && next == AIR && attempt.finish.is_some() {
                // Keep the receipt separate from the trusted draw; the
                // browser must never use this flag as framebuffer evidence.
                attempt.saw_air = true;
            } else {
                self.retire();
            }
        } else if self.completed.contains(&Some(cell)) || cell[1] == 0 {
            self.retire();
        }
    }
}

#[derive(Default)]
struct SandboxWire {
    raw_plot: Option<RawPlot>,
    issued: u32,
    pending: Option<u32>,
    ack: Option<u32>,
    retired: bool,
    survival: Option<SandboxSurvivalWire>,
}

impl SandboxWire {
    fn expected_mode(&self) -> GameMode {
        if self.survival.is_some() { GameMode::Survival } else { GameMode::Creative }
    }

    fn retire(&mut self) {
        self.raw_plot = None;
        self.pending = None;
        self.ack = None;
        self.retired = true;
        if let Some(survival) = self.survival.as_mut() { survival.retire(); }
    }
}

#[derive(Default)]
pub struct OfflineSession {
    pub phase: Phase,
    framing: FrameCodec,
    compression_negotiated: bool,
    catalog: RegistryCatalog,
    dimensions: Vec<Option<DimensionLayout>>,
    play_entry: Option<PlayEntry>,
    projection_policy: ProjectionPolicy,
    scene_updates: Vec<SceneUpdate>,
    // Validated post-Login world receipts are kept private until the first
    // authoritative pose anchors this dimension. Shares the ordinary cap.
    pre_pose_scene_updates: Vec<SceneUpdate>,
    position_revision: u64,
    respawn_correction: Option<RespawnCorrection>,
    player_load: PlayerLoad,
    interactions: InteractionAck,
    sandbox_wire: Option<SandboxWire>,
    fixture_mining: FixtureMining,
    chunk_pacer: Option<ChunkPacer>,
    play_bundle: PlayBundle,
    inventory: ClientInventory,
    server_hotbar_selection: Option<u8>,
    server_full_player_menu: bool,
    readonly_inventory: Option<ReadonlyInventory>,
    local_preview_inventory_optional: bool,
    local_preview_presence: Option<Presence>,
    local_preview_vitals: Option<crate::preview_vitals::Vitals>,
    inventory_swap: InventorySwap,
    fixture_craft: FixtureCraft,
    fixture_table: FixtureTableAcquisition,
    fixture_door: FixtureDoorUse,
    fixture_sidebar: Option<FixtureSidebar>,
    fixture_system_chat: Option<FixtureSystemChat>,
    fixture_pickup: bool,
    pickup_notice: Option<PickupNotice>,
    fixture_head_yaw: Option<Vec<(EntityLifetime, f32)>>,
    fixture_menu_unsafe: bool,
    player_status: StatusSnapshot,
    sounds: Vec<SoundCue>,
    entities: EntityCache,
    combat_observations: std::collections::VecDeque<CombatObservation>,
    velocity: std::collections::BTreeMap<i32, [f64; 3]>,
    entity_revision: u64,
    entity_snaps: std::collections::BTreeSet<i32>,
    scoped_entity_pose_pending: BTreeMap<i32, ScopedEntityPosePending>,
}

impl OfflineSession {
    /// Only the exact read-only Direct Local Preview binder may call this.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_local_preview_presence(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh || self.local_preview_presence.is_some() {
            return Err(SessionError::WrongPhase);
        }
        self.local_preview_presence = Some(Presence::default());
        Ok(())
    }

    pub(crate) fn local_preview_profile(&mut self, uuid: WireUuid) {
        if let Some(presence) = self.local_preview_presence.as_mut() { presence.local_profile(uuid); }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn local_preview_presence(&self) -> Option<Vec<(i32, String)>> {
        Some(self.local_preview_presence.as_ref()?.rows(|id| self.entities.generation(id)))
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn retire_local_preview_presence(&mut self) {
        self.local_preview_presence = None;
    }

    /// Dedicated synthetic Direct fixture. It never enables editable stacks.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_readonly_inventory(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh {
            return Err(SessionError::WrongPhase);
        }
        if self.readonly_inventory.is_some() || self.fixture_craft.status() != FixtureCraftStatus::Disarmed {
            return Err(SessionError::FixtureInventoryReadonly);
        }
        self.readonly_inventory = Some(ReadonlyInventory::default());
        Ok(())
    }

    /// Exact separately bound Local Sandbox route; no ordinary editable
    /// inventory or generic block action is authorized by this opt-in.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_sandbox_creative(&mut self) -> Result<(), SessionError> {
        self.arm_sandbox_wire(SandboxWire::default())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_sandbox_survival(&mut self) -> Result<(), SessionError> {
        self.arm_sandbox_wire(SandboxWire {
            survival: Some(SandboxSurvivalWire::default()), ..SandboxWire::default()
        })
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn arm_sandbox_wire(&mut self, scope: SandboxWire) -> Result<(), SessionError> {
        if self.sandbox_wire.is_some() || self.fixture_mining.enabled
            || !matches!(self.fixture_door, FixtureDoorUse::Disabled)
        {
            return Err(SessionError::FixtureInventoryReadonly);
        }
        self.arm_fixture_readonly_inventory()?;
        self.sandbox_wire = Some(scope);
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn sandbox_raw_plot(&self) -> Option<&RawPlot> {
        let scope = self.sandbox_wire.as_ref()?;
        (self.phase == Phase::Play && !scope.retired && !self.bundle_open() && self.player_load.anchor.is_some())
            .then_some(scope.raw_plot.as_ref())?
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn sandbox_creative_ready(&self) -> bool {
        self.phase == Phase::Play
            && !self.bundle_open()
            && self.player_status.mode == Some(GameMode::Creative)
            && self.sandbox_wire.as_ref().is_some_and(|scope| scope.survival.is_none())
            && self.player_load.anchor.is_some()
            && self.play_entry().is_some_and(|entry| entry.dimension == "minecraft:overworld"
                && entry.position.as_ref().is_some_and(|pose| pose.position.iter().all(|p| p.is_finite())
                    && (0.0..16.0).contains(&pose.position[0])
                    && (0.0..16.0).contains(&pose.position[2])))
            && self.sandbox_raw_plot().is_some()
            && self.readonly_inventory.as_ref().is_some_and(ReadonlyInventory::sandbox_creative_stone)
    }

    /// Exact accepted acknowledgement, never the boolean idle shortcut.
    /// Suppress receipt during bundle staging or after scope retirement.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn sandbox_creative_ack(&self) -> Option<u32> {
        let scope = self.sandbox_wire.as_ref()?;
        (self.phase == Phase::Play && !scope.retired && scope.survival.is_none() && !self.bundle_open())
            .then_some(scope.ack)?
    }

    /// Defense in depth after the browser route's trusted ray, occupancy,
    /// current renderer and one-use permit validation. Preflight and frame
    /// both native sends before reserving the exact connection sequence.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn encode_sandbox_creative(
        &mut self, hit: BlockHit, break_block: bool,
    ) -> Result<Option<(u32, Vec<u8>)>, SessionError> {
        use crate::block_registry::{AIR, STONE};
        if !self.sandbox_creative_ready() || !self.interactions.idle() || hit.inside_block
            || hit.world_border || hit.cursor.iter().any(|coord| !(0.0..=1.0).contains(coord))
        {
            return Ok(None);
        }
        let scope = self.sandbox_wire.as_ref().ok_or(SessionError::WrongPhase)?;
        let raw = scope.raw_plot.as_ref().ok_or(SessionError::WrongPhase)?;
        let BlockPosition { x, y, z } = hit.position;
        if scope.pending.is_some() || scope.issued >= 8 || raw.state([x, y, z]) != Some(STONE) {
            return Ok(None);
        }
        if break_block {
            if !(1..=2).contains(&y) { return Ok(None); }
        } else if hit.face != BlockFace::Up || !(0..=1).contains(&y)
            || raw.state([x, y + 1, z]) != Some(AIR)
        {
            return Ok(None);
        }

        let sequence = scope.issued + 1;
        let (id, payload) = if break_block {
            interactions::encode_dig(DigAction::Start, hit.position, hit.face, sequence)
        } else {
            interactions::encode_use_on_block(Hand::Main, hit, sequence)
        }.map_err(SessionError::Interaction)?;
        let mut bytes = self.framing.encode(id, &payload).map_err(SessionError::Framing)?;
        let (swing_id, swing) = interactions::encode_swing(Hand::Main);
        bytes.extend(self.framing.encode(swing_id, &swing).map_err(SessionError::Framing)?);
        if self.interactions.issue().map_err(SessionError::ActionAck)? != Some(sequence) {
            self.retire_sandbox_creative();
            return Err(SessionError::WrongPhase);
        }
        let scope = self.sandbox_wire.as_mut().ok_or(SessionError::WrongPhase)?;
        scope.issued = sequence;
        scope.pending = Some(sequence);
        scope.ack = None;
        Ok(Some((sequence, bytes)))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn sandbox_survival_ready(&self) -> bool {
        self.phase == Phase::Play
            && !self.bundle_open()
            && self.player_status.mode == Some(GameMode::Survival)
            && self.player_load.anchor.is_some()
            && self.sandbox_wire.as_ref().and_then(|scope| scope.survival.as_ref())
                .is_some_and(|mining| !mining.retired)
            && self.play_entry().is_some_and(|entry| entry.dimension == "minecraft:overworld"
                && entry.position.as_ref().is_some_and(|pose| self.sandbox_survival_feet(pose.position)))
            && self.sandbox_raw_plot().is_some()
            && self.readonly_inventory.as_ref().is_some_and(ReadonlyInventory::scoped_survival_empty_menu)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn sandbox_survival_feet(&self, [x, y, z]: [f64; 3]) -> bool {
        (2.0..=14.0).contains(&x) && (2.0..=14.0).contains(&z)
            && (0.998..=3.002).contains(&y)
    }

    /// Optional writes are permanently retired for that socket. The existing
    /// pose, ordinary motion/Leave and independent raw scene remain usable.
    pub(crate) fn retire_sandbox_survival(&mut self) {
        if let Some(survival) = self.sandbox_wire.as_mut().and_then(|scope| scope.survival.as_mut()) {
            survival.retire();
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn sandbox_survival_ack(&self) -> Option<(DigAction, u32)> {
        let scope = self.sandbox_wire.as_ref()?;
        let survival = scope.survival.as_ref()?;
        (self.phase == Phase::Play && !scope.retired && !survival.retired && !self.bundle_open())
            .then_some(survival.ack)?
    }

    /// Encode only a trusted, route-prechecked held dirt attempt. Admission
    /// and the paired accepted stage are defensive checks; the browser owns
    /// elapsed hold timing, continuity and actual renderer draw evidence.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn encode_sandbox_survival(
        &mut self, hit: BlockHit, stage: DigAction, grounded: bool,
    ) -> Result<Option<(u32, Vec<u8>)>, SessionError> {
        use crate::block_registry::{DIRT, STONE};
        if !grounded || !self.player_load.sent || !self.sandbox_survival_ready() || !self.interactions.idle()
            || hit.inside_block || hit.world_border
            || hit.cursor.iter().any(|coord| !(0.0..=1.0).contains(coord))
            || stage == DigAction::Abort
        {
            return Ok(None);
        }
        let scope = self.sandbox_wire.as_ref().ok_or(SessionError::WrongPhase)?;
        let raw = scope.raw_plot.as_ref().ok_or(SessionError::WrongPhase)?;
        let mining = scope.survival.as_ref().ok_or(SessionError::WrongPhase)?;
        let BlockPosition { x, y, z } = hit.position;
        let cell = [x, y, z];
        if scope.pending.is_some() || scope.issued >= 4 || !(1..=2).contains(&y)
            || raw.state(cell) != Some(DIRT) || raw.state([x, 0, z]) != Some(STONE)
            || mining.completed.contains(&Some(cell))
        {
            return Ok(None);
        }
        match stage {
            DigAction::Start if mining.active.is_none() => {},
            DigAction::Finish if mining.active.is_some_and(|attempt| attempt.cell == cell
                && attempt.face == hit.face && attempt.finish.is_none()
                && mining.ack == Some((DigAction::Start, attempt.start))) => {},
            _ => return Ok(None),
        }

        let sequence = scope.issued + 1;
        let (id, payload) = interactions::encode_dig(stage, hit.position, hit.face, sequence)
            .map_err(SessionError::Interaction)?;
        let mut bytes = self.framing.encode(id, &payload).map_err(SessionError::Framing)?;
        if stage == DigAction::Start {
            let (swing_id, swing) = interactions::encode_swing(Hand::Main);
            bytes.extend(self.framing.encode(swing_id, &swing).map_err(SessionError::Framing)?);
        }
        if self.interactions.issue().map_err(SessionError::ActionAck)? != Some(sequence) {
            self.retire_sandbox_survival();
            return Err(SessionError::WrongPhase);
        }
        let scope = self.sandbox_wire.as_mut().ok_or(SessionError::WrongPhase)?;
        let mining = scope.survival.as_mut().ok_or(SessionError::WrongPhase)?;
        match stage {
            DigAction::Start => mining.active = Some(SandboxSurvivalAttempt {
                cell, face: hit.face, start: sequence, finish: None, saw_air: false,
            }),
            DigAction::Finish => mining.active.as_mut().ok_or(SessionError::WrongPhase)?.finish = Some(sequence),
            DigAction::Abort => unreachable!(),
        }
        scope.issued = sequence;
        scope.pending = Some(sequence);
        scope.ack = None;
        mining.ack = None;
        Ok(Some((sequence, bytes)))
    }

    fn retire_sandbox_creative(&mut self) {
        if let Some(scope) = self.sandbox_wire.as_mut() { scope.retire(); }
    }

    /// Fixed Local Preview only. An unreadable inventory must not take
    /// away its independent read-only movement or enable the editable model.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_local_preview_inventory(&mut self) -> Result<(), SessionError> {
        self.arm_fixture_readonly_inventory()?;
        self.local_preview_inventory_optional = true;
        Ok(())
    }

    /// Complete player-menu contents and a valid explicit server-selected slot
    /// must both come from the current authority window.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn local_preview_inventory_view(&self) -> Option<inventory_wire::ReadonlyInventoryView> {
        if !self.local_preview_inventory_optional || self.phase != Phase::Play {
            return None;
        }
        self.readonly_inventory_view().filter(|view| view.selected_hotbar.is_some())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn readonly_inventory_view(&self) -> Option<inventory_wire::ReadonlyInventoryView> {
        self.readonly_inventory.as_ref()?.view()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn scoped_survival_hotbar_proof(&self) -> Option<(i32, u8)> {
        self.readonly_inventory.as_ref()?.scoped_survival_hotbar_proof()
    }

    pub(crate) fn disconnect_fixture_readonly_inventory(&mut self) {
        if let Some(inventory) = &mut self.readonly_inventory {
            inventory.clear();
        }
        // Never switch an already-armed session to a mutable inventory after
        // clearing data, even if a stale caller still owns a session handle.
    }

    fn require_editable_inventory(&self) -> Result<(), SessionError> {
        if self.readonly_inventory.is_some() {
            Err(SessionError::FixtureInventoryReadonly)
        } else {
            Ok(())
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_pickup(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh || self.fixture_pickup {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_pickup = true;
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn take_fixture_pickup(&mut self) -> Option<PickupNotice> {
        self.pickup_notice.take()
    }

    pub(crate) fn disconnect_fixture_pickup(&mut self) {
        self.fixture_pickup = false;
        self.pickup_notice = None;
    }

    /// Just the explicit Direct loopback presentation probe can retain these.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_head_yaw(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh || self.fixture_head_yaw.is_some() {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_head_yaw = Some(Vec::new());
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn take_fixture_head_yaw(&mut self) -> Vec<(EntityLifetime, f32)> {
        self.fixture_head_yaw
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub(crate) fn disconnect_fixture_head_yaw(&mut self) {
        self.fixture_head_yaw = None;
    }

    fn observe_fixture_head_yaw(&mut self, payload: &[u8]) -> Result<(), SessionError> {
        let (id, yaw) = entity_wire::decode_head_yaw(payload).map_err(SessionError::EntityWire)?;
        let Some(generation) = self.entities.generation(id) else {
            return Ok(());
        };
        let Some(notices) = self.fixture_head_yaw.as_mut() else {
            return Ok(());
        };
        let notice = (EntityLifetime { id, generation }, yaw);
        // Each packet can only update one tracked ID. Coalesce repeats and
        // cap the lifetime observations accumulated within a complete bundle.
        if let Some(previous) = notices.iter_mut().find(|(life, _)| life.id == id) {
            *previous = notice;
        } else if notices.len() < 64 {
            notices.push(notice);
        }
        Ok(())
    }

    fn observe_fixture_pickup(&mut self, payload: &[u8]) -> Result<(), SessionError> {
        let take = gameplay_notice_wire::decode_take_item(payload)
            .map_err(|error| SessionError::Play(PlayError::GameplayNotice(error)))?;
        if take.amount == 0 || take.item == take.collector || self.pickup_notice.is_some() {
            return Ok(());
        }
        let Some(item) = self.entities.generation(take.item) else { return Ok(()) };
        let Some(collector) = self.entities.generation(take.collector) else { return Ok(()) };
        if self.entities.get(take.item).is_none_or(|item| item.kind != crate::entity_registry::ITEM) {
            return Ok(());
        }
        self.pickup_notice = Some(PickupNotice {
            item: EntityLifetime { id: take.item, generation: item },
            collector: EntityLifetime { id: take.collector, generation: collector },
        });
        Ok(())
    }

    /// Only the explicitly opted-in synthetic Direct probe calls this while
    /// fresh. Other transports continue to validate and discard receipts.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_sidebar(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh || self.fixture_sidebar.is_some() {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_sidebar = Some(FixtureSidebar::default());
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_sidebar_revision(&self) -> Option<u64> {
        self.fixture_sidebar.as_ref().map(|sidebar| sidebar.revision)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_sidebar_view(&self) -> Option<scoreboard_wire::SidebarView<'_>> {
        self.fixture_sidebar.as_ref()?.model.view()
    }

    pub(crate) fn disconnect_fixture_sidebar(&mut self) {
        self.fixture_sidebar = None;
    }

    fn reset_fixture_sidebar(&mut self) {
        if let Some(sidebar) = self.fixture_sidebar.as_mut() {
            sidebar.model.clear();
            sidebar.revision = sidebar.revision.wrapping_add(1);
        }
    }

    /// Explicitly opted-in synthetic Direct preview only; not player chat.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_system_chat(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh || self.fixture_system_chat.is_some() {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_system_chat = Some(FixtureSystemChat::default());
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_chat_snapshot(&self) -> Option<FixtureChatSnapshot<'_>> {
        let chat = self.fixture_system_chat.as_ref()?;
        Some(FixtureChatSnapshot {
            revision: chat.revision,
            lines: &chat.lines,
            overlay: chat.overlay.as_deref(),
        })
    }

    pub(crate) fn disconnect_fixture_system_chat(&mut self) {
        self.fixture_system_chat = None;
    }

    fn reset_fixture_system_chat(&mut self) {
        if let Some(chat) = self.fixture_system_chat.as_mut() {
            chat.reset();
        }
    }

    /// Controlled synthetic preview only; choose the block projection before
    /// beginning the protocol so initial chunks and corrections agree.
    pub fn set_fixture_projection(&mut self, policy: ProjectionPolicy) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh {
            return Err(SessionError::WrongPhase);
        }
        self.projection_policy = policy;
        Ok(())
    }

    /// Ordered identifiers received in this exchange, not installed game data.
    pub fn catalog(&self) -> &RegistryCatalog {
        &self.catalog
    }

    /// Numeric dimension-type IDs index the server's original registry order.
    pub fn dimension_layout(&self, id: i32) -> Option<DimensionLayout> {
        self.dimensions
            .get(usize::try_from(id).ok()?)
            .copied()
            .flatten()
    }

    /// Call after sending the Configuration Finished acknowledgement.
    pub fn enter_play(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::ConfigurationFinished {
            return Err(SessionError::WrongPhase);
        }
        self.chunk_pacer = Some(ChunkPacer::new(4.0).map_err(SessionError::ChunkFlow)?);
        self.phase = Phase::AwaitingPlayLogin;
        Ok(())
    }

    pub fn play_entry(&self) -> Option<&PlayEntry> {
        self.play_entry.as_ref()
    }

    fn begin_player_load(&mut self) {
        let mut current = NEXT_PLAYER_LOAD.load(Ordering::Relaxed);
        let generation = loop {
            let Some(next) = current.checked_add(1) else { break None };
            match NEXT_PLAYER_LOAD.compare_exchange_weak(
                current, next, Ordering::Relaxed, Ordering::Relaxed,
            ) {
                Ok(_) => break Some(current),
                Err(actual) => current = actual,
            }
        };
        self.player_load = PlayerLoad { generation, ..PlayerLoad::default() };
    }

    /// Readiness request for the exact current feet section, not a receipt that
    /// it has been compiled. Only the mesh compiler may return this token
    /// after successfully compiling that section in this load generation.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn player_load_request(&self) -> Option<PlayerLoadRequest> {
        if self.phase != Phase::Play
            || self.play_bundle.is_open()
            || !self.player_load.chunks_announced
            || self.player_load.sent
        {
            return None;
        }
        let entry = self.play_entry()?;
        let [x, y, z] = self.player_load.anchor?;
        let block = |coordinate: f64| {
            let floor = coordinate.floor();
            (floor.is_finite() && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&floor))
                .then(|| floor as i32)
        };
        let feet_y = block(y)?;
        entry.layout.section_index(feet_y)?;
        Some(PlayerLoadRequest {
            generation: self.player_load.generation?,
            section: [block(x)?.div_euclid(16), feet_y.div_euclid(16), block(z)?.div_euclid(16)],
        })
    }

    /// Consumes one trusted compiler proof after rechecking the current Play
    /// phase, load generation, reason 13, and feet section. Returns frame
    /// bytes for the active transport or an empty no-op for a stale proof.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn encode_player_loaded(
        &mut self,
        proof: PlayerLoadRequest,
    ) -> Result<Vec<u8>, SessionError> {
        if self.player_load_request() != Some(proof) {
            return Ok(Vec::new());
        }
        let output = self.framing.encode(play::SERVERBOUND_PLAYER_LOADED, &[])
            .map_err(SessionError::Framing)?;
        // At-most-once even if the caller queues the frame awaiting Wisp
        // credit. The transport owns terminal failures; this is not a retry.
        self.player_load.sent = true;
        Ok(output)
    }

    pub fn take_scene_updates(&mut self) -> Vec<SceneUpdate> {
        std::mem::take(&mut self.scene_updates)
    }

    fn queue_scene(&mut self, update: SceneUpdate) -> Result<(), SessionError> {
        if self.scene_updates.len() + self.pre_pose_scene_updates.len() >= MAX_PENDING_SCENE_EVENTS
            || (matches!(update, SceneUpdate::Column(..))
                && self
                    .scene_updates
                    .iter()
                    .chain(self.pre_pose_scene_updates.iter())
                    .filter(|e| matches!(e, SceneUpdate::Column(..)))
                    .count()
                    >= MAX_PENDING_SCENE_COLUMNS)
        {
            return Err(SessionError::SceneUpdateLimit);
        }
        if let FixtureDoorUse::Pending(attempt) = &mut self.fixture_door {
            let still_scoped = match &update {
                SceneUpdate::Blocks(changes) => attempt.observe_blocks(changes),
                SceneUpdate::Column(chunk, _) => attempt.column() != chunk.column,
                SceneUpdate::Unload(column) => attempt.column() != *column,
                SceneUpdate::Reset => false,
                SceneUpdate::Light(_) => true,
            };
            if !still_scoped {
                self.fixture_door = FixtureDoorUse::Terminal;
            }
        }
        if let Some(scope) = self.sandbox_wire.as_mut().filter(|scope| !scope.retired) {
            match &update {
                SceneUpdate::Blocks(changes) => {
                    if let Some(plot) = scope.raw_plot.as_mut() {
                        for change in changes {
                            let cell = [change.x, change.y, change.z];
                            if let (Some(mining), Some(before)) = (scope.survival.as_mut(), plot.state(cell)) {
                                mining.observe(cell, before, change.state_id);
                            }
                            plot.observe(cell, change.state_id);
                        }
                        if let Some(mining) = scope.survival.as_mut() {
                            mining.complete_if_proven();
                        }
                    }
                }
                SceneUpdate::Unload([0, 0]) | SceneUpdate::Reset => scope.retire(),
                _ => {}
            }
        }
        if !matches!(update, SceneUpdate::Reset)
            && self.play_entry.as_ref().is_some_and(|entry| entry.position.is_none())
        {
            self.pre_pose_scene_updates.push(update);
        } else {
            self.scene_updates.push(update);
        }
        Ok(())
    }

    /// A scoped bridge must first own the one exact action it issued.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn fixture_block_action_acknowledged(&self) -> bool {
        self.interactions.idle()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn fixture_pending_action_sequence(&self) -> Option<u32> {
        self.interactions.pending()
    }

    pub fn position_revision(&self) -> u64 {
        self.position_revision
    }

    pub fn encode_and_record_movement(
        &mut self,
        motion: Movement,
    ) -> Result<Vec<u8>, SessionError> {
        let bytes = self.encode_play_movement(motion)?;
        if let Some(player) = self
            .play_entry
            .as_mut()
            .and_then(|entry| entry.position.as_mut())
        {
            match motion.change {
                MovementChange::Position(position) => player.position = position,
                MovementChange::PositionRotation(position, rotation) => {
                    player.position = position;
                    player.rotation = rotation;
                }
                MovementChange::Rotation(rotation) => player.rotation = rotation,
                MovementChange::StatusOnly => {}
            }
        }
        Ok(bytes)
    }

    pub fn entities(&self) -> &EntityCache {
        &self.entities
    }

    /// Drain observations for identities that still belong to this Play world.
    /// Unknown victims are never queued. New packets overwrite the oldest
    /// observations at the fixture cap; no game state is predicted from them.
    pub fn take_combat_observations(&mut self) -> Vec<CombatObservation> {
        let pending = std::mem::take(&mut self.combat_observations);
        if self.phase != Phase::Play {
            return Vec::new();
        }
        pending.into_iter().filter(|observation| match observation.victim {
            CombatVictim::LocalPlayer(id) =>
                self.play_entry.as_ref().is_some_and(|entry| entry.player_id == id),
            CombatVictim::RemoteEntity { id, generation } =>
                self.entities.generation(id) == Some(generation),
        }).collect()
    }

    /// Discard undrained observations on an external transport teardown.
    pub fn discard_combat_observations(&mut self) {
        self.combat_observations.clear();
    }

    fn observe_combat(&mut self, packet: &Packet) -> Result<(), SessionError> {
        let packet = entity_combat_wire::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::CombatWire)?;
        let id = packet.victim_id();
        let victim = if self.play_entry.as_ref().is_some_and(|entry| entry.player_id == id) {
            CombatVictim::LocalPlayer(id)
        } else if let Some(generation) = self.entities.generation(id) {
            CombatVictim::RemoteEntity { id, generation }
        } else {
            return Ok(());
        };
        if self.combat_observations.len() >= MAX_COMBAT_OBSERVATIONS {
            self.combat_observations.pop_front();
        }
        self.combat_observations.push_back(CombatObservation { victim, packet });
        Ok(())
    }

    /// Presentation hint for explicit teleports in this dispatch. Gameplay
    /// continues to read authoritative entity coordinates regardless.
    pub fn take_entity_snaps(&mut self) -> std::collections::BTreeSet<i32> {
        std::mem::take(&mut self.entity_snaps)
    }

    /// Consume presentation hints only after the committed dispatch. The bridge
    /// must still use the complete authoritative set, including removals.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn take_scoped_entity_pose_hints(
        &mut self,
    ) -> BTreeMap<i32, (u64, ScopedEntityPoseHint)> {
        std::mem::take(&mut self.scoped_entity_pose_pending)
            .into_iter().map(|(id, entry)| (id, (entry.generation, entry.hint))).collect()
    }

    /// Only existing validated cache entries get a hint; removing an entry
    /// removes its pending hint, so storage is bounded by the cache itself.
    fn note_scoped_entity_pose(
        &mut self,
        id: i32,
        from: [f64; 3],
        to: [f64; 3],
        eligible_relative: bool,
    ) {
        let Some(generation) = self.entities.generation(id) else { return };
        let entry = self.scoped_entity_pose_pending.entry(id).or_insert(ScopedEntityPosePending {
            generation, hint: ScopedEntityPoseHint::Relative, origin: from,
        });
        if entry.generation != generation {
            *entry = ScopedEntityPosePending {
                generation, hint: ScopedEntityPoseHint::Snap, origin: from,
            };
        }
        // Never coalesce across a discontinuity, or accumulate many individually
        // small relative moves into one large presentation blend.
        if !eligible_relative
            || !scoped_entity_blend_distance(from, to)
            || !scoped_entity_blend_distance(entry.origin, to)
        {
            entry.hint = ScopedEntityPoseHint::Snap;
        }
    }

    pub fn entity_revision(&self) -> u64 {
        self.entity_revision
    }

    pub fn encode_entity_action(
        &self,
        id: i32,
        relative_hit: [f64; 3],
        attack: bool,
    ) -> Result<Vec<u8>, SessionError> {
        if self.readonly_inventory.is_some() {
            return Ok(Vec::new());
        }
        if self.phase != Phase::Play || self.entities.get(id).is_none() {
            return Ok(Vec::new());
        }
        let (opcode, payload) = if attack {
            entity_interaction::encode_attack(id)
        } else {
            entity_interaction::encode_interact(id, Hand::Main, relative_hit, false)
        }
        .map_err(SessionError::EntityInteraction)?;
        let mut bytes = self
            .framing
            .encode(opcode, &payload)
            .map_err(SessionError::Framing)?;
        let (swing, data) = interactions::encode_swing(Hand::Main);
        bytes.extend(
            self.framing
                .encode(swing, &data)
                .map_err(SessionError::Framing)?,
        );
        Ok(bytes)
    }

    pub fn take_sounds(&mut self) -> Vec<SoundCue> {
        std::mem::take(&mut self.sounds)
    }

    fn step_sound(&mut self, packet: &Packet) -> Result<Vec<u8>, SessionError> {
        let sound = world_sounds::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::Sound)?;
        let (kind, range) = match sound.sound {
            SoundHolder::Registry(index) => (sound_event(index as i32), 16.0),
            SoundHolder::Direct {
                identifier,
                fixed_range,
            } => (
                sound_event_by_identifier(identifier),
                fixed_range.unwrap_or(16.0).clamp(0.25, 48.0),
            ),
        };
        let position = match sound.emitter {
            SoundEmitter::Entity { id } => self.entities.get(id).map(|entity| entity.position),
            position => position.world_position(),
        };
        if let Some((sample, position)) = kind
            .and_then(|kind| kind.identifier())
            .and_then(sound_preview::cue_for_key)
            .zip(position)
        {
            if self.sounds.len() < 32 {
                self.sounds.push(SoundCue {
                    sample,
                    position,
                    volume: sound.volume,
                    pitch: sound.pitch,
                    range,
                });
            }
        }
        Ok(Vec::new())
    }

    /// A scoped fresh-receipt ledger, independent from retained gameplay status.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_local_preview_vitals(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh || self.local_preview_vitals.is_some() {
            return Err(SessionError::WrongPhase);
        }
        self.local_preview_vitals = Some(crate::preview_vitals::Vitals::default());
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn retire_local_preview_vitals(&mut self) {
        self.local_preview_vitals = None;
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn local_preview_vitals(&self) -> Option<crate::preview_vitals::Vitals> {
        self.local_preview_vitals
    }

    pub fn status_snapshot(&self) -> StatusSnapshot {
        self.player_status
    }

    pub fn hotbar(&self) -> HotbarSnapshot {
        HotbarSnapshot {
            selected: self.inventory.selected_slot(),
            slots: *self.inventory.slots(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn scoped_placement_has_authoritative_hotbar(&self) -> bool {
        self.server_full_player_menu && self.server_hotbar_selection == Some(0)
            && self.inventory.selected_slot() == 0
    }

    /// Only the explicitly authorized synthetic crafting preview enables
    /// its one recipe. Standard Java and direct sessions remain disarmed.
    pub fn arm_fixture_craft(&mut self) -> Result<(), SessionError> {
        self.arm_craft(FixtureCraftAuthorization::LoopbackOakPlanks)
    }

    /// Explicitly opt in to one authoritative result pickup in the Direct fixture.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_craft_pickup(&mut self) -> Result<(), SessionError> {
        self.arm_craft(FixtureCraftAuthorization::LoopbackOakPlanksWithPickup)
    }

    /// Enable the one-shot aimed-table path, not the legacy unsolicited menu path.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_table_acquisition(&mut self) -> Result<(), SessionError> {
        self.arm_craft(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithPickup)?;
        self.fixture_table = FixtureTableAcquisition::Available;
        Ok(())
    }

    /// Separate owned crafting experiment; the ordinary one-pickup profile
    /// never inherits permission to change an additional storage slot.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_table_with_storage_and_close(&mut self) -> Result<(), SessionError> {
        self.arm_craft(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithStorageAndClose)?;
        self.fixture_table = FixtureTableAcquisition::Available;
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_table_with_advertised_recipe(&mut self) -> Result<(), SessionError> {
        self.arm_craft(FixtureCraftAuthorization::AimedLoopbackOakPlanksWithAdvertisedRecipe)?;
        self.fixture_table = FixtureTableAcquisition::Available;
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_table_can_request(&self) -> bool {
        self.phase == Phase::Play
            && self.fixture_table == FixtureTableAcquisition::Available
            && self.fixture_craft.status() == FixtureCraftStatus::WaitingForMenu
            && !self.bundle_open()
            && self.player_load.anchor.is_some()
            && self.readonly_inventory.is_none()
            && !self.fixture_menu_unsafe
            && self.fixture_mining.menu_snapshot_seen
            && self.inventory.held().is_none()
            && self.interactions.idle()
    }

    /// Browser must supply a trusted aimed hit on the exact resident dry
    /// crafting table, with range/occlusion already checked against its scene.
    /// Issue one USE_ITEM_ON and no swing or speculative menu mutation.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn encode_fixture_table_use(
        &mut self,
        hit: BlockHit,
        raw_state: u32,
    ) -> Result<Vec<u8>, SessionError> {
        if !self.fixture_table_can_request()
            || raw_state != crate::block_registry::CRAFTING_TABLE_STATE
            || hit.inside_block
            || hit.world_border
        {
            return Ok(Vec::new());
        }
        let (id, mut payload) = interactions::encode_use_on_block(Hand::Main, hit, 0)
            .map_err(SessionError::Interaction)?;
        let Some(sequence) = self.interactions.issue().map_err(SessionError::ActionAck)? else {
            return Ok(Vec::new());
        };
        payload.pop(); // placeholder sequence zero occupies exactly one byte
        crate::protocol::encode_varint(sequence as i32, &mut payload);
        let bytes = self.framing.encode(id, &payload).map_err(SessionError::Framing)?;
        self.fixture_table = FixtureTableAcquisition::Pending;
        Ok(bytes)
    }

    fn invalidate_fixture_table_wait(&mut self) {
        if matches!(
            self.fixture_table,
            FixtureTableAcquisition::Available | FixtureTableAcquisition::Pending
        ) {
            self.fixture_table = FixtureTableAcquisition::Terminal;
            self.fixture_craft.invalidate();
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_door_use(&mut self) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Fresh || !matches!(self.fixture_door, FixtureDoorUse::Disabled) {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_door = FixtureDoorUse::Available(DoorHandSource::LegacyEditable);
        Ok(())
    }

    /// Only the named Direct door profile opts into this exact combination.
    /// Prevalidate all components so a rejected arm leaves none armed.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn arm_fixture_door_use_readonly_chat(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh
            || !matches!(self.fixture_door, FixtureDoorUse::Disabled)
            || self.fixture_system_chat.is_some()
            || self.fixture_sidebar.is_some()
            || self.fixture_pickup
            || self.fixture_head_yaw.is_some()
            || self.fixture_mining.enabled
        {
            return Err(SessionError::WrongPhase);
        }
        self.arm_fixture_readonly_inventory()?;
        self.fixture_system_chat = Some(FixtureSystemChat::default());
        self.fixture_door = FixtureDoorUse::Available(DoorHandSource::VerifiedReadonly);
        Ok(())
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_door_use_ready(&self) -> bool {
        let empty = match self.fixture_door {
            FixtureDoorUse::Available(DoorHandSource::LegacyEditable) => {
                self.readonly_inventory.is_none()
                    && self.fixture_mining.menu_snapshot_seen
                    && self.inventory.held().is_none()
            }
            FixtureDoorUse::Available(DoorHandSource::VerifiedReadonly) => self
                .readonly_inventory
                .as_ref()
                .is_some_and(ReadonlyInventory::verified_selected_empty),
            _ => false,
        };
        self.phase == Phase::Play
            && !self.bundle_open()
            && self.player_load.anchor.is_some()
            && self.scene_updates.is_empty()
            && !self.fixture_menu_unsafe
            && empty
            && self.interactions.idle()
    }

    /// A fresh trusted Direct fixture click supplies the verified resident pair
    /// through the scene's current checked lookup, not through guessed state.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn encode_fixture_door_use(
        &mut self,
        hit: BlockHit,
        pair: crate::block_registry::ClosedOakDoorPair,
    ) -> Result<Vec<u8>, SessionError> {
        let lower = pair.lower();
        let upper = pair.upper();
        if !self.fixture_door_use_ready()
            || [hit.position.x, hit.position.y, hit.position.z] != pair.clicked()
            || !self.play_entry().is_some_and(|entry| {
                entry.layout.section_index(lower[1]).is_some()
                    && entry.layout.section_index(upper[1]).is_some()
            })
            || hit.inside_block
            || hit.world_border
        {
            return Ok(Vec::new());
        }
        let (id, mut payload) = interactions::encode_use_on_block(Hand::Main, hit, 0)
            .map_err(SessionError::Interaction)?;
        let Some(sequence) = self.interactions.issue().map_err(SessionError::ActionAck)? else {
            return Ok(Vec::new());
        };
        payload.pop(); // exact zero placeholder width
        crate::protocol::encode_varint(sequence as i32, &mut payload);
        let bytes = self.framing.encode(id, &payload).map_err(SessionError::Framing)?;
        self.fixture_door = FixtureDoorUse::Pending(DoorUseAttempt {
            lower: BlockPosition { x: lower[0], y: lower[1], z: lower[2] },
            sequence,
            acknowledged: false,
            open: [false, false],
        });
        Ok(bytes)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_door_open_proof(&self) -> Option<BlockPosition> {
        if self.phase != Phase::Play || self.bundle_open() {
            return None;
        }
        match &self.fixture_door {
            FixtureDoorUse::Pending(attempt) if attempt.acknowledged && attempt.open == [true, true] =>
                Some(attempt.lower),
            _ => None,
        }
    }

    fn arm_craft(&mut self, authorization: FixtureCraftAuthorization) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Fresh {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_craft
            .arm(authorization)
            .map_err(SessionError::FixtureCraft)
    }

    pub fn fixture_craft(&self) -> &FixtureCraft {
        &self.fixture_craft
    }

    pub fn disconnect_fixture_craft(&mut self) {
        self.invalidate_fixture_table_wait();
        self.fixture_craft.disconnect();
    }

    fn disconnect_active_fixture_craft(&mut self) {
        if self.fixture_craft.status() != FixtureCraftStatus::Disarmed {
            self.disconnect_fixture_craft();
        }
    }

    pub fn fill_fixture_recipe(&mut self) -> Result<Vec<u8>, SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play || self.bundle_open() {
            return Err(SessionError::WrongPhase);
        }
        let (id, payload) = self
            .fixture_craft
            .prepare_fill()
            .map_err(SessionError::FixtureCraft)?;
        match self.framing.encode(id, &payload) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.fixture_craft.invalidate();
                Err(SessionError::Framing(error))
            }
        }
    }

    /// Read-only preflight. Reject an in-flight bundle even though the
    /// previous committed snapshot remains visible until its delimiter.
    pub fn check_fixture_craft_pickup(&self) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play || self.bundle_open() {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_craft.check_pickup().map_err(SessionError::FixtureCraft)
    }

    /// One explicitly armed result click, unconfirmed until a newer full
    /// authoritative snapshot. Never retry or force a resync.
    pub fn pickup_fixture_craft_output(&mut self) -> Result<Vec<u8>, SessionError> {
        self.check_fixture_craft_pickup()?;
        let (id, payload) = self
            .fixture_craft
            .prepare_pickup()
            .map_err(SessionError::FixtureCraft)?;
        match self.framing.encode(id, &payload) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.fixture_craft.invalidate();
                Err(SessionError::Framing(error))
            }
        }
    }

    /// Only the fixed empty slot in the separately armed, current table.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn check_fixture_craft_storage(&self) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play || self.bundle_open() {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_craft.storage_preflight(11).map(|_| ())
            .ok_or(SessionError::FixtureCraft(FixtureCraftError::NotReady))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn store_fixture_craft_output(&mut self) -> Result<Vec<u8>, SessionError> {
        self.check_fixture_craft_storage()?;
        let (id, payload) = self.fixture_craft.prepare_storage(11).map_err(SessionError::FixtureCraft)?;
        match self.framing.encode(id, &payload) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.fixture_craft.invalidate();
                Err(SessionError::Framing(error))
            }
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn check_fixture_craft_storage_close(&self) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play || self.bundle_open() {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_craft.storage_close_preflight().map(|_| ())
            .ok_or(SessionError::FixtureCraft(FixtureCraftError::NotReady))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn close_fixture_craft_storage(&mut self) -> Result<Vec<u8>, SessionError> {
        self.check_fixture_craft_storage_close()?;
        let (id, payload) = self.fixture_craft.prepare_storage_close().map_err(SessionError::FixtureCraft)?;
        match self.framing.encode(id, &payload) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.fixture_craft.invalidate();
                Err(SessionError::Framing(error))
            }
        }
    }

    /// Arm a controlled loopback fixture whose active window is known to be
    /// the player menu. Never called implicitly by login or a menu-0 packet.
    /// Call after initial spawn and before the fixture's full menu snapshot.
    pub fn enable_fixture_inventory_swaps(&mut self) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play || self.play_entry().and_then(|entry| entry.position).is_none()
        {
            return Err(SessionError::WrongPhase);
        }
        if self.fixture_menu_unsafe {
            return Err(SessionError::FixtureMenuUnsafe);
        }
        self.inventory_swap.set_player_menu_active(true);
        Ok(())
    }

    /// Fail closed after a foreign screen, respawn, or uncertain fixture write.
    pub fn disable_fixture_inventory_swaps(&mut self) {
        self.fixture_menu_unsafe = true;
        self.inventory_swap.set_player_menu_active(false);
    }

    pub fn fixture_inventory_swap_pending(&self) -> bool {
        self.phase == Phase::Play && self.inventory_swap.waiting_for_snapshot()
    }

    /// Read-only state for the opt-in browser fixture button. It doesn't
    /// produce a transmitted packet or predict any visible inventory change.
    pub fn check_fixture_hotbar_swap(
        &self,
        source_menu_slot: i16,
        hotbar_button: u8,
    ) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play {
            return Err(SessionError::WrongPhase);
        }
        if self.fixture_menu_unsafe {
            return Err(SessionError::FixtureMenuUnsafe);
        }
        let invalid_click = |error| SessionError::InventorySwap(InventorySwapError::Click(error));
        let source = PlayerMenuSlot::try_from(source_menu_slot).map_err(invalid_click)?;
        let button = HotbarButton::try_from(hotbar_button).map_err(invalid_click)?;
        self.inventory_swap
            .check_swap(source, button)
            .map_err(SessionError::InventorySwap)
    }

    /// Emit exactly one framed fixture click. An independent, newer full
    /// server snapshot, not the predicted click, supplies subsequent stacks.
    pub fn swap_fixture_hotbar(
        &mut self,
        source_menu_slot: i16,
        hotbar_button: u8,
    ) -> Result<Vec<u8>, SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Play {
            return Err(SessionError::WrongPhase);
        }
        if self.fixture_menu_unsafe {
            return Err(SessionError::FixtureMenuUnsafe);
        }
        let invalid_click = |error| SessionError::InventorySwap(InventorySwapError::Click(error));
        let source = PlayerMenuSlot::try_from(source_menu_slot).map_err(invalid_click)?;
        let button = HotbarButton::try_from(hotbar_button).map_err(invalid_click)?;
        let (id, payload) = self
            .inventory_swap
            .prepare_swap(source, button)
            .map_err(SessionError::InventorySwap)?;
        match self.framing.encode(id, &payload) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.disable_fixture_inventory_swaps();
                Err(SessionError::Framing(error))
            }
        }
    }

    pub fn select_hotbar(&mut self, slot: u8) -> Result<Vec<u8>, SessionError> {
        if self.readonly_inventory.is_some() {
            return Ok(Vec::new());
        }
        if self.phase != Phase::Play {
            return Err(SessionError::WrongPhase);
        }
        let (id, payload) =
            inventory_wire::encode_select_hotbar(slot).map_err(SessionError::InventoryWire)?;
        if !self
            .inventory
            .select(slot as usize)
            .map_err(SessionError::InventoryState)?
        {
            return Ok(Vec::new());
        }
        self.interrupt_fixture_mining_if_ineligible();
        self.framing
            .encode(id, &payload)
            .map_err(SessionError::Framing)
    }

    fn apply_inventory_packet(&mut self, id: i32, bytes: &[u8], direct: bool) -> Result<(), SessionError> {
        if self.sandbox_wire.is_some()
            && matches!(id, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT | inventory_wire::CLIENTBOUND_CONTAINER_SLOT)
            && decode_varint(bytes).is_ok_and(|(menu, _)| menu > 0)
        {
            self.retire_sandbox_creative();
        }
        if self.sandbox_wire.as_ref().is_some_and(|scope| scope.survival.is_some())
            && !ReadonlyInventory::sandbox_survival_receipt(id, bytes)
        {
            self.retire_sandbox_survival();
        }
        if let Some(inventory) = self.readonly_inventory.as_mut() {
            if !self.fixture_mining.readonly_authority {
                let result = inventory.observe(id, bytes);
                if result.is_err() && (self.local_preview_inventory_optional || self.sandbox_wire.is_some()) && direct
                    // These recognized inventory packets have one-byte IDs.
                    // The transport has already enforced the frame boundary;
                    // never turn its limits or an unrelated packet into an optional error.
                    && bytes.len() < crate::direct_transport::MAX_MESSAGE_BYTES
                {
                    inventory.clear();
                    self.retire_sandbox_creative();
                    return Ok(());
                }
                return result.map_err(SessionError::ReadonlyInventory);
            }
            let receipt = inventory.observe_for_mining(id, bytes)
                .map_err(SessionError::ReadonlyInventory)?
                .map(|receipt| MiningHandEvidence::from(receipt.hand));
            let current = self.fixture_mining_observed_hand();
            if let Some(fence) = self.fixture_mining.wear_fence.as_mut() {
                let expected = fence.before.damage.checked_add(1);
                // An explicit same-slot replacement, jump or rollback is not
                // coherent one-use wear, even if it later returns to +1.
                fence.contradicted |= current.is_some_and(|observed| {
                    observed.slot == fence.before.slot
                        && (observed.hand != fence.before.hand
                            || (observed.damage != fence.before.damage
                                && Some(observed.damage) != expected)
                            || (fence.updated.is_some() && observed.damage == fence.before.damage))
                });
                if fence.updated != current {
                    fence.updated = None;
                }
                if let Some(receipt) = receipt.filter(|receipt| {
                    !fence.contradicted && Some(*receipt) == current
                        && receipt.slot == fence.before.slot
                        && receipt.hand == fence.before.hand
                        && Some(receipt.damage) == expected
                }) {
                    fence.updated = Some(receipt);
                }
            }
            self.interrupt_fixture_mining_if_ineligible();
            return Ok(());
        }
        let packet = inventory_wire::decode_clientbound(id, bytes).map_err(|error| {
            self.disable_fixture_inventory_swaps();
            self.fixture_craft.invalidate();
            SessionError::InventoryWire(error)
        })?;
        if matches!(
            &packet,
            InventoryPacket::Content { container_id, .. } | InventoryPacket::Slot { container_id, .. }
                if *container_id > 0
        ) {
            self.disable_fixture_inventory_swaps();
            self.invalidate_fixture_table_wait();
        }
        let _ = self.fixture_craft.observe_inventory(&packet);
        self.inventory_swap
            .apply_packet(&packet)
            .map_err(SessionError::InventorySwap)?;
        match packet {
            InventoryPacket::Content {
                container_id: 0,
                state_id,
                slots,
                ..
            } => {
                let board = slots.get(36..45).ok_or(SessionError::WrongPhase)?;
                self.inventory
                    .replace_container(state_id, board)
                    .map_err(SessionError::InventoryState)?;
                self.fixture_mining.menu_snapshot_seen = slots.len() == 46;
                self.server_full_player_menu = slots.len() == 46;
            }
            InventoryPacket::Slot {
                container_id: 0,
                state_id,
                slot,
                stack,
            } if (36..=44).contains(&slot) => {
                self.inventory
                    .set_slot(state_id, (slot - 36) as usize, stack)
                    .map_err(SessionError::InventoryState)?;
            }
            InventoryPacket::HeldSlot(slot) => {
                self.inventory
                    .select(slot as usize)
                    .map_err(SessionError::InventoryState)?;
                self.server_hotbar_selection = Some(slot);
            }
            InventoryPacket::PlayerInventory { slot, stack } if (0..=8).contains(&slot) => {
                self.inventory
                    .set_player_slot(slot as usize, stack)
                    .map_err(SessionError::InventoryState)?;
            }
            _ => {}
        }
        self.interrupt_fixture_mining_if_ineligible();
        Ok(())
    }

    /// Arm only from the dedicated synthetic Direct route before it starts.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn enable_fixture_mining(&mut self) -> Result<(), SessionError> {
        self.require_editable_inventory()?;
        if self.phase != Phase::Fresh || self.fixture_mining.enabled {
            return Err(SessionError::WrongPhase);
        }
        self.fixture_mining.enabled = true;
        Ok(())
    }

    /// Dedicated read-only Direct mining profile. All ordinary editable
    /// inventory writes remain blocked; only the existing scoped dig intent
    /// path can consume this raw, explicitly selected hand authority.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn enable_fixture_mining_readonly(&mut self) -> Result<(), SessionError> {
        if self.phase != Phase::Fresh
            || self.fixture_mining.enabled
            || !matches!(self.fixture_door, FixtureDoorUse::Disabled)
        {
            return Err(SessionError::WrongPhase);
        }
        self.arm_fixture_readonly_inventory()?;
        self.fixture_mining.enabled = true;
        self.fixture_mining.readonly_authority = true;
        Ok(())
    }

    fn clear_fixture_mining_world(&mut self) {
        self.fixture_mining.active = None;
        self.fixture_mining.menu_snapshot_seen = false;
        self.fixture_mining.wear_fence = None;
        // Do not touch connection-wide interaction sequences or pending ACKs.
    }

    fn fixture_mining_observed_hand(&self) -> Option<MiningHandEvidence> {
        if !self.fixture_mining.enabled {
            return None;
        }
        if self.fixture_mining.readonly_authority {
            return self.readonly_inventory.as_ref()?.verified_mining_hand().map(Into::into);
        }
        if !self.fixture_mining.menu_snapshot_seen || self.readonly_inventory.is_some() {
            return None;
        }
        // Legacy editable fixture supports only its original component-free stacks.
        let hand = match self.inventory.held() {
            None => FixtureMiningHand::Empty,
            Some(ItemStack { item_id: 941, count: 1 }) => FixtureMiningHand::WoodenPickaxe,
            Some(ItemStack { item_id: 951, count: 1 }) => FixtureMiningHand::StonePickaxe,
            Some(_) => return None,
        };
        Some(MiningHandEvidence { slot: self.inventory.selected_slot(), hand, damage: 0 })
    }

    fn fixture_mining_eligible_hand(&self) -> Option<MiningHandEvidence> {
        let current = self.fixture_mining_observed_hand()?;
        if let Some(fence) = &self.fixture_mining.wear_fence {
            // A post-STOP ACK, full-menu replacement, other-slot update or
            // unchanged echo cannot unlock another pickaxe use.
            if fence.contradicted || fence.updated != Some(current) {
                return None;
            }
        }
        Some(current)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn scoped_stone_mining_hand(&self) -> bool {
        self.fixture_mining_observed_hand() == Some(MiningHandEvidence {
            slot: 0, hand: FixtureMiningHand::StonePickaxe, damage: 0,
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn scoped_dirt_mining_hand(&self) -> bool {
        self.fixture_mining_observed_hand() == Some(MiningHandEvidence {
            slot: 0, hand: FixtureMiningHand::Empty, damage: 0,
        }) && self.readonly_inventory.as_ref().is_some_and(ReadonlyInventory::scoped_survival_empty_menu)
    }

    pub(crate) fn fixture_mining_hand(&self) -> Option<FixtureMiningHand> {
        self.fixture_mining_eligible_hand().map(|evidence| evidence.hand)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_mining_interrupted(&self) -> bool {
        self.fixture_mining.active.as_ref().is_some_and(|attempt| attempt.interrupted)
    }

    /// Continuation cannot accrue before the server accounts for START.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fixture_mining_continuation(&self) -> bool {
        self.fixture_mining.active.as_ref().is_some_and(|active| !active.interrupted)
            && self.interactions.idle()
    }

    fn interrupt_fixture_mining_if_ineligible(&mut self) {
        let evidence = self.fixture_mining_observed_hand();
        let survival = self.player_status.mode == Some(GameMode::Survival);
        if let Some(active) = self.fixture_mining.active.as_mut() {
            active.interrupted |= !survival || evidence != Some(active.evidence);
        }
    }

    /// The explicit loopback input owner checks resident target/range, grounded
    /// hand-specific hold timing and a fresh press. This reducer does not predict
    /// world, inventory, drops or whether the server accepts a dig.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn encode_fixture_mining(
        &mut self,
        hit: BlockHit,
        action: DigAction,
    ) -> Result<Vec<u8>, SessionError> {
        if !self.fixture_mining.enabled
            || self.phase != Phase::Play
            || self.bundle_open()
            || self.player_load.anchor.is_none()
        {
            return Ok(Vec::new());
        }

        let evidence = self.fixture_mining_eligible_hand();
        let eligible = evidence.is_some() && self.player_status.mode == Some(GameMode::Survival);
        let active = self.fixture_mining.active.as_ref();
        match action {
            DigAction::Start if !eligible || active.is_some() => return Ok(Vec::new()),
            DigAction::Finish
                if !eligible || !active.is_some_and(|attempt| {
                    !attempt.interrupted
                        && attempt.target == hit.position
                        && evidence == Some(attempt.evidence)
                }) => return Ok(Vec::new()),
            DigAction::Abort
                if !active.is_some_and(|attempt| attempt.target == hit.position) =>
            {
                return Ok(Vec::new());
            }
            _ => {}
        }

        // Precheck the position before taking a sequence. Abort uses the
        // vanilla DOWN/0 sentinel and never changes pending ACK state.
        let face = if action == DigAction::Abort { BlockFace::Down } else { hit.face };
        let (id, mut payload) = interactions::encode_dig(action, hit.position, face, 0)
            .map_err(SessionError::Interaction)?;
        let swing = if action == DigAction::Start {
            let (id, payload) = interactions::encode_swing(Hand::Main);
            self.framing.encode(id, &payload).map_err(SessionError::Framing)?
        } else {
            Vec::new()
        };
        if action != DigAction::Abort {
            let Some(sequence) = self.interactions.issue().map_err(SessionError::ActionAck)? else {
                return Ok(Vec::new());
            };
            payload.pop(); // sequence 0 is exactly one trailing byte
            crate::protocol::encode_varint(sequence as i32, &mut payload);
        }
        let mut bytes = self.framing.encode(id, &payload).map_err(SessionError::Framing)?;
        bytes.extend(swing);
        if let Some(evidence) = evidence {
            if action == DigAction::Start {
                self.fixture_mining.wear_fence = None;
            } else if action == DigAction::Finish
                && self.fixture_mining.readonly_authority
                && evidence.hand != FixtureMiningHand::Empty
            {
                self.fixture_mining.wear_fence = Some(MiningWearFence {
                    before: evidence,
                    updated: None,
                    contradicted: false,
                });
            }
        }
        self.fixture_mining.active = evidence
            .filter(|_| action == DigAction::Start)
            .map(|evidence| MiningAttempt { target: hit.position, evidence, interrupted: false });
        Ok(bytes)
    }

    /// The loopback fixture has a creative-mode test target. Do not simulate
    /// survival breaking or change terrain before authoritative server updates.
    pub fn encode_block_action(
        &mut self,
        hit: BlockHit,
        break_block: bool,
    ) -> Result<Vec<u8>, SessionError> {
        if self.readonly_inventory.is_some() {
            return Ok(Vec::new());
        }
        if self.phase != Phase::Play || self.play_entry().and_then(|entry| entry.position).is_none()
        {
            return Err(SessionError::WrongPhase);
        }
        if break_block && self.player_status.mode != Some(GameMode::Creative) {
            // This preview supports the creative fixture only, not survival break timing.
            return Ok(Vec::new());
        }
        let Some(sequence) = self.interactions.issue().map_err(SessionError::ActionAck)? else {
            return Ok(Vec::new());
        };
        let (id, payload) = if break_block {
            interactions::encode_dig(DigAction::Start, hit.position, hit.face, sequence)
        } else {
            interactions::encode_use_on_block(Hand::Main, hit, sequence)
        }
        .map_err(SessionError::Interaction)?;
        let mut bytes = self
            .framing
            .encode(id, &payload)
            .map_err(SessionError::Framing)?;
        let (swing_id, swing) = interactions::encode_swing(Hand::Main);
        bytes.extend(
            self.framing
                .encode(swing_id, &swing)
                .map_err(SessionError::Framing)?,
        );
        Ok(bytes)
    }

    /// Wire-only: the caller must obtain movement from its gameplay simulation.
    pub fn encode_play_movement(&self, motion: Movement) -> Result<Vec<u8>, SessionError> {
        if self.phase != Phase::Play || self.play_entry().and_then(|entry| entry.position).is_none()
        {
            return Err(SessionError::WrongPhase);
        }
        let (id, body) = play::encode_movement(motion).map_err(SessionError::Play)?;
        self.framing
            .encode(id, &body)
            .map_err(SessionError::Framing)
    }

    pub fn begin(
        &mut self,
        host: &str,
        port: u16,
        name: &str,
        uuid: WireUuid,
    ) -> Result<Vec<u8>, SessionError> {
        if self.phase != Phase::Fresh {
            return Err(SessionError::WrongPhase);
        }
        if self.sandbox_wire.is_some() {
            return Err(SessionError::WrongPhase);
        }
        let mut bytes = encode_login_handshake(host, port).map_err(SessionError::Handshake)?;
        bytes.extend(login::encode_login_start(name, uuid).map_err(SessionError::Login)?);
        self.readonly_inventory = None;
        self.disconnect_fixture_sidebar();
        self.disconnect_fixture_system_chat();
        self.disconnect_fixture_pickup();
        self.disconnect_fixture_head_yaw();
        self.fixture_mining = FixtureMining::default();
        self.fixture_door = FixtureDoorUse::Disabled;
        if self.fixture_table != FixtureTableAcquisition::Disabled {
            self.fixture_table = FixtureTableAcquisition::Disabled;
            self.fixture_craft = FixtureCraft::default();
        }
        self.fixture_craft.disable_pickup();
        self.phase = Phase::Login;
        Ok(bytes)
    }

    /// Consume at most one new frame, retaining partial input. Feed only the
    /// suffix after `consumed` on the next call; that next frame can use a new
    /// compression format and/or a different protocol phase.
    pub fn step(&mut self, input: &[u8]) -> Result<Step, SessionError> {
        if self.sandbox_wire.is_some() {
            return Err(SessionError::WrongPhase);
        }
        if !matches!(
            self.phase,
            Phase::Login | Phase::Configuration | Phase::AwaitingPlayLogin | Phase::Play
        ) {
            return Err(SessionError::WrongPhase);
        }
        let result = self.step_active(input);
        if result.is_err() {
            self.phase = Phase::Stopped;
            self.retire_sandbox_creative();
            self.pre_pose_scene_updates.clear();
            self.fixture_mining = FixtureMining::default();
            self.fixture_door = FixtureDoorUse::Disabled;
            self.discard_combat_observations();
            self.disconnect_fixture_sidebar();
            self.disconnect_fixture_system_chat();
            self.disconnect_active_fixture_craft();
            self.disconnect_fixture_pickup();
            self.disconnect_fixture_head_yaw();
        }
        result
    }

    fn step_active(&mut self, input: &[u8]) -> Result<Step, SessionError> {
        let (consumed, packet) = self.framing.push(input).map_err(SessionError::Framing)?;
        let Some(packet) = packet else {
            return Ok(Step {
                consumed,
                packet_complete: false,
                send: Vec::new(),
            });
        };
        let send = self.handle_packet(packet, false)?;
        Ok(Step {
            consumed,
            packet_complete: true,
            send,
        })
    }

    // EaglerX completes login before handing us unframed Minecraft Configuration
    // messages. Do not send a vanilla Login Acknowledgement on this route.
    pub(crate) fn begin_direct_configuration(&mut self) -> Result<Vec<u8>, SessionError> {
        if self.phase != Phase::Fresh {
            return Err(SessionError::WrongPhase);
        }
        let preferences = config_extras::ClientInformation::default()
            .encode()
            .map_err(SessionError::ConfigExtra)?;
        self.phase = Phase::Configuration;
        Ok(preferences)
    }

    pub(crate) fn step_direct_packet(&mut self, packet: Packet) -> Result<Vec<u8>, SessionError> {
        if !matches!(
            self.phase,
            Phase::Configuration | Phase::AwaitingPlayLogin | Phase::Play
        ) {
            return Err(SessionError::WrongPhase);
        }
        let result = self.handle_packet(packet, true);
        if result.is_err() {
            self.phase = Phase::Stopped;
            self.retire_sandbox_creative();
            self.pre_pose_scene_updates.clear();
            self.fixture_mining = FixtureMining::default();
            self.fixture_door = FixtureDoorUse::Disabled;
            self.discard_combat_observations();
            self.disconnect_fixture_sidebar();
            self.disconnect_fixture_system_chat();
            self.disconnect_active_fixture_craft();
            self.disconnect_fixture_pickup();
            self.disconnect_fixture_head_yaw();
        }
        result
    }

    fn handle_packet(&mut self, packet: Packet, direct: bool) -> Result<Vec<u8>, SessionError> {
        let send = match self.phase {
            Phase::Login => self.step_login(&packet)?,
            Phase::Configuration => self.step_configuration(&packet)?,
            Phase::AwaitingPlayLogin | Phase::Play => match self
                .play_bundle
                .accept(packet)
                .map_err(SessionError::PlayBundle)?
            {
                BundleEvent::Single(packet) => self.step_play(&packet, direct)?,
                BundleEvent::Pending => Vec::new(),
                BundleEvent::Complete(packets) => {
                    let mut replies = Vec::new();
                    for packet in packets {
                        replies.extend(self.step_play(&packet, direct)?);
                    }
                    replies
                }
            },

            _ => return Err(SessionError::WrongPhase),
        };
        Ok(send)
    }

    pub fn bundle_open(&self) -> bool {
        self.play_bundle.is_open()
    }

    pub fn finish_play_input(&mut self) -> Result<(), SessionError> {
        self.retire_sandbox_creative();
        self.pre_pose_scene_updates.clear();
        self.scoped_entity_pose_pending.clear();
        self.respawn_correction = None;
        self.player_load = PlayerLoad::default();
        self.fixture_mining = FixtureMining::default();
        self.fixture_door = FixtureDoorUse::Disabled;
        self.disconnect_fixture_readonly_inventory();
        self.discard_combat_observations();
        self.disconnect_fixture_sidebar();
        self.disconnect_fixture_system_chat();
        self.disconnect_active_fixture_craft();
        self.disconnect_fixture_pickup();
        self.disconnect_fixture_head_yaw();
        self.play_bundle
            .finish_stream()
            .map_err(SessionError::PlayBundle)
    }

    fn step_login(&mut self, packet: &Packet) -> Result<Vec<u8>, SessionError> {
        match login::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::Login)?
        {
            ClientboundLogin::Finished(_) => {
                let mut send = self.encode_reply(&login::encode_login_acknowledgement())?;
                let preferences = config_extras::ClientInformation::default()
                    .encode()
                    .map_err(SessionError::ConfigExtra)?;
                send.extend(self.encode_body(&preferences)?);
                self.phase = Phase::Configuration;
                Ok(send)
            }
            ClientboundLogin::Disconnect { .. } => {
                self.phase = Phase::Stopped;
                Ok(Vec::new())
            }
            ClientboundLogin::Compression { threshold } => {
                if self.compression_negotiated {
                    return Err(SessionError::RepeatedCompression);
                }
                // FrameCodec has completed this old-format frame. Only future
                // packets (including acknowledgements) see the new threshold.
                if !self.framing.set_compression(threshold) {
                    return Err(SessionError::Framing(FrameError::DecoderFailed));
                }
                self.compression_negotiated = true;
                Ok(Vec::new())
            }
            ClientboundLogin::EncryptionRequest { .. } => Err(SessionError::EncryptionRequired),
        }
    }

    fn step_configuration(&mut self, packet: &Packet) -> Result<Vec<u8>, SessionError> {
        match packet.id {
            config_safety::DISCONNECT_ID
            | config_safety::RESOURCE_PACK_POP_ID
            | config_safety::RESOURCE_PACK_PUSH_ID
            | config_safety::TRANSFER_ID
            | config_safety::CODE_OF_CONDUCT_ID => {
                return match config_safety::decode_clientbound(packet.id, &packet.payload)
                    .map_err(SessionError::ConfigSafety)?
                {
                    ConfigSafetyPacket::ResourcePackPush(pack) => match pack.decision() {
                        PackDecision::DeclineOptional => {
                            self.encode_body(&config_safety::encode_pack_decline(pack.id))
                        }
                        PackDecision::RefuseRequired => {
                            Err(SessionError::RequiredResourcePackUnsupported)
                        }
                    },
                    ConfigSafetyPacket::ResourcePackPop { .. } => Ok(Vec::new()),
                    ConfigSafetyPacket::Disconnect { .. } => {
                        Err(SessionError::ConfigurationDisconnected)
                    }
                    ConfigSafetyPacket::BlockedTransfer { .. } => {
                        Err(SessionError::ConfigurationTransferBlocked)
                    }
                    ConfigSafetyPacket::BlockedCodeOfConduct { .. } => {
                        Err(SessionError::ConfigurationTermsPending)
                    }
                };
            }
            config_extras::COOKIE_REQUEST_ID
            | config_extras::CUSTOM_PAYLOAD_ID
            | config_extras::STORE_COOKIE_ID
            | config_extras::UPDATE_TAGS_ID => {
                return match config_extras::decode_clientbound(packet.id, &packet.payload)
                    .map_err(SessionError::ConfigExtra)?
                {
                    ClientboundConfigExtra::CookieRequest { key } => {
                        let reply = config_extras::encode_empty_cookie_response(key)
                            .map_err(SessionError::ConfigExtra)?;
                        self.encode_body(&reply)
                    }
                    // The fixture never retains cookies or acts on arbitrary plugin messages.
                    ClientboundConfigExtra::CustomPayload { .. }
                    | ClientboundConfigExtra::StoreCookie { .. }
                    | ClientboundConfigExtra::UpdateTags(_) => Ok(Vec::new()),
                };
            }
            _ => {}
        }
        let packet = configuration::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::Configuration)?;
        match packet {
            ConfigurationPacket::KeepAlive(id) => {
                self.encode_reply(&configuration::encode_keep_alive(id))
            }
            ConfigurationPacket::Ping(id) => self.encode_reply(&configuration::encode_pong(id)),
            ConfigurationPacket::KnownPacks(_) => {
                self.encode_reply(&configuration::encode_empty_pack_selection())
            }
            ConfigurationPacket::RegistryData(data) => {
                let layouts = if matches!(
                    data.registry,
                    "minecraft:dimension_type" | ":dimension_type" | "dimension_type"
                ) {
                    // Cap the registry this client materializes; never synthesize unknown pack data.
                    if data.entries.len() > 1_024 {
                        return Err(SessionError::TooManyDimensions);
                    }
                    Some(
                        data.entries
                            .iter()
                            .map(|entry| entry.data.map(DimensionLayout::decode).transpose())
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(SessionError::Dimension)?,
                    )
                } else {
                    None
                };
                self.catalog
                    .record_registry(data)
                    .map_err(SessionError::Catalog)?;
                if let Some(layouts) = layouts {
                    self.dimensions = layouts;
                }
                Ok(Vec::new())
            }
            ConfigurationPacket::EnabledFeatures(features) => {
                self.catalog
                    .record_features(features)
                    .map_err(SessionError::Catalog)?;
                Ok(Vec::new())
            }
            ConfigurationPacket::IgnoredServerLinks => Ok(Vec::new()),
            ConfigurationPacket::Finish => {
                let send = self.encode_reply(&configuration::encode_finish_acknowledgment())?;
                self.phase = Phase::ConfigurationFinished;
                Ok(send)
            }
        }
    }

    fn step_entity(&mut self, packet: &Packet) -> Result<Vec<u8>, SessionError> {
        let event = entity_wire::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::EntityWire)?;
        match event {
            EntityPacket::Spawn(spawn) => {
                if !is_valid_entity_type_id(spawn.kind) {
                    return Err(SessionError::UnknownEntityType(spawn.kind));
                }
                if self
                    .play_entry()
                    .is_some_and(|entry| entry.player_id == spawn.id)
                {
                    return Ok(Vec::new());
                }
                self.entities
                    .insert(EntitySnapshot {
                        id: spawn.id,
                        kind: spawn.kind,
                        position: spawn.position,
                        yaw: spawn.rotation.yaw,
                        pitch: spawn.rotation.pitch,
                        on_ground: false,
                    })
                    .map_err(SessionError::EntityCache)?;
                if spawn.kind == crate::entity_registry::PLAYER {
                    if let (Some(presence), Some(generation)) =
                        (self.local_preview_presence.as_mut(), self.entities.generation(spawn.id))
                    {
                        presence.spawn(spawn.id, generation, spawn.uuid);
                    }
                }
                self.velocity.insert(spawn.id, spawn.velocity);
                self.note_scoped_entity_pose(spawn.id, spawn.position, spawn.position, false);
            }
            EntityPacket::Relative(relative) => {
                let Some(old) = self.entities.get(relative.id).copied() else {
                    return Ok(Vec::new());
                };
                let position = relative
                    .delta
                    .map(|delta| entity_wire::decode_relative_position(old.position, delta))
                    .transpose()
                    .map_err(SessionError::EntityWire)?;
                self.entities
                    .update_pose(
                        relative.id,
                        position,
                        relative.rotation.map(|rot| [rot.yaw, rot.pitch]),
                        relative.on_ground,
                    )
                    .map_err(SessionError::EntityCache)?;
                let next = position.unwrap_or(old.position);
                let [yaw, pitch] = relative.rotation.map_or([old.yaw, old.pitch], |rot| [rot.yaw, rot.pitch]);
                if next != old.position || yaw != old.yaw || pitch != old.pitch {
                    self.note_scoped_entity_pose(relative.id, old.position, next, next != old.position);
                }
            }
            EntityPacket::Sync(sync) => {
                let Some(old) = self.entities.get(sync.id).copied() else {
                    return Ok(Vec::new());
                };
                self.entities
                    .update_pose(
                        sync.id,
                        Some(sync.position),
                        Some([sync.rotation.yaw, sync.rotation.pitch]),
                        sync.on_ground,
                    )
                    .map_err(SessionError::EntityCache)?;
                self.velocity.insert(sync.id, sync.velocity);
                // Periodic absolute syncs that repeat the rendered target (even
                // with ground/velocity updates) do not break an admitted blend.
                if sync.position != old.position || sync.rotation.yaw != old.yaw
                    || sync.rotation.pitch != old.pitch
                {
                    self.note_scoped_entity_pose(sync.id, old.position, sync.position, false);
                }
            }
            EntityPacket::Teleport(teleport) => {
                let Some(old) = self.entities.get(teleport.id) else {
                    return Ok(Vec::new());
                };
                let old_position = old.position;
                let previous = Transform {
                    position: old_position,
                    velocity: self.velocity.get(&teleport.id).copied().unwrap_or([0.0; 3]),
                    rotation: play::Rotation {
                        yaw: old.yaw,
                        pitch: old.pitch,
                    },
                };
                let transform = play_updates::resolve_teleport(
                    previous,
                    PlayerPosition {
                        teleport_id: 0,
                        position: teleport.position,
                        delta_movement: teleport.velocity,
                        rotation: teleport.rotation,
                        relative_flags: teleport.relative_flags,
                    },
                )
                .map_err(SessionError::PlayUpdate)?;
                self.entities
                    .update_pose(
                        teleport.id,
                        Some(transform.position),
                        Some([transform.rotation.yaw, transform.rotation.pitch]),
                        teleport.on_ground,
                    )
                    .map_err(SessionError::EntityCache)?;
                self.velocity.insert(teleport.id, transform.velocity);
                self.entity_snaps.insert(teleport.id);
                self.note_scoped_entity_pose(teleport.id, old_position, transform.position, false);
            }
            EntityPacket::Remove(ids) => {
                self.combat_observations
                    .retain(|event| !ids.contains(&event.packet.victim_id()));
                for id in ids {
                    if let Some(presence) = self.local_preview_presence.as_mut() {
                        presence.remove_actor(id);
                    }
                    self.entities.remove(id);
                    self.entity_snaps.remove(&id);
                    self.scoped_entity_pose_pending.remove(&id);
                    self.velocity.remove(&id);
                }
            }
        }
        self.entity_revision = self.entity_revision.wrapping_add(1);
        Ok(Vec::new())
    }

    fn step_play(&mut self, packet: &Packet, direct: bool) -> Result<Vec<u8>, SessionError> {
        // Java 26.2 CB Tab List is two TEXT fields. The proxy can reset
        // them before Play Login; accept only two anonymous empty TAG_Strings.
        const TAB_LIST_ID: i32 = 0x7a;
        if direct && self.phase == Phase::AwaitingPlayLogin && packet.id == TAB_LIST_ID {
            return if packet.payload == [8, 0, 0, 8, 0, 0] {
                Ok(Vec::new())
            } else {
                Err(SessionError::Play(PlayError::UnsupportedPacket(TAB_LIST_ID)))
            };
        }
        if direct && self.phase == Phase::AwaitingPlayLogin && packet.id == play_metadata::CUSTOM_PAYLOAD_ID {
            play_metadata::discard_early_channel_registration(&packet.payload)
                .map_err(|error| match error {
                    PlayMetadataError::UnsupportedPacket(id) => SessionError::Play(PlayError::UnsupportedPacket(id)),
                    error => SessionError::PlayMetadata(error),
                })?;
            return Ok(Vec::new());
        }
        match packet.id {
            entity_wire::CLIENTBOUND_ROTATE_HEAD
                if self.phase == Phase::Play && self.fixture_head_yaw.is_some() =>
            {
                self.observe_fixture_head_yaw(&packet.payload)?;
                return Ok(Vec::new());
            }
            player_info_wire::PLAY_PLAYER_INFO_UPDATE_ID | player_info_wire::PLAY_PLAYER_INFO_REMOVE_ID
                if self.phase == Phase::Play && self.local_preview_presence.is_some() =>
            {
                let presence = self.local_preview_presence.as_mut().unwrap();
                let wire_error = |error| SessionError::Play(PlayError::PlayerInfo(error));
                if packet.id == player_info_wire::PLAY_PLAYER_INFO_UPDATE_ID {
                    match player_info_wire::preview_profile_updates(&packet.payload).map_err(wire_error)? {
                        Some(profiles) => for (uuid, name) in profiles { presence.profile(uuid, name); },
                        None => presence.reset_world(),
                    }
                } else {
                    match player_info_wire::preview_profile_removals(&packet.payload).map_err(wire_error)? {
                        Some(uuids) => for uuid in uuids { presence.remove_profile(uuid); },
                        None => presence.reset_world(),
                    }
                }
                return Ok(Vec::new());
            }
            TAKE_ITEM_ENTITY_ID if self.phase == Phase::Play && self.fixture_pickup => {
                self.observe_fixture_pickup(&packet.payload)?;
                return Ok(Vec::new());
            }
            system_chat_wire::SYSTEM_CHAT_ID | system_chat_wire::ACTION_BAR_ID
                if self.phase == Phase::Play && self.fixture_system_chat.is_some() =>
            {
                let chat = system_chat_wire::decode_fixture_literal_chat(packet.id, &packet.payload)
                    .map_err(|error| SessionError::Play(PlayError::SystemChat(error)))?;
                if let (Some(state), Some(line)) = (self.fixture_system_chat.as_mut(), chat) {
                    state.apply(line);
                }
                return Ok(Vec::new());
            }
            scoreboard_wire::SET_OBJECTIVE_ID
            | scoreboard_wire::SET_DISPLAY_OBJECTIVE_ID
            | scoreboard_wire::SET_SCORE_ID
            | scoreboard_wire::RESET_SCORE_ID
                if self.phase == Phase::Play && self.fixture_sidebar.is_some() =>
            {
                if let Some(sidebar) = self.fixture_sidebar.as_mut() {
                    if sidebar.model.observe(packet.id, &packet.payload)
                        .map_err(|error| SessionError::Play(PlayError::Scoreboard(error)))?
                    {
                        sidebar.revision = sidebar.revision.wrapping_add(1);
                    }
                }
                return Ok(Vec::new());
            }
            CLIENTBOUND_CONTAINER_CLOSE
            | CLIENTBOUND_MOUNT_SCREEN_OPEN
            | CLIENTBOUND_OPEN_BOOK
            | CLIENTBOUND_OPEN_SCREEN
            | CLIENTBOUND_OPEN_SIGN_EDITOR
                if self.phase == Phase::Play =>
            {
                if let Some(inventory) = self.readonly_inventory.as_mut() {
                    let clears = match packet.id {
                        CLIENTBOUND_OPEN_SCREEN => {
                            crafting_wire::decode_open_screen(&packet.payload)
                                .map_err(SessionError::CraftingWire)?;
                            true
                        }
                        CLIENTBOUND_CONTAINER_CLOSE => decode_varint(&packet.payload)
                            .is_ok_and(|(id, width)| id >= 0 && width == packet.payload.len()),
                        _ => false,
                    };
                    if clears || self.fixture_mining.readonly_authority
                        || self.local_preview_inventory_optional || self.sandbox_wire.is_some()
                    {
                        inventory.clear();
                        self.retire_sandbox_creative();
                        if let Some(fence) = self.fixture_mining.wear_fence.as_mut() {
                            fence.updated = None;
                        }
                        self.interrupt_fixture_mining_if_ineligible();
                    }
                    return Ok(Vec::new());
                }
                // These screens are not implemented. Even an unrecognized
                // payload makes the fixture's menu-0 assumption unsafe.
                self.disable_fixture_inventory_swaps();
                if self.fixture_craft.status() != FixtureCraftStatus::Disarmed {
                    match packet.id {
                        CLIENTBOUND_OPEN_SCREEN => {
                            let open = crafting_wire::decode_open_screen(&packet.payload)
                                .map_err(SessionError::CraftingWire)?;
                            match self.fixture_table {
                                FixtureTableAcquisition::Disabled => {
                                    let _ = self.fixture_craft.observe_open(&open);
                                }
                                FixtureTableAcquisition::Pending => {
                                    self.fixture_table = FixtureTableAcquisition::Terminal;
                                    // Only the pending aimed path may bind a stock
                                    // ServerPlayer menu ID, never an ACK or a reopen.
                                    let _ = self.fixture_craft.observe_aimed_open(&open);
                                }
                                FixtureTableAcquisition::Available => {
                                    self.invalidate_fixture_table_wait();
                                }
                                FixtureTableAcquisition::Terminal => {
                                    // Keep the existing reducer's duplicate-open invalidation.
                                    let _ = self.fixture_craft.observe_open(&open);
                                }
                            }
                        }
                        CLIENTBOUND_CONTAINER_CLOSE => {
                            self.invalidate_fixture_table_wait();
                            let closed = decode_varint(&packet.payload)
                                .ok()
                                .filter(|(id, width)| *id >= 0 && *width == packet.payload.len());
                            if let Some((id, _)) = closed {
                                self.fixture_craft.observe_close(id);
                            } else {
                                self.fixture_craft.invalidate();
                            }
                        }
                        _ => {
                            self.invalidate_fixture_table_wait();
                            self.fixture_craft.invalidate();
                        }
                    }
                }
                return Ok(Vec::new());
            }
            crafting_wire::CLIENTBOUND_PLACE_GHOST_RECIPE
                if self.phase == Phase::Play
                    && self.fixture_craft.status() != FixtureCraftStatus::Disarmed =>
            {
                let ghost = crafting_wire::decode_ghost_recipe(&packet.payload)
                    .map_err(SessionError::CraftingWire)?;
                self.fixture_craft.observe_ghost(ghost.container_id);
                return Ok(Vec::new());
            }
            world_sounds::CLIENTBOUND_SOUND | world_sounds::CLIENTBOUND_SOUND_ENTITY
                if self.phase == Phase::Play =>
            {
                return self.step_sound(packet);
            }
            player_status::CLIENTBOUND_HEALTH
            | player_status::CLIENTBOUND_EXPERIENCE
            | player_status::CLIENTBOUND_GAME_EVENT
                if self.phase == Phase::Play =>
            {
                match player_status::decode_clientbound(packet.id, &packet.payload)
                    .map_err(SessionError::PlayerStatus)?
                {
                    PlayerStatusUpdate::Health(value) => {
                        self.player_status.health = Some(value);
                        if let Some(vitals) = self.local_preview_vitals.as_mut() { vitals.health = Some(value); }
                    }
                    PlayerStatusUpdate::Experience(value) => {
                        self.player_status.xp = Some(value);
                        if let Some(vitals) = self.local_preview_vitals.as_mut() { vitals.xp = Some(value); }
                    }
                    PlayerStatusUpdate::GameMode(value) => {
                        self.player_status.mode = Some(value);
                        if self.sandbox_wire.as_ref().is_some_and(|scope| value != scope.expected_mode()) {
                            self.retire_sandbox_creative();
                        }
                        self.interrupt_fixture_mining_if_ineligible();
                    }
                    PlayerStatusUpdate::OtherGameEvent { event, parameter }
                        if event == play_liveness::LEVEL_CHUNKS_LOAD_START && parameter == 0.0 =>
                    {
                        self.player_load.chunks_announced = true;
                    }
                    PlayerStatusUpdate::OtherGameEvent { .. } => {}
                }
                return Ok(Vec::new());
            }
            entity_combat_wire::CLIENTBOUND_DAMAGE_EVENT
            | entity_combat_wire::CLIENTBOUND_HURT_ANIMATION
                if self.phase == Phase::Play =>
            {
                self.observe_combat(packet)?;
                return Ok(Vec::new());
            }
            entity_wire::CLIENTBOUND_SPAWN
            | entity_wire::CLIENTBOUND_SYNC
            | entity_wire::CLIENTBOUND_RELATIVE_POSITION
            | entity_wire::CLIENTBOUND_RELATIVE_POSITION_ROTATION
            | entity_wire::CLIENTBOUND_RELATIVE_ROTATION
            | entity_wire::CLIENTBOUND_REMOVE
            | entity_wire::CLIENTBOUND_TELEPORT
                if self.phase == Phase::Play =>
            {
                return self.step_entity(packet);
            }
            play_liveness::CLIENTBOUND_PING
            | play_liveness::CLIENTBOUND_SERVER_DATA
            | play_liveness::CLIENTBOUND_SET_TIME
            | play_liveness::CLIENTBOUND_TICKING_STATE
            | play_liveness::CLIENTBOUND_TICKING_STEP
                if self.phase == Phase::Play =>
            {
                return match play_liveness::decode_clientbound_packet(packet.id, &packet.payload)
                    .map_err(SessionError::PlayLiveness)?
                {
                    PlayLiveness::Ping(token) => {
                        let (id, body) = play_liveness::encode_pong(token);
                        self.framing
                            .encode(id, &body)
                            .map_err(SessionError::Framing)
                    }
                    _ => Ok(Vec::new()),
                };
            }
            inventory_wire::CLIENTBOUND_CONTAINER_CONTENT
            | inventory_wire::CLIENTBOUND_CONTAINER_SLOT
            | inventory_wire::CLIENTBOUND_CURSOR_ITEM
            | inventory_wire::CLIENTBOUND_HELD_SLOT
            | inventory_wire::CLIENTBOUND_PLAYER_INVENTORY
                if self.phase == Phase::Play =>
            {
                self.apply_inventory_packet(packet.id, &packet.payload, direct)?;
                return Ok(Vec::new());
            }
            recipe_sync_wire::RECIPE_BOOK_ADD_ID | recipe_sync_wire::RECIPE_BOOK_REMOVE_ID
                if self.phase == Phase::Play =>
            {
                // step_play sees bundle packets only at the closing delimiter.
                let consumed = direct && self.fixture_craft
                    .observe_fixture_recipe_book(packet.id, &packet.payload)
                    .map_err(|error| SessionError::Play(PlayError::RecipeSync(error)))?;
                if !consumed {
                    let result = if packet.id == recipe_sync_wire::RECIPE_BOOK_ADD_ID {
                        recipe_sync_wire::discard_recipe_book_add(&packet.payload)
                    } else {
                        recipe_sync_wire::discard_recipe_book_remove(&packet.payload)
                    };
                    result.map_err(|error| SessionError::Play(PlayError::RecipeSync(error)))?;
                }
                return Ok(Vec::new());
            }
            play_metadata::CLEAR_TITLES_ID if self.phase == Phase::Play => {
                play_metadata::discard_clear_titles(&packet.payload)
                    .map_err(SessionError::PlayMetadata)?;
                return Ok(Vec::new());
            }
            play_metadata::DIFFICULTY_ID
            | play_metadata::CUSTOM_PAYLOAD_ID
            | play_metadata::INITIALIZE_BORDER_ID
            | play_metadata::PLAYER_ABILITIES_ID
                if self.phase == Phase::Play =>
            {
                // Recognize and validate metadata, but do not execute plugin messages
                // or present unimplemented abilities, difficulty, and border effects as working.
                play_metadata::decode_clientbound(packet.id, &packet.payload)
                    .map_err(SessionError::PlayMetadata)?;
                return Ok(Vec::new());
            }
            BLOCK_CHANGED_ACK_ID if self.phase == Phase::Play => {
                if self.sandbox_wire.as_ref().is_some_and(|scope| !scope.retired) {
                    let exact = decode_varint(&packet.payload).is_ok_and(|(sequence, width)| {
                        let mut canonical = Vec::new();
                        crate::protocol::encode_varint(sequence, &mut canonical);
                        sequence >= 0 && width == packet.payload.len() && canonical == packet.payload
                    });
                    if !exact {
                        return Err(SessionError::ActionAck(AckError::InvalidSequence));
                    }
                }
                self.interactions
                    .observe(&packet.payload)
                    .map_err(SessionError::ActionAck)?;
                if let Some(scope) = self.sandbox_wire.as_mut().filter(|scope| !scope.retired) {
                    let sequence = decode_varint(&packet.payload).ok().map(|(seq, _)| seq as u32);
                    if scope.pending.is_some() && sequence == scope.pending {
                        scope.ack = scope.pending.take();
                        if let (Some(mining), Some(sequence)) = (scope.survival.as_mut(), scope.ack) {
                            mining.acknowledge(sequence);
                        }
                    }
                }
                if let FixtureDoorUse::Pending(attempt) = &mut self.fixture_door {
                    // observe() already verified exact width and signed bounds.
                    attempt.acknowledged |= decode_varint(&packet.payload)
                        .is_ok_and(|(ack, _)| ack == attempt.sequence as i32);
                }
                return Ok(Vec::new());
            }
            block_updates::CLIENTBOUND_BLOCK_UPDATE if self.phase == Phase::Play => {
                self.queue_scene(SceneUpdate::Blocks(vec![
                    block_updates::decode_block_update(&packet.payload)
                        .map_err(SessionError::BlockUpdate)?,
                ]))?;
                return Ok(Vec::new());
            }
            block_updates::CLIENTBOUND_SECTION_BLOCKS_UPDATE if self.phase == Phase::Play => {
                self.queue_scene(SceneUpdate::Blocks(
                    block_updates::decode_section_blocks_update(&packet.payload)
                        .map_err(SessionError::BlockUpdate)?,
                ))?;
                return Ok(Vec::new());
            }
            chunk_flow::CHUNK_BATCH_START_ID
            | chunk_flow::CHUNK_BATCH_FINISH_ID
            | chunk_flow::CHUNK_CACHE_CENTER_ID
            | chunk_flow::CHUNK_CACHE_RADIUS_ID
            | chunk_flow::SIMULATION_DISTANCE_ID
                if self.phase == Phase::Play =>
            {
                let event = chunk_flow::decode_chunk_flow(packet.id, &packet.payload)
                    .map_err(SessionError::ChunkFlow)?;
                let reply = self
                    .chunk_pacer
                    .as_mut()
                    .ok_or(SessionError::WrongPhase)?
                    .handle_control(event)
                    .map_err(SessionError::ChunkFlow)?;
                return reply.map_or(Ok(Vec::new()), |body| self.encode_body(&body));
            }
            play_updates::CLIENTBOUND_KEEP_ALIVE if self.phase == Phase::Play => {
                let counter = play_updates::decode_keep_alive(&packet.payload)
                    .map_err(SessionError::PlayUpdate)?;
                let (id, response) = play_updates::encode_keep_alive(counter);
                return self
                    .framing
                    .encode(id, &response)
                    .map_err(SessionError::Framing);
            }
            play_updates::CLIENTBOUND_FORGET_CHUNK if self.phase == Phase::Play => {
                let coords = play_updates::decode_forget_chunk(&packet.payload)
                    .map_err(SessionError::PlayUpdate)?;
                self.queue_scene(SceneUpdate::Unload([coords.x, coords.z]))?;
                return Ok(Vec::new());
            }
            play_updates::CLIENTBOUND_PLAYER_ROTATION if self.phase == Phase::Play => {
                // Stock startup can establish the initial camera with several
                // native corrections. Only the once-loaded room grants input.
                if self.player_load.sent {
                    self.retire_sandbox_survival();
                }
                let previous = self
                    .play_entry()
                    .and_then(|entry| entry.position)
                    .ok_or(SessionError::WrongPhase)?;
                let update = play_updates::decode_player_rotation(&packet.payload)
                    .map_err(SessionError::PlayUpdate)?;
                let rotation = play_updates::resolve_rotation(previous.rotation, update)
                    .map_err(SessionError::PlayUpdate)?;
                let reply = self.encode_and_record_movement(Movement {
                    change: MovementChange::Rotation(rotation),
                    on_ground: false,
                    horizontal_collision: false,
                })?;
                self.position_revision = self.position_revision.wrapping_add(1);
                return Ok(reply);
            }
            _ => {}
        }
        if packet.id == CLIENTBOUND_LIGHT_UPDATE && self.phase == Phase::Play {
            let entry = self.play_entry().ok_or(SessionError::WrongPhase)?;
            self.queue_scene(SceneUpdate::Light(
                NetworkLight::decode_standalone(&packet.payload, entry.layout)
                    .map_err(SessionError::NetworkChunk)?,
            ))?;
            return Ok(Vec::new());
        }
        if packet.id == CLIENTBOUND_CHUNK_WITH_LIGHT {
            if self.phase != Phase::Play {
                return Err(SessionError::WrongPhase);
            }
            // Absolute chunk coordinates use the committed dimension layout,
            // not player position. A server may send its first batch before
            // teleporting us; queue_scene quarantines those receipts.
            let entry = self.play_entry().ok_or(SessionError::WrongPhase)?;
            let biomes = self
                .catalog
                .registry("minecraft:worldgen/biome")
                .filter(|registry| !registry.entries.is_empty())
                .ok_or(SessionError::MissingBiomeRegistry)?;
            let retain_plot = direct && self.sandbox_wire.as_ref().is_some_and(|scope| !scope.retired);
            let (terrain, lighting, raw_plot) = NetworkChunk::decode_with_raw_plot(
                &packet.payload,
                entry.layout,
                biomes.entries.len() as u32,
                self.projection_policy,
                retain_plot,
            )
            .map_err(SessionError::NetworkChunk)?;
            if retain_plot && terrain.column == [0, 0] {
                let scope = self.sandbox_wire.as_mut().ok_or(SessionError::WrongPhase)?;
                if scope.raw_plot.is_some() || raw_plot.is_none() {
                    // A complete same-column replacement cannot be attributed
                    // to a current one-shot request.
                    scope.retire();
                } else {
                    scope.raw_plot = raw_plot;
                }
            }
            if let Some(pacer) = self
                .chunk_pacer
                .as_mut()
                .filter(|p| p.pending_chunks().is_some())
            {
                pacer.accepted_chunk().map_err(SessionError::ChunkFlow)?;
            }
            self.queue_scene(SceneUpdate::Column(terrain, lighting))?;
            return Ok(Vec::new());
        }
        let event = play::decode_clientbound_packet(packet.id, &packet.payload)
            .map_err(SessionError::Play)?;
        match event {
            PlayPacket::Disconnected => Err(SessionError::PlayDisconnected),
            PlayPacket::IgnoredServerLinks | PlayPacket::IgnoredMetadata
                if self.phase == Phase::Play =>
            {
                Ok(Vec::new())
            }
            PlayPacket::Login(login) if self.phase == Phase::AwaitingPlayLogin => {
                self.reset_fixture_sidebar();
                self.reset_fixture_system_chat();
                self.pickup_notice = None;
                if let Some(notices) = self.fixture_head_yaw.as_mut() {
                    notices.clear();
                }
                let layout = self
                    .dimension_layout(login.spawn.dimension_type)
                    .ok_or(SessionError::UnknownDimension(login.spawn.dimension_type))?;
                self.disconnect_fixture_readonly_inventory();
                self.player_status.mode = spawn_game_mode(login.spawn.game_mode);
                if self.sandbox_wire.as_ref().is_some_and(|scope| self.player_status.mode != Some(scope.expected_mode())) {
                    self.retire_sandbox_creative();
                }
                self.play_entry = Some(PlayEntry {
                    player_id: login.player_id,
                    dimension: login.spawn.dimension.to_owned(),
                    layout,
                    position: None,
                });
                self.phase = Phase::Play;
                self.respawn_correction = None;
                self.begin_player_load();
                Ok(Vec::new())
            }
            PlayPacket::Respawn(respawn) if self.phase == Phase::Play => {
                self.retire_sandbox_creative();
                // Resolve the new registry layout before touching the old world.
                let layout = self
                    .dimension_layout(respawn.spawn.dimension_type)
                    .ok_or(SessionError::UnknownDimension(respawn.spawn.dimension_type))?;
                let entry = self.play_entry.as_mut().ok_or(SessionError::WrongPhase)?;
                self.player_status.mode = spawn_game_mode(respawn.spawn.game_mode);
                entry.dimension = respawn.spawn.dimension.to_owned();
                entry.layout = layout;
                self.respawn_correction = entry.position.take().and_then(|previous| {
                    (respawn.data_to_keep & RESPAWN_KEEP_ENTITY_DATA != 0)
                        .then_some(RespawnCorrection {
                            rotation: previous.rotation,
                            velocity: previous.delta_movement,
                        })
                });
                self.begin_player_load();
                self.clear_fixture_mining_world();

                // Old-world packets may already be queued, including before a
                // Respawn in a delivered bundle. Drop those receipts atomically
                // and leave one reset marker for any subsequent new-world packets.
                self.scene_updates.clear();
                self.pre_pose_scene_updates.clear();
                self.server_hotbar_selection = None;
                self.server_full_player_menu = false;
                self.scene_updates.push(SceneUpdate::Reset);
                self.sounds.clear();

                // Preserve ordinary inventory, health, XP, and connection-side
                // pacing/ack bookkeeping. Other keep bits do not affect this preview.
                self.reset_fixture_sidebar();
                self.reset_fixture_system_chat();
                self.pickup_notice = None;
                if let Some(notices) = self.fixture_head_yaw.as_mut() {
                    notices.clear();
                }
                self.disable_fixture_inventory_swaps();
                self.disconnect_fixture_readonly_inventory();
                self.invalidate_fixture_table_wait();
                self.fixture_craft.invalidate();
                if !matches!(self.fixture_door, FixtureDoorUse::Disabled) {
                    self.fixture_door = FixtureDoorUse::Terminal;
                }
                self.entities.clear();
                if let Some(presence) = self.local_preview_presence.as_mut() { presence.reset_world(); }
                if let Some(vitals) = self.local_preview_vitals.as_mut() { *vitals = Default::default(); }
                self.discard_combat_observations();
                self.entity_snaps.clear();
                self.scoped_entity_pose_pending.clear();
                self.velocity.clear();
                self.entity_revision = self.entity_revision.wrapping_add(1);
                Ok(Vec::new())
            }
            PlayPacket::Position(position) if self.phase == Phase::Play => {
                // An anchor can exist before stock spawn has finished
                // correcting it. Do not retire optional Survival edits until
                // the current compiled feet section sent PlayerLoaded.
                if self.player_load.sent {
                    self.retire_sandbox_survival();
                }
                if self.sandbox_wire.as_ref().is_some_and(|scope| scope.pending.is_some()) {
                    self.retire_sandbox_creative();
                }
                let previous = self.play_entry().and_then(|entry| entry.position);
                let old = if let Some(prior) = previous {
                    Transform {
                        position: prior.position,
                        velocity: prior.delta_movement,
                        rotation: prior.rotation,
                    }
                } else if position.relative_flags == 0 {
                    Transform::default()
                } else {
                    let retained = self.respawn_correction.as_ref().filter(|_| {
                        position.relative_flags & !RESPAWN_RELATIVE_ANGLES_AND_DELTA == 0
                    }).ok_or(SessionError::RelativePositionUnsupported(position.relative_flags))?;
                    Transform {
                        position: [0.0; 3], // XYZ must all be absolute here.
                        velocity: retained.velocity,
                        rotation: retained.rotation,
                    }
                };
                let absolute = play_updates::resolve_teleport(old, position)
                    .map_err(SessionError::PlayUpdate)?;
                let (id, body) =
                    play::encode_teleport_ack(position.teleport_id).map_err(SessionError::Play)?;
                let mut reply = self
                    .framing
                    .encode(id, &body)
                    .map_err(SessionError::Framing)?;
                let (movement_id, movement) = play::encode_movement(Movement {
                    change: MovementChange::PositionRotation(absolute.position, absolute.rotation),
                    on_ground: false,
                    horizontal_collision: false,
                })
                .map_err(SessionError::Play)?;
                reply.extend(
                    self.framing
                        .encode(movement_id, &movement)
                        .map_err(SessionError::Framing)?,
                );
                self.play_entry
                    .as_mut()
                    .ok_or(SessionError::WrongPhase)?
                    .position = Some(PlayerPosition {
                    position: absolute.position,
                    delta_movement: absolute.velocity,
                    rotation: absolute.rotation,
                    relative_flags: 0,
                    ..position
                });
                self.respawn_correction = None;
                self.player_load.anchor = Some(absolute.position);
                self.position_revision = self.position_revision.wrapping_add(1);
                self.scene_updates.append(&mut self.pre_pose_scene_updates);
                Ok(reply)
            }
            _ => Err(SessionError::WrongPhase),
        }
    }

    fn encode_reply(&self, reply: &[u8]) -> Result<Vec<u8>, SessionError> {
        // State-specific encoders still return plain frames; reframe their
        // packet IDs and payloads under the negotiated transport mode.
        let (body, _) = decode_uncompressed_frame(reply).map_err(SessionError::Handshake)?;
        self.encode_body(body)
    }

    fn encode_body(&self, body: &[u8]) -> Result<Vec<u8>, SessionError> {
        let (id, offset) =
            decode_varint(body).map_err(|_| SessionError::Framing(FrameError::InvalidPacketId))?;
        self.framing
            .encode(id, &body[offset..])
            .map_err(SessionError::Framing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: WireUuid = [0x11; 16];
    const SESSION: WireUuid = [0x22; 16];
    // Precomputed independently with Python zlib.compress for the 40-byte
    // Login Finished body: id, profile UUID, "Radio", empty properties, session UUID.
    const COMPRESSED_LOGIN_FINISH: &[u8] = &[
        22, 40, 0x78, 0x9c, 0x63, 0x12, 0x44, 0x03, 0xac, 0x41, 0x89, 0x29, 0x99, 0xf9, 0x0c, 0x4a,
        0x68, 0x00, 0x00, 0x5a, 0xdd, 0x05, 0x27,
    ];

    fn login_finished() -> Vec<u8> {
        let mut bytes = vec![40, 2];
        bytes.extend(PROFILE);
        bytes.extend([5, b'R', b'a', b'd', b'i', b'o', 0]);
        bytes.extend(SESSION);
        bytes
    }

    fn begin() -> OfflineSession {
        let mut state = OfflineSession::default();
        let open = state.begin("localhost", 25565, "Radio", PROFILE).unwrap();
        let (handshake, used) = decode_uncompressed_frame(&open).unwrap();
        assert_eq!(
            handshake,
            [0, 0x88, 6, 9, b'l', b'o', b'c', b'a', b'l', b'h', b'o', b's', b't', 0x63, 0xdd, 2]
        );
        let mut login = vec![0, 5, b'R', b'a', b'd', b'i', b'o'];
        login.extend(PROFILE);
        assert_eq!(
            decode_uncompressed_frame(&open[used..]).unwrap().0,
            login.as_slice()
        );
        state
    }

    fn assert_login_reply(bytes: &[u8], threshold: Option<i32>) {
        let mut reader = FrameCodec::new();
        if let Some(threshold) = threshold {
            assert!(reader.set_compression(threshold));
        }
        let (used, ack) = reader.push(bytes).unwrap();
        assert_eq!(
            ack,
            Some(Packet {
                id: 3,
                payload: Vec::new()
            })
        );
        let (length, preferences) = reader.push(&bytes[used..]).unwrap();
        assert_eq!(used + length, bytes.len());
        let expected = b"\x05en_us\x08\x00\x01\x7f\x01\x00\x00\x00";
        assert_eq!(
            preferences,
            Some(Packet {
                id: 0,
                payload: expected.to_vec()
            })
        );
    }

    fn swap_fixture_session() -> OfflineSession {
        spawned_fixture_session(begin())
    }

    fn spawned_fixture_session(mut state: OfflineSession) -> OfflineSession {
        let wire = FrameCodec::new();
        state.step(&login_finished()).unwrap();
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        state.step(&wire.encode(7, dimension).unwrap()).unwrap();
        state.step(&[1, 3]).unwrap();
        state.enter_play().unwrap();
        assert_eq!(
            state.enable_fixture_inventory_swaps(),
            Err(SessionError::WrongPhase)
        );
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        feed_swap_fixture(&mut state, play::CLIENTBOUND_LOGIN, login);
        assert_eq!(
            state.enable_fixture_inventory_swaps(),
            Err(SessionError::WrongPhase)
        );
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &[0; 61]);
        state
    }

    fn feed_swap_fixture(state: &mut OfflineSession, id: i32, fields: &[u8]) -> Step {
        let frame = FrameCodec::new().encode(id, fields).unwrap();
        state.step(&frame).unwrap()
    }

    fn respawn_test_string(body: &mut Vec<u8>, value: &str) {
        crate::protocol::encode_varint(value.len() as i32, body);
        body.extend(value.as_bytes());
    }

    fn respawn_test_spawn(index: u8, name: &str) -> Vec<u8> {
        // CommonPlayerSpawnInfo, preserving the exact 26.2 order and widths.
        let mut body = vec![index];
        respawn_test_string(&mut body, name);
        body.extend(42i64.to_be_bytes());
        // Creative, absent previous mode, debug, flat, death, cooldown, sea level.
        body.extend([1, 0xff, 0, 0, 0, 0, 63]);
        body
    }

    fn respawn_test_session() -> OfflineSession {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        respawn_test_configure(state)
    }

    fn respawn_test_configure(state: OfflineSession) -> OfflineSession {
        let mut state = prepose_test_configure(state);
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &[0; 61]);
        state
    }

    fn prepose_test_configure(mut state: OfflineSession) -> OfflineSession {
        let mut registry = Vec::new();
        respawn_test_string(&mut registry, "minecraft:dimension_type");
        registry.push(2);
        for (id, min_y, height, sky) in [
            ("minecraft:overworld", -64i32, 384i32, 1),
            ("minecraft:the_nether", 0, 256, 0),
        ] {
            respawn_test_string(&mut registry, id);
            registry.extend(b"\x01\x0a\x03\x00\x05min_y");
            registry.extend(min_y.to_be_bytes());
            registry.extend(b"\x03\x00\x06height");
            registry.extend(height.to_be_bytes());
            registry.extend(b"\x01\x00\x0chas_skylight");
            registry.extend([sky, 0]);
        }
        feed_swap_fixture(&mut state, 7, &registry);
        let mut biomes = Vec::new();
        respawn_test_string(&mut biomes, "minecraft:worldgen/biome");
        biomes.push(1);
        respawn_test_string(&mut biomes, "minecraft:plains");
        biomes.push(0); // omitted entry data; no biome names are used to render.
        feed_swap_fixture(&mut state, 7, &biomes);
        feed_swap_fixture(&mut state, 3, &[]);
        state.enter_play().unwrap();
        let mut login = vec![0, 0, 0, 23, 0, 2];
        respawn_test_string(&mut login, "minecraft:overworld");
        respawn_test_string(&mut login, "minecraft:the_nether");
        login.extend([20, 8, 6, 0, 1, 0]);
        login.extend(respawn_test_spawn(0, "minecraft:overworld"));
        login.extend([0, 0]); // offline mode, no secure chat enforcement.
        feed_swap_fixture(&mut state, play::CLIENTBOUND_LOGIN, &login);
        state
    }

    fn mining_fixture_setup() -> (OfflineSession, BlockHit) {
        let mut state = OfflineSession::default();
        state.enable_fixture_mining().unwrap();
        state.begin_direct_configuration().unwrap();
        let mut state = respawn_test_configure(state);
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, &[3, 0, 0, 0, 0]);
        let hit = BlockHit {
            position: BlockPosition { x: 8, y: 2, z: 8 },
            face: BlockFace::South,
            cursor: [0.5, 0.6, 1.0],
            inside_block: false,
            world_border: false,
        };
        (state, hit)
    }

    fn mining_inventory(state: &mut OfflineSession, tool: bool) {
        let mut data = vec![0, 1, 46];
        data.extend([0; 36]);
        if tool {
            data.extend([1, 1, 0, 0]);
        } else {
            data.push(0);
        }
        data.extend([0; 10]);
        feed_swap_fixture(state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &data);
    }

    #[test]
    fn fixture_mining_emits_exact_start_stop_abort_and_does_not_release_on_stale_ack() {
        let (mut state, hit) = mining_fixture_setup();
        mining_inventory(&mut state, false);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap(),
            [12, 0x29, 0, 0, 0, 2, 0, 0, 0, 0x80, 2, 3, 1, 2, 0x3f, 0]);
        assert!(!state.fixture_mining_continuation());
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[0]);
        assert!(!state.fixture_mining_continuation());
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        assert!(state.fixture_mining_continuation());
        let mut other = hit;
        other.position.z += 1;
        assert!(state.encode_fixture_mining(other, DigAction::Finish).unwrap().is_empty());
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap(),
            [12, 0x29, 2, 0, 0, 2, 0, 0, 0, 0x80, 2, 3, 2]);
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[2]);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 3);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap(),
            [12, 0x29, 1, 0, 0, 2, 0, 0, 0, 0x80, 2, 0, 0]);
        assert!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap().is_empty());
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[0]);
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[3]);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 4);
        assert!(state.take_scene_updates().is_empty());
        assert!(state.inventory.held().is_none());
    }

    #[test]
    fn fixture_mining_denies_unknown_tool_mode_bundle_and_clears_on_respawn() {
        let (mut state, hit) = mining_fixture_setup();
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &[0, 0, 0, 36, 0]);
        assert_eq!(state.fixture_mining_hand(), None);
        mining_inventory(&mut state, true);
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        mining_inventory(&mut state, false);
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, &[3, 0x3f, 0x80, 0, 0]);
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, &[3, 0, 0, 0, 0]);
        feed_swap_fixture(&mut state, 0, &[]);
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        feed_swap_fixture(&mut state, 0, &[]);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 1);
        state.select_hotbar(1).unwrap();
        state.select_hotbar(0).unwrap();
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        let mode = respawn.len() - 7;
        respawn[mode] = 0;
        respawn.push(0);
        feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
        assert_eq!(state.fixture_mining_hand(), None);
        assert!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap().is_empty());
        mining_inventory(&mut state, false);
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &respawn_test_teleport(0));
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 2);
        state.finish_play_input().unwrap();
        assert_eq!(state.fixture_mining_hand(), None);
        assert!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap().is_empty());
    }

    fn mining_wire_slot(count: u8, raw_item: [u8; 2]) -> [u8; 9] {
        [0, 1, 0, 36, count, raw_item[0], raw_item[1], 0, 0]
    }

    #[test]
    fn fixture_mining_classifies_only_selected_exact_component_free_single_tools() {
        use FixtureMiningHand::{Empty, StonePickaxe, WoodenPickaxe};
        let (mut state, hit) = mining_fixture_setup();
        let wood = mining_wire_slot(1, [0xad, 7]);
        let stone = mining_wire_slot(1, [0xb7, 7]);
        let stack = mining_wire_slot(2, [0xad, 7]);
        let axe = mining_wire_slot(1, [0xae, 7]);
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &wood);
        assert_eq!(state.fixture_mining_hand(), None);
        mining_inventory(&mut state, false);
        assert_eq!(state.fixture_mining_hand(), Some(Empty));
        for (wire, expected) in [(wood, Some(WoodenPickaxe)), (stone, Some(StonePickaxe)), (stack, None), (axe, None)] {
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &wire);
            assert_eq!(state.fixture_mining_hand(), expected);
            for action in [DigAction::Finish, DigAction::Abort] {
                assert!(state.encode_fixture_mining(hit, action).unwrap().is_empty());
            }
            if expected.is_none() {
                assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
            }
        }
        let mut elsewhere = wood;
        elsewhere[3] = 37;
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &elsewhere);
        assert_eq!(state.fixture_mining_hand(), None);
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[1]);
        assert_eq!(state.fixture_mining_hand(), Some(WoodenPickaxe));
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 1);

        // Item-stack patch adds no components and removes one (Damage ID 3).
        // Editable inventory refuses the packet; the wire shape cannot
        // collapse into a component-free ItemStack or authorize a STOP.
        let component_slot = [0, 1, 0, 37, 1, 0xad, 7, 0, 1, 3];
        let wire = FrameCodec::new()
            .encode(inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &component_slot).unwrap();
        assert_eq!(state.step(&wire), Err(SessionError::InventoryWire(InventoryError::UnsupportedComponents)));
        assert_eq!(state.fixture_mining_hand(), None);
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
    }

    #[test]
    fn fixture_mining_hand_change_and_restore_are_sticky_even_in_one_bundle() {
        use FixtureMiningHand::{StonePickaxe, WoodenPickaxe};
        let (mut state, hit) = mining_fixture_setup();
        mining_inventory(&mut state, false);
        let wood = mining_wire_slot(1, [0xad, 7]);
        let stone = mining_wire_slot(1, [0xb7, 7]);
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &wood);
        assert_eq!(state.fixture_mining_hand(), Some(WoodenPickaxe));
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 1);
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        assert!(state.fixture_mining_continuation());
        // Repeated exact same authoritative snapshots do not interrupt.
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &wood);
        assert!(!state.fixture_mining_interrupted());
        feed_swap_fixture(&mut state, 0, &[]);
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &stone);
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &wood);
        assert!(!state.fixture_mining_interrupted());
        assert!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap().is_empty());
        feed_swap_fixture(&mut state, 0, &[]);
        assert_eq!(state.fixture_mining_hand(), Some(WoodenPickaxe));
        assert!(state.fixture_mining_interrupted());
        assert!(!state.fixture_mining_continuation());
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap()[12], 0);
        assert!(!state.fixture_mining_interrupted());
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &stone);
        assert_eq!(state.fixture_mining_hand(), Some(StonePickaxe));
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 2);
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[2]);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap()[12], 3);
    }


    fn fixture_table_test_setup() -> (OfflineSession, BlockHit) {
        let mut state = OfflineSession::default();
        state.arm_fixture_table_acquisition().unwrap();
        state.begin_direct_configuration().unwrap();
        let state = respawn_test_configure(state);
        let hit = BlockHit {
            position: BlockPosition { x: 8, y: 2, z: 8 },
            face: BlockFace::South,
            cursor: [0.5, 0.625, 1.0],
            inside_block: false,
            world_border: false,
        };
        (state, hit)
    }

    const FIXTURE_TABLE_OPEN: &[u8] = b"\x02\x0c\x08\x00\x05Craft";

    #[test]
    fn fixture_table_uses_exact_block_once_and_waits_for_menu_not_ack() {
        let (mut state, hit) = fixture_table_test_setup();
        assert!(!state.fixture_table_can_request());
        mining_inventory(&mut state, true);
        assert!(state.encode_fixture_table_use(hit, 5310).unwrap().is_empty());
        mining_inventory(&mut state, false);
        assert!(state.fixture_table_can_request());
        assert!(state.encode_fixture_table_use(hit, 5311).unwrap().is_empty());
        let outside = BlockHit { world_border: true, ..hit };
        assert!(state.encode_fixture_table_use(outside, 5310).unwrap().is_empty());
        feed_swap_fixture(&mut state, 0, &[]);
        assert!(state.encode_fixture_table_use(hit, 5310).unwrap().is_empty());
        feed_swap_fixture(&mut state, 0, &[]);
        assert_eq!(state.encode_fixture_table_use(hit, 5310).unwrap(),
            [
                26, 0x42, 0, 0, 0, 2, 0, 0, 0, 0x80, 2, 3, // Opaque hit position/face.
                0x3f, 0, 0, 0, 0x3f, 0x20, 0, 0, 0x3f, 0x80, 0, 0, 0, 0, 1,
            ],
        );
        assert!(state.encode_fixture_table_use(hit, 5310).unwrap().is_empty());
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::WaitingForMenu);
        assert!(state.encode_fixture_table_use(hit, 5310).unwrap().is_empty());
        assert!(state.fill_fixture_recipe().is_err());
        assert!(state.pickup_fixture_craft_output().is_err());
        feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, FIXTURE_TABLE_OPEN);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::WaitingForSnapshot);
        assert!(state.fixture_craft().snapshot().is_none());
        assert!(state.fill_fixture_recipe().is_err());

        let mut stock = vec![2, 1, 46];
        for slot in 0..46 {
            if slot == 10 { stock.extend([2, 0xa1, 1, 0, 0]); }
            else { stock.push(0); }
        }
        stock.push(0); // no carried item
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &stock);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::Ready);
        assert_eq!(state.fill_fixture_recipe().unwrap(), [4, 0x27, 2, 7, 0]);
        assert!(state.pickup_fixture_craft_output().is_err());
    }

    #[test]
    fn fixture_table_open_is_pending_only_exact_and_one_lifetime() {
        for early_screen in [
            FIXTURE_TABLE_OPEN,
            &b"\x02\x0b\x08\x00\x05Craft"[..],
        ] {
            let (mut state, hit) = fixture_table_test_setup();
            mining_inventory(&mut state, false);
            feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, early_screen);
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);
            assert!(state.encode_fixture_table_use(hit, 5310).unwrap().is_empty());
            feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, FIXTURE_TABLE_OPEN);
            assert!(state.fill_fixture_recipe().is_err());
        }
        let (mut state, hit) = fixture_table_test_setup();
        mining_inventory(&mut state, false);
        state.encode_fixture_table_use(hit, 5310).unwrap();
        feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, b"\x65\x0c\x08\x00\x05Craft"); // 101 is outside the stock counter.
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);
        feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, FIXTURE_TABLE_OPEN);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);

        let (mut state, hit) = fixture_table_test_setup();
        mining_inventory(&mut state, false);
        state.encode_fixture_table_use(hit, 5310).unwrap();
        // A bundled menu does not become authoritative before the delimiter.
        feed_swap_fixture(&mut state, 0, &[]);
        feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, FIXTURE_TABLE_OPEN);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::WaitingForMenu);
        feed_swap_fixture(&mut state, 0, &[]);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::WaitingForSnapshot);
        feed_swap_fixture(&mut state, BLOCK_CHANGED_ACK_ID, &[1]); // Open before ACK also valid.
        feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, FIXTURE_TABLE_OPEN);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);
    }


    fn table_menu_open_fields(id: u8) -> [u8; 10] {
        [id, 12, 8, 0, 5, b'C', b'r', b'a', b'f', b't']
    }

    fn table_menu_stock(id: u8, revision: u8, filled: bool, picked: bool) -> Vec<u8> {
        let mut fields = vec![id, revision, 46];
        for slot in 0..46 {
            match slot {
                0 if filled => fields.extend([4, 63, 0, 0]),
                5 if filled => fields.extend([1, 0xa1, 1, 0, 0]),
                10 => fields.extend([if filled || picked { 1 } else { 2 }, 0xa1, 1, 0, 0]),
                _ => fields.push(0),
            }
        }
        if picked {
            fields.extend([4, 63, 0, 0]);
        } else {
            fields.push(0);
        }
        fields
    }

    #[test]
    fn fixture_table_stock_id_follows_every_command_and_full_snapshot() {
        for id in [1, 100] {
            let (mut state, hit) = fixture_table_test_setup();
            mining_inventory(&mut state, false);
            state.encode_fixture_table_use(hit, 5310).unwrap();
            feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, &table_menu_open_fields(id));
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::WaitingForSnapshot);
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(id, 1, false, false));
            assert_eq!(state.fixture_craft().snapshot().unwrap().container_id, i32::from(id));
            assert_eq!(state.fill_fixture_recipe().unwrap(), [4, 0x27, id, 7, 0]);
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(id, 2, true, false));
            let pickup = state.pickup_fixture_craft_output().unwrap();
            let (body, consumed) = decode_uncompressed_frame(&pickup).unwrap();
            assert_eq!(consumed, pickup.len());
            assert_eq!(&body[..3], &[0x12, id, 2]); // Click Container scopes slot zero to this menu.
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::PickupPending);
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(id, 3, false, true));
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::PickupConfirmed);
            assert_eq!(state.fixture_craft().pickup_cursor().unwrap().count, 4);
            feed_swap_fixture(&mut state, CLIENTBOUND_CONTAINER_CLOSE, &[id]);
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::Closed);
            feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, &table_menu_open_fields(id));
            assert!(state.fixture_craft().pickup_cursor().is_none());
            assert!(state.pickup_fixture_craft_output().is_err());
        }
    }

    #[test]
    fn fixture_table_foreign_or_wrapped_id_cannot_confirm_or_retire_as_owner() {
        for foreign in [inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, CLIENTBOUND_CONTAINER_CLOSE, CLIENTBOUND_OPEN_SCREEN] {
            let (mut state, hit) = fixture_table_test_setup();
            mining_inventory(&mut state, false);
            state.encode_fixture_table_use(hit, 5310).unwrap();
            feed_swap_fixture(&mut state, CLIENTBOUND_OPEN_SCREEN, &table_menu_open_fields(100));
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(100, 1, false, false));
            state.fill_fixture_recipe().unwrap();
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(100, 2, true, false));
            state.pickup_fixture_craft_output().unwrap();
            // 1 would be the wrapped successor of 100, not the currently bound menu.
            let wrong = match foreign {
                inventory_wire::CLIENTBOUND_CONTAINER_CONTENT => table_menu_stock(1, 3, false, true),
                CLIENTBOUND_CONTAINER_CLOSE => vec![1],
                _ => table_menu_open_fields(1).to_vec(),
            };
            feed_swap_fixture(&mut state, foreign, &wrong);
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);
            feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(100, 3, false, true));
            assert!(state.fixture_craft().pickup_cursor().is_none());
            assert!(state.pickup_fixture_craft_output().is_err());
        }

        let mut legacy = OfflineSession::default();
        legacy.arm_fixture_craft_pickup().unwrap();
        legacy.begin_direct_configuration().unwrap();
        let mut legacy = respawn_test_configure(legacy);
        feed_swap_fixture(&mut legacy, CLIENTBOUND_OPEN_SCREEN, &table_menu_open_fields(1));
        assert_eq!(legacy.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);
        assert!(legacy.fixture_craft().snapshot().is_none());
    }


    fn direct_close_test_packet(state: &mut OfflineSession, id: i32, body: &[u8]) -> Vec<u8> {
        state.step_direct_packet(Packet { id, payload: body.to_vec() }).unwrap()
    }

    fn fixture_table_for_close(id: u8, confirm: bool) -> (OfflineSession, BlockHit) {
        let (mut state, hit) = fixture_table_test_setup();
        mining_inventory(&mut state, false);
        state.encode_fixture_table_use(hit, 5310).unwrap();
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        direct_close_test_packet(&mut state, CLIENTBOUND_OPEN_SCREEN, &table_menu_open_fields(id));
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
            &table_menu_stock(id, 1, false, false));
        state.fill_fixture_recipe().unwrap();
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
            &table_menu_stock(id, 2, true, false));
        state.pickup_fixture_craft_output().unwrap();
        if confirm {
            direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
                &table_menu_stock(id, 3, false, true));
        }
        (state, hit)
    }

    #[test]
    fn fixture_table_owner_server_close_is_silent_and_preserves_same_play_world() {
        use crate::fixture_craft::FixtureCraftCloseProof::{None as NoProof, OwnerClosedAfterConfirmedPickup};
        const MENU: u8 = 100;
        let (mut state, hit) = fixture_table_for_close(MENU, true);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::PickupConfirmed);
        assert_eq!(state.fixture_craft().close_proof(), NoProof);
        let entry = state.play_entry().unwrap();
        let (dimension, layout, position) = (entry.dimension.clone(), entry.layout, entry.position);
        let revision = state.position_revision();
        let hotbar = state.hotbar();
        let previous_scene = state.take_scene_updates();
        assert!(previous_scene.is_empty());

        assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
        assert!(direct_close_test_packet(&mut state, 0x11, &[MENU]).is_empty());
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::PickupConfirmed);
        assert_eq!(state.fixture_craft().close_proof(), NoProof);
        assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::Closed);
        assert_eq!(state.fixture_craft().close_proof(), OwnerClosedAfterConfirmedPickup);
        assert!(state.fixture_craft().snapshot().is_none());
        assert!(state.fixture_craft().pickup_cursor().is_none());
        assert_eq!(state.phase, Phase::Play);
        assert_eq!(state.play_entry().unwrap().dimension, dimension);
        assert_eq!(state.play_entry().unwrap().layout, layout);
        assert_eq!(state.play_entry().unwrap().position, position);
        assert_eq!(state.position_revision(), revision);
        assert_eq!(state.hotbar(), hotbar);
        assert!(state.take_scene_updates().is_empty());

        for (id, body) in [
            (CLIENTBOUND_CONTAINER_CLOSE, vec![MENU]),
            (CLIENTBOUND_CONTAINER_CLOSE, vec![1]), // foreign/wrapped ID
            (inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, table_menu_stock(MENU, 4, false, true)),
            (inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, table_menu_stock(1, 4, false, true)),
            (CLIENTBOUND_OPEN_SCREEN, table_menu_open_fields(MENU).to_vec()),
            (CLIENTBOUND_OPEN_SCREEN, table_menu_open_fields(1).to_vec()),
        ] {
            assert!(direct_close_test_packet(&mut state, id, &body).is_empty());
        }
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::Closed);
        assert_eq!(state.fixture_craft().close_proof(), OwnerClosedAfterConfirmedPickup);
        assert!(state.encode_fixture_table_use(hit, 5310).unwrap().is_empty());
        assert!(state.fill_fixture_recipe().is_err());
        assert!(state.pickup_fixture_craft_output().is_err());

        let counter = [0, 0, 0, 0, 0x10, 0x20, 0x30, 0x40];
        let reply = direct_close_test_packet(&mut state, 0x2c, &counter);
        assert_eq!(reply, [9, 0x1c, 0, 0, 0, 0, 0x10, 0x20, 0x30, 0x40]);
        let xyz = [1.25, 65.5, -2.5];
        let movement = state.encode_and_record_movement(Movement {
            change: MovementChange::Position(xyz),
            on_ground: true,
            horizontal_collision: false,
        }).unwrap();
        let (body, consumed) = decode_uncompressed_frame(&movement).unwrap();
        assert_eq!(consumed, movement.len());
        assert_eq!(body[0], 0x1e);
        assert_eq!(body[25], 1);
        assert_eq!(state.play_entry().unwrap().position.unwrap().position, xyz);
        assert_eq!(state.fixture_craft().close_proof(), OwnerClosedAfterConfirmedPickup);
    }

    #[test]
    fn fixture_table_owner_close_without_confirmation_does_not_credit_late_pickup() {
        use crate::fixture_craft::FixtureCraftCloseProof::{None as NoProof, OwnerClosed};
        let (mut state, _) = fixture_table_for_close(1, false);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::PickupPending);
        assert!(direct_close_test_packet(&mut state, 0x11, &[1]).is_empty());
        assert_eq!(state.fixture_craft().close_proof(), OwnerClosed);
        assert!(direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
            &table_menu_stock(1, 3, false, true)).is_empty());
        assert_eq!(state.fixture_craft().close_proof(), OwnerClosed);
        assert!(state.fixture_craft().pickup_cursor().is_none());

        for body in [&[2][..], &[1, 0][..]] {
            let (mut state, _) = fixture_table_for_close(1, true);
            assert!(direct_close_test_packet(&mut state, 0x11, body).is_empty());
            assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::NotConfirmed);
            assert_eq!(state.fixture_craft().close_proof(), NoProof);
            assert!(direct_close_test_packet(&mut state, 0x11, &[1]).is_empty());
            assert_eq!(state.fixture_craft().close_proof(), NoProof);
            assert!(state.fixture_craft().pickup_cursor().is_none());
            assert_eq!(state.phase, Phase::Play);
        }
    }


    #[test]
    fn fixture_oak_door_section_updates_commit_complete_pairs_without_outbound_actions() {
        let mut state = respawn_test_session();
        let baseline = state.position_revision();
        assert!(state.take_scene_updates().is_empty());
        let closed = &[0, 0, 0, 0, 0, 0, 0, 0, 2, 0x82, 0xd1, 0x88, 0x0b, 0x83, 0xd1, 0x86, 0x0b];
        let opened = &[0, 0, 0, 0, 0, 0, 0, 0, 2, 0x82, 0x91, 0x88, 0x0b, 0x83, 0x91, 0x86, 0x0b];
        for (wire, expected) in [(closed, [5666, 5658]), (opened, [5664, 5656]), (closed, [5666, 5658])] {
            assert!(state.step_direct_packet(Packet { id: 0, payload: vec![] }).unwrap().is_empty());
            assert!(state.step_direct_packet(Packet { id: 0x54, payload: wire.to_vec() }).unwrap().is_empty());
            assert!(state.take_scene_updates().is_empty(), "no half or whole pair before bundle close");
            assert!(state.step_direct_packet(Packet { id: 0, payload: vec![] }).unwrap().is_empty());
            let updates = state.take_scene_updates();
            assert!(matches!(&updates[..], [SceneUpdate::Blocks(changes)] if changes == &[
                BlockMutation { x: 8, y: 2, z: 8, state_id: expected[0] },
                BlockMutation { x: 8, y: 3, z: 8, state_id: expected[1] },
            ]));
            assert_eq!(state.position_revision(), baseline);
        }
        let counter = [0, 0, 0, 0, 0x10, 0x20, 0x30, 0x40];
        assert_eq!(
            state.step_direct_packet(Packet { id: 0x2c, payload: counter.to_vec() }).unwrap(),
            [9, 0x1c, 0, 0, 0, 0, 0x10, 0x20, 0x30, 0x40],
        );
        let movement = state.encode_and_record_movement(Movement {
            change: MovementChange::Position([8.25, 64.0, -2.0]),
            on_ground: true,
            horizontal_collision: false,
        }).unwrap();
        let (body, consumed) = decode_uncompressed_frame(&movement).unwrap();
        assert_eq!(consumed, movement.len());
        assert_eq!(body[0], 0x1e);
        assert_eq!(body[25], 1);

        // Truncate only the second half of an otherwise plausible opened pair.
        // The section packet is invalid and must not enqueue its first change.
        assert_eq!(
            state.step_direct_packet(Packet { id: 0x54, payload: opened[..opened.len() - 1].to_vec() }),
            Err(SessionError::BlockUpdate(block_updates::BlockUpdateError::Truncated)),
        );
        assert!(state.take_scene_updates().is_empty());
    }


    fn fixture_door_test_setup(armed: bool) -> (OfflineSession, BlockHit, crate::block_registry::ClosedOakDoorPair) {
        let mut state = OfflineSession::default();
        if armed {
            state.arm_fixture_door_use().unwrap();
        }
        state.begin_direct_configuration().unwrap();
        let state = respawn_test_configure(state);
        let hit = BlockHit {
            position: BlockPosition { x: 8, y: 2, z: 8 },
            face: BlockFace::South,
            cursor: [0.5, 0.625, 0.1875],
            inside_block: false,
            world_border: false,
        };
        let pair = crate::block_registry::closed_oak_door_pair([8, 2, 8], |pos| match pos {
            [8, 2, 8] => Some(5666),
            [8, 3, 8] => Some(5658),
            _ => None,
        }).unwrap();
        (state, hit, pair)
    }

    // VarLong field bytes for stock 26.2 exact lower/upper open and lower closed.
    const DOOR_SECTION_LOWER_OPEN: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 0, 1, 0x82, 0x91, 0x88, 0x0b];
    const DOOR_SECTION_UPPER_OPEN: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 0, 1, 0x83, 0x91, 0x86, 0x0b];
    const DOOR_SECTION_LOWER_CLOSED: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 0, 1, 0x82, 0xd1, 0x88, 0x0b];

    #[test]
    fn fixture_door_use_requires_explicit_ready_and_writes_only_exact_main_hand_use() {
        let (mut passive, hit, pair) = fixture_door_test_setup(false);
        mining_inventory(&mut passive, false);
        assert!(passive.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        assert!(passive.fixture_door_open_proof().is_none());

        let (mut state, hit, pair) = fixture_door_test_setup(true);
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        mining_inventory(&mut state, true);
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        mining_inventory(&mut state, false);
        assert!(state.fixture_door_use_ready());
        let different = BlockHit { position: BlockPosition { x: 9, ..hit.position }, ..hit };
        assert!(state.encode_fixture_door_use(different, pair).unwrap().is_empty());
        assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
        let bytes = state.encode_fixture_door_use(hit, pair).unwrap();
        assert_eq!(bytes, [
            26, 0x42, 0, 0, 0, 2, 0, 0, 0, 0x80, 2, 3,
            0x3f, 0, 0, 0, 0x3f, 0x20, 0, 0, 0x3e, 0x40, 0, 0, 0, 0, 1,
        ]);
        assert!(state.take_scene_updates().is_empty());
        assert!(state.inventory.held().is_none());
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        assert!(!state.fixture_door_use_ready());
    }

    #[test]
    fn fixture_door_proof_requires_exact_ack_same_pair_and_both_committed_open_halves() {
        for ack_first in [false, true] {
            let (mut state, hit, pair) = fixture_door_test_setup(true);
            mining_inventory(&mut state, false);
            state.encode_fixture_door_use(hit, pair).unwrap();
            if ack_first {
                assert!(direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]).is_empty());
            }
            assert!(state.fixture_door_open_proof().is_none());
            let mut foreign = DOOR_SECTION_UPPER_OPEN.to_vec();
            foreign[9] = 0x93; // local z=9, not selected pair z=8.
            assert!(direct_close_test_packet(&mut state, 0x54, &foreign).is_empty());
            assert!(direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_LOWER_OPEN).is_empty());
            assert!(state.fixture_door_open_proof().is_none());
            assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
            assert!(direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_UPPER_OPEN).is_empty());
            assert!(state.fixture_door_open_proof().is_none());
            assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
            if !ack_first {
                assert!(direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[0]).is_empty());
                assert!(state.fixture_door_open_proof().is_none());
                assert!(direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]).is_empty());
            }
            assert_eq!(state.fixture_door_open_proof(), Some(hit.position));
            assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
            assert!(direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_LOWER_CLOSED).is_empty());
            assert!(state.fixture_door_open_proof().is_none());
            assert!(direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_LOWER_OPEN).is_empty());
            assert!(state.fixture_door_open_proof().is_none(), "later re-open cannot resurrect a revoked witness");
            assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        }
    }

    #[test]
    fn fixture_door_proof_does_not_survive_unload_authoritative_world_reset_or_close() {
        for invalidate in [0, 1, 2] {
            let (mut state, hit, pair) = fixture_door_test_setup(true);
            mining_inventory(&mut state, false);
            state.encode_fixture_door_use(hit, pair).unwrap();
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
            direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_LOWER_OPEN);
            direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_UPPER_OPEN);
            assert_eq!(state.fixture_door_open_proof(), Some(hit.position));
            match invalidate {
                0 => {
                    direct_close_test_packet(&mut state, play_updates::CLIENTBOUND_FORGET_CHUNK, &[0; 8]);
                }
                1 => {
                    let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
                    respawn.push(0);
                    direct_close_test_packet(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
                }
                _ => state.finish_play_input().unwrap(),
            }
            assert!(state.fixture_door_open_proof().is_none());
            assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        }
    }


    #[test]
    fn fixture_door_combined_requires_explicit_current_readonly_selection_and_preserves_readonly() {
        let (_, hit, pair) = fixture_door_test_setup(false);
        let mut state = OfflineSession::default();
        state.arm_fixture_door_use_readonly_chat().unwrap();
        assert_eq!(state.arm_fixture_door_use_readonly_chat(), Err(SessionError::WrongPhase));
        assert!(state.fixture_chat_snapshot().unwrap().lines.is_empty());
        assert!(state.readonly_inventory_view().is_none());
        state.begin_direct_configuration().unwrap();
        let mut state = respawn_test_configure(state);
        assert!(!state.fixture_door_use_ready());
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        mining_inventory(&mut state, true); // current occupied slot 0 in full menu.
        assert!(!state.fixture_door_use_ready()); // full inventory alone is not an explicit selection.
        assert!(direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[2]).is_empty());
        assert!(state.fixture_door_use_ready()); // verified empty, slot 0 remains occupied.
        assert!(direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]).is_empty());
        assert!(!state.fixture_door_use_ready());
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        assert!(state.select_hotbar(2).unwrap().is_empty()); // cannot spoof a selection by sending.
        assert!(!state.fixture_door_use_ready());
        assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
        assert!(direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[2]).is_empty());
        assert!(!state.fixture_door_use_ready());
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
        assert!(direct_close_test_packet(&mut state, 0, &[]).is_empty());
        assert!(state.fixture_door_use_ready());

        assert!(state.encode_block_action(hit, false).unwrap().is_empty());
        assert!(state.encode_block_action(hit, true).unwrap().is_empty());
        assert!(state.encode_entity_action(23, [0.0; 3], true).unwrap().is_empty());
        assert_eq!(state.swap_fixture_hotbar(9, 0), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.fill_fixture_recipe(), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.pickup_fixture_craft_output(), Err(SessionError::FixtureInventoryReadonly));
        assert!(direct_close_test_packet(&mut state, system_chat_wire::SYSTEM_CHAT_ID, b"\x08\0\x04Door\0").is_empty());
        assert!(direct_close_test_packet(&mut state, system_chat_wire::ACTION_BAR_ID, b"\x08\0\x04Open").is_empty());
        let chat = state.fixture_chat_snapshot().unwrap();
        assert_eq!(chat.lines.iter().map(String::as_str).collect::<Vec<_>>(), ["Door"]);
        assert_eq!(chat.overlay, Some("Open"));

        let output = state.encode_fixture_door_use(hit, pair).unwrap();
        let (body, consumed) = decode_uncompressed_frame(&output).unwrap();
        assert_eq!(consumed, output.len());
        assert_eq!(body[0..2], [0x42, 0]);
        assert_eq!(body.last(), Some(&1));
        assert!(direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]).is_empty());
        assert!(state.fixture_door_open_proof().is_none());
        direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_LOWER_OPEN);
        assert!(state.fixture_door_open_proof().is_none());
        direct_close_test_packet(&mut state, 0x54, DOOR_SECTION_UPPER_OPEN);
        assert_eq!(state.fixture_door_open_proof(), Some(hit.position));
        assert!(state.encode_fixture_door_use(hit, pair).unwrap().is_empty());
    }

    #[test]
    fn fixture_door_combined_fails_closed_on_lost_inventory_authority_and_never_arms_other_profiles() {
        let (_, hit, pair) = fixture_door_test_setup(false);
        let mut ordinary = OfflineSession::default();
        ordinary.arm_fixture_readonly_inventory().unwrap();
        ordinary.arm_fixture_system_chat().unwrap();
        ordinary.begin_direct_configuration().unwrap();
        let mut ordinary = respawn_test_configure(ordinary);
        mining_inventory(&mut ordinary, false);
        direct_close_test_packet(&mut ordinary, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]);
        assert!(!ordinary.fixture_door_use_ready());
        assert!(ordinary.encode_fixture_door_use(hit, pair).unwrap().is_empty());

        let mut combined = OfflineSession::default();
        combined.arm_fixture_door_use_readonly_chat().unwrap();
        combined.begin_direct_configuration().unwrap();
        let mut combined = respawn_test_configure(combined);
        mining_inventory(&mut combined, false);
        direct_close_test_packet(&mut combined, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]);
        assert!(combined.fixture_door_use_ready());
        direct_close_test_packet(&mut combined, CLIENTBOUND_OPEN_SCREEN, FIXTURE_TABLE_OPEN);
        assert!(!combined.fixture_door_use_ready()); // last menu-0 evidence withdrawn.
        assert!(combined.encode_fixture_door_use(hit, pair).unwrap().is_empty());

        let mut raw = OfflineSession::default();
        raw.arm_fixture_door_use_readonly_chat().unwrap();
        raw.begin("127.0.0.1", 25565, "Radio", [0; 16]).unwrap();
        assert!(raw.readonly_inventory.is_none());
        assert!(raw.fixture_chat_snapshot().is_none());
        assert!(!raw.fixture_door_use_ready());
    }


    fn durability_mining_setup(tool: [u8; 2]) -> (OfflineSession, BlockHit) {
        let (_, hit) = mining_fixture_setup();
        let mut state = OfflineSession::default();
        state.enable_fixture_mining_readonly().unwrap();
        state.begin_direct_configuration().unwrap();
        let mut state = respawn_test_configure(state);
        direct_close_test_packet(&mut state, player_status::CLIENTBOUND_GAME_EVENT, &[3, 0, 0, 0, 0]);
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT,
            &durability_mining_menu(1, tool, 0));
        assert!(state.fixture_mining_hand().is_none()); // no explicit server-held-slot yet
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]);
        (state, hit)
    }

    fn durability_mining_stack(tool: [u8; 2], wear: u8) -> Vec<u8> {
        let mut stack = vec![1, tool[0], tool[1]];
        if wear == 0 { stack.extend([0, 0]); }
        else { stack.extend([1, 0, 3, wear]); } // one mutable Damage component, no removals.
        stack
    }

    fn durability_mining_menu(revision: u8, tool: [u8; 2], wear: u8) -> Vec<u8> {
        let mut body = vec![0, revision, 46];
        body.extend([0; 36]);
        body.extend(durability_mining_stack(tool, wear));
        body.extend([0; 10]);
        body
    }

    fn durability_mining_slot(revision: u8, slot: u8, tool: [u8; 2], wear: u8) -> Vec<u8> {
        let mut body = vec![0, revision, 0, slot];
        body.extend(durability_mining_stack(tool, wear));
        body
    }

    #[test]
    fn fixture_durability_mining_wear_fence_needs_exact_selected_fresh_slot_delta_and_press() {
        for (wire, hand) in [
            ([0xad, 7], FixtureMiningHand::WoodenPickaxe),
            ([0xb7, 7], FixtureMiningHand::StonePickaxe),
        ] {
            let (mut state, hit) = durability_mining_setup(wire);
            assert_eq!(state.fixture_mining_hand(), Some(hand));
            assert!(state.select_hotbar(1).unwrap().is_empty());
            assert!(state.encode_block_action(hit, false).unwrap().is_empty());
            assert!(state.encode_entity_action(23, [0.0; 3], true).unwrap().is_empty());
            assert_eq!(state.swap_fixture_hotbar(9, 0), Err(SessionError::FixtureInventoryReadonly));
            assert_eq!(state.fill_fixture_recipe(), Err(SessionError::FixtureInventoryReadonly));

            assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 1);
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
            assert_eq!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap()[12], 2);
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[2]);
            assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());

            for (packet, fields) in [
                (inventory_wire::CLIENTBOUND_CONTAINER_SLOT, durability_mining_slot(1, 36, wire, 1)), // same revision
                (inventory_wire::CLIENTBOUND_CONTAINER_SLOT, durability_mining_slot(2, 37, wire, 1)), // wrong slot
                (inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, durability_mining_menu(3, wire, 1)), // full not a wear receipt
            ] {
                assert!(direct_close_test_packet(&mut state, packet, &fields).is_empty());
                assert!(state.fixture_mining_hand().is_none());
                assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
            }
            let valid = durability_mining_slot(4, 36, wire, 1);
            assert!(direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &valid).is_empty());
            assert_eq!(state.fixture_mining_hand(), Some(hand));
            assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
            assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 3);
            assert!(state.take_scene_updates().is_empty());
            assert!(state.inventory.held().is_none(), "read-only evidence never populated editable inventory");
        }
    }

    #[test]
    fn fixture_durability_mining_wrong_wear_and_rollback_cannot_authorize_later_matching_echo() {
        let wire = [0xad, 7];
        for states in [[2, 1, 1], [1, 0, 1]] {
            let (mut state, hit) = durability_mining_setup(wire);
            state.encode_fixture_mining(hit, DigAction::Start).unwrap();
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
            state.encode_fixture_mining(hit, DigAction::Finish).unwrap();
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[2]);
            direct_close_test_packet(&mut state, 0, &[]);
            for (offset, damage) in states.into_iter().enumerate() {
                direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT,
                    &durability_mining_slot(2 + offset as u8, 36, wire, damage));
            }
            direct_close_test_packet(&mut state, 0, &[]);
            assert!(state.fixture_mining_hand().is_none());
            assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        }
    }

    #[test]
    fn fixture_durability_mining_sticks_on_same_class_damage_change_and_restore_inside_bundle() {
        let wire = [0xb7, 7];
        let (mut state, hit) = durability_mining_setup(wire);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 1);
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        assert!(state.fixture_mining_continuation());
        direct_close_test_packet(&mut state, 0, &[]);
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT,
            &durability_mining_slot(2, 36, wire, 1));
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT,
            &durability_mining_slot(3, 36, wire, 0));
        assert!(!state.fixture_mining_interrupted()); // still buffered
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
        direct_close_test_packet(&mut state, 0, &[]);
        assert_eq!(state.fixture_mining_hand(), Some(FixtureMiningHand::StonePickaxe));
        assert!(state.fixture_mining_interrupted());
        assert!(!state.fixture_mining_continuation());
        assert!(state.encode_fixture_mining(hit, DigAction::Finish).unwrap().is_empty());
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Abort).unwrap()[12], 0);
        assert_eq!(state.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 2);
    }

    #[test]
    fn fixture_durability_mining_ignores_aggregate_or_foreign_authority_and_allows_empty_hand() {
        let wire = [0xad, 7];
        let (mut state, hit) = durability_mining_setup(wire);
        state.encode_fixture_mining(hit, DigAction::Start).unwrap();
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        state.encode_fixture_mining(hit, DigAction::Finish).unwrap();
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[2]);

        // No accepted receipt if a positive foreign menu id is observed.
        let mut foreign = durability_mining_slot(2, 36, wire, 1);
        foreign[0] = 2;
        assert!(direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_SLOT, &foreign).is_empty());
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());
        // Re-established menu evidence is not a selected 0x14.
        mining_inventory(&mut state, false);
        direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]);
        assert!(state.encode_fixture_mining(hit, DigAction::Start).unwrap().is_empty());

        let (mut empty, hit) = durability_mining_setup(wire);
        mining_inventory(&mut empty, false);
        assert_eq!(empty.fixture_mining_hand(), Some(FixtureMiningHand::Empty));
        assert_eq!(empty.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 1);
        direct_close_test_packet(&mut empty, BLOCK_CHANGED_ACK_ID, &[1]);
        assert_eq!(empty.encode_fixture_mining(hit, DigAction::Finish).unwrap()[12], 2);
        direct_close_test_packet(&mut empty, BLOCK_CHANGED_ACK_ID, &[2]);
        assert_eq!(empty.encode_fixture_mining(hit, DigAction::Start).unwrap()[12], 3);
    }

    fn respawn_test_teleport(flags: u32) -> Vec<u8> {
        let mut body = vec![0xac, 2]; // absolute teleport ID 300
        for value in [8.25f64, 64.0, -2.25, 0.25, 0.0, -0.25] {
            body.extend(value.to_be_bytes());
        }
        body.extend(94.0f32.to_be_bytes());
        body.extend((-17.0f32).to_be_bytes());
        body.extend(flags.to_be_bytes());
        body
    }



    fn direct_registration_awaiting_play() -> OfflineSession {
        let mut state = OfflineSession::default();
        state.begin_direct_configuration().unwrap();
        let registry = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        direct_close_test_packet(&mut state, 7, registry);
        direct_close_test_packet(&mut state, 3, &[]);
        state.enter_play().unwrap();
        state
    }

    #[test]
    fn direct_early_registration_is_inert_and_ordinary_play_login_still_succeeds() {
        let mut state = direct_registration_awaiting_play();
        let register = b"\x12minecraft:registerlegacy:eag18-synthetic\0legacy:eag18-other\0test:example/path";
        assert!(direct_close_test_packet(&mut state, 0x18, register).is_empty());
        assert_eq!(state.phase, Phase::AwaitingPlayLogin);
        assert!(state.play_entry().is_none());
        assert!(state.take_scene_updates().is_empty());
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        assert!(direct_close_test_packet(&mut state, 0x31, login).is_empty());
        assert_eq!(state.phase, Phase::Play);
        assert!(state.play_entry().unwrap().position.is_none());
        // Post-Login arbitrary custom handling remains the existing receipt-only
        // behavior; we did not impose the early registration grammar on it.
        assert!(direct_close_test_packet(&mut state, 0x18, b"\x0fminecraft:brand\x01X").is_empty());
        assert!(direct_close_test_packet(&mut state, 0x18, b"\x12minecraft:register\0").is_empty());
    }

    #[test]
    fn direct_early_registration_does_not_allow_arbitrary_or_malformed_payload_or_wisp() {
        let register = b"\x12minecraft:registerlegacy:eag18-synthetic";
        let mut java = direct_registration_awaiting_play();
        // The framed step entry is the java/raw/Wisp lane, even with same phase.
        assert_eq!(prepose_test_step(&mut java, 0x18, register),
            Err(SessionError::Play(PlayError::UnsupportedPacket(0x18))));
        let mut config = OfflineSession::default();
        config.begin_direct_configuration().unwrap();
        assert!(matches!(config.step_direct_packet(Packet { id: 0x18, payload: register.to_vec() }),
            Err(SessionError::Configuration(_))));

        for malformed in [
            &b"\x12minecraft:register"[..],
            &b"\x12minecraft:registerlegacy:eag18-one\0"[..],
            &b"\x12minecraft:registerlegacy:eag18-one\0\0legacy:eag18-two"[..],
            &b"\x12minecraft:registerlegacy:\0abc:y"[..],
            &b"\x12minecraft:registerlegacy:eag18-\xff"[..],
            &b"\x12minecraft:registerlegacy:eag18-A"[..],
            &b"\x12minecraft:registerlegacy:eag18:a"[..],
        ] {
            let mut state = direct_registration_awaiting_play();
            assert_eq!(state.step_direct_packet(Packet { id: 0x18, payload: malformed.to_vec() }),
                Err(SessionError::PlayMetadata(PlayMetadataError::InvalidChannelRegistration)));
            assert_eq!(state.phase, Phase::Stopped);
            assert!(state.take_scene_updates().is_empty());
        }
        let mut unrelated = direct_registration_awaiting_play();
        assert_eq!(
            unrelated.step_direct_packet(Packet { id: 0x18, payload: b"\x0fminecraft:brand\x01X".to_vec() }),
            Err(SessionError::Play(PlayError::UnsupportedPacket(0x18))),
        );
    }


    #[test]
    fn direct_early_tab_reset_accepts_only_the_captured_pair_of_empty_components() {
        let empty = [8, 0, 0, 8, 0, 0];
        let mut direct = direct_registration_awaiting_play();
        assert!(direct_close_test_packet(&mut direct, 0x18, b"\x12minecraft:registerlegacy:eag18-synthetic").is_empty());
        assert!(direct_close_test_packet(&mut direct, 0x7a, &empty).is_empty());
        assert_eq!(direct.phase, Phase::AwaitingPlayLogin);
        assert!(direct.play_entry().is_none());
        assert!(direct.take_scene_updates().is_empty());
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        assert!(direct_close_test_packet(&mut direct, 0x31, login).is_empty());
        assert_eq!(direct.phase, Phase::Play);
        let error = SessionError::Play(PlayError::UnsupportedPacket(0x7a));
        assert_eq!(direct.step_direct_packet(Packet { id: 0x7a, payload: empty.to_vec() }), Err(error));

        let mut java = direct_registration_awaiting_play();
        assert_eq!(prepose_test_step(&mut java, 0x7a, &empty),
            Err(SessionError::Play(PlayError::UnsupportedPacket(0x7a))));
        for payload in [
            &empty[..5], // truncated
            &b"\x08\0\0\x08\0\0\x00"[..], // trailing data
            &b"\x08\0\x01A\x08\0\0"[..], // nonempty literal header
            &b"\x08\0\0\x08\0\x01B"[..], // nonempty literal footer
            &b"\x0a\0\x08\0\0"[..],      // alternate compound form not admitted
        ] {
            let mut direct = direct_registration_awaiting_play();
            assert_eq!(direct.step_direct_packet(Packet { id: 0x7a, payload: payload.to_vec() }),
                Err(SessionError::Play(PlayError::UnsupportedPacket(0x7a))));
        }
    }


    #[test]
    fn clear_titles_is_play_only_strict_and_does_not_clear_chat_or_overlay() {
        let mut early = direct_registration_awaiting_play();
        assert_eq!(early.step_direct_packet(Packet { id: 0x0e, payload: vec![1] }),
            Err(SessionError::Play(PlayError::UnsupportedPacket(0x0e))));
        let mut live = OfflineSession::default();
        live.arm_fixture_system_chat().unwrap();
        live.begin_direct_configuration().unwrap();
        let mut live = respawn_test_configure(live);
        direct_close_test_packet(&mut live, system_chat_wire::SYSTEM_CHAT_ID, b"\x08\0\x04text\0");
        direct_close_test_packet(&mut live, system_chat_wire::ACTION_BAR_ID, b"\x08\0\x03bar");
        let revision = live.fixture_chat_snapshot().unwrap().revision;
        for flag in [0, 1] {
            assert!(direct_close_test_packet(&mut live, 0x0e, &[flag]).is_empty());
            assert_eq!(live.phase, Phase::Play);
            let snapshot = live.fixture_chat_snapshot().unwrap();
            assert_eq!(snapshot.revision, revision);
            assert_eq!(snapshot.lines.iter().map(String::as_str).collect::<Vec<_>>(), ["text"]);
            assert_eq!(snapshot.overlay, Some("bar"));
            assert!(live.take_scene_updates().is_empty());
        }

        for (payload, expected) in [
            (&[][..], PlayMetadataError::Truncated),
            (&[2][..], PlayMetadataError::InvalidBoolean(2)),
            (&[255][..], PlayMetadataError::InvalidBoolean(255)),
            (&[0, 0][..], PlayMetadataError::TrailingBytes),
            (&[1, 0][..], PlayMetadataError::TrailingBytes),
        ] {
            let mut java = respawn_test_session();
            assert_eq!(prepose_test_step(&mut java, 0x0e, payload), Err(SessionError::PlayMetadata(expected)));
        }
    }

    fn prepose_test_session() -> OfflineSession {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        prepose_test_configure(state)
    }

    fn prepose_test_chunk(column: [i32; 2], count: usize) -> Vec<u8> {
        let mut chunk = Vec::new();
        for coordinate in column { chunk.extend(coordinate.to_be_bytes()); }
        chunk.push(0); // empty heightmap list
        let sections = [0u8; 8].repeat(count); // uniform air, uniform biome
        crate::protocol::encode_varint(sections.len() as i32, &mut chunk);
        chunk.extend(sections);
        chunk.extend([0; 7]); // no block entities and no light update bits/arrays
        chunk
    }

    fn prepose_test_step(state: &mut OfflineSession, id: i32, fields: &[u8]) -> Result<Step, SessionError> {
        state.step(&FrameCodec::new().encode(id, fields).unwrap())
    }

    #[test]
    fn prepose_chunk_batch_is_validated_and_acked_without_exposing_terrain_until_absolute_pose() {
        let mut state = prepose_test_session();
        assert_eq!(state.phase, Phase::Play);
        assert!(state.play_entry().unwrap().position.is_none());
        assert_eq!(state.position_revision(), 0);
        let motion = Movement { change: MovementChange::StatusOnly, on_ground: true, horizontal_collision: false };
        assert_eq!(state.encode_play_movement(motion), Err(SessionError::WrongPhase));
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, &[13, 0, 0, 0, 0]);
        feed_swap_fixture(&mut state, chunk_flow::CHUNK_CACHE_CENTER_ID, &[0, 0]);
        assert!(state.player_load_request().is_none());
        assert!(feed_swap_fixture(&mut state, chunk_flow::CHUNK_BATCH_START_ID, &[]).send.is_empty());
        let chunk = prepose_test_chunk([0, 0], 24);
        assert!(feed_swap_fixture(&mut state, 0x2d, &chunk).send.is_empty());
        assert!(state.take_scene_updates().is_empty());
        assert_eq!(feed_swap_fixture(&mut state, chunk_flow::CHUNK_BATCH_FINISH_ID, &[1]).send,
            [5, 0x0b, 0x40, 0x80, 0, 0]);
        assert!(feed_swap_fixture(&mut state, CLIENTBOUND_LIGHT_UPDATE, &[0; 8]).send.is_empty());
        assert!(feed_swap_fixture(&mut state, block_updates::CLIENTBOUND_BLOCK_UPDATE, &[0; 9]).send.is_empty());
        assert!(state.take_scene_updates().is_empty());
        assert_eq!(state.pre_pose_scene_updates.len(), 3);
        assert!(state.player_load_request().is_none());
        assert_eq!(state.encode_play_movement(motion), Err(SessionError::WrongPhase));

        let reply = feed_swap_fixture(&mut state, 0x48, &respawn_test_teleport(0)).send;
        let (ack, used) = decode_uncompressed_frame(&reply).unwrap();
        assert_eq!(ack, [0, 0xac, 2]);
        assert_eq!(decode_uncompressed_frame(&reply[used..]).unwrap().0[0], 0x1f);
        let updates = state.take_scene_updates();
        assert!(matches!(&updates[..], [SceneUpdate::Column(chunk, _), SceneUpdate::Light(_), SceneUpdate::Blocks(changes)]
            if chunk.column == [0, 0] && changes.len() == 1));
        assert!(state.pre_pose_scene_updates.is_empty());
        assert!(state.player_load_request().is_some());
        assert_eq!(state.encode_play_movement(motion).unwrap(), [2, 0x21, 1]);
    }

    #[test]
    fn raw_direct_play_keeps_prepose_terrain_hidden_until_packet_position() {
        let mut state = prepose_test_session();
        let cold = Packet { id: 0x2d, payload: prepose_test_chunk([1, -1], 24) };
        assert!(state.step_direct_packet(cold).unwrap().is_empty());
        assert!(state.take_scene_updates().is_empty());
        assert!(state.play_entry().unwrap().position.is_none());
        assert!(state.player_load_request().is_none());

        let anchor = Packet { id: 0x48, payload: respawn_test_teleport(0) };
        assert!(!state.step_direct_packet(anchor).unwrap().is_empty());
        assert!(matches!(&state.take_scene_updates()[..], [SceneUpdate::Column(chunk, _)]
            if chunk.column == [1, -1]));
        assert!(state.take_scene_updates().is_empty());
    }

    #[test]
    fn prepose_scene_fails_closed_before_login_on_malformed_chunk_and_at_caps() {
        let chunk = prepose_test_chunk([0, 0], 24);
        let mut before_login = OfflineSession { phase: Phase::AwaitingPlayLogin, ..Default::default() };
        assert_eq!(prepose_test_step(&mut before_login, 0x2d, &chunk), Err(SessionError::WrongPhase));
        let mut no_biome = prepose_test_session();
        no_biome.catalog = RegistryCatalog::default();
        assert_eq!(prepose_test_step(&mut no_biome, 0x2d, &chunk), Err(SessionError::MissingBiomeRegistry));
        let mut malformed = prepose_test_session();
        assert!(matches!(prepose_test_step(&mut malformed, 0x2d, &chunk[..chunk.len()-1]),
            Err(SessionError::NetworkChunk(_))));
        assert!(malformed.take_scene_updates().is_empty());

        let mut capped = prepose_test_session();
        for _ in 0..MAX_PENDING_SCENE_COLUMNS {
            feed_swap_fixture(&mut capped, 0x2d, &chunk);
        }
        assert_eq!(prepose_test_step(&mut capped, 0x2d, &chunk), Err(SessionError::SceneUpdateLimit));
        assert!(capped.take_scene_updates().is_empty());
        assert!(capped.pre_pose_scene_updates.is_empty());

        let mut capped = prepose_test_session();
        for _ in 0..MAX_PENDING_SCENE_EVENTS {
            feed_swap_fixture(&mut capped, play_updates::CLIENTBOUND_FORGET_CHUNK, &[0; 8]);
        }
        assert_eq!(prepose_test_step(&mut capped, play_updates::CLIENTBOUND_FORGET_CHUNK, &[0; 8]),
            Err(SessionError::SceneUpdateLimit));
        assert!(capped.pre_pose_scene_updates.is_empty());
    }

    #[test]
    fn prepose_reset_exposes_only_reset_and_never_releases_old_world_or_relative_initial_pose() {
        let mut state = prepose_test_session();
        feed_swap_fixture(&mut state, 0x2d, &prepose_test_chunk([1, -2], 24));
        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        respawn.push(0);
        feed_swap_fixture(&mut state, 0x52, &respawn);
        assert!(matches!(&state.take_scene_updates()[..], [SceneUpdate::Reset]));
        assert!(state.pre_pose_scene_updates.is_empty());
        feed_swap_fixture(&mut state, 0x2d, &prepose_test_chunk([-3, 4], 16));
        assert!(state.take_scene_updates().is_empty());
        feed_swap_fixture(&mut state, 0x48, &respawn_test_teleport(0));
        assert!(matches!(&state.take_scene_updates()[..], [SceneUpdate::Column(chunk, _)]
            if chunk.column == [-3, 4] && chunk.projected.section_count == 16));

        let mut rejected = prepose_test_session();
        feed_swap_fixture(&mut rejected, 0x2d, &prepose_test_chunk([1, -2], 24));
        assert_eq!(prepose_test_step(&mut rejected, 0x48, &respawn_test_teleport(1)),
            Err(SessionError::RelativePositionUnsupported(1)));
        assert!(rejected.pre_pose_scene_updates.is_empty());
        assert!(rejected.take_scene_updates().is_empty());
        let mut closed = prepose_test_session();
        feed_swap_fixture(&mut closed, 0x2d, &prepose_test_chunk([0, 0], 24));
        closed.finish_play_input().unwrap();
        assert!(closed.pre_pose_scene_updates.is_empty());
        assert!(closed.take_scene_updates().is_empty());
    }

    fn respawn_test_sound(x_eighths: i32) -> Vec<u8> {
        let mut body = Vec::new();
        // Direct holder avoids any registry assumptions except the verified
        // stone sound preview key.
        body.push(0);
        respawn_test_string(&mut body, "minecraft:block.stone.break");
        body.extend([0, 4]); // no fixed range, Blocks
        for coord in [x_eighths, 512, 0] {
            body.extend(coord.to_be_bytes());
        }
        body.extend(1.0f32.to_be_bytes());
        body.extend(1.0f32.to_be_bytes());
        body.extend(0i64.to_be_bytes());
        body
    }

    #[test]
    fn preview_vitals_require_fresh_world_receipts_and_do_not_clear_gameplay_status() {
        let mut state = OfflineSession::default();
        state.arm_local_preview_vitals().unwrap();
        assert!(state.arm_local_preview_vitals().is_err());
        state.begin_direct_configuration().unwrap();
        let mut state = respawn_test_configure(state);
        let health = b"A\x98\x00\x00\x11@\x00\x00\x00";
        let xp = b"?\x00\x00\x00\x02\x09";
        assert_eq!(state.local_preview_vitals(), Some(Default::default()));
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_HEALTH, health);
        assert!(state.local_preview_vitals().unwrap().health.is_some());
        assert!(state.local_preview_vitals().unwrap().xp.is_none());
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_EXPERIENCE, xp);
        let gameplay = state.status_snapshot();
        assert!(state.local_preview_vitals().unwrap().xp.is_some());

        let mut respawn = respawn_test_spawn(0, "minecraft:overworld");
        respawn.push(3);
        feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
        assert_eq!(state.local_preview_vitals(), Some(Default::default()));
        assert_eq!(state.status_snapshot(), gameplay);
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_EXPERIENCE, xp);
        let fresh = state.local_preview_vitals().unwrap();
        assert!(fresh.health.is_none() && fresh.xp.is_some());
        state.retire_local_preview_vitals();
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_HEALTH, health);
        assert_eq!(state.local_preview_vitals(), None);
        assert_eq!(state.status_snapshot(), gameplay);
    }

    #[test]
    fn same_socket_respawn_clears_old_world_before_new_pose_and_acks_once() {
        let mut state = respawn_test_session();
        let old = state.play_entry().unwrap().layout;
        assert_eq!((old.min_y(), old.section_count(), old.has_skylight()), (-64, 24, true));
        let old_generation = spawn_combat_peer(&mut state, 42);
        let old_entity_revision = state.entity_revision();
        state.step(&[6, 0x2a, 42, 0, 0, 0, 0]).unwrap();
        assert_eq!(state.combat_observations.len(), 1);
        feed_swap_fixture(&mut state, world_sounds::CLIENTBOUND_SOUND, &respawn_test_sound(-16));
        assert_eq!(state.sounds.len(), 1);
        feed_swap_fixture(&mut state, inventory_wire::CLIENTBOUND_PLAYER_INVENTORY, &[0, 2, 1, 0, 0]);
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_HEALTH, b"A\x98\x00\x00\x11@\x00\x00\x00");
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_EXPERIENCE, b"?\x00\x00\x00\x02\x09");
        let retained_hotbar = state.hotbar();
        let retained_status = state.status_snapshot();
        assert!(retained_hotbar.slots[0].is_some());
        assert!(retained_status.health.is_some() && retained_status.xp.is_some());

        for i in 0..MAX_PENDING_SCENE_EVENTS {
            let mut old_column = 99i32.to_be_bytes().to_vec();
            old_column.extend((i as i32).to_be_bytes());
            feed_swap_fixture(&mut state, play_updates::CLIENTBOUND_FORGET_CHUNK, &old_column);
        }
        assert_eq!(state.scene_updates.len(), MAX_PENDING_SCENE_EVENTS);

        // Simulate one completed server bundle, old world to new world, with
        // no consumer drain between packets. Respawn itself emits no reply.
        feed_swap_fixture(&mut state, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]);
        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        respawn.push(3); // Stock keep byte; the following correction is absolute.
        assert!(feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn).send.is_empty());
        assert!(feed_swap_fixture(&mut state, world_sounds::CLIENTBOUND_SOUND, &respawn_test_sound(24)).send.is_empty());
        assert!(feed_swap_fixture(&mut state, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]).send.is_empty());
        assert_eq!(state.phase, Phase::Play);
        let entry = state.play_entry().unwrap();
        assert_eq!(entry.player_id, 23);
        assert_eq!(entry.dimension, "minecraft:the_nether");
        assert_eq!((entry.layout.min_y(), entry.layout.section_count(), entry.layout.has_skylight()), (0, 16, false));
        assert_eq!(entry.position, None);
        assert!(state.entities().is_empty());
        assert!(state.velocity.is_empty());
        assert_ne!(state.entity_revision(), old_entity_revision);
        assert!(state.take_combat_observations().is_empty());
        assert_eq!(state.hotbar(), retained_hotbar);
        assert_eq!(state.status_snapshot(), retained_status);
        let sounds = state.take_sounds();
        assert_eq!(sounds.len(), 1);
        assert_eq!(sounds[0].position, [3.0, 64.0, 0.0]);

        let status = Movement {
            change: MovementChange::StatusOnly,
            on_ground: false,
            horizontal_collision: false,
        };
        assert_eq!(state.encode_play_movement(status), Err(SessionError::WrongPhase));

        let prior_revision = state.position_revision();
        let outbound = feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &respawn_test_teleport(0)).send;
        let (ack, used) = decode_uncompressed_frame(&outbound).unwrap();
        assert_eq!(ack, [0, 0xac, 2]);
        let (echo, next) = decode_uncompressed_frame(&outbound[used..]).unwrap();
        assert_eq!(used + next, outbound.len());
        let position = state.play_entry().unwrap().position.unwrap();
        assert_eq!(position.position, [8.25, 64.0, -2.25]);
        assert_eq!(position.delta_movement, [0.25, 0.0, -0.25]);
        assert_eq!(position.rotation, play::Rotation { yaw: 94.0, pitch: -17.0 });
        let mut expected_echo = vec![0x1f];
        for coord in position.position { expected_echo.extend(coord.to_be_bytes()); }
        expected_echo.extend(94.0f32.to_be_bytes());
        expected_echo.extend((-17.0f32).to_be_bytes());
        expected_echo.push(0);
        assert_eq!(echo, expected_echo);
        assert_eq!(state.position_revision(), prior_revision + 1);
        assert_eq!(state.encode_play_movement(status).unwrap(), [2, 0x21, 0]);

        // First column after the correction must use 16 (Nether) sections,
        // not the old world’s 24. Uniform air and biome use singleton palettes.
        let mut chunk = vec![0; 9]; // chunk x/z and empty heightmap list
        let sections = [0u8; 8].repeat(16);
        crate::protocol::encode_varint(sections.len() as i32, &mut chunk);
        chunk.extend(sections);
        chunk.extend([0; 7]); // no block entities, four empty masks, two empty array lists
        assert!(feed_swap_fixture(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &chunk).send.is_empty());
        assert!(matches!(&state.take_scene_updates()[..], [SceneUpdate::Reset, SceneUpdate::Column(..)]));
        assert_ne!(spawn_combat_peer(&mut state, 42), old_generation);
    }

    #[test]
    fn same_socket_respawn_without_fresh_absolute_base_rejects_relative_correction() {
        let mut state = respawn_test_session();
        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        respawn.push(0);
        assert!(feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn).send.is_empty());
        let frame = FrameCodec::new().encode(play::CLIENTBOUND_POSITION, &respawn_test_teleport(1)).unwrap();
        assert_eq!(state.step(&frame), Err(SessionError::RelativePositionUnsupported(1)));
        assert_eq!(state.phase, Phase::Stopped);
        assert!(state.play_entry().unwrap().position.is_none());
    }

    #[test]
    fn portal_respawn_uses_retained_angles_and_delta_but_fresh_xyz_and_load_proof() {
        let mut state = respawn_test_session();
        let old_pose = respawn_test_teleport(0);
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &old_pose);
        feed_swap_fixture(&mut state, play_liveness::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START);
        let old_proof = state.player_load_request().unwrap();
        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        respawn.push(3);
        feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
        feed_swap_fixture(&mut state, play_liveness::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START);
        assert!(state.play_entry().unwrap().position.is_none());
        assert!(state.player_load_request().is_none());

        let mut teleport = respawn_test_teleport(0x1f8);
        // Use distinct absolute XYZ and a quarter turn on both axes.
        for (index, coordinate) in [-16.25f64, 32.0, 17.0].into_iter().enumerate() {
            let offset = 2 + index * 8;
            teleport[offset..offset + 8].copy_from_slice(&coordinate.to_be_bytes());
        }
        teleport[50..54].copy_from_slice(&90.0f32.to_be_bytes());
        teleport[54..58].copy_from_slice(&90.0f32.to_be_bytes());
        let reply = feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &teleport).send;
        let (ack, used) = decode_uncompressed_frame(&reply).unwrap();
        assert_eq!(ack, [0, 0xac, 2]);
        let (echo, next) = decode_uncompressed_frame(&reply[used..]).unwrap();
        assert_eq!(used + next, reply.len());
        let fresh = state.play_entry().unwrap().position.unwrap();
        assert_eq!(fresh.position, [-16.25, 32.0, 17.0]);
        // Old [1/4, 0, -1/4] rotated -90° about X gives [1/4, 1/4, 0],
        // then -90° about Y gives [0, 1/4, 1/4]; add the packet's delta.
        for (actual, expected) in fresh.delta_movement.into_iter().zip([0.25, 0.25, 0.0]) {
            assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
        }
        assert_eq!(fresh.rotation, play::Rotation { yaw: 184.0, pitch: 73.0 });
        let mut expected_echo = vec![0x1f];
        for coordinate in fresh.position {
            expected_echo.extend(coordinate.to_be_bytes());
        }
        expected_echo.extend(184.0f32.to_be_bytes());
        expected_echo.extend(73.0f32.to_be_bytes());
        expected_echo.push(0);
        assert_eq!(echo, expected_echo);
        assert!(state.respawn_correction.is_none());
        assert!(state.encode_player_loaded(old_proof).unwrap().is_empty());
        let new_proof = state.player_load_request().unwrap();
        assert_eq!(new_proof.section, [-2, 2, 1]);
        assert_eq!(state.encode_player_loaded(new_proof).unwrap(), [1, 0x2c]);
    }

    #[test]
    fn first_portal_correction_rejects_unproved_or_disallowed_relative_bases() {
        for (keep, flags, second_respawn) in [
            (3, 0x1f9, false), // absolute world point is mandatory
            (3, 0x3f8, false), // unknown relative fields fail closed
            (1, 0x1f8, false), // keep attributes alone has no transform
            (3, 0x1f8, true), // a second unanchored respawn cannot inherit stale proof
        ] {
            let mut state = respawn_test_session();
            let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
            respawn.push(keep);
            feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
            if second_respawn {
                feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
            }
            let frame = FrameCodec::new()
                .encode(play::CLIENTBOUND_POSITION, &respawn_test_teleport(flags))
                .unwrap();
            assert_eq!(state.step(&frame), Err(SessionError::RelativePositionUnsupported(flags)));
            assert!(state.play_entry().unwrap().position.is_none());
            assert!(state.player_load_request().is_none());
        }
    }

    const LEVEL_CHUNKS_LOAD_START: &[u8] = &[13, 0, 0, 0, 0];

    #[test]
    fn player_loaded_waits_for_a_current_feet_section_proof_and_encodes_once() {
        let mut state = respawn_test_session();
        assert!(state.player_load_request().is_none()); // initial teleport already acknowledged
        feed_swap_fixture(&mut state, crate::chunk_flow::CHUNK_BATCH_START_ID, &[]);
        let mut chunk = vec![0; 9];
        let sections = [0u8; 8].repeat(24);
        crate::protocol::encode_varint(sections.len() as i32, &mut chunk);
        chunk.extend(sections);
        chunk.extend([0; 7]);
        assert!(feed_swap_fixture(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &chunk).send.is_empty());
        let batch_ack = feed_swap_fixture(&mut state, crate::chunk_flow::CHUNK_BATCH_FINISH_ID, &[1]);
        assert_eq!(batch_ack.send, [5, 0x0b, 0x40, 0x80, 0, 0]);
        assert!(state.player_load_request().is_none());
        // Nonzero reason-13 parameter is not the verified stock sentinel.
        assert!(feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, &[13, 0x3f, 0x80, 0, 0]).send.is_empty());
        assert!(state.player_load_request().is_none());

        feed_swap_fixture(&mut state, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]);
        assert!(feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START).send.is_empty());
        assert!(state.player_load_request().is_none());
        assert!(feed_swap_fixture(&mut state, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]).send.is_empty());
        let prior_feet = state.player_load_request().unwrap();
        assert_eq!(prior_feet.section, [0, 0, 0]);

        let corrected_feet = [-0.25f64, 15.75, -16.01];
        state.encode_and_record_movement(Movement {
            change: MovementChange::Position(corrected_feet),
            on_ground: false,
            horizontal_collision: false,
        }).unwrap();
        assert_eq!(state.play_entry().unwrap().position.unwrap().position, corrected_feet);
        assert_eq!(state.player_load_request(), Some(prior_feet));
        // Only authoritative correction can change the load request, even if
        // it repeats our exact prediction and the stored play pose is unchanged.
        let mut correction = respawn_test_teleport(0);
        for (field, coord) in correction[2..26].chunks_exact_mut(8).zip(corrected_feet) {
            field.copy_from_slice(&coord.to_be_bytes());
        }
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &correction);
        assert!(state.encode_player_loaded(prior_feet).unwrap().is_empty());
        let compiled = state.player_load_request().unwrap();
        assert_eq!(compiled.section, [-1, 0, -2]); // floor feet, not eye height or truncation
        let mut wrong_y = compiled;
        wrong_y.section[1] += 1;
        assert!(state.encode_player_loaded(wrong_y).unwrap().is_empty());

        let bytes = state.encode_player_loaded(compiled).unwrap();
        assert_eq!(bytes, [1, 0x2c]); // uncompressed Java frame; Direct strips length.
        assert_eq!(crate::direct_transport::split_plain_replies(&bytes).unwrap(), [vec![0x2c]]);
        assert!(state.player_load_request().is_none());
        assert!(state.encode_player_loaded(compiled).unwrap().is_empty());
        assert!(feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START).send.is_empty());
        assert!(state.player_load_request().is_none());
    }

    #[test]
    fn player_loaded_rearms_on_respawn_and_rejects_same_section_stale_tokens() {
        let mut state = respawn_test_session();
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &respawn_test_teleport(0));
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START);
        let old = state.player_load_request().unwrap();
        assert_eq!(old.section, [0, 4, -1]);
        assert_eq!(state.encode_player_loaded(old).unwrap(), [1, 0x2c]);

        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        respawn.push(3);
        assert!(feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn).send.is_empty());
        assert!(feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START).send.is_empty());
        assert!(state.player_load_request().is_none()); // reason received; no fresh feet
        assert!(state.encode_player_loaded(old).unwrap().is_empty());

        let correction = feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &respawn_test_teleport(0));
        let (ack, used) = decode_uncompressed_frame(&correction.send).unwrap();
        assert_eq!(ack, [0, 0xac, 2]);
        let (echo, size) = decode_uncompressed_frame(&correction.send[used..]).unwrap();
        assert_eq!(echo[0], 0x1f);
        assert_eq!(used + size, correction.send.len());
        let fresh = state.player_load_request().unwrap();
        assert_eq!(fresh.section, old.section);
        assert_ne!(fresh, old);
        assert!(state.encode_player_loaded(old).unwrap().is_empty());
        // Verify framing inherits the current stream's compression mode.
        assert!(state.framing.set_compression(10));
        assert_eq!(state.encode_player_loaded(fresh).unwrap(), [2, 0, 0x2c]);
        assert!(state.encode_player_loaded(fresh).unwrap().is_empty());
    }

    #[test]
    fn player_loaded_refuses_cross_session_out_of_height_and_closed_proofs() {
        let mut old = respawn_test_session();
        feed_swap_fixture(&mut old, player_status::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START);
        let other = old.player_load_request().unwrap();

        let mut state = respawn_test_session();
        feed_swap_fixture(&mut state, player_status::CLIENTBOUND_GAME_EVENT, LEVEL_CHUNKS_LOAD_START);
        let ready = state.player_load_request().unwrap();
        assert_eq!(other.section, ready.section);
        assert_ne!(other, ready);
        assert!(state.encode_player_loaded(other).unwrap().is_empty());
        let mut correction = respawn_test_teleport(0);
        correction[10..18].copy_from_slice(&320.0f64.to_be_bytes()); // top boundary, exclusive
        feed_swap_fixture(&mut state, play::CLIENTBOUND_POSITION, &correction);
        assert!(state.player_load_request().is_none());
        assert!(state.encode_player_loaded(ready).unwrap().is_empty());

        old.finish_play_input().unwrap();
        assert!(old.player_load_request().is_none());
        assert!(old.encode_player_loaded(other).unwrap().is_empty());
    }

    #[test]
    fn framed_play_disconnect_stops_incoming_processing_without_exposing_reason() {
        for in_play in [false, true] {
            let phase = || if in_play { Phase::Play } else { Phase::AwaitingPlayLogin };
            let mut session = OfflineSession { phase: phase(), ..OfflineSession::default() };
            let frame = session.framing.encode(0x20, b"\x08\x00\x05abcde").unwrap();
            assert_eq!(session.step(&frame), Err(SessionError::PlayDisconnected));
            assert_eq!(session.phase, Phase::Stopped);
            let mut direct = OfflineSession { phase: phase(), ..OfflineSession::default() };
            assert_eq!(direct.step_direct_packet(Packet {
                id: play::CLIENTBOUND_DISCONNECT,
                payload: vec![8, 0, 2, b'O', b'K'],
            }), Err(SessionError::PlayDisconnected));
            assert_eq!(direct.phase, Phase::Stopped);
        }
    }

    #[test]
    fn bounded_crafting_pickup_framing_and_full_snapshot_proof() {
        let mut state = OfflineSession::default();
        assert_eq!(
            state.pickup_fixture_craft_output(),
            Err(SessionError::WrongPhase)
        );
        let mut ordinary = swap_fixture_session();
        assert_eq!(
            ordinary.pickup_fixture_craft_output(),
            Err(SessionError::FixtureCraft(FixtureCraftError::NotReady))
        );
        fn direct_packet(state: &mut OfflineSession, id: i32, payload: &[u8]) -> Vec<u8> {
            state.step_direct_packet(Packet { id, payload: payload.to_vec() }).unwrap()
        }
        fn direct_craft(mut state: OfflineSession) -> OfflineSession {
            state.begin_direct_configuration().unwrap();
            direct_packet(&mut state, 7, b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00");
            direct_packet(&mut state, 3, &[]);
            state.enter_play().unwrap();
            direct_packet(&mut state, play::CLIENTBOUND_LOGIN, b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00");
            direct_packet(&mut state, play::CLIENTBOUND_POSITION, &[0; 61]);
            direct_packet(&mut state, 0x3b, b"\x02\x0c\x08\x00\x05Craft");
            state
        }
        state.arm_fixture_craft_pickup().unwrap();
        let mut state = direct_craft(state);
        assert_eq!(
            state.swap_fixture_hotbar(9, 8),
            Err(SessionError::FixtureMenuUnsafe)
        );
        let contents = |revision: u8, filled: bool, picked: bool| {
            let mut fields = vec![2, revision, 46];
            for slot in 0..46 {
                match slot {
                    0 if filled => fields.extend([4, 63, 0, 0]),
                    5 if filled => fields.extend([1, 0xa1, 1, 0, 0]),
                    10 => fields.extend([if filled || picked { 1 } else { 2 }, 0xa1, 1, 0, 0]),
                    _ => fields.push(0),
                }
            }
            if picked {
                fields.extend([4, 63, 0, 0]);
            } else {
                fields.push(0);
            }
            fields
        };
        direct_packet(&mut state, 0x12, &contents(1, false, false));
        assert_eq!(state.fill_fixture_recipe(), Ok(vec![4, 0x27, 2, 7, 0]));
        direct_packet(&mut state, 0x12, &contents(2, true, false));
        let mut legacy = OfflineSession::default();
        legacy.arm_fixture_craft().unwrap();
        assert!(legacy.arm_fixture_craft_pickup().is_err());
        let mut legacy = direct_craft(legacy);
        direct_packet(&mut legacy, 0x12, &contents(1, false, false));
        assert_eq!(legacy.fill_fixture_recipe(), Ok(vec![4, 0x27, 2, 7, 0]));
        direct_packet(&mut legacy, 0x12, &contents(2, true, false));
        assert_eq!(legacy.fixture_craft().output().map(|stack| stack.count), Some(4));
        assert_eq!(legacy.pickup_fixture_craft_output(), Err(SessionError::FixtureCraft(FixtureCraftError::NotReady)));

        let mut raw = OfflineSession::default();
        raw.arm_fixture_craft_pickup().unwrap();
        raw.begin("127.0.0.1", 25565, "Radio", PROFILE).unwrap();
        let mut raw = spawned_fixture_session(raw);
        feed_swap_fixture(&mut raw, 0x3b, b"\x02\x0c\x08\x00\x05Craft");
        feed_swap_fixture(&mut raw, 0x12, &contents(1, false, false));
        assert_eq!(raw.fill_fixture_recipe(), Ok(vec![4, 0x27, 2, 7, 0]));
        feed_swap_fixture(&mut raw, 0x12, &contents(2, true, false));
        assert_eq!(raw.pickup_fixture_craft_output(), Err(SessionError::FixtureCraft(FixtureCraftError::NotReady)));

        let bundle = crate::play_bundle::BUNDLE_DELIMITER_ID;
        assert!(direct_packet(&mut state, bundle, &[]).is_empty());
        assert_eq!(state.check_fixture_craft_pickup(), Err(SessionError::WrongPhase));
        assert_eq!(state.pickup_fixture_craft_output(), Err(SessionError::WrongPhase));
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::OutputAvailable);
        assert!(direct_packet(&mut state, bundle, &[]).is_empty());
        assert_eq!(state.check_fixture_craft_pickup(), Ok(()));
        let pickup = state.pickup_fixture_craft_output().unwrap();
        assert_eq!(
            pickup,
            [19, 0x12, 2, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 5, 0, 1, 63, 4, 0, 0]
        );
        assert_eq!(
            state.fixture_craft().status(),
            FixtureCraftStatus::PickupPending
        );
        assert_eq!(state.fixture_craft().pickup_cursor(), None);
        direct_packet(&mut state, 0x14, &[2, 3, 0, 5, 0]);
        direct_packet(&mut state, 0x60, &[4, 63, 0, 0]);
        assert_eq!(
            state.fixture_craft().status(),
            FixtureCraftStatus::PickupPending
        );
        assert_eq!(state.fixture_craft().pickup_cursor(), None);
        direct_packet(&mut state, 0x12, &contents(3, false, true));
        assert_eq!(
            state.fixture_craft().status(),
            FixtureCraftStatus::PickupConfirmed
        );
        assert_eq!(
            state.fixture_craft().pickup_cursor(),
            Some(ItemStack {
                item_id: 63,
                count: 4
            })
        );
        assert_eq!(
            state.pickup_fixture_craft_output(),
            Err(SessionError::FixtureCraft(
                FixtureCraftError::PickupAlreadyRequested
            ))
        );
        direct_packet(&mut state, 0x11, &[2]);
        assert_eq!(state.fixture_craft().status(), FixtureCraftStatus::Closed);
        assert_eq!(state.fixture_craft().pickup_cursor(), None);
        let mut broken = OfflineSession::default();
        broken.arm_fixture_craft_pickup().unwrap();
        let mut broken = direct_craft(broken);
        direct_packet(&mut broken, 0x12, &contents(1, false, false));
        broken.fill_fixture_recipe().unwrap();
        direct_packet(&mut broken, 0x12, &contents(2, true, false));
        broken.pickup_fixture_craft_output().unwrap();
        direct_packet(&mut broken, bundle, &[]);
        direct_packet(&mut broken, 0x12, &contents(3, false, true));
        direct_packet(&mut broken, 0x12, &[]);
        assert_eq!(broken.fixture_craft().pickup_cursor(), None);
        assert!(broken.step_direct_packet(Packet { id: bundle, payload: vec![] }).is_err());
        assert_eq!(broken.fixture_craft().status(), FixtureCraftStatus::Disconnected);
        assert_eq!(broken.fixture_craft().pickup_cursor(), None);
        assert_eq!(broken.pickup_fixture_craft_output(), Err(SessionError::WrongPhase));
    }

    /// Independent snapshot vectors with one source slot and an optional
    /// server-confirmed move to the last hotbar slot.
    fn fixture_container_fields(state: u8, after_swap: bool) -> Vec<u8> {
        let mut body = vec![0, state, 46];
        for index in 0..46 {
            if index == if after_swap { 44 } else { 9 } {
                body.extend([64, 0xac, 2, 0, 0]);
            } else {
                body.push(0);
            }
        }
        body.push(0);
        body
    }

    #[test]
    fn preview_projection_defaults_to_verified_and_cannot_change_after_join() {
        let mut session = OfflineSession::default();
        assert_eq!(session.projection_policy, ProjectionPolicy::VerifiedOnly);
        assert_eq!(
            session.set_fixture_projection(ProjectionPolicy::IncludeUnverified),
            Ok(())
        );
        session.phase = Phase::Login;
        assert_eq!(
            session.set_fixture_projection(ProjectionPolicy::VerifiedOnly),
            Err(SessionError::WrongPhase)
        );
        assert_eq!(
            session.projection_policy,
            ProjectionPolicy::IncludeUnverified
        );
    }

    #[test]
    fn fixture_inventory_swap_stays_off_through_normal_play_entry_and_menu_content() {
        let mut pre_play = OfflineSession::default();
        assert_eq!(
            pre_play.enable_fixture_inventory_swaps(),
            Err(SessionError::WrongPhase)
        );
        assert_eq!(
            pre_play.swap_fixture_hotbar(9, 8),
            Err(SessionError::WrongPhase)
        );
        let mut state = swap_fixture_session();
        feed_swap_fixture(&mut state, 0x12, &fixture_container_fields(7, false));
        assert_eq!(
            state.swap_fixture_hotbar(9, 8),
            Err(SessionError::InventorySwap(
                InventorySwapError::InactiveMenu
            ))
        );
        state.enable_fixture_inventory_swaps().unwrap();
        // Snapshots received before explicit arming cannot authorize swaps.
        assert_eq!(
            state.swap_fixture_hotbar(9, 8),
            Err(SessionError::InventorySwap(
                InventorySwapError::MissingSnapshot
            ))
        );
    }

    #[test]
    fn fixture_swap_button_check_never_reserves_a_request() {
        let mut state = swap_fixture_session();
        state.enable_fixture_inventory_swaps().unwrap();
        assert_eq!(
            state.check_fixture_hotbar_swap(9, 8),
            Err(SessionError::InventorySwap(
                InventorySwapError::MissingSnapshot
            ))
        );
        feed_swap_fixture(&mut state, 0x12, &fixture_container_fields(7, false));
        assert_eq!(state.check_fixture_hotbar_swap(9, 8), Ok(()));
        assert_eq!(state.check_fixture_hotbar_swap(9, 8), Ok(()));
        assert!(!state.fixture_inventory_swap_pending());
        assert!(state.swap_fixture_hotbar(9, 8).is_ok());
        assert_eq!(
            state.check_fixture_hotbar_swap(9, 8),
            Err(SessionError::InventorySwap(
                InventorySwapError::WaitingForSnapshot
            ))
        );
        state.disable_fixture_inventory_swaps();
        assert_eq!(
            state.check_fixture_hotbar_swap(9, 8),
            Err(SessionError::FixtureMenuUnsafe)
        );
    }
    #[test]
    fn fixture_inventory_swap_frames_authoritative_cursor_and_never_predicts_visible_items() {
        let mut state = swap_fixture_session();
        state.enable_fixture_inventory_swaps().unwrap();
        feed_swap_fixture(&mut state, 0x12, &fixture_container_fields(7, false));
        feed_swap_fixture(&mut state, 0x60, &[2, 3, 0, 0]);
        let outbound = state.swap_fixture_hotbar(9, 8).unwrap();
        assert_eq!(
            decode_uncompressed_frame(&outbound).unwrap().0,
            [0x12, 0, 7, 0, 9, 8, 2, 2, 0, 9, 0, 0, 44, 1, 0xac, 2, 64, 0, 0, 1, 3, 2, 0, 0]
        );
        assert_eq!(state.hotbar().slots[8], None);
        assert!(state.fixture_inventory_swap_pending());
        let waiting = Err(SessionError::InventorySwap(
            InventorySwapError::WaitingForSnapshot,
        ));
        assert_eq!(state.swap_fixture_hotbar(9, 8), waiting);
        // A real single-slot correction applies without enabling a second click.
        feed_swap_fixture(&mut state, 0x14, &[0, 8, 0, 44, 64, 0xac, 2, 0, 0]);
        assert_eq!(
            state.hotbar().slots[8],
            Some(ItemStack {
                item_id: 300,
                count: 64
            })
        );
        assert_eq!(state.swap_fixture_hotbar(9, 8), waiting);
        feed_swap_fixture(&mut state, 0x12, &fixture_container_fields(8, true));
        assert!(!state.fixture_inventory_swap_pending());
        let subsequent = state.swap_fixture_hotbar(9, 8).unwrap();
        assert_eq!(
            decode_uncompressed_frame(&subsequent).unwrap().0,
            [0x12, 0, 8, 0, 9, 8, 2, 2, 0, 9, 1, 0xac, 2, 64, 0, 0, 0, 44, 0, 0]
        );
    }

    #[test]
    fn fixture_inventory_swap_does_not_rearm_after_foreign_screen_or_container() {
        for (id, fields) in [
            (0x3b, &[2, 0, 8, 0, 0][..]),
            (0x29, &[2, 3, 0, 0, 0, 1][..]),
            (0x14, &[2, 3, 0, 9, 0][..]),
        ] {
            let mut early = swap_fixture_session();
            feed_swap_fixture(&mut early, id, fields);
            assert_eq!(
                early.enable_fixture_inventory_swaps(),
                Err(SessionError::FixtureMenuUnsafe)
            );

            let mut active = swap_fixture_session();
            active.enable_fixture_inventory_swaps().unwrap();
            feed_swap_fixture(&mut active, 0x12, &fixture_container_fields(7, false));
            active.swap_fixture_hotbar(9, 8).unwrap();
            feed_swap_fixture(&mut active, id, fields);
            assert!(!active.fixture_inventory_swap_pending());
            feed_swap_fixture(&mut active, 0x12, &fixture_container_fields(8, true));
            assert_eq!(
                active.swap_fixture_hotbar(9, 8),
                Err(SessionError::FixtureMenuUnsafe)
            );
        }
    }

    #[test]
    fn answers_without_storing_cookies_and_accepts_empty_tag_map() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let frame = |id, body| FrameCodec::new().encode(id, body).unwrap();
        let key = b"\x0dminecraft:key";
        assert!(state
            .step(&frame(0x0a, b"\x0dminecraft:key\x01\x55"))
            .unwrap()
            .send
            .is_empty());
        let reply = state.step(&frame(0, key)).unwrap().send;
        assert_eq!(
            decode_uncompressed_frame(&reply).unwrap().0,
            b"\x01\x0dminecraft:key\x00"
        );
        assert!(state.step(&frame(0x0d, b"\x00")).unwrap().send.is_empty());
    }

    #[test]
    fn play_entry_requires_dimension_then_resolves_relative_updates() {
        let mut state = begin();
        let wire = FrameCodec::new();
        state.step(&login_finished()).unwrap();
        assert_eq!(state.enter_play(), Err(SessionError::WrongPhase));
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        state.step(&wire.encode(7, dimension).unwrap()).unwrap();
        state.step(&[1, 3]).unwrap();
        state.enter_play().unwrap();
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        state
            .step(&wire.encode(play::CLIENTBOUND_LOGIN, login).unwrap())
            .unwrap();
        let entry = state.play_entry().unwrap();
        assert_eq!(entry.player_id, 23);
        assert_eq!(entry.layout.min_y(), -64);
        assert!(entry.position.is_none());

        let mut position = vec![0xac, 2];
        for value in [2.0f64, 72.0, -3.0, 0.0, 0.0, 0.0] {
            position.extend(value.to_be_bytes());
        }
        position.extend([0; 12]);
        let ack = state
            .step(&wire.encode(play::CLIENTBOUND_POSITION, &position).unwrap())
            .unwrap();
        assert_eq!(&ack.send[..4], &[3, 0, 0xac, 2]);
        assert_eq!(
            decode_uncompressed_frame(&ack.send[4..]).unwrap().0[0],
            0x1f
        );
        assert_eq!(
            state.play_entry().unwrap().position.unwrap().position,
            [2.0, 72.0, -3.0]
        );
        let movement = Movement {
            change: play::MovementChange::StatusOnly,
            on_ground: true,
            horizontal_collision: false,
        };
        assert_eq!(state.encode_play_movement(movement).unwrap(), [2, 0x21, 1]);
        *position.last_mut().unwrap() = 1;
        state
            .step(&wire.encode(play::CLIENTBOUND_POSITION, &position).unwrap())
            .unwrap();
        assert_eq!(
            state.play_entry().unwrap().position.unwrap().position,
            [4.0, 72.0, -3.0]
        );
        assert_eq!(state.position_revision(), 2);
        let keep = wire
            .encode(
                play_updates::CLIENTBOUND_KEEP_ALIVE,
                &(-19_i64).to_be_bytes(),
            )
            .unwrap();
        assert_eq!(
            decode_uncompressed_frame(&state.step(&keep).unwrap().send)
                .unwrap()
                .0,
            [vec![0x1c], (-19_i64).to_be_bytes().to_vec()].concat()
        );
        let forget = wire
            .encode(
                play_updates::CLIENTBOUND_FORGET_CHUNK,
                &[0, 0, 0, 4, 255, 255, 255, 251],
            )
            .unwrap();
        state.step(&forget).unwrap();
        assert!(matches!(
            &state.take_scene_updates()[..],
            [SceneUpdate::Unload([-5, 4])]
        ));
    }

    #[test]
    fn installs_dimension_layout_by_wire_index_without_guessing_missing_packs() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let payload = b"\x18minecraft:dimension_type\x02\x07missing\x00\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        let frame = FrameCodec::new().encode(7, payload).unwrap();
        state.step(&frame).unwrap();
        assert_eq!(state.dimension_layout(0), None);
        let layout = state.dimension_layout(1).unwrap();
        assert_eq!(layout.min_y(), -64);
        assert_eq!(layout.section_count(), 24);
        assert_eq!(state.dimension_layout(-1), None);
    }

    #[test]
    fn configuration_declines_optional_packs_and_rejects_required_packs() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let url = b"https://radio-fixture.invalid/test.zip";
        let mut push = vec![0x19; 16];
        push.push(url.len() as u8);
        push.extend(url);
        push.extend([0, 0, 0]); // empty hash, optional, no prompt
        let wire = FrameCodec::new();
        let decline = state
            .step(
                &wire
                    .encode(config_safety::RESOURCE_PACK_PUSH_ID, &push)
                    .unwrap(),
            )
            .unwrap()
            .send;
        let message = decode_uncompressed_frame(&decline).unwrap().0;
        assert_eq!(message[0], config_safety::RESOURCE_PACK_RESPONSE_ID);
        assert_eq!(&message[1..17], &[0x19; 16]);
        assert_eq!(message[17], 1);
        let required = push.len() - 2;
        push[required] = 1;
        assert_eq!(
            state.step(
                &wire
                    .encode(config_safety::RESOURCE_PACK_PUSH_ID, &push)
                    .unwrap()
            ),
            Err(SessionError::RequiredResourcePackUnsupported)
        );
        assert_eq!(state.phase, Phase::Stopped);
    }

    #[test]
    fn stores_registry_wire_order_and_rejects_duplicate_catalog_packets() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        let registry = b"\x07\x04test\x02\x01z\x00\x01a\x01\x0a\x00";
        let frame = FrameCodec::new().encode(7, &registry[1..]).unwrap();
        assert!(state.step(&frame).unwrap().send.is_empty());
        let data = state.catalog().registry("minecraft:test").unwrap();
        assert_eq!(data.entries[0].id, "minecraft:z");
        assert_eq!(data.entries[1].id, "minecraft:a");
        assert!(!data.entries[0].data_present && data.entries[1].data_present);
        let flags = FrameCodec::new().encode(0x0c, b"\x01\x07vanilla").unwrap();
        assert!(state.step(&flags).unwrap().send.is_empty());
        assert_eq!(state.catalog().features().unwrap(), &["minecraft:vanilla"]);
        assert!(matches!(state.step(&frame), Err(SessionError::Catalog(_))));
        assert_eq!(state.phase, Phase::Stopped);
    }

    #[test]
    fn coalesced_login_and_configuration_are_processed_in_distinct_phases() {
        let mut state = begin();
        let mut bytes = login_finished();
        bytes.extend([2, 0x0e, 0, 1, 3]);
        let ack = state.step(&bytes).unwrap();
        assert!(ack.packet_complete);
        assert_login_reply(&ack.send, None);
        assert_eq!(state.phase, Phase::Configuration);
        let packs = state.step(&bytes[ack.consumed..]).unwrap();
        assert_eq!(packs.send, [2, 7, 0]);
        let finish = state.step(&bytes[ack.consumed + packs.consumed..]).unwrap();
        assert_eq!(finish.send, [1, 3]);
        assert_eq!(state.phase, Phase::ConfigurationFinished);
        assert_eq!(state.step(&[]), Err(SessionError::WrongPhase));
    }

    #[test]
    fn buffers_partial_frames_without_requiring_resubmission() {
        let mut state = begin();
        let finished = login_finished();
        assert_eq!(
            state.step(&finished[..5]).unwrap(),
            Step {
                consumed: 5,
                packet_complete: false,
                send: Vec::new()
            },
        );
        assert_eq!(state.phase, Phase::Login);
        assert_login_reply(&state.step(&finished[5..]).unwrap().send, None);
    }

    #[test]
    fn splits_old_and_new_framing_and_preserves_coalesced_suffixes() {
        let mut state = begin();
        assert!(!state.step(&[2]).unwrap().packet_complete); // split old-mode packet
        let mut chunk = vec![3, 10]; // compression threshold 10
        chunk.extend_from_slice(&COMPRESSED_LOGIN_FINISH[..5]);
        let negotiation = state.step(&chunk).unwrap();
        assert_eq!(
            negotiation,
            Step {
                consumed: 2,
                packet_complete: true,
                send: Vec::new()
            }
        );
        let partial = state.step(&chunk[negotiation.consumed..]).unwrap();
        assert_eq!(
            partial,
            Step {
                consumed: 5,
                packet_complete: false,
                send: Vec::new()
            }
        );
        assert_eq!(state.phase, Phase::Login);

        let mut chunk = COMPRESSED_LOGIN_FINISH[5..].to_vec();
        chunk.extend([3, 0, 0x0e, 0, 2, 0, 3]); // size-zero compression headers for small packets
        let ack = state.step(&chunk).unwrap();
        assert_eq!(ack.consumed, COMPRESSED_LOGIN_FINISH.len() - 5);
        assert_login_reply(&ack.send, Some(10));
        assert_eq!(state.phase, Phase::Configuration);
        let packs = state.step(&chunk[ack.consumed..]).unwrap();
        assert_eq!(packs.send, [3, 0, 7, 0]);
        let finish = state.step(&chunk[ack.consumed + packs.consumed..]).unwrap();
        assert_eq!(finish.send, [2, 0, 3]);
        assert_eq!(state.phase, Phase::ConfigurationFinished);
    }

    #[test]
    fn zero_threshold_compresses_even_the_single_byte_ack() {
        let mut state = begin();
        let mut chunk = vec![2, 3, 0];
        chunk.extend(COMPRESSED_LOGIN_FINISH);
        let negotiation = state.step(&chunk).unwrap();
        assert_eq!(negotiation.consumed, 3);
        let ack = state.step(&chunk[negotiation.consumed..]).unwrap();
        assert_eq!(&ack.send[..2], [10, 1]);
        assert_login_reply(&ack.send, Some(0));
    }

    #[test]
    fn encryption_and_repeated_negotiation_stop_the_exchange() {
        let mut state = begin();
        assert_eq!(
            state.step(&[5, 1, 0, 0, 0, 0]),
            Err(SessionError::EncryptionRequired)
        );
        assert_eq!(state.phase, Phase::Stopped);
        assert_eq!(state.step(&[1, 3]), Err(SessionError::WrongPhase));

        let mut state = begin();
        let negative_threshold = [6, 3, 0xff, 0xff, 0xff, 0xff, 0x0f];
        assert!(state.step(&negative_threshold).unwrap().send.is_empty());
        assert_eq!(
            state.step(&[2, 3, 0]),
            Err(SessionError::RepeatedCompression)
        );
        assert_eq!(state.phase, Phase::Stopped);

        let mut state = begin();
        assert!(state.step(&negative_threshold).unwrap().send.is_empty());
        assert_login_reply(&state.step(&login_finished()).unwrap().send, None);
    }

    fn spawn_combat_peer(session: &mut OfflineSession, id: u8) -> u64 {
        let mut fields = vec![id];
        fields.extend_from_slice(&[0x13; 16]); // fixture profile UUID
        fields.push(0); // in-range entity_type
        fields.extend_from_slice(&[0; 24 + 5]); // position, LP velocity, angles, data
        assert!(feed_swap_fixture(session, entity_wire::CLIENTBOUND_SPAWN, &fields).send.is_empty());
        session.entities.generation(i32::from(id)).unwrap()
    }

    fn scoped_relative_test(state: &mut OfflineSession, id: u8, dx: i16) {
        let [hi, lo] = dx.to_be_bytes();
        let payload = [id, hi, lo, 0, 0, 0, 0, 0, 0, 1];
        assert!(feed_swap_fixture(state, entity_wire::CLIENTBOUND_RELATIVE_POSITION_ROTATION, &payload).send.is_empty());
    }

    fn scoped_sync_test(state: &mut OfflineSession, id: u8, x: f64, yaw: f32, grounded: bool, teleport: bool) {
        let mut payload = vec![id];
        for value in [x, 0.0, 0.0, 0.375, 0.0, 0.0] {
            payload.extend_from_slice(&value.to_be_bytes());
        }
        payload.extend_from_slice(&yaw.to_be_bytes());
        payload.extend_from_slice(&0.0_f32.to_be_bytes());
        if teleport {
            payload.extend_from_slice(&0_u32.to_be_bytes());
        }
        payload.push(u8::from(grounded));
        let kind = if teleport { entity_wire::CLIENTBOUND_TELEPORT } else { entity_wire::CLIENTBOUND_SYNC };
        assert!(feed_swap_fixture(state, kind, &payload).send.is_empty());
    }

    #[test]
    fn scoped_entity_pose_repeats_relative_and_preserves_same_target_sync() {
        use ScopedEntityPoseHint::{Relative, Snap};
        use crate::play_bundle::BUNDLE_DELIMITER_ID as BUNDLE;
        let mut state = swap_fixture_session();
        let generation = spawn_combat_peer(&mut state, 42);
        assert_eq!(state.take_scoped_entity_pose_hints(), BTreeMap::from([(42, (generation, Snap))]));
        feed_swap_fixture(&mut state, BUNDLE, &[]);
        scoped_relative_test(&mut state, 42, 3072);
        scoped_relative_test(&mut state, 42, 3072); // same bytes, another +0.75, not a retransmit
        scoped_sync_test(&mut state, 42, 1.5, 0.0, false, false);
        assert!(state.take_scoped_entity_pose_hints().is_empty());
        assert_eq!(state.entities.get(42).unwrap().position, [0.0, 0.0, 0.0]);
        feed_swap_fixture(&mut state, BUNDLE, &[]);
        assert_eq!(state.take_scoped_entity_pose_hints(), BTreeMap::from([(42, (generation, Relative))]));
        assert_eq!(state.entities.get(42).unwrap().position, [1.5, 0.0, 0.0]);
        assert!(!state.entities.get(42).unwrap().on_ground);
        assert_eq!(state.velocity.get(&42), Some(&[0.375, 0.0, 0.0]));
        scoped_sync_test(&mut state, 42, 1.5, 0.0, true, false);
        scoped_relative_test(&mut state, 42, 0);
        scoped_relative_test(&mut state, 99, 3072);
        assert!(state.take_scoped_entity_pose_hints().is_empty());
    }

    #[test]
    fn scoped_entity_pose_never_blends_across_correction_or_large_coalesced_distance() {
        use ScopedEntityPoseHint::{Relative, Snap};
        let mut state = swap_fixture_session();
        let generation = spawn_combat_peer(&mut state, 42);
        state.take_scoped_entity_pose_hints();
        scoped_relative_test(&mut state, 42, 5632);
        scoped_sync_test(&mut state, 42, 1.375, 0.0, false, false);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(generation, Relative)));
        scoped_relative_test(&mut state, 42, 3072);
        scoped_sync_test(&mut state, 42, 1.25, 0.0, true, false); // corrective Sync
        scoped_relative_test(&mut state, 42, 3072);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(generation, Snap)));

        scoped_sync_test(&mut state, 42, 2.0, 0.0, true, true); // even an exact same-target teleport is a barrier
        scoped_relative_test(&mut state, 42, 3072);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(generation, Snap)));
        assert_eq!(state.take_entity_snaps().into_iter().collect::<Vec<_>>(), vec![42]);
        scoped_relative_test(&mut state, 42, 5632);
        scoped_relative_test(&mut state, 42, 5632);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(generation, Snap)));
        assert_eq!(state.entities.get(42).unwrap().position, [5.5, 0.0, 0.0]);
        scoped_sync_test(&mut state, 42, 5.5, 90.0, true, false);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(generation, Snap)));
        scoped_relative_test(&mut state, 42, 8193);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(generation, Snap)));
    }

    #[test]
    fn scoped_entity_pose_never_outlives_despawn_same_id_reuse_or_world_reset() {
        use ScopedEntityPoseHint::Snap;
        let mut state = respawn_test_session();
        let old_generation = spawn_combat_peer(&mut state, 42);
        state.take_scoped_entity_pose_hints();
        scoped_relative_test(&mut state, 42, 1024);
        feed_swap_fixture(&mut state, entity_wire::CLIENTBOUND_REMOVE, &[1, 42]);
        assert!(state.take_scoped_entity_pose_hints().is_empty());
        let new_generation = spawn_combat_peer(&mut state, 42);
        assert_ne!(old_generation, new_generation);
        scoped_relative_test(&mut state, 42, 1024);
        assert_eq!(state.take_scoped_entity_pose_hints().get(&42), Some(&(new_generation, Snap)));
        scoped_relative_test(&mut state, 42, 1024);
        let mut respawn = respawn_test_spawn(1, "minecraft:the_nether");
        respawn.push(3);
        feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
        assert!(state.take_scoped_entity_pose_hints().is_empty());
        assert!(state.entities.is_empty());
    }

    #[test]
    fn combat_packets_never_send_or_change_health_or_entity_pose() {
        use crate::entity_combat_wire::{DamageEvent, HurtAnimation};
        let mut state = swap_fixture_session();
        let generation = spawn_combat_peer(&mut state, 42);
        let status = state.status_snapshot();
        let entity = *state.entities().get(42).unwrap();
        let revision = state.entity_revision();
        let unknown = [6, 0x2a, 99, 0, 0, 0, 0];
        assert!(state.step(&unknown).unwrap().send.is_empty());
        assert!(state.take_combat_observations().is_empty());

        // These are literal 776 TCP frames: known local hurt and remote damage.
        assert!(state.step(&[6, 0x2a, 23, 0xc2, 0xb4, 0, 0]).unwrap().send.is_empty());
        assert!(state.step(&[6, 0x19, 42, 0, 0x18, 0x2b, 0]).unwrap().send.is_empty());
        assert_eq!(state.take_combat_observations(), [
            CombatObservation {
                victim: CombatVictim::LocalPlayer(23),
                packet: CombatPacket::Hurt(HurtAnimation { victim_id: 23, yaw: -90.0 }),
            },
            CombatObservation {
                victim: CombatVictim::RemoteEntity { id: 42, generation },
                packet: CombatPacket::Damage(DamageEvent {
                    victim_id: 42, source_type_id: 0, source_cause_id: Some(23),
                    source_direct_id: Some(42), source_position: None,
                }),
            },
        ]);
        assert!(state.take_combat_observations().is_empty());
        assert_eq!(state.status_snapshot(), status);
        assert_eq!(state.entities().get(42), Some(&entity));
        assert_eq!(state.entity_revision(), revision);
    }

    #[test]
    fn combat_queue_does_not_cross_despawn_reuse_respawn_or_disconnect() {
        let mut state = swap_fixture_session();
        let old = spawn_combat_peer(&mut state, 42);
        state.step(&[6, 0x2a, 23, 0, 0, 0, 0]).unwrap();
        state.step(&[6, 0x2a, 42, 0, 0, 0, 0]).unwrap();
        state.step(&[3, 0x4d, 1, 42]).unwrap(); // remove remote fixture ID
        let newest = spawn_combat_peer(&mut state, 42);
        assert_ne!(old, newest);
        state.step(&[6, 0x2a, 42, 0x3f, 0x80, 0, 0]).unwrap();
        let events = state.take_combat_observations();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].victim, CombatVictim::LocalPlayer(23));
        assert_eq!(events[1].victim, CombatVictim::RemoteEntity { id: 42, generation: newest });
        state.step(&[6, 0x2a, 23, 0, 0, 0, 0]).unwrap();
        let respawn = b"\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00";
        feed_swap_fixture(&mut state, play::CLIENTBOUND_RESPAWN, respawn);
        assert!(state.take_combat_observations().is_empty());
        state.step(&[6, 0x2a, 23, 0, 0, 0, 0]).unwrap();
        state.finish_play_input().unwrap();
        assert!(state.take_combat_observations().is_empty());
    }

    #[test]
    fn native_combat_queue_caps_and_malformed_packet_discards_pending_observations() {
        use crate::entity_combat_wire::HurtAnimation;
        let mut state = swap_fixture_session();
        for yaw in 0..MAX_COMBAT_OBSERVATIONS + 2 {
            let mut wire = vec![6, 0x2a, 23];
            wire.extend((yaw as f32).to_be_bytes());
            assert!(state.step(&wire).unwrap().send.is_empty());
        }
        let pending = state.take_combat_observations();
        assert_eq!(pending.len(), MAX_COMBAT_OBSERVATIONS);
        assert_eq!(pending[0].packet, CombatPacket::Hurt(HurtAnimation { victim_id: 23, yaw: 2.0 }));

        state.step(&[6, 0x2a, 23, 0, 0, 0, 0]).unwrap();
        assert_eq!(state.step(&[6, 0x19, 42, 0, 0, 0, 2]), Err(SessionError::CombatWire(CombatWireError::InvalidBoolean)));
        assert_eq!(state.phase, Phase::Stopped);
        assert!(state.take_combat_observations().is_empty());
    }

    #[test]
    fn server_links_are_ignored_during_configuration_and_play_without_replies() {
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        // Config packet ID 0x10 followed by a built-in Website link.
        let mut config = vec![26, 0x10, 1, 1, 6, 21];
        config.extend_from_slice(b"https://radio.invalid");
        assert!(state.step(&config).unwrap().send.is_empty());
        assert_eq!(state.phase, Phase::Configuration);
        assert_eq!(state.step(&[1, 3]).unwrap().send, [1, 3]);

        let mut state = swap_fixture_session();
        assert!(state.step(&[3, 0x89, 0x01, 0]).unwrap().send.is_empty());
        assert_eq!(state.phase, Phase::Play);
        assert_eq!(state.step(&[4, 0x89, 0x01, 0, 0]),
            Err(SessionError::Play(PlayError::ServerLinks(crate::server_links::ServerLinksError::TrailingBytes))));
    }

    #[test]
    fn play_startup_metadata_leaves_session_and_outgoing_stream_unchanged() {
        let mut state = swap_fixture_session();
        let prior_position = state.play_entry().unwrap().position;
        let prior_entity_revision = state.entity_revision;
        state.take_scene_updates();

        let commands: &[u8] = &[0x10, 2, 0, 1, 1, 5, 0, 4, b'h', b'e', b'l', b'p', 0];
        let mut profile = vec![0x46, 1, 1];
        profile.extend([0x24; 16]);
        profile.extend([5, b'R', b'a', b'd', b'i', b'o', 0]);
        let mut remove = vec![0x45, 1];
        remove.extend([0x24; 16]);
        let recipes: &[u8] = &[0x85, 1, 0, 1, 2, 1, 5, 0xb7, 2, 2, 0, 0];

        for body in [commands, &profile, &remove, recipes] {
            let frame = state.encode_body(body).unwrap();
            let step = state.step(&frame).unwrap();
            assert_eq!(step.consumed, frame.len());
            assert!(step.send.is_empty());
            assert_eq!(state.phase, Phase::Play);
            assert_eq!(state.play_entry().unwrap().position, prior_position);
            assert_eq!(state.entity_revision, prior_entity_revision);
            assert!(state.take_scene_updates().is_empty());
        }
    }

    #[test]
    fn malformed_startup_metadata_still_stops_the_strict_session() {
        let mut state = swap_fixture_session();
        let invalid = state.encode_body(&[0x10, 0, 0]).unwrap();
        assert!(matches!(
            state.step(&invalid),
            Err(SessionError::Play(PlayError::CommandTree(_)))
        ));
        assert_eq!(state.phase, Phase::Stopped);
    }

    #[test]
    fn startup_environment_and_attributes_are_not_teleports_or_state_changes() {
        let mut state = swap_fixture_session();
        let prior_status = state.player_status;
        let prior_position = state.play_entry().unwrap().position;
        let prior_dimension = state.play_entry().unwrap().dimension.clone();
        let prior_entity_revision = state.entity_revision;
        state.take_scene_updates();

        let mut default_spawn = vec![0x61, 20];
        default_spawn.extend_from_slice(b"minecraft:the_nether");
        default_spawn.extend([0xff, 0xff, 0xff, 0x80, 0, 0, 0x30, 0x40]);
        default_spawn.extend([0x42, 0xb4, 0, 0, 0, 0, 0, 0]);
        let permissions: &[u8] = &[0x22, 0, 0, 0, 23, 28];
        let recipe_book: &[u8] = &[0x4c, 1, 0, 0, 1, 0, 0, 0, 1];
        let attributes: &[u8] = &[0x83, 1, 23, 1, 23, 0x3f, 0xf0, 0, 0, 0, 0, 0, 0, 0];

        for packet in [&default_spawn, permissions, recipe_book, attributes] {
            let input = state.encode_body(packet).unwrap();
            let step = state.step(&input).unwrap();
            assert_eq!(step.consumed, input.len());
            assert!(step.send.is_empty());
            assert_eq!(state.phase, Phase::Play);
            assert_eq!(state.player_status, prior_status);
            assert_eq!(state.play_entry().unwrap().position, prior_position);
            assert_eq!(state.play_entry().unwrap().dimension, prior_dimension);
            assert_eq!(state.entity_revision, prior_entity_revision);
            assert!(state.take_scene_updates().is_empty());
        }
    }

    #[test]
    fn equipment_and_entity_data_do_not_change_the_tracked_entity() {
        let mut state = swap_fixture_session();
        let generation = spawn_combat_peer(&mut state, 42);
        let entity = *state.entities().get(42).unwrap();
        let status = state.status_snapshot();
        let revision = state.entity_revision();
        state.take_scene_updates();
        let equipment: &[u8] = &[0x66, 42, 0x80, 1, 0xbf, 7, 0, 0, 5, 1, 0xe2, 7, 0, 0];
        let metadata: &[u8] = &[0x63, 42, 9, 3, 0x41, 0xa0, 0, 0, 16, 8, 1, 0xff];
        for body in [equipment, metadata] {
            let input = state.encode_body(body).unwrap();
            let result = state.step(&input).unwrap();
            assert_eq!(result.consumed, input.len());
            assert!(result.send.is_empty());
            assert_eq!(state.phase, Phase::Play);
            assert_eq!(state.status_snapshot(), status);
            assert_eq!(state.entities().generation(42), Some(generation));
            assert_eq!(*state.entities().get(42).unwrap(), entity);
            assert_eq!(state.entity_revision(), revision);
            assert!(state.take_scene_updates().is_empty());
            assert!(state.take_combat_observations().is_empty());
        }
    }

    #[test]
    fn validated_server_presentation_packets_never_modify_play_state() {
        let mut state = swap_fixture_session();
        let prior_status = state.status_snapshot();
        let prior_position = state.play_entry().unwrap().position;
        state.take_scene_updates();

        // Objective Test (integer), sidebar assignment, score, and reset.
        let objective: &[u8] = &[0x6a, 1, b'v', 0, 8, 0, 4, b'T', b'e', b's', b't', 0, 0];
        let display: &[u8] = &[0x62, 1, 1, b'v'];
        let score: &[u8] = &[0x6e, 1, b'k', 1, b'v', 7, 0, 0];
        let reset: &[u8] = &[0x4f, 1, b'k', 1, 1, b'v'];
        let member: &[u8] = &[0x6d, 1, b't', 3, 1, 1, b'k'];
        let mut boss = vec![0x09];
        boss.extend([0x24; 16]);
        // Even effect flags are validated as metadata, not acted upon.
        boss.extend([0, 8, 0, 1, b'B', 0x3f, 0, 0, 0, 2, 0, 7]);

        for body in [objective, display, score, reset, member, &boss] {
            let input = state.encode_body(body).unwrap();
            let result = state.step(&input).unwrap();
            assert_eq!(result.consumed, input.len());
            assert!(result.send.is_empty());
            assert_eq!(state.phase, Phase::Play);
            assert_eq!(state.status_snapshot(), prior_status);
            assert_eq!(state.play_entry().unwrap().position, prior_position);
            assert!(state.take_scene_updates().is_empty());
            assert!(state.take_combat_observations().is_empty());
        }
    }

    #[test]
    fn direct_head_yaw_is_generation_bound_and_bundle_atomic() {
        fn packet(s: &mut OfflineSession, id: i32, payload: &[u8]) -> Result<Vec<u8>, SessionError> {
            s.step_direct_packet(Packet { id, payload: payload.to_vec() })
        }
        let mut s = OfflineSession::default();
        s.arm_fixture_head_yaw().unwrap();
        assert_eq!(s.arm_fixture_head_yaw(), Err(SessionError::WrongPhase));
        s.phase = Phase::Play;
        let snapshot = EntitySnapshot {
            id: 42, kind: crate::entity_registry::PIG, position: [1.0, 2.0, 3.0],
            yaw: 12.0, pitch: 7.0, on_ground: false,
        };
        s.entities.insert(snapshot).unwrap();
        packet(&mut s, 0, &[]).unwrap();
        packet(&mut s, entity_wire::CLIENTBOUND_ROTATE_HEAD, &[42, 0x40]).unwrap();
        packet(&mut s, entity_wire::CLIENTBOUND_ROTATE_HEAD, &[42, 0xc0]).unwrap();
        assert!(s.take_fixture_head_yaw().is_empty());
        packet(&mut s, 0, &[]).unwrap();
        let facts = s.take_fixture_head_yaw();
        assert_eq!(facts, vec![(EntityLifetime {
            id: 42, generation: s.entities.generation(42).unwrap()
        }, -90.0)]);
        assert_eq!(s.entities.get(42), Some(&snapshot));
        assert!(packet(&mut s, entity_wire::CLIENTBOUND_ROTATE_HEAD, &[99, 0x40]).unwrap().is_empty());
        assert!(s.take_fixture_head_yaw().is_empty());

        packet(&mut s, entity_wire::CLIENTBOUND_ROTATE_HEAD, &[42, 0]).unwrap();
        assert!(packet(&mut s, entity_wire::CLIENTBOUND_ROTATE_HEAD, &[42, 0, 0]).is_err());
        assert!(s.take_fixture_head_yaw().is_empty());
    }

    #[test]
    fn direct_pickup_notice_is_bounded_and_never_mutates_item_or_inventory() {
        fn direct(s: &mut OfflineSession, id: i32, payload: &[u8]) -> Result<Vec<u8>, SessionError> {
            s.step_direct_packet(Packet { id, payload: payload.to_vec() })
        }
        let mut session = OfflineSession::default();
        session.arm_fixture_pickup().unwrap();
        assert_eq!(session.arm_fixture_pickup(), Err(SessionError::WrongPhase));
        session.begin_direct_configuration().unwrap();
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        direct(&mut session, 7, dimension).unwrap();
        direct(&mut session, 3, &[]).unwrap();
        session.enter_play().unwrap();
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        direct(&mut session, play::CLIENTBOUND_LOGIN, login).unwrap();
        let item = EntitySnapshot { id: 42, kind: crate::entity_registry::ITEM, position: [1.0, 2.0, 3.0], yaw: 0.0, pitch: 0.0, on_ground: false };
        let pig = EntitySnapshot { id: 43, kind: crate::entity_registry::PIG, ..item };
        session.entities.insert(item).unwrap();
        session.entities.insert(pig).unwrap();
        let hotbar = session.hotbar();
        let revision = session.entity_revision();
        for payload in [[42, 99, 1], [42, 42, 1], [42, 43, 0], [43, 42, 1]] {
            assert!(direct(&mut session, TAKE_ITEM_ENTITY_ID, &payload).unwrap().is_empty());
            assert!(session.take_fixture_pickup().is_none());
        }

        for _ in 0..32 {
            assert!(direct(&mut session, TAKE_ITEM_ENTITY_ID, &[42, 43, 3]).unwrap().is_empty());
        }
        let notice = session.take_fixture_pickup().unwrap();
        assert_eq!(notice.item.generation, session.entities.generation(42).unwrap());
        assert_eq!(notice.collector.generation, session.entities.generation(43).unwrap());
        assert!(session.take_fixture_pickup().is_none());
        assert_eq!(*session.entities.get(42).unwrap(), item);
        assert_eq!(session.entity_revision(), revision);
        assert_eq!(session.hotbar(), hotbar);

        direct(&mut session, TAKE_ITEM_ENTITY_ID, &[42, 43, 1]).unwrap();
        assert!(direct(&mut session, TAKE_ITEM_ENTITY_ID, &[42, 43, 1, 0]).is_err());
        assert_eq!(session.phase, Phase::Stopped);
        assert!(session.take_fixture_pickup().is_none());
    }

    #[test]
    fn direct_readonly_inventory_receives_without_writes_and_rolls_back_invalid_snapshot() {
        fn direct(s: &mut OfflineSession, id: i32, payload: &[u8]) -> Result<Vec<u8>, SessionError> {
            s.step_direct_packet(Packet { id, payload: payload.to_vec() })
        }
        let mut state = OfflineSession::default();
        state.arm_fixture_readonly_inventory().unwrap();
        assert_eq!(state.arm_fixture_craft(), Err(SessionError::FixtureInventoryReadonly));
        state.begin_direct_configuration().unwrap();
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        direct(&mut state, 7, dimension).unwrap();
        direct(&mut state, 3, &[]).unwrap();
        state.enter_play().unwrap();
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        direct(&mut state, play::CLIENTBOUND_LOGIN, login).unwrap();
        let mut full = vec![0, 1, 46];
        full.extend([0; 36]);
        full.extend([1, 1, 1, 0, 3, 7]);
        full.extend([0; 10]);
        let hotbar = state.hotbar();
        assert!(direct(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &full).unwrap().is_empty());
        assert!(direct(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[2]).unwrap().is_empty());
        let observed = state.readonly_inventory_view();
        assert_eq!(observed.unwrap().component_slots, 1);
        assert_eq!(observed.unwrap().selected_hotbar, Some(2));
        assert!(state.select_hotbar(0).unwrap().is_empty());
        assert_eq!(state.enable_fixture_inventory_swaps(), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.swap_fixture_hotbar(9, 0), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.fill_fixture_recipe(), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.hotbar(), hotbar);
        assert_eq!(state.readonly_inventory_view(), observed);
        let mut malformed = full.clone();
        malformed[1] = 2;
        malformed.pop();
        malformed.extend([1, 1, 1, 0, 1]);
        assert!(direct(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &malformed).is_err());
        assert_eq!(state.phase, Phase::Stopped);
        assert_eq!(state.readonly_inventory_view(), observed);
        state.disconnect_fixture_readonly_inventory();
        assert!(state.readonly_inventory_view().is_none());
        assert_eq!(state.swap_fixture_hotbar(9, 0), Err(SessionError::FixtureInventoryReadonly));
    }

    fn local_preview_inventory_session() -> OfflineSession {
        let mut state = OfflineSession::default();
        state.arm_local_preview_inventory().unwrap();
        assert_eq!(state.arm_local_preview_inventory(), Err(SessionError::FixtureInventoryReadonly));
        state.arm_fixture_system_chat().unwrap();
        state.begin_direct_configuration().unwrap();
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        direct_close_test_packet(&mut state, 7, dimension);
        direct_close_test_packet(&mut state, 3, &[]);
        state.enter_play().unwrap();
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        direct_close_test_packet(&mut state, play::CLIENTBOUND_LOGIN, login);
        direct_close_test_packet(&mut state, play::CLIENTBOUND_POSITION, &[0; 61]);
        assert_eq!(state.arm_local_preview_inventory(), Err(SessionError::WrongPhase));
        state
    }

    fn local_preview_menu_full(revision: u8) -> Vec<u8> {
        let mut full = vec![0, revision, 46];
        full.extend([0; 36]);
        full.extend([1, 0xb7, 7, 0, 0]);
        full.extend([0; 10]);
        full
    }

    fn sandbox_test_session() -> OfflineSession {
        sandbox_test_mode(false, 1)
    }

    fn sandbox_test_mode(survival: bool, mode: u8) -> OfflineSession {
        let mut state = OfflineSession::default();
        if survival { state.arm_sandbox_survival().unwrap(); }
        else { state.arm_sandbox_creative().unwrap(); }
        assert!(state.arm_sandbox_survival().is_err());
        assert!(state.arm_sandbox_creative().is_err());
        assert_eq!(state.begin("127.0.0.1", 25565, "Radio", [0; 16]), Err(SessionError::WrongPhase));
        state.begin_direct_configuration().unwrap();
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        let biomes = b"\x18minecraft:worldgen/biome\x01\x10minecraft:plains\x00";
        direct_close_test_packet(&mut state, 7, dimension);
        direct_close_test_packet(&mut state, 7, biomes);
        direct_close_test_packet(&mut state, 3, &[]);
        state.enter_play().unwrap();
        let mut login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00".to_vec();
        let mode_index = login.iter().position(|byte| *byte == 0xff).unwrap() - 1;
        login[mode_index] = mode;
        direct_close_test_packet(&mut state, play::CLIENTBOUND_LOGIN, &login);
        state
    }

    fn sandbox_stone_chunk(column: [i32; 2]) -> Vec<u8> {
        let mut chunk = prepose_test_chunk(column, 24);
        let section = 11 + 4 * 8; // 24*8 needs a two-byte section-length VarInt.
        chunk[section] = 0x10; // uniform block palette has 4096 stone cells.
        chunk[section + 5] = 1;
        chunk
    }

    fn sandbox_stone_menu(state: &mut OfflineSession) {
        let mut menu = vec![0, 1, 46];
        menu.extend([0; 36]);
        menu.extend([1, 1, 0, 0]);
        menu.extend([0; 10]);
        direct_close_test_packet(state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &menu);
        direct_close_test_packet(state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]);
    }

    fn sandbox_mutation(state: &mut OfflineSession, [x, y, z]: [u32; 3], id: u32) {
        let mut payload = ((u64::from(x) << 38) | (u64::from(z) << 12) | u64::from(y)).to_be_bytes().to_vec();
        crate::protocol::encode_varint(id as i32, &mut payload);
        direct_close_test_packet(state, block_updates::CLIENTBOUND_BLOCK_UPDATE, &payload);
    }

    fn sandbox_hit(x: i32, y: i32, z: i32) -> BlockHit {
        BlockHit {
            position: BlockPosition { x, y, z }, face: BlockFace::Up,
            cursor: [0.5, 1.0, 0.5], inside_block: false, world_border: false,
        }
    }

    #[test]
    fn sandbox_wire_validates_origin_plot_and_reserves_only_complete_exact_sends() {
        let mut state = sandbox_test_session();
        assert!(!state.sandbox_creative_ready());
        direct_close_test_packet(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &sandbox_stone_chunk([1, 0]));
        assert!(state.sandbox_raw_plot().is_none());
        direct_close_test_packet(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &sandbox_stone_chunk([0, 0]));
        sandbox_stone_menu(&mut state);
        assert!(!state.sandbox_creative_ready()); // no first absolute pose.
        direct_close_test_packet(&mut state, play::CLIENTBOUND_POSITION, &[0; 61]);
        assert!(state.sandbox_creative_ready());
        assert_eq!(state.sandbox_raw_plot().unwrap().state([8, 0, 8]), Some(1));
        assert_eq!(state.sandbox_raw_plot().unwrap().state([4, 1, 8]), None);
        assert!(state.encode_block_action(sandbox_hit(8, 1, 8), true).unwrap().is_empty());
        assert!(state.select_hotbar(1).unwrap().is_empty());
        for invalid in [sandbox_hit(4, 1, 8), sandbox_hit(8, 0, 8), sandbox_hit(8, 3, 8)] {
            assert_eq!(state.encode_sandbox_creative(invalid, true), Ok(None));
        }
        let mut invalid = sandbox_hit(8, 1, 8);
        invalid.cursor[0] = f32::NAN;
        assert_eq!(state.encode_sandbox_creative(invalid, true), Ok(None));
        assert_eq!(state.encode_sandbox_creative(sandbox_hit(8, 1, 8), false), Ok(None));

        let (sequence, wire) = state.encode_sandbox_creative(sandbox_hit(8, 1, 8), true).unwrap().unwrap();
        assert_eq!(sequence, 1);
        let (action, used) = decode_uncompressed_frame(&wire).unwrap();
        let (swing, end) = decode_uncompressed_frame(&wire[used..]).unwrap();
        assert_eq!(action, &[0x29, 0, 0, 0, 2, 0, 0, 0, 0x80, 1, 1, 1]);
        assert_eq!(swing, &[0x3f, 0]);
        assert_eq!(used + end, wire.len());
        assert_eq!(state.encode_sandbox_creative(sandbox_hit(9, 1, 8), true), Ok(None));

        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[0]);
        assert_eq!(state.sandbox_creative_ack(), None);
        direct_close_test_packet(&mut state, 0, &[]);
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        sandbox_mutation(&mut state, [8, 1, 8], 0);
        assert_eq!(state.sandbox_creative_ack(), None);
        assert!(state.sandbox_raw_plot().is_none()); // do not lend staged authority.
        direct_close_test_packet(&mut state, 0, &[]);
        assert_eq!(state.sandbox_creative_ack(), Some(1));
        assert_eq!(state.sandbox_raw_plot().unwrap().state([8, 1, 8]), Some(0));
        assert_eq!(state.encode_sandbox_creative(sandbox_hit(8, 1, 8), true), Ok(None));

        let (next, wire) = state.encode_sandbox_creative(sandbox_hit(8, 0, 8), false).unwrap().unwrap();
        assert_eq!(next, 2);
        assert_eq!(decode_uncompressed_frame(&wire).unwrap().0[0], 0x42);
        assert_eq!(state.sandbox_creative_ack(), None);
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
        assert_eq!(state.sandbox_creative_ack(), None);
        direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[2]);
        assert_eq!(state.sandbox_creative_ack(), Some(2));
        state.finish_play_input().unwrap();
        assert_eq!(state.sandbox_creative_ack(), None);
        assert_eq!(state.encode_sandbox_creative(sandbox_hit(8, 1, 8), true), Ok(None));
    }

    #[test]
    fn sandbox_wire_cannot_rearm_after_foreign_menu_or_a_noncanonical_ack() {
        for outcome in [0, 1] {
            let mut state = sandbox_test_session();
            direct_close_test_packet(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &sandbox_stone_chunk([0, 0]));
            direct_close_test_packet(&mut state, play::CLIENTBOUND_POSITION, &[0; 61]);
            sandbox_stone_menu(&mut state);
            assert!(state.sandbox_creative_ready());
            if outcome == 0 {
                direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &[1, 1, 0, 0]);
                sandbox_stone_menu(&mut state);
                assert!(!state.sandbox_creative_ready());
            } else {
                assert!(state.encode_sandbox_creative(sandbox_hit(8, 1, 8), true).unwrap().is_some());
                assert_eq!(state.step_direct_packet(Packet {
                    id: BLOCK_CHANGED_ACK_ID, payload: vec![0x81, 0],
                }), Err(SessionError::ActionAck(AckError::InvalidSequence)));
                assert_eq!(state.sandbox_creative_ack(), None);
                assert_eq!(state.phase, Phase::Stopped);
            }
        }
    }

    fn sandbox_survival_test_pose(state: &mut OfflineSession, x: f64) {
        let mut body = vec![0; 61];
        body[1..9].copy_from_slice(&x.to_be_bytes());
        body[9..17].copy_from_slice(&1.0_f64.to_be_bytes());
        body[17..25].copy_from_slice(&12.5_f64.to_be_bytes());
        direct_close_test_packet(state, play::CLIENTBOUND_POSITION, &body);
    }

    fn sandbox_survival_test_menu(state: &mut OfflineSession) {
        let mut menu = vec![0, 1, 46];
        menu.extend([0; 47]);
        assert!(direct_close_test_packet(state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &menu).is_empty());
        assert!(direct_close_test_packet(state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0]).is_empty());
    }

    fn sandbox_survival_test_lane(mode: u8) -> OfflineSession {
        let mut state = sandbox_test_mode(true, mode);
        direct_close_test_packet(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &sandbox_stone_chunk([0, 0]));
        sandbox_mutation(&mut state, [8, 1, 8], 10);
        sandbox_mutation(&mut state, [10, 1, 8], 10);
        sandbox_survival_test_pose(&mut state, 8.5);
        sandbox_survival_test_menu(&mut state);
        sandbox_survival_test_load(&mut state);
        state.take_scene_updates();
        state
    }

    fn sandbox_survival_test_load(state: &mut OfflineSession) {
        direct_close_test_packet(state, player_status::CLIENTBOUND_GAME_EVENT, &[13, 0, 0, 0, 0]);
        let proof = state.player_load_request().unwrap();
        assert_eq!(state.encode_player_loaded(proof).unwrap(), [1, play::SERVERBOUND_PLAYER_LOADED as u8]);
    }

    #[test]
    fn sandbox_survival_boot_positions_and_rotation_do_not_retire_until_exact_feet_load() {
        for post_load_rotation in [false, true] {
            let mut state = sandbox_test_mode(true, 0);
            direct_close_test_packet(&mut state, CLIENTBOUND_CHUNK_WITH_LIGHT, &sandbox_stone_chunk([0, 0]));
            sandbox_mutation(&mut state, [8, 1, 8], 10);
            sandbox_survival_test_menu(&mut state);
            sandbox_survival_test_pose(&mut state, 8.5);
            sandbox_survival_test_pose(&mut state, 8.6);
            let rotation = [0x43, 0x34, 0, 0, 0, 0x41, 0x90, 0, 0, 0]; // absolute yaw 180°, pitch 18°
            direct_close_test_packet(&mut state, play_updates::CLIENTBOUND_PLAYER_ROTATION, &rotation);
            assert!(state.sandbox_survival_ready());
            let latest = state.play_entry().unwrap().position.unwrap();
            assert_eq!(latest.position, [8.6, 1.0, 12.5]);
            assert_eq!(latest.rotation, play::Rotation { yaw: 180.0, pitch: 18.0 });
            let hit = BlockHit { face: BlockFace::South, ..sandbox_hit(8, 1, 8) };
            assert_eq!(state.encode_sandbox_survival(hit, DigAction::Start, true), Ok(None));
            sandbox_survival_test_load(&mut state);
            assert!(state.sandbox_survival_ready());
            assert_eq!(state.encode_sandbox_survival(hit, DigAction::Start, true).unwrap().unwrap().0, 1);
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
            if post_load_rotation {
                direct_close_test_packet(&mut state, play_updates::CLIENTBOUND_PLAYER_ROTATION, &rotation);
            } else {
                sandbox_survival_test_pose(&mut state, 8.6);
            }
            assert!(!state.sandbox_survival_ready());
            assert_eq!(state.sandbox_survival_ack(), None);
            assert_eq!(state.encode_sandbox_survival(hit, DigAction::Finish, true), Ok(None));
        }
    }

    #[test]
    fn sandbox_survival_needs_stage_ack_and_air_in_both_commit_orders() {
        let mut state = sandbox_survival_test_lane(0);
        assert!(state.sandbox_survival_ready());
        assert!(!state.sandbox_creative_ready());
        let a = BlockHit { face: BlockFace::South, ..sandbox_hit(8, 1, 8) };
        let b = BlockHit { face: BlockFace::West, ..sandbox_hit(10, 1, 8) };
        assert!(state.encode_block_action(a, true).unwrap().is_empty());
        assert!(state.encode_fixture_mining(a, DigAction::Start).unwrap().is_empty());
        assert_eq!(state.encode_sandbox_survival(a, DigAction::Start, false), Ok(None));
        assert_eq!(state.encode_sandbox_survival(a, DigAction::Finish, true), Ok(None));
        assert_eq!(state.encode_sandbox_survival(a, DigAction::Abort, true), Ok(None));
        assert_eq!(state.encode_sandbox_survival(sandbox_hit(8, 0, 8), DigAction::Start, true), Ok(None));

        for (i, (hit, cell)) in [(a, [8, 1, 8]), (b, [10, 1, 8])].into_iter().enumerate() {
            let start = (2 * i + 1) as u8;
            let finish = start + 1;
            let (sequence, wire) = state.encode_sandbox_survival(hit, DigAction::Start, true).unwrap().unwrap();
            let (action, used) = decode_uncompressed_frame(&wire).unwrap();
            let (swing, end) = decode_uncompressed_frame(&wire[used..]).unwrap();
            assert_eq!((sequence, action[0], action[1], action[10], action[11]),
                (u32::from(start), 0x29, 0, hit.face as u8, start));
            assert_eq!(swing, &[0x3f, 0]);
            assert_eq!(used + end, wire.len());

            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[start - 1]);
            assert_eq!(state.sandbox_survival_ack(), None);
            assert_eq!(state.encode_sandbox_survival(hit, DigAction::Finish, true), Ok(None));
            if i == 1 { direct_close_test_packet(&mut state, 0, &[]); }
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[start]);
            if i == 1 {
                assert_eq!(state.sandbox_survival_ack(), None);
                assert!(state.sandbox_raw_plot().is_none());
                direct_close_test_packet(&mut state, 0, &[]);
            }
            assert_eq!(state.sandbox_survival_ack(), Some((DigAction::Start, u32::from(start))));
            let wrong_face = BlockHit { face: BlockFace::Up, ..hit };
            assert_eq!(state.encode_sandbox_survival(wrong_face, DigAction::Finish, true), Ok(None));
            let (sequence, wire) = state.encode_sandbox_survival(hit, DigAction::Finish, true).unwrap().unwrap();
            let (action, used) = decode_uncompressed_frame(&wire).unwrap();
            assert_eq!((sequence, action[0], action[1], action[10], action[11]),
                (u32::from(finish), 0x29, 2, hit.face as u8, finish));
            assert_eq!(used, wire.len()); // no FINISH swing.
            assert_eq!(state.sandbox_survival_ack(), None);

            if i == 0 {
                // Neither ACK nor mutation alone admits the next cycle.
                direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[finish]);
                assert_eq!(state.sandbox_survival_ack(), Some((DigAction::Finish, u32::from(finish))));
                assert_eq!(state.encode_sandbox_survival(b, DigAction::Start, true), Ok(None));
                sandbox_mutation(&mut state, cell, 0);
            } else {
                sandbox_mutation(&mut state, cell, 0);
                assert!(state.sandbox_survival_ack().is_none());
                direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[finish]);
            }
            assert_eq!(state.sandbox_raw_plot().unwrap().state(cell.map(|n| n as i32)), Some(0));
            assert_eq!(state.sandbox_survival_ack(), Some((DigAction::Finish, u32::from(finish))));
            assert_eq!(state.encode_sandbox_survival(hit, DigAction::Start, true), Ok(None));
        }
        assert!(matches!(state.take_scene_updates().as_slice(), [SceneUpdate::Blocks(_), SceneUpdate::Blocks(_)]));
        assert!(state.encode_sandbox_survival(b, DigAction::Start, true).unwrap().is_none());
    }

    #[test]
    fn sandbox_survival_terminal_action_guards_do_not_grant_any_writes() {
        let a = BlockHit { face: BlockFace::South, ..sandbox_hit(8, 1, 8) };
        let wrong = sandbox_survival_test_lane(1);
        assert!(!wrong.sandbox_survival_ready()); // stock Creative cannot enter Survival route.
        for case in [0, 1, 2, 3, 4] {
            let mut state = sandbox_survival_test_lane(0);
            assert_eq!(state.encode_sandbox_survival(a, DigAction::Start, true).unwrap().unwrap().0, 1);
            direct_close_test_packet(&mut state, BLOCK_CHANGED_ACK_ID, &[1]);
            match case {
                0 => state.retire_sandbox_survival(),
                1 => sandbox_mutation(&mut state, [8, 1, 8], 0), // stale/pre-FINISH AIR is not proof.
                2 => sandbox_survival_test_pose(&mut state, 8.5), // authoritative correction invalidates old hold.
                3 => { // Canonical-equivalent but not stock explicit selection.
                    direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_HELD_SLOT, &[0x80, 0]);
                }
                _ => {
                    direct_close_test_packet(&mut state, inventory_wire::CLIENTBOUND_CONTAINER_CONTENT, &[1, 1, 0, 0]);
                }
            }
            sandbox_survival_test_menu(&mut state);
            assert!(!state.sandbox_survival_ready());
            assert_eq!(state.sandbox_survival_ack(), None);
            assert_eq!(state.encode_sandbox_survival(a, DigAction::Finish, true), Ok(None));
            assert_eq!(state.encode_sandbox_survival(a, DigAction::Abort, true), Ok(None));
            let motion = Movement {
                change: MovementChange::Position([8.7, 1.0, 12.3]), on_ground: true, horizontal_collision: false,
            };
            assert!(!state.encode_and_record_movement(motion).unwrap().is_empty());
        }
    }

    #[test]
    fn local_preview_inventory_requires_fresh_full_and_selection_after_invalid_receipts() {
        use inventory_wire::{CLIENTBOUND_CONTAINER_CONTENT as FULL, CLIENTBOUND_CONTAINER_SLOT as SLOT,
            CLIENTBOUND_CURSOR_ITEM as CURSOR, CLIENTBOUND_HELD_SLOT as HELD};
        let mut state = local_preview_inventory_session();
        assert_eq!(state.local_preview_inventory_view(), None);
        let snapshot = local_preview_menu_full(1);
        assert!(direct_close_test_packet(&mut state, FULL, &snapshot).is_empty());
        assert_eq!(state.local_preview_inventory_view(), None);
        assert!(direct_close_test_packet(&mut state, HELD, &[0]).is_empty());
        let view = state.local_preview_inventory_view().unwrap();
        assert_eq!((view.selected_hotbar, view.hotbar[0].count), (Some(0), 1));
        for (id, invalid) in [
            (CURSOR, &[1, 1, 1, 0, 1][..]), // unsupported lengthless component addition
            (FULL, &[0, 1, 46, 0]), // unambiguously truncated menu
            (HELD, &[9]), // not a stock selected hotbar index
            (SLOT, &[0, 2, 0, 46, 0]), // full player menu ends at index 45
        ] {
            assert!(direct_close_test_packet(&mut state, id, invalid).is_empty());
            assert_eq!(state.local_preview_inventory_view(), None);
            assert_eq!(state.readonly_inventory_view(), None);
            assert_eq!(state.phase, Phase::Play);
            assert!(direct_close_test_packet(&mut state, SLOT, &[0, 2, 0, 36, 0]).is_empty());
            assert!(direct_close_test_packet(&mut state, HELD, &[0]).is_empty());
            assert_eq!(state.local_preview_inventory_view(), None);
            assert!(direct_close_test_packet(&mut state, FULL, &snapshot).is_empty());
            assert_eq!(state.local_preview_inventory_view(), Some(view));
        }
        let motion = state.encode_and_record_movement(Movement {
            change: MovementChange::PositionRotation([0.0, 0.0, 0.125],
                play::Rotation { yaw: 0.0, pitch: 0.0 }),
            on_ground: true,
            horizontal_collision: false,
        }).unwrap();
        assert!(!motion.is_empty());
        let token = (-7_i64).to_be_bytes();
        assert!(!direct_close_test_packet(&mut state, play_updates::CLIENTBOUND_KEEP_ALIVE, &token).is_empty());
        assert!(state.select_hotbar(1).unwrap().is_empty());
        assert_eq!(state.swap_fixture_hotbar(9, 0), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.fill_fixture_recipe(), Err(SessionError::FixtureInventoryReadonly));
        assert_eq!(state.local_preview_inventory_view(), Some(view));
    }

    #[test]
    fn local_preview_inventory_never_reuses_foreign_world_or_unrelated_failure_state() {
        use inventory_wire::{CLIENTBOUND_CONTAINER_CONTENT as FULL, CLIENTBOUND_HELD_SLOT as HELD};
        let mut state = local_preview_inventory_session();
        let snapshot = local_preview_menu_full(9);
        let observe_full = |state: &mut OfflineSession| {
            direct_close_test_packet(state, HELD, &[0]);
            direct_close_test_packet(state, FULL, &snapshot);
            assert!(state.local_preview_inventory_view().is_some());
        };
        observe_full(&mut state);
        assert!(direct_close_test_packet(&mut state, FULL, &[2, 0, 0, 0]).is_empty());
        assert!(state.local_preview_inventory_view().is_none());
        direct_close_test_packet(&mut state, FULL, &snapshot);
        assert!(state.local_preview_inventory_view().is_none(), "foreign menu reset the old selected slot too");
        observe_full(&mut state);
        let mut respawn = respawn_test_spawn(0, "minecraft:overworld");
        respawn.push(0);
        direct_close_test_packet(&mut state, play::CLIENTBOUND_RESPAWN, &respawn);
        assert!(state.local_preview_inventory_view().is_none());
        observe_full(&mut state);
        state.finish_play_input().unwrap();
        assert!(state.local_preview_inventory_view().is_none());
        assert!(state.select_hotbar(0).unwrap().is_empty());

        let mut state = local_preview_inventory_session();
        observe_full(&mut state);
        assert!(state.step_direct_packet(Packet {
            id: system_chat_wire::ACTION_BAR_ID,
            payload: vec![8, 0, 2, b'f'], // unrelated packet truncation remains fatal
        }).is_err());
        assert_eq!(state.phase, Phase::Stopped);
        assert!(state.local_preview_inventory_view().is_none());
    }

    #[test]
    fn fixture_chat_is_bounded_committed_inbound_only_and_ephemeral() {
        fn receive(s: &mut OfflineSession, id: i32, payload: &[u8]) -> Result<Vec<u8>, SessionError> {
            s.step_direct_packet(Packet { id, payload: payload.to_vec() })
        }

        let chat = system_chat_wire::SYSTEM_CHAT_ID;
        let bar = system_chat_wire::ACTION_BAR_ID;
        let bundle = crate::play_bundle::BUNDLE_DELIMITER_ID;
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        let respawn = b"\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00";

        let mut session = OfflineSession::default();
        assert!(session.fixture_chat_snapshot().is_none());
        session.arm_fixture_system_chat().unwrap();
        assert_eq!(session.arm_fixture_system_chat(), Err(SessionError::WrongPhase));
        session.begin_direct_configuration().unwrap();
        receive(&mut session, 7, dimension).unwrap();
        receive(&mut session, 3, &[]).unwrap();
        session.enter_play().unwrap();
        receive(&mut session, play::CLIENTBOUND_LOGIN, login).unwrap();
        let joined = session.fixture_chat_snapshot().unwrap().revision;

        assert!(receive(&mut session, bundle, &[]).unwrap().is_empty());
        for i in 0..10u8 {
            assert!(receive(&mut session, chat, &[8, 0, 1, b'0' + i, 0]).unwrap().is_empty());
        }
        assert!(receive(&mut session, chat, b"\x08\x00\x03bar\x01").unwrap().is_empty());
        let before_commit = session.fixture_chat_snapshot().unwrap();
        assert_eq!(before_commit.revision, joined);
        assert!(before_commit.lines.is_empty());
        assert_eq!(before_commit.overlay, None);
        assert!(receive(&mut session, bundle, &[]).unwrap().is_empty());

        let view = session.fixture_chat_snapshot().unwrap();
        assert_eq!(view.lines.iter().map(String::as_str).collect::<Vec<_>>(),
            ["2", "3", "4", "5", "6", "7", "8", "9"]);
        assert_eq!(view.overlay, Some("bar"));
        let committed = view.revision;
        // Structurally valid compound with a nonliteral field is inert.
        assert!(receive(&mut session, bar, b"\x0a\x08\x00\x09translate\x00\x03key\x00").unwrap().is_empty());
        assert_eq!(session.fixture_chat_snapshot().unwrap().revision, committed);
        assert_eq!(session.fixture_chat_snapshot().unwrap().overlay, Some("bar"));

        assert!(receive(&mut session, bar, b"\x08\x00\x04next").unwrap().is_empty());
        assert_eq!(session.fixture_chat_snapshot().unwrap().overlay, Some("next"));
        assert!(receive(&mut session, bar, b"\x08\x00\x00").unwrap().is_empty());
        assert_eq!(session.fixture_chat_snapshot().unwrap().overlay, None);
        assert!(receive(&mut session, chat, b"\x08\x00\x03new\x01").unwrap().is_empty());
        assert!(receive(&mut session, play::CLIENTBOUND_RESPAWN, respawn).unwrap().is_empty());
        let cleared = session.fixture_chat_snapshot().unwrap();
        assert!(cleared.lines.is_empty());
        assert_eq!(cleared.overlay, None);
        assert_ne!(cleared.revision, committed);

        assert!(receive(&mut session, bundle, &[]).unwrap().is_empty());
        assert!(receive(&mut session, chat, b"\x08\x00\x01X\x00").unwrap().is_empty());
        assert!(receive(&mut session, bar, b"\x08\x00\x04bad").unwrap().is_empty());
        assert!(session.fixture_chat_snapshot().unwrap().lines.is_empty());
        assert!(receive(&mut session, bundle, &[]).is_err());
        assert_eq!(session.phase, Phase::Stopped);
        assert!(session.fixture_chat_snapshot().is_none());

        let mut ordinary = OfflineSession { phase: Phase::Play, ..Default::default() };
        assert!(receive(&mut ordinary, chat, b"\x08\x00\x01X\x00").unwrap().is_empty());
        assert!(receive(&mut ordinary, bar, b"\x08\x00\x01X").unwrap().is_empty());
        assert!(ordinary.fixture_chat_snapshot().is_none());
        assert_eq!(ordinary.arm_fixture_system_chat(), Err(SessionError::WrongPhase));

        let mut raw = OfflineSession::default();
        raw.arm_fixture_system_chat().unwrap();
        raw.begin("127.0.0.1", 25565, "Radio", [0x5a; 16]).unwrap();
        assert!(raw.fixture_chat_snapshot().is_none());

        let mut closed = OfflineSession::default();
        closed.arm_fixture_system_chat().unwrap();
        closed.begin_direct_configuration().unwrap();
        closed.finish_play_input().unwrap();
        assert!(closed.fixture_chat_snapshot().is_none());
    }

    #[test]
    fn direct_fixture_sidebar_is_opt_in_and_clears_on_respawn_or_bad_packet() {
        fn direct_packet(s: &mut OfflineSession, id: i32, payload: &[u8]) -> Result<Vec<u8>, SessionError> {
            s.step_direct_packet(Packet { id, payload: payload.to_vec() })
        }
        let mut session = OfflineSession::default();
        assert_eq!(session.fixture_sidebar_revision(), None);
        session.arm_fixture_sidebar().unwrap();
        assert_eq!(session.arm_fixture_sidebar(), Err(SessionError::WrongPhase));
        session.begin_direct_configuration().unwrap();
        let dimension = b"\x18minecraft:dimension_type\x01\x05local\x01\x0a\x03\x00\x05min_y\xff\xff\xff\xc0\x03\x00\x06height\x00\x00\x01\x80\x01\x00\x0chas_skylight\x01\x00";
        direct_packet(&mut session, 7, dimension).unwrap();
        direct_packet(&mut session, 3, &[]).unwrap();
        session.enter_play().unwrap();
        let login = b"\x00\x00\x00\x17\x00\x01\x13minecraft:overworld\x14\x08\x06\x00\x01\x00\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00\x00";
        direct_packet(&mut session, play::CLIENTBOUND_LOGIN, login).unwrap();
        let joined = session.fixture_sidebar_revision().unwrap();
        assert!(session.fixture_sidebar_view().is_none());
        let receipts: &[(i32, &[u8])] = &[
            (0x6a, b"\x01v\0\x08\0\x04Test\0\0"),
            (0x62, b"\x01\x01v"),
            (0x6e, b"\x01k\x01v\x07\0\0"),
        ];
        direct_packet(&mut session, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]).unwrap();
        for (id, payload) in receipts {
            assert!(direct_packet(&mut session, *id, payload).unwrap().is_empty());
            assert_eq!(session.fixture_sidebar_revision(), Some(joined));
            assert!(session.fixture_sidebar_view().is_none());
        }
        let close = direct_packet(&mut session, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]).unwrap();
        assert!(close.is_empty());
        let view = session.fixture_sidebar_view().unwrap();
        assert_eq!(view.title, "Test");
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].score, 7);
        assert_ne!(session.fixture_sidebar_revision(), Some(joined));

        let respawn = b"\x00\x13minecraft:overworld\x00\x00\x00\x00\x00\x00\x00\x2a\x01\xff\x00\x01\x00\x00\x3f\x00";
        direct_packet(&mut session, play::CLIENTBOUND_RESPAWN, respawn).unwrap();
        assert!(session.fixture_sidebar_view().is_none());
        for (id, payload) in receipts {
            direct_packet(&mut session, *id, payload).unwrap();
        }
        assert!(session.fixture_sidebar_view().is_some());
        direct_packet(&mut session, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]).unwrap();
        direct_packet(&mut session, 0x6e, b"\x01k\x01v\x08\0\0").unwrap();
        direct_packet(&mut session, 0x62, b"\x01\x01").unwrap();
        assert_eq!(session.fixture_sidebar_view().unwrap().rows[0].score, 7);
        assert!(direct_packet(&mut session, crate::play_bundle::BUNDLE_DELIMITER_ID, &[]).is_err());
        assert_eq!(session.phase, Phase::Stopped);
        assert_eq!(session.fixture_sidebar_revision(), None);
    }

    #[test]
    fn raw_begin_and_finished_stream_cannot_leave_a_sidebar_observer_armed() {
        let mut state = OfflineSession::default();
        state.arm_fixture_sidebar().unwrap();
        state.begin("127.0.0.1", 25565, "Radio", [0x5a; 16]).unwrap();
        assert_eq!(state.fixture_sidebar_revision(), None);
        let mut state = OfflineSession::default();
        state.arm_fixture_sidebar().unwrap();
        state.begin_direct_configuration().unwrap();
        state.finish_play_input().unwrap();
        assert_eq!(state.fixture_sidebar_revision(), None);
    }

    #[test]
    fn server_presentation_validation_does_not_bypass_play_phase() {
        let body = [0x62, 1, 0]; // clear sidebar: valid only after the Play join.
        let mut state = begin();
        state.step(&login_finished()).unwrap();
        state.step(&[1, 3]).unwrap();
        state.enter_play().unwrap();
        let input = state.encode_body(&body).unwrap();
        assert_eq!(state.step(&input), Err(SessionError::WrongPhase));
        assert_eq!(state.phase, Phase::Stopped);
    }

    #[test]
    fn item_and_animation_notices_do_not_remove_or_change_entities() {
        let mut state = swap_fixture_session();
        let generation = spawn_combat_peer(&mut state, 42);
        let snapshot = *state.entities().get(42).unwrap();
        let revision = state.entity_revision();
        let status = state.status_snapshot();
        state.take_scene_updates();

        let swing: &[u8] = &[0x02, 42, 0];
        let take: &[u8] = &[0x7c, 42, 23, 3];
        for body in [swing, take] {
            let wire = state.encode_body(body).unwrap();
            assert!(state.step(&wire).unwrap().send.is_empty());
            assert_eq!(state.entities().generation(42), Some(generation));
            assert_eq!(*state.entities().get(42).unwrap(), snapshot);
            assert_eq!(state.entity_revision(), revision);
            assert_eq!(state.status_snapshot(), status);
            assert!(state.take_scene_updates().is_empty());
        }
    }

    #[test]
    fn advertised_recipe_reduction_is_bundle_atomic_and_direct_only() {
        fn state() -> OfflineSession {
            let mut state = OfflineSession::default();
            state.arm_fixture_table_with_advertised_recipe().unwrap();
            state.phase = Phase::Play;
            let open = crafting_wire::decode_open_screen(&[2, 0x0c, 8, 0, 1, b'X']).unwrap();
            state.fixture_craft.observe_aimed_open(&open).unwrap();
            let mut slots = vec![None; crate::fixture_craft::CRAFTING_TABLE_SLOTS];
            slots[10] = Some(ItemStack { item_id: crate::fixture_craft::OAK_LOG_ID, count: 2 });
            state.fixture_craft.observe_inventory(&InventoryPacket::Content {
                container_id: 2, state_id: 1, slots, carried: None,
            }).unwrap();
            state
        }
        let emit = |s: &mut OfflineSession, id, payload: &[u8], direct|
            s.handle_packet(Packet { id, payload: payload.to_vec() }, direct).unwrap();
        let add = [
            1, 0xb4, 2, 0, 1, 4, 0xa1, 1, 5, 63, 4, 0, 0, 4, 0xe8, 2, 0, 0, 0, 0, 1,
        ];
        let remove = [1, 0xb4, 2];
        let bundle = crate::play_bundle::BUNDLE_DELIMITER_ID;
        let mut raw = state();
        assert!(emit(&mut raw, recipe_sync_wire::RECIPE_BOOK_ADD_ID, &add, false).is_empty());
        assert_eq!(raw.fill_fixture_recipe(), Err(SessionError::FixtureCraft(FixtureCraftError::NotReady)));

        let mut direct = state();
        assert!(emit(&mut direct, recipe_sync_wire::RECIPE_BOOK_ADD_ID, &add, true).is_empty());
        assert!(emit(&mut direct, bundle, &[], true).is_empty());
        assert!(emit(&mut direct, recipe_sync_wire::RECIPE_BOOK_REMOVE_ID, &remove, true).is_empty());
        assert_eq!(direct.fill_fixture_recipe(), Err(SessionError::WrongPhase));
        assert!(emit(&mut direct, bundle, &[], true).is_empty());
        assert_eq!(direct.fill_fixture_recipe(), Err(SessionError::FixtureCraft(FixtureCraftError::NotReady)));

        assert!(emit(&mut direct, bundle, &[], true).is_empty());
        assert!(emit(&mut direct, recipe_sync_wire::RECIPE_BOOK_ADD_ID, &add, true).is_empty());
        assert_eq!(direct.fill_fixture_recipe(), Err(SessionError::WrongPhase));
        assert!(emit(&mut direct, bundle, &[], true).is_empty());
        assert_eq!(direct.fill_fixture_recipe(), Ok(vec![5, 0x27, 2, 0xb4, 2, 0]));
    }

}
