//! Browser transport for offline login/configuration on a synthetic loopback peer.
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use js_sys::{ArrayBuffer, Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use web_sys::{AbortSignal, BinaryType, CloseEvent, Document, Event, MessageEvent, WebSocket, Window};

use crate::{
    block_registry::{oak_door_state, OakDoorHalf},
    block_shapes::dry_straight_oak_stair,
    browser::{self, ActionTarget, FixtureAction, LiveFixtureHandle, LiveGpuHooks, LiveTerrain},
    browser_craft::{CraftChoice, CraftPanel, CraftPanelState},
    browser_inventory::{InventorySwapControl, InventorySwapView},
    browser_readonly_inventory::ReadonlyInventoryPanel,
    browser_scoreboard::ScoreboardPanel,
    browser_system_chat::SystemChatPanel,
    camera::Camera,
    craft_lifetime::{self, CraftLifetime},
    dirt_lease::{self, Lease as DirtLease, Phase as DirtLeasePhase},
    creative_roundtrip::{self, Click as RoundtripClick, Stage as RoundtripStage},
    direct_observer_policy::DirectObservationProof,
    direct_play::DirectPlay,
    direct_transport,
    entity_combat_wire::CombatPacket,
    entity_hurt_visual::{EntityHurtFlash, EntityLifetime},
    entity_visual::EntityVisual,
    fixture_craft::{FixtureCraft, FixtureCraftCloseProof, FixtureCraftStatus},
    interactions::{BlockFace, BlockHit, BlockPosition, DigAction},
    inventory_swap::InventorySwapError,
    inventory_wire::ReadonlyInventoryView,
    light_cache::LightCache,
    loopback_fixture::{combined_target_from_href, craft_target_from_href, direct_creative_target_from_href, direct_observer_target_from_href, door_target_from_href, durability_mining_target_matches, half_step_target_matches, port as fixture_port, preview_target_from_href, stair_ascent_target_matches, wisp_creative_target_matches, HOST},
    offline_session::{CombatVictim, OfflineSession, Phase, PlayerLoadRequest, SceneUpdate, SessionError},
    play::{Movement, MovementChange, Rotation},
    player_status::GameMode,
    player_input_wire::PlayerInput,
    protocol::MAX_FRAME_BYTES,
    sandbox_cycle::{DocumentCycle, Ticket as SandboxTicket},
    sandbox_surface::{self, SandboxSurface},
    survival_sandbox_surface::Surface as SurvivalSandbox,
    scene_revisions::{SceneLayer, SceneRevisions},
    terrain_cache::TerrainCache,
    terrain_view::ProjectionPolicy,
    voxel_collision::EYE_HEIGHT,
    voxel_target::{Face, Hit},
    wisp_outbox::WispOutbox,
    wisp_v1::{WispClientClose, WispError, WispEvent, WispServerClose, WispState, WispTcpStream},
};

const WISP_FIXTURE_HOST: &str = "radio-fixture.invalid";
const WISP_FIXTURE_PORT: u16 = 25565;
const DEADLINE_MS: i32 = 5_000;
const SWAP_SOURCE_SLOT: i16 = 9;
const SWAP_HOTBAR_INDEX: u8 = 0;
fn fixture_craft_choice(fixture: &FixtureCraft) -> Option<CraftChoice> {
    Some(CraftChoice {
        menu_id: fixture.bound_container_id()?,
        recipe_id: fixture.choice_display_id()?,
    })
}
const MESSAGE_LIMIT: usize = MAX_FRAME_BYTES + 3;
const MAX_BROWSER_BUFFER: usize = 2 * 1024 * 1024;
const EXCHANGE_LIMIT: usize = 8 * 1024 * 1024;
const OBSERVATION_EXCHANGE_LIMIT: usize = 64 * 1024 * 1024;
const OBSERVATION_JOIN_GRACE_MS: i32 = 15_000;
const OBSERVATION_COMPLETE: &str = "Synthetic read-only Wisp observation completed";
const COMBINED_WEBGPU_ABORTED: &str = "combined WebGPU fixture aborted";
const DIRECT_PREVIEW_WEBGPU_ABORTED: &str = "local preview WebGPU aborted";
const SECURE_PROFILE_LEFT: &str = "Direct local secure profile left";
const DIRECT_PREVIEW_LEFT: &str = "Direct local preview left";
const DIRECT_PREVIEW_OWNED_LIFETIME_MS: i32 = 600_000;
const DIRECT_OBSERVATION_COMPLETE: &str = "Direct loopback observation completed";
const DIRECT_OBSERVATION_MS: i32 = 300_000;
const DIRECT_CLOSE_GRACE_MS: i32 = 5_000;
const DIRECT_DOOR: &str = "Synthetic direct EaglerX door passage completed";
const DIRECT_COMBINED: &str = "Synthetic direct EaglerX combined local play completed";
const DIRECT_SUSTAINED: &str = "Synthetic direct EaglerX interactive session completed";
const DIRECT_SURVIVAL_STONE: &str = "Direct loopback one-shot survival stone completed";
const DIRECT_SURVIVAL_HOTBAR: &str = "Direct loopback one-shot survival hotbar completed";
const DIRECT_CREATIVE_PLACEMENT: &str = "Direct loopback one-shot creative placement completed";
const DIRECT_CREATIVE_PASSAGE: &str = "Direct loopback one-shot creative passage completed";
const WISP_CREATIVE_PASSAGE: &str = "Synthetic Wisp one-shot creative passage completed";
const WISP_CREATIVE_BLOCK: BlockPosition = BlockPosition { x: 8, y: 1, z: 8 };
const SUSTAINED: &str = "Synthetic interactive session completed";
const TERRAIN: &str = "Synthetic network terrain loaded";
const SPAWNED: &str = "Synthetic Play spawn acknowledged";
const FINISHED: &str = "Configuration finished (not in play)";
const FIXTURE_PROFILE: [u8; 16] = [
    0x52, 0x61, 0x64, 0x69, 0x6f, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1,
];

enum Transport {
    Raw,
    Direct,
    Wisp {
        stream: WispTcpStream,
        pending: Option<Vec<u8>>,
        initial_drained: bool,
        outbox: WispOutbox,
    },
}

fn wisp_error(error: WispError) -> JsValue {
    JsValue::from_str(&format!("invalid Wisp fixture exchange: {error:?}"))
}

fn send_bounded(socket: &WebSocket, message: &[u8]) -> Result<(), JsValue> {
    if socket.ready_state() != WebSocket::OPEN {
        return Err(JsValue::from_str("fixture socket is not open"));
    }
    if message.len() > MAX_BROWSER_BUFFER
        || socket.buffered_amount() as usize > MAX_BROWSER_BUFFER - message.len()
    {
        return Err(JsValue::from_str(
            "fixture browser send buffer exceeded its limit",
        ));
    }
    socket.send_with_u8_array(message)
}

fn flush_wisp(
    socket: &WebSocket,
    stream: &mut WispTcpStream,
    outbox: &mut WispOutbox,
) -> Result<(), JsValue> {
    while stream.credits() > 0 && !outbox.is_empty() {
        let Some(frame) = outbox.next_message(stream).map_err(wisp_error)? else {
            break;
        };
        send_bounded(socket, &frame)?;
    }
    Ok(())
}

fn enqueue_wisp(outbox: &mut WispOutbox, bytes: &[u8]) -> Result<(), JsValue> {
    outbox
        .push(bytes)
        .map_err(|e| JsValue::from_str(&format!("Wisp outbox exceeded its limits: {e:?}")))
}

/// Sent movement samples must enter an end of the scoped door cell,
/// traverse its center while grounded, and exit through the opposite end.
struct DoorPassage {
    lower: BlockPosition,
    from_north: Option<bool>,
    entered: bool,
    last_z: Option<f64>,
    crossed: bool,
}

impl DoorPassage {
    fn new(lower: BlockPosition) -> Self {
        Self { lower, from_north: None, entered: false, last_z: None, crossed: false }
    }

    fn observe(&mut self, camera: Camera, grounded: bool, collided: bool) {
        let [x, eye, z] = camera.position.map(f64::from);
        let relative_z = z - f64::from(self.lower.z);
        if !grounded || collided
            || (x - f64::from(self.lower.x) - 0.5).abs() > 0.22
            || (eye - f64::from(EYE_HEIGHT) - f64::from(self.lower.y)).abs() > 0.2
            || !(-5.0..=6.0).contains(&relative_z)
        {
            *self = Self::new(self.lower);
            return;
        }
        if self.last_z.is_some_and(|last| (last - z).abs() > 1.25) {
            *self = Self::new(self.lower);
        }
        self.last_z = Some(z);
        let side = if relative_z <= 0.0 {
            Some(true)
        } else if relative_z >= 1.0 {
            Some(false)
        } else {
            None
        };
        match (self.from_north, side) {
            (None, Some(side)) => self.from_north = Some(side),
            (Some(_), None) => self.entered = true,
            (Some(start), Some(side)) if side != start && self.entered => self.crossed = true,
            (Some(start), Some(side)) if side == start && !self.crossed => self.entered = false,
            _ => {}
        }
    }
}

#[derive(Default)]
struct CreativeTrial {
    direct_only: bool,
    blocked_revision: Option<u64>,
    sent_revision: Option<u64>,
    exact_mutation_update: bool,
    placement: bool,
    invalid: bool,
    passage: Option<DoorPassage>,
    finished: bool,
}

impl CreativeTrial {
    fn invalidate(&mut self) {
        self.blocked_revision = None;
        self.invalid |= self.placement || self.sent_revision.is_some();
        self.passage = None;
    }
}

#[derive(Default)]
struct SurvivalHotbarTrial {
    displaced_frames: u8,
    sent: Option<(u64, i32)>,
    readback: bool,
    invalid: bool,
    finished: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ScopedStonePhase {
    #[default] Ready,
    FirstStart,
    Aborted,
    SecondStart,
    Finished,
}

#[derive(Default)]
struct SurvivalStoneTrial {
    dirt: bool,
    phase: ScopedStonePhase,
    revision: Option<u64>,
    exact_air: bool,
    invalid: bool,
    passed: bool,
    passage: Option<DoorPassage>,
}

struct LiveProbe {
    survival_stone_trial: Option<SurvivalStoneTrial>,
    survival_hotbar_trial: Option<SurvivalHotbarTrial>,
    creative_trial: Option<CreativeTrial>,
    gpu: Option<LiveGpuHooks>,
    inventory_probe: bool,
    jump_probe: bool,
    half_step_probe: bool,
    stair_ascent_probe: bool,
    touch_probe: bool,
    placement_probe: bool,
    mining_probe: bool,
    craft_probe: bool,
    craft_pickup_probe: bool,
    craft_table_probe: bool,
    door_probe: bool,
    entity_visual_probe: bool,
    scoped_entity_motion: bool,
    hurt_observed: bool,
    sidebar_probe: bool,
    system_chat_probe: bool,
    combined_play: bool,
    pickup_probe: bool,
    head_yaw_probe: bool,
    head_yaw_observed: bool,
    player_input_probe: bool,
    input_observed: bool,
    observation_started: Option<f64>,
    readonly_inventory_probe: bool,
    local_preview_inventory: bool,
    craft_storage_view: bool,
    readonly_inventory_panel: Option<(ReadonlyInventoryPanel, ReadonlyInventoryView)>,
    sidebar_observed: bool,
    sidebar_panel: Option<ScoreboardPanel>,
    system_chat_panel: Option<Weak<RefCell<SystemChatPanel>>>,
    system_chat_observed: bool,
    combined_anchor: Option<[f32; 2]>,
    combined_motion_observed: bool,
    combined_inventory: Option<(Weak<ReadonlyInventoryPanel>, ReadonlyInventoryView)>,
    sidebar_revision: Option<u64>,
    projection_policy: ProjectionPolicy,
    inventory_armed: bool,
    swap_control: Option<InventorySwapControl>,
    craft_control: Option<(CraftPanel, Rc<Cell<CraftPanelState>>)>,
    craft_pickup_control: Option<(Weak<CraftPanel>, Rc<Cell<CraftPanelState>>)>,
    craft_pickup_observed: bool,
    craft_close_proof: FixtureCraftCloseProof,
    craft_close_origin: Option<[f64; 2]>,
    craft_resume_observed: bool,
    door_passage: Option<DoorPassage>,
    terrain: Rc<RefCell<LiveTerrain>>,
    renderer: Option<LiveFixtureHandle>,
    started: bool,
    last_motion: Option<f64>,
    last_motion_ground: Option<bool>,
    correction_revision: u64,
    entities_revision: u64,
    last_entity_action: Option<f64>,
}

impl LiveProbe {
    fn new() -> Result<Self, JsValue> {
        Ok(Self {
            creative_trial: None,
            survival_hotbar_trial: None,
            survival_stone_trial: None,
            gpu: None,
            inventory_probe: false,
            jump_probe: false,
            half_step_probe: false,
            stair_ascent_probe: false,
            touch_probe: false,
            placement_probe: false,
            mining_probe: false,
            craft_probe: false,
            craft_pickup_probe: false,
            craft_table_probe: false,
            door_probe: false,
            entity_visual_probe: false,
            scoped_entity_motion: false,
            hurt_observed: false,
            sidebar_probe: false,
            system_chat_probe: false,
            combined_play: false,
            combined_anchor: None,
            combined_motion_observed: false,
            combined_inventory: None,
            system_chat_panel: None,
            system_chat_observed: false,
            pickup_probe: false,
            head_yaw_probe: false,
            head_yaw_observed: false,
            player_input_probe: false,
            input_observed: false,
            observation_started: None,
            readonly_inventory_probe: false,
            local_preview_inventory: false,
            craft_storage_view: false,
            readonly_inventory_panel: None,
            sidebar_observed: false,
            sidebar_panel: None,
            sidebar_revision: None,
            projection_policy: ProjectionPolicy::VerifiedOnly,
            inventory_armed: false,
            swap_control: None,
            craft_control: None,
            craft_pickup_control: None,
            craft_pickup_observed: false,
            craft_close_proof: FixtureCraftCloseProof::None,
            craft_close_origin: None,
            craft_resume_observed: false,
            door_passage: None,
            terrain: Rc::new(RefCell::new(LiveTerrain {
                cache: TerrainCache::new(4)
                    .map_err(|_| JsValue::from_str("invalid fixture cache budget"))?,
                layout: None,
                revision: 0,
                lighting: None,
                hotbar: Default::default(),
                player_status: Default::default(),
                preview_audio_retired: false,
                preview_names: None,
                preview_dimension_loaded: None,
                preview_loaded_epoch: None,
                survival_dirt_stage: None,
                survival_dirt_promotable: false,
                survival_dirt_loaded_epoch: None,
                preview_vitals: Default::default(),
                sounds: Vec::new(),
                connected: true,
                bundle_open: false,
                entities: Vec::new(),
                visual_entities: None,
                visual_update_ms: 0.0,
                pickup_probe: false,
                pickup_rendered: false,
                hurt_flash: None,
                hurt_update_ms: 0.0,
                scene_stamp: SceneRevisions::default(),
                correction: None,
                motion_anchor_ready: false,
                motion_epoch: 0,
                player_load_request: None,
                door_open_proof: None,
                door_rendered_open: None,
                hotbar_travel_ready: false,
                creative_break_open_ready: false,
                creative_break_open_drawn: false,
                readonly_observer_drawn_at: None,
                secure_profile_view: false,
                secure_passive_readbacks: false,
                secure_craft_touch_view: false,
                secure_creative_view: false,
                secure_profile_epoch: None,
                craft_lifetime_drawn_scene: None,
                creative_roundtrip: None,
                sandbox: None,
                survival_sandbox: None,
                mining_hand: None,
                mining_attempt_interrupted: false,
                mining_continuation: false,
            })),
            renderer: None,
            started: false,
            last_motion: None,
            last_motion_ground: None,
            correction_revision: 0,
            entities_revision: 0,
            last_entity_action: None,
        })
    }
}

enum Engine {
    Java(Box<OfflineSession>),
    Direct(Box<DirectPlay>),
}

impl Engine {
    fn session(&self) -> &OfflineSession {
        match self {
            Self::Java(session) => session,
            Self::Direct(direct) => direct.session(),
        }
    }

    fn session_mut(&mut self) -> &mut OfflineSession {
        match self {
            Self::Java(session) => session,
            Self::Direct(direct) => direct.session_mut(),
        }
    }
}

struct ProbeAbort {
    signal: AbortSignal,
    callback: Closure<dyn FnMut(Event)>,
}

impl Drop for ProbeAbort {
    fn drop(&mut self) {
        let _ = self.signal.remove_event_listener_with_callback(
            "abort",
            self.callback.as_ref().unchecked_ref(),
        );
    }
}

struct Probe {
    secure_profile: bool,
    sealed_profile_ticket: Option<SandboxTicket>,
    secure_ready_epoch: Option<u64>,
    sandbox_ticket: Option<SandboxTicket>,
    survival_sandbox: bool,
    sandbox_clean_leave: bool,
    transport: Transport,
    test_spawn: bool,
    test_terrain: bool,
    live: Option<LiveProbe>,
    engine: Engine,
    socket: WebSocket,
    window: Window,
    timer: Option<i32>,
    abort: Option<ProbeAbort>,
    received: usize,
    observation_minimum_ms: Option<i32>,
    direct_observation: Option<DirectObservationProof>,
    direct_preview_leaving: Option<bool>,
    craft_lifetime: Option<CraftLifetime>,
    dirt_lease: Option<DirtLease>,
    opened: bool,
    done: bool,
    waiting_for_flush: bool,
    resolve: Function,
    reject: Function,
}

impl Probe {
    fn settle(&mut self, result: Result<(), JsValue>) {
        if self.done {
            return;
        }
        self.done = true;
        self.set_secure_ready(None);
        if let Some(ticket) = self.sealed_profile_ticket {
            if let Some(document) = self.window.document() {
                sealed_profile_cycle(&document, |cycle| cycle.fail(ticket));
            }
        }
        let result = if let Some(ticket) = self.sandbox_ticket {
            // A pending owner is retired on every path other than the exact
            // close callback. That callback already transitioned the cycle.
            fail_sandbox_owner(ticket);
            if result.is_ok() && !self.sandbox_clean_leave {
                Err(JsValue::from_str("Local Sandbox ended without an owned clean Leave"))
            } else { result }
        } else if self.survival_sandbox && result.is_ok() && !self.sandbox_clean_leave {
            Err(JsValue::from_str("Local Survival sandbox ended without an owned clean Leave"))
        } else { result };
        self.abort.take();
        // Unhook only this probe's socket and timer before retiring its UI.
        // Handlers from a later probe are installed on a different socket.
        if let Some(timer) = self.timer.take() {
            self.window.clear_timeout_with_handle(timer);
        }
        self.socket.set_onopen(None);
        self.socket.set_onmessage(None);
        self.socket.set_onerror(None);
        self.socket.set_onclose(None);
        if let Some(live) = self.live.as_mut() {
            {
                let mut display = live.terrain.borrow_mut();
                display.connected = false;
                display.preview_names = None;
                display.preview_dimension_loaded = None;
                display.preview_loaded_epoch = None;
                display.preview_vitals = Default::default();
                display.readonly_observer_drawn_at = None;
                display.craft_lifetime_drawn_scene = None;
                if let Some(scope) = display.creative_roundtrip.as_mut() { scope.retire(); }
                if let Some(scope) = display.sandbox.as_mut() { scope.invalidate(); }
                if let Some(scope) = display.survival_sandbox.as_mut() { scope.invalidate(); }
                display.creative_break_open_ready = false;
                display.creative_break_open_drawn = false;
                if let Some(hurt) = display.hurt_flash.as_mut() {
                    hurt.clear();
                }
            }
            // No token is recorded for a failed/early start, so closing that
            // probe cannot stop another probe's active renderer.
            if let Some(renderer) = live.renderer.take() {
                if live.survival_stone_trial.as_ref().is_some_and(|trial| trial.dirt && !trial.passed) {
                    renderer.retire_survival_dirt_marker();
                }
                renderer.stop();
            }
            // Retire only the DOM handles owned by this probe. Their Drop
            // removes listeners (where present) and detaches the actual nodes.
            live.sidebar_panel.take();
            live.system_chat_panel.take();
            live.combined_inventory.take();
            live.craft_pickup_control.take();
            live.readonly_inventory_panel.take();
            live.swap_control.take();
            if let Some((panel, view)) = live.craft_control.take() {
                view.set(CraftPanelState::Closed);
                let _ = panel.sync();
            }
        }
        self.engine.session_mut().disconnect_fixture_craft();
        self.sync_craft_storage_view();
        self.engine.session_mut().disconnect_fixture_sidebar();
        self.engine.session_mut().disconnect_fixture_system_chat();
        self.engine.session_mut().disconnect_fixture_pickup();
        self.engine.session_mut().disconnect_fixture_head_yaw();
        self.engine.session_mut().disconnect_fixture_readonly_inventory();
        self.engine.session_mut().retire_local_preview_presence();
        self.engine.session_mut().retire_local_preview_vitals();
        self.engine.session_mut().discard_combat_observations();
        if let Transport::Wisp { stream, .. } = &mut self.transport {
            if stream.state() == WispState::Open {
                let reason = if result.is_ok() {
                    WispClientClose::Voluntary
                } else {
                    WispClientClose::NetworkError
                };
                if let Ok(close) = stream.close(reason) {
                    let _ = self.socket.send_with_u8_array(&close);
                }
            }
        }
        // WebSocket close follows previously queued sends, including the Finish ACK.
        let _ = self.socket.close();
        match result {
            Ok(()) => {
                let _ = self.resolve.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str(if self.survival_sandbox {
                        "Direct local Survival sandbox left"
                    } else if self.live.as_ref().is_some_and(|live| live.terrain.borrow().sandbox.is_some()) {
                        "Direct local sandbox left"
                    } else if self.secure_profile {
                        SECURE_PROFILE_LEFT
                    } else if self.direct_preview_leaving.is_some() {
                        DIRECT_PREVIEW_LEFT
                    } else if self.direct_observation.is_some() {
                        DIRECT_OBSERVATION_COMPLETE
                    } else if self.observation_minimum_ms.is_some() {
                        OBSERVATION_COMPLETE
                    } else if self.live.as_ref().is_some_and(|live| live.terrain.borrow().creative_roundtrip.is_some()) {
                        "Direct local Creative roundtrip completed with a clean close"
                    } else if let Some(trial) = self.live.as_ref().and_then(|live| live.creative_trial.as_ref()).filter(|trial| trial.finished) {
                        if trial.placement { DIRECT_CREATIVE_PLACEMENT } else if trial.direct_only { DIRECT_CREATIVE_PASSAGE } else { WISP_CREATIVE_PASSAGE }
                    } else if self.live.as_ref().and_then(|live| live.survival_stone_trial.as_ref()).is_some_and(|trial| trial.dirt && trial.passed) {
                        "Direct local Survival dirt gameplay observed; local socket closed"
                    } else if self.live.as_ref().and_then(|live| live.survival_stone_trial.as_ref()).is_some_and(|trial| trial.passed) {
                        DIRECT_SURVIVAL_STONE
                    } else if self.live.as_ref().and_then(|live| live.survival_hotbar_trial.as_ref()).is_some_and(|trial| trial.finished) {
                        DIRECT_SURVIVAL_HOTBAR
                    } else if self.live.as_ref().is_some_and(|live| live.door_probe) {
                        DIRECT_DOOR
                    } else if self.live.as_ref().is_some_and(|live| live.combined_play) {
                        DIRECT_COMBINED
                    } else if matches!(self.transport, Transport::Direct) {
                        DIRECT_SUSTAINED
                    } else if self.live.is_some() {
                        SUSTAINED
                    } else if self.test_terrain {
                        TERRAIN
                    } else if self.test_spawn {
                        SPAWNED
                    } else {
                        FINISHED
                    }),
                );
            }
            Err(error) => {
                let _ = self.reject.call1(&JsValue::UNDEFINED, &error);
            }
        }
    }

    fn dirt_now(&self) -> f64 {
        self.window.performance().map_or(f64::NAN, |clock| clock.now())
    }

    fn check_dirt_deadline(&self) -> Result<(), JsValue> {
        if self.dirt_lease.as_ref().is_some_and(|lease| !lease.alive(self.dirt_now())) {
            return Err(JsValue::from_str("Local Survival dirt deadline passed"));
        }
        Ok(())
    }

    fn dirt_expiry(&mut self, owner: &Weak<RefCell<Self>>, phase: DirtLeasePhase, delay: i32)
        -> Result<(), JsValue>
    {
        let owner = owner.clone();
        let expire = Closure::once_into_js(move || {
            if let Some(probe) = owner.upgrade() {
                let mut state = probe.borrow_mut();
                if !state.done && state.dirt_lease.as_ref().is_some_and(|lease| lease.phase() == phase) {
                    let failure = if phase == DirtLeasePhase::Leaving {
                        "Local Survival dirt Leave was not acknowledged"
                    } else {
                        "Local Survival dirt observation time limit reached"
                    };
                    state.settle(Err(JsValue::from_str(failure)));
                }
            }
        });
        let timer = self.window.set_timeout_with_callback_and_timeout_and_arguments_0(
            expire.unchecked_ref(), delay,
        )?;
        if let Some(old) = self.timer.replace(timer) {
            self.window.clear_timeout_with_handle(old);
        }
        Ok(())
    }

    fn begin_dirt_observation(&mut self, owner: &Weak<RefCell<Self>>) -> Result<(), JsValue> {
        let now = self.dirt_now();
        if !self.dirt_lease.as_mut().is_some_and(|lease| lease.start_observing(now)) {
            return Err(JsValue::from_str("Local Survival dirt passage did not fit the setup deadline"));
        }
        self.dirt_expiry(owner, DirtLeasePhase::Observing, dirt_lease::OBSERVE_MS)
    }

    fn leave_dirt(&mut self, owner: &Weak<RefCell<Self>>, event: Event) -> bool {
        if self.done || !event.is_trusted() || event.type_() != "click"
            || !self.window.document().and_then(|doc| doc.get_element_by_id("local-leave"))
                .is_some_and(|button| event.current_target().is_some_and(|target|
                    js_sys::Object::is(button.as_ref(), target.as_ref())))
            || self.socket.ready_state() != WebSocket::OPEN
        {
            return false;
        }
        let now = self.dirt_now();
        if !self.dirt_lease.as_mut().is_some_and(|lease| lease.begin_leave(now)) {
            return false;
        }
        if let Err(error) = self.dirt_expiry(owner, DirtLeasePhase::Leaving, DIRECT_CLOSE_GRACE_MS)
            .and_then(|()| self.socket.close_with_code(1000))
        {
            self.settle(Err(error));
        }
        true
    }

    fn sandbox_now(&self) -> Option<u64> {
        sandbox_clock(&self.window)
    }

    fn sandbox_active(&self) -> Result<Option<bool>, JsValue> {
        if self.sandbox_ticket.is_none() && !self.survival_sandbox { return Ok(None); }
        let live = self.live.as_ref()
            .ok_or_else(|| JsValue::from_str("Missing Local Sandbox owner"))?;
        let mut world = live.terrain.borrow_mut();
        let now = self.sandbox_now()
            .ok_or_else(|| JsValue::from_str("Missing Sandbox monotonic clock"))?;
        let result = if let Some(scope) = world.survival_sandbox.as_mut() {
            if scope.closing() { return Ok(Some(false)); }
            scope.active_at(now)
        } else {
            let scope = world.sandbox.as_mut()
                .ok_or_else(|| JsValue::from_str("Missing Local Sandbox deadline"))?;
            if scope.closing() { return Ok(Some(false)); }
            scope.active_at(now)
        };
        result.map(Some).map_err(|error| JsValue::from_str(error.message()))
    }

    fn sandbox_closing(&self) -> bool {
        (self.sandbox_ticket.is_some() || self.survival_sandbox) && self.live.as_ref().is_some_and(|live| {
            let world = live.terrain.borrow();
            world.sandbox.as_ref().is_some_and(SandboxSurface::closing)
                || world.survival_sandbox.as_ref().is_some_and(SurvivalSandbox::closing)
        })
    }

    fn tick_sandbox_timer(&mut self, owner: &Weak<RefCell<Self>>) {
        if self.done || self.sandbox_closing() { return; }
        let remaining = (|| {
            let now = self.sandbox_now()
                .ok_or_else(|| JsValue::from_str("Missing Sandbox monotonic clock"))?;
            let live = self.live.as_ref()
                .ok_or_else(|| JsValue::from_str("Missing Local Sandbox owner"))?;
            let mut world = live.terrain.borrow_mut();
            let remaining = if let Some(scope) = world.survival_sandbox.as_mut() {
                scope.remaining(now)
            } else {
                world.sandbox.as_mut().ok_or_else(|| JsValue::from_str("Missing Local Sandbox deadline"))?
                    .remaining(now)
            };
            remaining.map_err(|error| JsValue::from_str(error.message()))
        })();
        let delay = match remaining {
            Ok(delay) => delay,
            Err(error) => { self.settle(Err(error)); return; }
        };
        // Recheck the same original deadline if a timer fires early, and only
        // move from the setup boundary to the existing absolute one.
        let owner = owner.clone();
        let check = Closure::once_into_js(move || {
            if let Some(state) = owner.upgrade() {
                state.borrow_mut().tick_sandbox_timer(&owner);
            }
        });
        match self.window.set_timeout_with_callback_and_timeout_and_arguments_0(
            check.unchecked_ref(), delay,
        ) {
            Ok(handle) => {
                if let Some(old) = self.timer.replace(handle) { self.window.clear_timeout_with_handle(old); }
            }
            Err(error) => self.settle(Err(error)),
        }
    }

    fn leave_survival_sandbox(&mut self, owner: &Weak<RefCell<Self>>, event: Event) -> bool {
        if self.done || !self.survival_sandbox || self.socket.ready_state()!=WebSocket::OPEN
            || !self.window.document().is_some_and(|document|
                trusted_sandbox_button(&document,&event,"local-leave"))
        { return false; }
        if let Err(error) = self.sandbox_active() { self.settle(Err(error)); return false; }
        {
            let Some(live) = self.live.as_ref() else { return false; };
            let mut world = live.terrain.borrow_mut();
            let Some(scope) = world.survival_sandbox.as_mut().filter(|scope| !scope.closing()) else { return false; };
            scope.begin_close();
        }
        self.engine.session_mut().retire_sandbox_survival();
        let owner = owner.clone();
        let check = Closure::once_into_js(move || {
            if let Some(state) = owner.upgrade() {
                state.borrow_mut().settle(Err(JsValue::from_str("Local Survival sandbox Leave not acknowledged")));
            }
        });
        match self.window.set_timeout_with_callback_and_timeout_and_arguments_0(
            check.unchecked_ref(), DIRECT_CLOSE_GRACE_MS
        ) {
            Ok(timer) => {
                if let Some(old) = self.timer.replace(timer) { self.window.clear_timeout_with_handle(old); }
                if let Err(e) = self.socket.close_with_code(1000) { self.settle(Err(e)); }
            }
            Err(error) => self.settle(Err(error)),
        }
        true
    }

    fn leave_sandbox(&mut self, owner: &Weak<RefCell<Self>>, event: Event) -> bool {
        let Some(ticket) = self.sandbox_ticket else { return false; };
        let Some(document) = self.window.document() else { return false; };
        if self.done || self.socket.ready_state() != WebSocket::OPEN
            || !trusted_sandbox_button(&document, &event, "local-leave")
        {
            return false;
        }
        if let Err(error) = self.sandbox_active() {
            self.settle(Err(error));
            return false;
        }
        {
            let Some(live) = self.live.as_ref() else { return false; };
            let mut terrain = live.terrain.borrow_mut();
            let Some(scope) = terrain.sandbox.as_mut().filter(|scope| !scope.closing()) else {
                return false;
            };
            let Some(now) = self.sandbox_now() else { return false; };
            let allowed = SANDBOX_DOCUMENT_CYCLE.with(|slot| slot.borrow_mut().as_mut()
                .filter(|owner| owner.document.is_same_node(Some(document.as_ref())))
                .is_some_and(|owner| owner.cycle.request_leave(ticket, now)));
            if !allowed { return false; }
            scope.begin_close();
        }
        let owner = owner.clone();
        let timeout = Closure::once_into_js(move || {
            if let Some(probe) = owner.upgrade() {
                probe.borrow_mut().settle(Err(JsValue::from_str("Local Creative sandbox Leave was not acknowledged")));
            }
        });
        match self.window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(), DIRECT_CLOSE_GRACE_MS,
        ) {
            Ok(handle) => {
                if let Some(old) = self.timer.replace(handle) { self.window.clear_timeout_with_handle(old); }
                if let Err(error) = self.socket.close_with_code(1000) { self.settle(Err(error)); }
            }
            Err(error) => self.settle(Err(error)),
        }
        true
    }

    fn direct_draw_mark(&self) -> Option<(u64, f64)> {
        let live = self.live.as_ref()?;
        if !live.renderer.as_ref().is_some_and(LiveFixtureHandle::is_active) {
            return None;
        }
        let world = live.terrain.borrow();
        (world.connected && world.motion_anchor_ready && !world.bundle_open)
            .then_some(world.readonly_observer_drawn_at)
            .flatten()
            .filter(|(epoch, _)| *epoch == world.motion_epoch)
    }

    fn secure_draw_epoch(&self) -> Option<u64> {
        let (epoch, _) = self.direct_draw_mark()?;
        let live = self.live.as_ref()?;
        let world = live.terrain.borrow();
        (world.preview_loaded_epoch == Some(epoch) && world.correction.is_none()
            && self.socket.ready_state() == WebSocket::OPEN)
            .then_some(epoch)
    }

    fn set_secure_ready(&mut self, epoch: Option<u64>) {
        if !self.secure_profile || self.secure_ready_epoch == epoch { return; }
        self.secure_ready_epoch = epoch;
        if let Some(live) = &self.live {
            live.terrain.borrow_mut().secure_profile_epoch = epoch;
            if epoch.is_none() {
                if let Some(renderer) = &live.renderer { renderer.revoke_secure_touch(); }
            }
        }
        if let Some(canvas) = self.window.document().and_then(|doc| doc.get_element_by_id("game")) {
            if epoch.is_some() {
                let _ = canvas.set_attribute("data-secure-profile-ready", "true");
            } else {
                let _ = canvas.remove_attribute("data-secure-profile-ready");
            }
        }
    }

    fn leave_secure_profile(&mut self, owner: &Weak<RefCell<Self>>, event: Event) -> bool {
        if self.done || self.direct_preview_leaving != Some(false)
            || self.secure_ready_epoch.is_none() || self.secure_draw_epoch() != self.secure_ready_epoch
            || !self.window.document().is_some_and(|doc| trusted_sandbox_button(&doc, &event, "local-leave"))
        {
            return false;
        }
        if let Some(ticket) = self.sealed_profile_ticket {
            let allowed = self.window.document().zip(self.sandbox_now()).and_then(|(doc, now)|
                sealed_profile_cycle(&doc, |cycle| cycle.request_leave(ticket, now))).unwrap_or(false);
            if !allowed { return false; }
        }
        self.set_secure_ready(None);
        self.leave_preview(owner);
        self.direct_preview_leaving == Some(true) && !self.done
    }

    fn craft_epoch(&self, require_draw: bool) -> Option<u64> {
        let live = self.live.as_ref()?;
        let renderer = live.renderer.as_ref()?;
        if !live.craft_table_probe || !live.started || self.done || !renderer.is_active()
            || (require_draw
                && (self.socket.ready_state() != WebSocket::OPEN || !renderer.owns_nonempty_canvas()))
        {
            return None;
        }
        let world = live.terrain.borrow();
        (world.connected && world.motion_anchor_ready && world.cache.columns().len() > 0
            && (!require_draw || (!world.bundle_open && world.correction.is_none()
                && world.craft_lifetime_drawn_scene == Some((world.motion_epoch, world.scene_stamp)))))
            .then_some(world.motion_epoch)
    }

    fn check_extended_craft_lifetime(&self) -> Result<(), JsValue> {
        let Some(lifetime) = self.craft_lifetime.as_ref().filter(|lifetime| lifetime.extended()) else {
            return Ok(());
        };
        let now = self.window.performance().map_or(f64::NAN, |clock| clock.now());
        if lifetime.allows_extended(now, self.craft_epoch(false)) {
            Ok(())
        } else {
            Err(JsValue::from_str("Local Craft lifetime expired or lost its live world"))
        }
    }

    fn leave_preview(&mut self, owner: &Weak<RefCell<Self>>) {
        if self.done || self.direct_preview_leaving != Some(false) {
            return;
        }
        if self.direct_draw_mark().is_none() || self.socket.ready_state() != WebSocket::OPEN {
            self.settle(Err(JsValue::from_str("Local preview canceled before a rendered join")));
            return;
        }
        self.direct_preview_leaving = Some(true);
        self.engine.session_mut().retire_local_preview_presence();
        self.engine.session_mut().retire_local_preview_vitals();
        if let Some(live) = &self.live {
            {
                let mut world = live.terrain.borrow_mut();
                world.preview_audio_retired = true;
                world.preview_names = None;
                world.preview_dimension_loaded = None;
                world.preview_loaded_epoch = None;
                world.preview_vitals = Default::default();
                world.sounds.clear();
            }
            if let Some(renderer) = &live.renderer {
                renderer.mute_preview_audio();
                renderer.retire_preview_presence();
                renderer.clear_preview_status();
                renderer.retire_preview_mouse_look();
                renderer.retire_preview_jump();
            }
        }
        if let Err(error) = self.socket.close_with_code(1000) {
            self.settle(Err(error));
            return;
        }
        if let Some(timer) = self.timer.take() {
            self.window.clear_timeout_with_handle(timer);
        }
        let owner = owner.clone();
        let timeout = Closure::once_into_js(move || {
            if let Some(probe) = owner.upgrade() {
                probe.borrow_mut().settle(Err(JsValue::from_str("Local preview did not receive normal close")));
            }
        });
        match self.window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(), DIRECT_CLOSE_GRACE_MS,
        ) {
            Ok(timer) => self.timer = Some(timer),
            Err(error) => self.settle(Err(error)),
        }
    }

    fn stop_observation(&mut self, owner: &Weak<RefCell<Self>>) {
        if self.done {
            return;
        }
        if self.direct_observation.is_some() {
            let mark = self.direct_draw_mark();
            let now = self.window.performance().map(|clock| clock.now());
            let evidence = self.direct_observation.as_mut().unwrap();
            if evidence.is_closing() {
                return;
            }
            evidence.sync_draw(mark);
            let ready = self.socket.ready_state() == WebSocket::OPEN
                && mark.zip(now).is_some_and(|((epoch, _), now)| evidence.request_close(epoch, now));
            if !ready {
                self.settle(Err(JsValue::from_str("Direct observation stopped before current rendered Play, motion, heartbeat or duration proof")));
                return;
            }
            if let Err(e) = self.socket.close_with_code(1000) {
                self.settle(Err(e));
                return;
            }
            if let Some(timer) = self.timer.take() {
                self.window.clear_timeout_with_handle(timer);
            }
            let owner = owner.clone();
            let timeout = Closure::once_into_js(move || {
                if let Some(probe) = owner.upgrade() {
                    probe.borrow_mut().settle(Err(JsValue::from_str("Direct observation close was not acknowledged")));
                }
            });
            match self.window.set_timeout_with_callback_and_timeout_and_arguments_0(
                timeout.unchecked_ref(), DIRECT_CLOSE_GRACE_MS,
            ) {
                Ok(timer) => self.timer = Some(timer),
                Err(e) => self.settle(Err(e)),
            }
            return;
        }
        let Some(minimum) = self.observation_minimum_ms else { return };
        let quiet_transport = matches!(&self.transport, Transport::Wisp { stream, outbox, .. }
            if stream.state() == WispState::Open && outbox.is_empty());
        let observed = self.live.as_ref().is_some_and(|live| {
            let now = self.window.performance().map(|clock| clock.now());
            live.started && live.last_motion.is_some() &&
                now.zip(live.observation_started)
                    .is_some_and(|(now, start)| now - start >= f64::from(minimum))
        });
        if !observed || !quiet_transport || self.socket.ready_state() != WebSocket::OPEN {
            self.settle(Err(JsValue::from_str("read-only observation ended before its duration, motion, or transport completed")));
            return;
        }
        let result = self.engine.session_mut().finish_play_input()
            .map_err(|err| JsValue::from_str(&format!("incomplete read-only observation: {err:?}")));
        self.settle(result);
    }

    fn send_session_frames(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        if self.sandbox_closing() { return Ok(()); }
        self.sandbox_active()?;
        match &mut self.transport {
            Transport::Raw => send_bounded(&self.socket, bytes),
            Transport::Direct => {
                let messages = direct_transport::split_plain_replies(bytes).map_err(|e| {
                    JsValue::from_str(&format!("invalid direct fixture control frames: {e:?}"))
                })?;
                for raw in messages {
                    send_bounded(&self.socket, &raw)?;
                }
                Ok(())
            }
            Transport::Wisp { stream, outbox, .. } => {
                enqueue_wisp(outbox, bytes)?;
                flush_wisp(&self.socket, stream, outbox)
            }
        }
    }

    fn send_local_motion_frame(&mut self, bytes: Vec<u8>) -> Result<(), JsValue> {
        if let Transport::Wisp { stream, outbox, .. } = &mut self.transport {
            outbox.push_local_movement(bytes)
                .map_err(|_| JsValue::from_str("could not queue a complete bounded Wisp tick movement"))?;
            flush_wisp(&self.socket, stream, outbox)
        } else {
            self.send_session_frames(&bytes)
        }
    }

    fn finish_when_writes_drain(&mut self) -> bool {
        if let Transport::Wisp { outbox, .. } = &self.transport {
            if !outbox.is_empty() {
                self.waiting_for_flush = true;
                return false;
            }
        }
        true
    }

    fn send_motion(
        &mut self,
        time: f64,
        camera: Camera,
        collided: bool,
        on_ground: bool,
        force: bool,
        trusted_directional_attempt: bool,
        trusted_preview_jump_motion: bool,
        owner: &Weak<RefCell<Self>>,
    ) -> Result<(), JsValue> {
        self.check_dirt_deadline()?;
        if self.dirt_lease.as_ref().is_some_and(|lease| lease.phase() != DirtLeasePhase::Setup) {
            return Ok(());
        }
        if self.direct_observation.as_ref().is_some_and(DirectObservationProof::is_closing)
            || self.direct_preview_leaving.is_some_and(|leaving|
                leaving || !(trusted_directional_attempt || trusted_preview_jump_motion)) {
            return Ok(());
        }
        if self.secure_profile && (self.secure_ready_epoch.is_none()
            || self.secure_draw_epoch() != self.secure_ready_epoch || !trusted_directional_attempt) {
            return Ok(());
        }
        if self.live.as_ref().and_then(|live| live.survival_stone_trial.as_ref()).is_some_and(|trial| trial.dirt) {
            let [x, eye, z] = camera.position;
            if !trusted_directional_attempt || !on_ground || collided
                || (x - 8.5).abs() > 0.04 || (eye - EYE_HEIGHT - 1.0).abs() > 0.03
                || !(7.45..11.55).contains(&z)
            { return Ok(()); }
        }
        if self.sandbox_ticket.is_some() || self.survival_sandbox {
            let ready = self.live.as_ref().is_some_and(|live| {
                let world = live.terrain.borrow();
                (world.sandbox.as_ref().is_some_and(|scope| scope.motion_ready())
                    || world.survival_sandbox.as_ref().is_some_and(|scope| scope.motion_ready()))
                    && world.connected && world.motion_anchor_ready && !world.bundle_open && world.correction.is_none()
            });
            if self.sandbox_active()? != Some(true) || !ready || !trusted_directional_attempt
                || !on_ground || !sandbox_surface::canonical_ground_camera(camera)
            {
                return Ok(());
            }
        }
        if let Some((view, serial)) = self.live.as_ref().and_then(|live| {
            let world = live.terrain.borrow();
            let scope = world.creative_roundtrip.as_ref()?;
            Some((scope.view, scope.input().map(|(_, serial)| serial)))
        }) {
            if !trusted_directional_attempt || view.is_none() || serial.is_none() { return Ok(()); }
        }
        let draw_mark = if self.direct_observation.is_some() {
            self.direct_draw_mark()
        } else {
            None
        };
        let previous = self.engine.session().play_entry().and_then(|entry| entry.position)
            .map(|pose| pose.position);
        let Some(live) = self.live.as_mut() else {
            return Ok(());
        };
        if self.done
            || !live.started
            || live.creative_trial.as_ref().is_some_and(|trial| trial.finished)
            || live.survival_stone_trial.as_ref().is_some_and(|trial|
                trial.invalid || trial.passed || !trusted_directional_attempt || !live.terrain.borrow().creative_break_open_drawn)
            || live.survival_hotbar_trial.as_ref().is_some_and(|trial|
                !trial.readback || trial.invalid || trial.finished || !trusted_directional_attempt)
            || !live.terrain.borrow().motion_anchor_ready
            || (!force
                && live.last_motion_ground == Some(on_ground)
                && live
                    .last_motion
                    .is_some_and(|last| time - last < if live.jump_probe { 45.0 } else { 95.0 }))
        {
            return Ok(());
        }
        live.last_motion = Some(time);
        live.last_motion_ground = Some(on_ground);
        let movement = Movement {
            change: MovementChange::PositionRotation(
                [
                    camera.position[0] as f64,
                    (camera.position[1] - EYE_HEIGHT) as f64,
                    camera.position[2] as f64,
                ],
                Rotation {
                    yaw: camera.yaw.to_degrees() - 180.0,
                    pitch: -camera.pitch.to_degrees(),
                },
            ),
            on_ground,
            horizontal_collision: collided,
        };
        let bytes = self
            .engine
            .session_mut()
            .encode_and_record_movement(movement)
            .map_err(|e| JsValue::from_str(&format!("fixture movement error: {e:?}")))?;
        let displaced = live.combined_anchor.is_some_and(|[x, z]| {
            let dx = camera.position[0] - x;
            let dz = camera.position[2] - z;
            dx * dx + dz * dz >= 0.05_f32.powi(2)
        });
        let resumed_craft_motion = live.craft_close_origin.is_some_and(|[x, z]| {
            let dx = f64::from(camera.position[0]) - x;
            let dz = f64::from(camera.position[2]) - z;
            dx * dx + dz * dz >= 0.05_f64.powi(2)
        });
        let rendered_door = if live.door_probe {
            let terrain = live.terrain.borrow();
            terrain.door_rendered_open.filter(|lower| terrain.door_open_proof == Some(*lower))
        } else {
            None
        };
        let sent_or_queued_motion = !bytes.is_empty();
        self.send_local_motion_frame(bytes)?;
        if let Some(observation) = &mut self.direct_observation {
            observation.sync_draw(draw_mark);
            if sent_or_queued_motion && on_ground {
                if let Some((epoch, _)) = draw_mark {
                    let displaced = previous.is_some_and(|[x, _, z]| {
                        (f64::from(camera.position[0]) - x).abs() + (f64::from(camera.position[2]) - z).abs() > 0.002
                    });
                    observation.motion_sent(epoch, trusted_directional_attempt, displaced || collided);
                }
            }
        }
        if sent_or_queued_motion {
            if let Some(live) = self.live.as_ref() {
                let mut world = live.terrain.borrow_mut();
                if let Some(scope) = world.sandbox.as_mut() { scope.last_sent = Some(camera); }
                if let Some(scope) = world.survival_sandbox.as_mut() { scope.last_sent = Some(camera); }
                if let Some(scope) = world.creative_roundtrip.as_mut() {
                    if let (Some(view), Some((_,serial)), Some(trial)) =
                        (scope.view, scope.input(), scope.trial.as_mut())
                    {
                        trial.observe_motion(view, serial, creative_roundtrip::Pose {
                            x: camera.position[0], feet_y: camera.position[1] - EYE_HEIGHT,
                            z: camera.position[2], grounded: on_ground, collided,
                        });
                    }
                }
            }
        }
        let mut creative_finished = false;
        if sent_or_queued_motion {
            if let Some(live) = &mut self.live {
                if let Some(trial) = live.creative_trial.as_mut() {
                    let revision = self.engine.session().position_revision();
                    let terrain = live.terrain.borrow();
                    let [x, eye, z] = camera.position;
                    if !trial.placement && !trial.invalid && trial.sent_revision.is_none() && collided && on_ground
                        && (x - 8.5).abs() <= 0.2 && (eye - EYE_HEIGHT - 1.0).abs() <= 0.2
                        && (9.29..=9.7).contains(&z)
                        && terrain.cache.column([0, 0]).is_some()
                        && terrain.cache.world().block(8, 1, 8) == crate::terrain_view::PreviewMaterial::Stone as u32
                    {
                        trial.blocked_revision = Some(revision);
                    }
                    if !trial.invalid && trial.sent_revision == Some(revision)
                        && terrain.creative_break_open_ready && terrain.creative_break_open_drawn
                    {
                        if trial.placement {
                            trial.finished = on_ground && collided && trusted_directional_attempt
                                && (x - 8.5).abs() <= 0.10 && (eye - EYE_HEIGHT - 1.0).abs() <= 0.15
                                && (9.29..=9.7).contains(&z);
                        } else {
                            let passage = trial.passage.get_or_insert_with(|| DoorPassage::new(WISP_CREATIVE_BLOCK));
                            passage.observe(camera, on_ground, collided);
                            trial.finished = passage.crossed && passage.from_north == Some(false) && z < 7.76;
                        }
                        creative_finished = trial.finished;
                    }
                }
                live.combined_motion_observed |= displaced;
                live.craft_resume_observed |= resumed_craft_motion;
                if let Some(lower) = rendered_door {
                    let passage = live.door_passage.get_or_insert_with(|| DoorPassage::new(lower));
                    if passage.lower != lower {
                        *passage = DoorPassage::new(lower);
                    }
                    if !passage.crossed {
                        passage.observe(camera, on_ground, collided);
                    }
                } else if live.door_probe {
                    live.door_passage = None;
                }
            }
        }
        let hotbar_finished = if on_ground && trusted_directional_attempt && sent_or_queued_motion {
            if let Some(trial) = self.live.as_mut().and_then(|live| live.survival_hotbar_trial.as_mut()) {
                let displaced = previous.is_some_and(|[x, _, z]|
                    (f64::from(camera.position[0]) - x).abs() + (f64::from(camera.position[2]) - z).abs() > 0.005);
                if displaced {
                    trial.displaced_frames = trial.displaced_frames.saturating_add(1);
                }
                let [x, eye, z] = camera.position;
                trial.finished = !trial.invalid && trial.readback && trial.displaced_frames >= 2
                    && (x - 8.5).abs() <= 0.10 && (eye - EYE_HEIGHT - 1.0).abs() <= 0.15
                    && (9.29..11.59).contains(&z);
                trial.finished
            } else { false }
        } else { false };
        let mut dirt_passed = false;
        let stone_finished = if on_ground && trusted_directional_attempt && sent_or_queued_motion {
            if let Some(trial) = self.live.as_mut().and_then(|live| live.survival_stone_trial.as_mut()) {
                if trial.invalid || !trial.exact_air || trial.phase != ScopedStonePhase::Finished {
                    false
                } else {
                    let passage = trial.passage.get_or_insert_with(|| DoorPassage::new(WISP_CREATIVE_BLOCK));
                    passage.observe(camera, on_ground, collided);
                    trial.passed = passage.crossed && passage.from_north == Some(false) && camera.position[2] < 7.76;
                    // A rendered gameplay milestone is not WebSocket closure evidence.
                    if trial.dirt {
                        dirt_passed = trial.passed;
                        false
                    } else {
                        trial.passed
                    }
                }
            } else { false }
        } else { false };
        if dirt_passed {
            self.begin_dirt_observation(owner)?;
            if let Some(live) = &self.live {
                live.terrain.borrow_mut().survival_dirt_stage = Some(crate::scoped_survival_dirt::Stage::GameplayVerified);
            }
        }
        if creative_finished || hotbar_finished || stone_finished {
            self.engine.session_mut().finish_play_input()
                .map_err(|error| JsValue::from_str(&format!("incomplete creative fixture input: {error:?}")))?;
            if self.finish_when_writes_drain() {
                self.settle(Ok(()));
            }
        }
        Ok(())
    }

    fn send_player_input(&mut self, mask: u8) -> Result<(), JsValue> {
        let Some(live) = self.live.as_mut() else { return Ok(()) };
        if self.done || !live.started || !live.player_input_probe || self.socket.ready_state() != WebSocket::OPEN {
            return Ok(());
        }
        // Neutral input may clear an old held state while changing worlds.
        // A new press must wait for this world's authoritative anchor.
        if mask != 0 && !live.terrain.borrow().motion_anchor_ready {
            return Ok(());
        }
        let Engine::Direct(direct) = &self.engine else { return Ok(()) };
        let input = PlayerInput::from_mask(mask)
            .map_err(|_| JsValue::from_str("invalid fixture keyboard mask"))?;
        let packet = direct.player_input(input)
            .map_err(|err| JsValue::from_str(&format!("fixture keyboard error: {err:?}")))?;
        send_bounded(&self.socket, &packet)?;
        live.input_observed |= mask != 0;
        Ok(())
    }

    fn send_sandbox_action(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        let ActionTarget::Block(hit) = target else { return Ok(()); };
        if self.done || !matches!(self.transport, Transport::Direct)
            || self.socket.ready_state() != WebSocket::OPEN || !self.engine.session().sandbox_creative_ready()
        {
            return Ok(());
        }
        if self.sandbox_active()? != Some(true) { return Ok(()); }
        let Some(now) = self.sandbox_now() else { return Err(JsValue::from_str("Missing Sandbox monotonic clock")); };
        let Some(live) = self.live.as_ref() else { return Ok(()); };
        if !live.started || !live.renderer.as_ref().is_some_and(LiveFixtureHandle::is_active) {
            return Ok(());
        }
        let terrain = live.terrain.clone();
        let (queued, flush_pose) = {
            let mut world = terrain.borrow_mut();
            if !world.connected || !world.motion_anchor_ready || world.bundle_open || world.correction.is_some() {
                return Ok(());
            }
            let Some(scope) = world.sandbox.as_mut().filter(|scope| scope.motion_ready()) else {
                return Ok(());
            };
            let Some(queued) = scope.take_click() else { return Ok(()); };
            if queued.hit != hit || !matches!((queued.action, command),
                (FixtureAction::Break, FixtureAction::Break) | (FixtureAction::Use, FixtureAction::Use))
                || !sandbox_surface::canonical_ground_camera(queued.camera)
            {
                scope.invalidate();
                return Ok(());
            }
            let flush = !scope.last_sent.is_some_and(|sent| sandbox_surface::same_camera(sent, queued.camera));
            (queued, flush)
        };
        let Some((sequence, action_bytes)) = self.engine.session_mut()
            .encode_sandbox_creative(Self::block_action_hit(hit), matches!(command, FixtureAction::Break))
            .map_err(|_| JsValue::from_str("Cannot encode the sandbox action"))?
        else { return Ok(()); };
        if !terrain.borrow_mut().sandbox.as_mut().is_some_and(|scope|
            scope.bind_sequence(queued.permit, sequence, now))
        {
            return Err(JsValue::from_str("Sandbox action authority expired before sending"));
        }
        // If an actual drawn aim changed within the ordinary throttle, order
        // its grounded pose before the separately admitted action.
        if flush_pose {
            let camera = queued.camera;
            let motion = Movement {
                change: MovementChange::PositionRotation([
                    f64::from(camera.position[0]), f64::from(camera.position[1] - EYE_HEIGHT),
                    f64::from(camera.position[2]),
                ], Rotation { yaw: camera.yaw.to_degrees()-180.0, pitch: -camera.pitch.to_degrees() }),
                on_ground: true, horizontal_collision: false,
            };
            let bytes = self.engine.session_mut().encode_and_record_movement(motion)
                .map_err(|_| JsValue::from_str("Cannot encode the drawn sandbox pose"))?;
            self.send_local_motion_frame(bytes)?;
            if let Some(scope) = terrain.borrow_mut().sandbox.as_mut() { scope.last_sent = Some(camera); }
        }
        self.send_session_frames(&action_bytes)
    }

    fn send_action(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        if self.sandbox_ticket.is_some() {
            return self.send_sandbox_action(target, command);
        }
        if self.live.as_ref().is_some_and(|live| live.terrain.borrow().creative_roundtrip.is_some()) {
            return self.send_creative_roundtrip_action(target, command);
        }
        if self.direct_preview_leaving.is_some() || self.live.as_ref().is_some_and(|live| live.survival_hotbar_trial.is_some()) {
            return Ok(());
        }
        if let Some(trial) = self.live.as_ref().and_then(|live| live.creative_trial.as_ref()) {
            return if trial.placement {
                self.send_scoped_creative_placement(target, command)
            } else {
                self.send_scoped_creative_break(target, command)
            };
        }
        if self.live.as_ref().is_some_and(|live| live.door_probe) {
            return self.send_fixture_door_use(target, command);
        }
        if self.live.as_ref().is_some_and(|live| live.craft_table_probe) {
            return self.send_fixture_table_use(target, command);
        }
        if self.done
            || !self
                .live
                .as_ref()
                .is_some_and(|live| {
                    live.started && !live.craft_probe && !live.mining_probe && !live.system_chat_probe
                        && !live.half_step_probe && !live.stair_ascent_probe && live.terrain.borrow().motion_anchor_ready
                })
            || self.observation_minimum_ms.is_some()
        {
            return Ok(());
        }
        let hit = match target {
            ActionTarget::Block(hit) => hit,
            ActionTarget::Entity(hit) => {
                let Some(live) = self.live.as_mut() else {
                    return Ok(());
                };
                let now = js_sys::Date::now();
                if live
                    .last_entity_action
                    .is_some_and(|last| now - last < 200.0 && now >= last)
                {
                    return Ok(());
                }
                live.last_entity_action = Some(now);
                let packet = self
                    .engine
                    .session_mut()
                    .encode_entity_action(
                        hit.id,
                        hit.relative_hit,
                        matches!(command, FixtureAction::Break),
                    )
                    .map_err(|e| {
                        JsValue::from_str(&format!("fixture entity action failed: {e:?}"))
                    })?;
                if !packet.is_empty() {
                    self.send_session_frames(&packet)?;
                }
                return Ok(());
            }
        };
        if self.live.as_ref().is_some_and(|live| {
            let terrain = live.terrain.borrow();
            Self::passive_architecture_blocks_action(&terrain, hit, command)
        }) {
            return Ok(());
        }
        let bytes = self
            .engine
            .session_mut()
            .encode_block_action(Self::block_action_hit(hit), matches!(command, FixtureAction::Break))
            .map_err(|e| JsValue::from_str(&format!("fixture action failed: {e:?}")))?;
        if !bytes.is_empty() {
            self.send_session_frames(&bytes)?;
        }
        Ok(())
    }

    fn send_creative_roundtrip_action(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        let ActionTarget::Block(hit) = target else { return Ok(()); };
        if self.done || !matches!(self.transport, Transport::Direct) { return Ok(()); }
        let session = self.engine.session();
        let held = session.scoped_placement_has_authoritative_hotbar()
            && session.hotbar().slots[0].is_some_and(|item|
                item.item_id == crate::fixture_placement::STONE_ITEM_ID && item.count == 1);
        let Some(live) = self.live.as_ref() else { return Ok(()); };
        if !live.renderer.as_ref().is_some_and(LiveFixtureHandle::is_active) { return Ok(()); }
        let requested = {
            let mut world = live.terrain.borrow_mut();
            let stamp = world.scene_stamp;
            let Some(scope) = world.creative_roundtrip.as_mut().filter(|scope| scope.valid()) else { return Ok(()); };
            let (Some(view), Some((button, serial, mut aim)), Some(trial)) =
                (scope.view, scope.click.take(), scope.trial.as_mut()) else { return Ok(()); };
            if !matches!((button, command), (RoundtripClick::Left, FixtureAction::Break) |
                (RoundtripClick::Right, FixtureAction::Use)) || aim.block != hit.block
            {
                return Ok(());
            }
            aim.exact_plain_stone_selected = held;
            trial.request(view, serial, button, true, scope.draw == Some(stamp), aim)
        };
        let Some(request) = requested else { return Ok(()); };
        let (sequence, breaking) = match request {
            creative_roundtrip::Request::Dig { sequence } => (sequence, true),
            creative_roundtrip::Request::Place { sequence } => (sequence, false),
        };
        let session = self.engine.session_mut();
        let bytes = session.encode_block_action(Self::block_action_hit(hit), breaking)
            .map_err(|_| JsValue::from_str("could not encode scoped Creative action"))?;
        if bytes.is_empty() || session.fixture_pending_action_sequence() != Some(sequence as u32) {
            return Err(JsValue::from_str("unexpected scoped Creative action sequence"));
        }
        self.send_session_frames(&bytes)
    }

    fn send_scoped_creative_placement(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        let ActionTarget::Block(hit) = target else { return Ok(()); };
        let session = self.engine.session();
        if self.done || !matches!(&self.transport, Transport::Direct)
            || !matches!(command, FixtureAction::Use) || hit.block != [8, 0, 8]
            || hit.face != Face::Up || !hit.distance.is_finite() || hit.distance > 4.5
            || !(0.47..=0.53).contains(&hit.cursor[0]) || (hit.cursor[1] - 1.0).abs() > 0.0001
            || !(0.41..=0.59).contains(&hit.cursor[2])
            || session.status_snapshot().mode != Some(GameMode::Creative) || session.bundle_open()
            || !session.scoped_placement_has_authoritative_hotbar()
        {
            return Ok(());
        }
        let Some(pose) = session.play_entry().and_then(|entry| entry.position) else { return Ok(()); };
        let [x, y, z] = pose.position;
        if (x - 8.5).abs() > 0.03 || (y - 1.0).abs() > 0.015 || (z - 12.5).abs() > 0.03
            || ((pose.rotation.yaw - 180.0 + 180.0).rem_euclid(360.0) - 180.0).abs() > 0.25
            || (pose.rotation.pitch - 22.0).abs() > 0.25
        {
            return Ok(());
        }
        let revision = session.position_revision();
        let valid = self.live.as_ref().is_some_and(|live| {
            let terrain = live.terrain.borrow();
            live.started && terrain.connected && terrain.motion_anchor_ready && !terrain.bundle_open
                && terrain.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == terrain.motion_epoch)
                && terrain.hotbar.selected == 0 && terrain.hotbar.slots[0].is_some_and(|item|
                    item.item_id == crate::fixture_placement::STONE_ITEM_ID && item.count == 1)
                && terrain.cache.column([0, 0]).is_some()
                && terrain.cache.world().block(8, 0, 8) == crate::terrain_view::PreviewMaterial::Stone as u32
                && terrain.cache.world().block(8, 1, 8) == crate::world::AIR
                && live.creative_trial.as_ref().is_some_and(|trial| trial.placement && !trial.invalid
                    && trial.sent_revision.is_none())
        });
        if !valid { return Ok(()); }
        let bytes = self.engine.session_mut().encode_block_action(Self::block_action_hit(hit), false)
            .map_err(|_| JsValue::from_str("could not issue exact creative fixture placement"))?;
        if bytes.is_empty() { return Ok(()); }
        if let Some(trial) = self.live.as_mut().and_then(|live| live.creative_trial.as_mut()) {
            trial.sent_revision = Some(revision);
        }
        self.send_session_frames(&bytes)
    }

    fn send_scoped_creative_break(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        let ActionTarget::Block(hit) = target else { return Ok(()); };
        let Some(trial) = self.live.as_ref().and_then(|live| live.creative_trial.as_ref()) else {
            return Ok(());
        };
        let expected_transport = if trial.direct_only {
            matches!(&self.transport, Transport::Direct)
        } else {
            matches!(&self.transport, Transport::Wisp { .. })
        };
        if self.done || self.observation_minimum_ms.is_some()
            || !expected_transport
            || !matches!(command, FixtureAction::Break)
            || hit.block != [8, 1, 8] || hit.face != Face::South
            || self.engine.session().status_snapshot().mode != Some(GameMode::Creative)
            || self.engine.session().bundle_open()
        {
            return Ok(());
        }
        let state = self.engine.session().play_entry().and_then(|entry| entry.position);
        if trial.direct_only && !state.is_some_and(|pose| {
            let [x, y, z] = pose.position;
            (x-8.5).abs() <= 0.18 && (y-1.0).abs() <= 0.02 && (11.2..=11.9).contains(&z)
                && ((pose.rotation.yaw - 180.0 + 180.0).rem_euclid(360.0) - 180.0).abs() <= 1.0
                && (pose.rotation.pitch - 22.0).abs() <= 1.0
        }) {
            return Ok(());
        }
        let revision = self.engine.session().position_revision();
        let valid = self.live.as_ref().is_some_and(|live| {
            let terrain = live.terrain.borrow();
            live.started && terrain.connected && terrain.motion_anchor_ready && !terrain.bundle_open
                && terrain.cache.column([0, 0]).is_some()
                && terrain.cache.world().block(8, 1, 8) == crate::terrain_view::PreviewMaterial::Stone as u32
                && live.creative_trial.as_ref().is_some_and(|trial| {
                    !trial.invalid && trial.sent_revision.is_none() && trial.blocked_revision == Some(revision)
                })
        });
        if !valid {
            return Ok(());
        }
        let bytes = self.engine.session_mut()
            .encode_block_action(Self::block_action_hit(hit), true)
            .map_err(|_| JsValue::from_str("could not issue exact creative fixture break"))?;
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(trial) = self.live.as_mut().and_then(|live| live.creative_trial.as_mut()) {
            trial.sent_revision = Some(revision);
        }
        self.send_session_frames(&bytes)
    }

    fn send_fixture_door_use(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        let ActionTarget::Block(hit) = target else { return Ok(()) };
        if self.done
            || !matches!(command, FixtureAction::Use)
            || !matches!(&self.transport, Transport::Direct)
            || !self.engine.session().fixture_door_use_ready()
        {
            return Ok(());
        }
        let pair = self.live.as_ref().filter(|live| live.started && live.door_probe)
            .and_then(|live| browser::verified_oak_door_pair(&live.terrain.borrow(), hit));
        let Some(pair) = pair else { return Ok(()) };
        let bytes = self.engine.session_mut().encode_fixture_door_use(Self::block_action_hit(hit), pair)
            .map_err(|_| JsValue::from_str("could not encode fixture oak-door use"))?;
        if !bytes.is_empty() {
            self.send_session_frames(&bytes)?;
        }
        Ok(())
    }

    fn passive_architecture_blocks_action(terrain: &LiveTerrain, hit: Hit, command: FixtureAction) -> bool {
        let [x, y, z] = hit.block;
        let world = terrain.cache.world();
        let state = world.block(x, y, z);
        if oak_door_state(state).is_some() || dry_straight_oak_stair(state).is_some() {
            return true;
        }
        if matches!(command, FixtureAction::Break) {
            // Removing this block could remove the door's support. Other
            // neighbors are not silently added to the passive door scope.
            return y.checked_add(1).is_some_and(|above| {
                oak_door_state(world.block(x, above, z))
                    .is_some_and(|door| door.half == OakDoorHalf::Lower)
            });
        }
        let (axis, step) = match hit.face {
            Face::Down => (1, -1),
            Face::Up => (1, 1),
            Face::North => (2, -1),
            Face::South => (2, 1),
            Face::West => (0, -1),
            Face::East => (0, 1),
        };
        let mut destination = hit.block;
        let Some(coordinate) = destination[axis].checked_add(step) else {
            return false;
        };
        destination[axis] = coordinate;
        let [x, y, z] = destination;
        let destination = world.block(x, y, z);
        oak_door_state(destination).is_some() || dry_straight_oak_stair(destination).is_some()
    }

    fn send_fixture_table_use(&mut self, target: ActionTarget, command: FixtureAction) -> Result<(), JsValue> {
        let ActionTarget::Block(hit) = target else { return Ok(()) };
        if self.done
            || !matches!(command, FixtureAction::Use)
            || !matches!(&self.transport, Transport::Direct)
            || !self.engine.session().fixture_table_can_request()
        {
            return Ok(());
        }
        let raw_state = self.live.as_ref().filter(|live| {
            live.started && live.craft_table_probe
                && live.craft_pickup_control.as_ref().and_then(|(panel, _)| panel.upgrade()).is_some()
        }).and_then(|live| browser::verified_crafting_table_state(&live.terrain.borrow(), hit));
        let Some(raw_state) = raw_state else { return Ok(()) };
        let bytes = self.engine.session_mut().encode_fixture_table_use(Self::block_action_hit(hit), raw_state)
            .map_err(|_| JsValue::from_str("could not encode fixture crafting table use"))?;
        if !bytes.is_empty() {
            self.send_session_frames(&bytes)?;
        }
        Ok(())
    }

    fn block_action_hit(hit: Hit) -> BlockHit {
        let [x, y, z] = hit.block;
        let face = match hit.face {
            Face::Down => BlockFace::Down,
            Face::Up => BlockFace::Up,
            Face::North => BlockFace::North,
            Face::South => BlockFace::South,
            Face::West => BlockFace::West,
            Face::East => BlockFace::East,
        };
        BlockHit {
            position: BlockPosition { x, y, z },
            face,
            cursor: hit.cursor,
            inside_block: false,
            world_border: false,
        }
    }

    fn send_scoped_survival_stone(&mut self, hit: Hit, action: DigAction) -> Result<bool, JsValue> {
        self.check_dirt_deadline()?;
        let session = self.engine.session();
        let revision = session.position_revision();
        let dirt = self.live.as_ref().and_then(|live| live.survival_stone_trial.as_ref()).is_some_and(|trial| trial.dirt);
        if dirt && action == DigAction::Abort {
            return Err(JsValue::from_str("Scoped dirt hold was interrupted; this attempt is over"));
        }
        if self.done || !matches!(&self.transport, Transport::Direct)
            || hit.block != [8, 1, 8] || hit.face != Face::South || !hit.distance.is_finite()
            || hit.distance > 3.0 || session.status_snapshot().mode != Some(GameMode::Survival)
            || session.bundle_open() || !(if dirt { session.scoped_dirt_mining_hand() } else { session.scoped_stone_mining_hand() })
        {
            return Ok(false);
        }
        let Some(pose) = session.play_entry().and_then(|entry| entry.position) else { return Ok(false); };
        let [x, y, z] = pose.position;
        if (x - 8.5).abs() > 0.04 || (y - 1.0).abs() > 0.02 || (z - 11.5).abs() > 0.04
            || ((pose.rotation.yaw - 180.0 + 180.0).rem_euclid(360.0) - 180.0).abs() > 0.3
            || (pose.rotation.pitch - 22.0).abs() > 0.3
        {
            return Ok(false);
        }
        let Some(live) = &mut self.live else { return Ok(false); };
        {
            let terrain = live.terrain.borrow();
            if !live.started || !terrain.connected || !terrain.motion_anchor_ready || terrain.bundle_open
                || terrain.readonly_observer_drawn_at.is_none_or(|(epoch, _)| epoch != terrain.motion_epoch)
                || terrain.cache.column([0, 0]).is_none()
                || terrain.cache.world().block(8, 1, 8) != if dirt {
                    crate::terrain_view::PreviewMaterial::Soil as u32 // Canonical projection of raw DIRT only.
                } else {
                    crate::terrain_view::PreviewMaterial::Stone as u32
                }
                || (dirt && (!terrain.survival_dirt_promotable
                    || terrain.survival_dirt_loaded_epoch != Some(terrain.motion_epoch)
                    || terrain.correction.is_some()
                    || !live.renderer.as_ref().is_some_and(LiveFixtureHandle::owns_nonempty_canvas)))
            {
                return Ok(false);
            }
        }
        let Some(trial) = live.survival_stone_trial.as_mut() else { return Ok(false); };
        if trial.invalid || trial.revision.is_some_and(|before| before != revision) {
            return Ok(false);
        }
        let dirt_next = if dirt {
            let Some(current) = live.terrain.borrow().survival_dirt_stage else { return Ok(false); };
            let Some(next) = crate::scoped_survival_dirt::after_action(current, action, session.fixture_mining_continuation())
                else { return Ok(false); };
            Some(next)
        } else { None };
        let next = match (trial.phase, action) {
            (ScopedStonePhase::Ready, DigAction::Start) if dirt => ScopedStonePhase::SecondStart,
            (ScopedStonePhase::Ready, DigAction::Start) => ScopedStonePhase::FirstStart,
            (ScopedStonePhase::FirstStart, DigAction::Abort) => ScopedStonePhase::Aborted,
            (ScopedStonePhase::Aborted, DigAction::Start) if session.fixture_block_action_acknowledged()
                => ScopedStonePhase::SecondStart,
            (ScopedStonePhase::SecondStart, DigAction::Finish) if session.fixture_mining_continuation()
                => ScopedStonePhase::Finished,
            (ScopedStonePhase::SecondStart, DigAction::Abort) => {
                trial.invalid = true;
                ScopedStonePhase::SecondStart
            }
            _ => return Ok(false),
        };
        let bytes = self.engine.session_mut().encode_fixture_mining(Self::block_action_hit(hit), action)
            .map_err(|_| JsValue::from_str("native Survival stone action failed"))?;
        if bytes.is_empty() { return Ok(false); }
        trial.revision = Some(revision);
        trial.phase = next;
        if let Some(stage) = dirt_next { live.terrain.borrow_mut().survival_dirt_stage = Some(stage); }
        self.send_session_frames(&bytes)?;
        if let Some(live) = &self.live {
            Self::sync_mining(self.engine.session(), &mut live.terrain.borrow_mut());
        }
        Ok(true)
    }

    fn send_survival_sandbox_mining(&mut self, hit: Hit, action: DigAction) -> Result<bool, JsValue> {
        if self.done || self.sandbox_active()? != Some(true) || !matches!(self.transport,Transport::Direct)
            || self.socket.ready_state() != WebSocket::OPEN || !self.engine.session().sandbox_survival_ready()
        { return Ok(false); }
        let Some(now) = self.sandbox_now() else { return Ok(false); };
        let Some(live) = self.live.as_ref() else { return Ok(false); };
        if !live.started || !live.renderer.as_ref().is_some_and(LiveFixtureHandle::is_active) {
            return Ok(false);
        }
        let terrain = live.terrain.clone();
        let (command,flush) = {
            let mut world = terrain.borrow_mut();
            if !world.connected || !world.motion_anchor_ready || world.bundle_open || world.correction.is_some() {
                return Ok(false);
            }
            let Some(scope) = world.survival_sandbox.as_mut().filter(|scope| scope.motion_ready()) else {
                return Ok(false);
            };
            let Some(command) = scope.take_command() else { return Ok(false); };
            if command.hit != hit || command.stage != action
                || !sandbox_surface::canonical_ground_camera(command.camera)
            { scope.invalidate(); return Ok(false); }
            (command,!scope.last_sent.is_some_and(|sent|sandbox_surface::same_camera(sent,command.camera)))
        };
        if flush {
            let camera = command.camera;
            let movement = Movement {
                change: MovementChange::PositionRotation([
                    f64::from(camera.position[0]), f64::from(camera.position[1]-EYE_HEIGHT),
                    f64::from(camera.position[2]),
                ],Rotation { yaw:camera.yaw.to_degrees()-180.0, pitch:-camera.pitch.to_degrees() }),
                on_ground:true, horizontal_collision:false,
            };
            let bytes = self.engine.session_mut().encode_and_record_movement(movement)
                .map_err(|_|JsValue::from_str("Local Survival sandbox drawn pose could not be sent"))?;
            self.send_local_motion_frame(bytes)?;
            if let Some(scope) = terrain.borrow_mut().survival_sandbox.as_mut() { scope.last_sent=Some(camera); }
        }
        let Some((sequence,bytes)) = self.engine.session_mut()
            .encode_sandbox_survival(Self::block_action_hit(hit),action,true)
            .map_err(|_|JsValue::from_str("Local Survival sandbox could not encode scoped hold action"))?
        else { return Ok(false); };
        if !terrain.borrow_mut().survival_sandbox.as_mut().is_some_and(|s|s.bind(action,sequence,now)) {
            return Err(JsValue::from_str("Local Survival sandbox action authority expired"));
        }
        self.send_session_frames(&bytes)?;
        Ok(true)
    }

    fn send_mining(&mut self, hit: Hit, action: DigAction) -> Result<bool, JsValue> {
        if self.survival_sandbox { return self.send_survival_sandbox_mining(hit,action); }
        if self.live.as_ref().is_some_and(|live| live.survival_stone_trial.is_some()) {
            return self.send_scoped_survival_stone(hit, action);
        }
        if self.done
            || self.observation_minimum_ms.is_some()
            || !matches!(&self.transport, Transport::Direct)
            || !self.live.as_ref().is_some_and(|live| {
                if !live.started || !live.mining_probe {
                    return false;
                }
                let terrain = live.terrain.borrow();
                terrain.connected && terrain.motion_anchor_ready && !terrain.bundle_open
            })
        {
            return Ok(false);
        }
        let bytes = self
            .engine
            .session_mut()
            .encode_fixture_mining(Self::block_action_hit(hit), action)
            .map_err(|e| JsValue::from_str(&format!("fixture mining failed: {e:?}")))?;
        if bytes.is_empty() {
            return Ok(false);
        }
        self.send_session_frames(&bytes)?;
        if let Some(live) = &self.live {
            Self::sync_mining(self.engine.session(), &mut live.terrain.borrow_mut());
        }
        Ok(true)
    }

    fn sync_mining(session: &OfflineSession, terrain: &mut LiveTerrain) {
        terrain.mining_hand = session.fixture_mining_hand();
        terrain.mining_continuation = session.fixture_mining_continuation();
        terrain.mining_attempt_interrupted = session.fixture_mining_interrupted();
    }

    fn send_scoped_survival_hotbar(&mut self, slot: u8) -> Result<(), JsValue> {
        let session = self.engine.session();
        if self.done || slot != 1 || !matches!(&self.transport, Transport::Direct)
            || self.socket.ready_state() != WebSocket::OPEN || session.bundle_open()
            || session.status_snapshot().mode != Some(GameMode::Survival)
        { return Ok(()); }
        let Some((revision, 0)) = session.scoped_survival_hotbar_proof() else { return Ok(()); };
        let position_revision = session.position_revision();
        let Some(live) = self.live.as_mut() else { return Ok(()); };
        let ready = {
            let scene = live.terrain.borrow();
            live.started && scene.connected && scene.motion_anchor_ready && !scene.bundle_open
                && scene.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == scene.motion_epoch)
        };
        let Some(trial) = live.survival_hotbar_trial.as_mut() else { return Ok(()); };
        if !ready || trial.sent.is_some() || trial.invalid { return Ok(()); }
        let (id, payload) = crate::inventory_wire::encode_select_hotbar(slot)
            .map_err(|_| JsValue::from_str("invalid scoped held-slot encoding"))?;
        if id != 0x35 || payload.as_slice() != [0, 1] {
            return Err(JsValue::from_str("noncanonical scoped held-slot encoding"));
        }
        trial.sent = Some((position_revision, revision));
        // There is deliberately no optimistic write to the inventory model.
        send_bounded(&self.socket, &[0x35, 0, 1])
    }

    fn send_selection(&mut self, slot: u8) -> Result<(), JsValue> {
        if self.live.as_ref().is_some_and(|live| live.survival_hotbar_trial.is_some()) {
            return self.send_scoped_survival_hotbar(slot);
        }
        if self.direct_preview_leaving.is_some() {
            return Ok(());
        }
        if self.done || self.observation_minimum_ms.is_some()
            || !self.live.as_ref().is_some_and(|live| {
                live.started && !live.system_chat_probe && !live.craft_table_probe && !live.door_probe
                    && live.creative_trial.is_none() && !live.half_step_probe && !live.stair_ascent_probe && live.terrain.borrow().motion_anchor_ready
            })
        {
            return Ok(());
        }
        let bytes = self
            .engine
            .session_mut()
            .select_hotbar(slot)
            .map_err(|e| JsValue::from_str(&format!("fixture selection failed: {e:?}")))?;
        if !bytes.is_empty() {
            self.send_session_frames(&bytes)?;
        }
        if let Some(live) = self.live.as_mut() {
            let mut terrain = live.terrain.borrow_mut();
            terrain.hotbar = self.engine.session().hotbar();
            if live.mining_probe {
                Self::sync_mining(self.engine.session(), &mut terrain);
            }
        }
        Ok(())
    }

    fn send_player_loaded(&mut self, proof: PlayerLoadRequest) -> Result<(), JsValue> {
        self.check_dirt_deadline()?;
        if self.sandbox_closing() { return Ok(()); }
        self.sandbox_active()?;
        if self.done || self.dirt_lease.as_ref().is_some_and(|lease| lease.phase() != DirtLeasePhase::Setup)
            || self.engine.session().player_load_request() != Some(proof)
        {
            return Ok(());
        }
        let bytes = self
            .engine
            .session_mut()
            .encode_player_loaded(proof)
            .map_err(|e| JsValue::from_str(&format!("player-loaded acknowledgement unavailable: {e:?}")))?;
        if bytes.is_empty() {
            return Ok(());
        }
        if let Transport::Wisp { stream, outbox, .. } = &mut self.transport {
            outbox.push_player_loaded(bytes)
                .map_err(|e| JsValue::from_str(&format!("Wisp outbox exceeded its limits: {e:?}")))?;
            flush_wisp(&self.socket, stream, outbox)
        } else {
            self.send_session_frames(&bytes)?;
            if let Some(live) = self.live.as_ref() {
                let mut world = live.terrain.borrow_mut();
                let epoch = world.motion_epoch;
                if let Some(scope) = world.sandbox.as_mut() { scope.mark_loaded(epoch); }
                if let Some(scope) = world.survival_sandbox.as_mut() { scope.mark_loaded(epoch); }
            }
            if let Some(live) = self.live.as_ref().filter(|live|
                live.survival_stone_trial.as_ref().is_some_and(|trial| trial.dirt)) {
                let mut world = live.terrain.borrow_mut();
                world.survival_dirt_loaded_epoch = Some(world.motion_epoch);
            }
            if self.direct_preview_leaving == Some(false) {
                if let Some(live) = self.live.as_ref() {
                    let mut world = live.terrain.borrow_mut();
                    world.preview_loaded_epoch = Some(world.motion_epoch);
                    world.preview_dimension_loaded = self.engine.session().play_entry()
                        .and_then(|entry| crate::preview_dimension::PreviewDimension::from_world_key(&entry.dimension))
                        .map(|label| (world.motion_epoch, label));
                }
            }
            Ok(())
        }
    }

    fn send_inventory_swap(&mut self) -> Result<(), JsValue> {
        if self.done
            || !self
                .live
                .as_ref()
                .is_some_and(|live| live.inventory_armed && live.started)
        {
            return Err(JsValue::from_str(
                "synthetic inventory session is unavailable",
            ));
        }
        let bytes = self
            .engine
            .session_mut()
            .swap_fixture_hotbar(SWAP_SOURCE_SLOT, SWAP_HOTBAR_INDEX)
            .map_err(|e| JsValue::from_str(&format!("fixture swap unavailable: {e:?}")))?;
        if let Err(error) = self.send_session_frames(&bytes) {
            self.engine.session_mut().disable_fixture_inventory_swaps();
            return Err(error);
        }
        Ok(())
    }

    fn send_fixture_craft(&mut self, choice: CraftChoice) -> bool {
        if self.done
            || fixture_craft_choice(self.engine.session().fixture_craft()) != Some(choice)
            || !self
                .live
                .as_ref()
                .is_some_and(|live| live.started && live.craft_probe)
        {
            return false;
        }
        if self.live.as_ref().is_some_and(|live| live.craft_pickup_probe)
            && (self.engine.session().bundle_open() || self.active_craft_pickup_panel().is_none())
        {
            return false;
        }
        let Ok(bytes) = self.engine.session_mut().fill_fixture_recipe() else {
            return false;
        };
        if let Err(error) = self.send_session_frames(&bytes) {
            self.settle(Err(error));
            return false;
        }
        true
    }

    fn active_craft_pickup_panel(&self) -> Option<Rc<CraftPanel>> {
        self.live.as_ref()
            .filter(|live| live.started && live.craft_pickup_probe)
            .and_then(|live| live.craft_pickup_control.as_ref())
            .and_then(|(panel, _)| panel.upgrade())
    }

    fn send_fixture_craft_pickup(&mut self, choice: CraftChoice) -> bool {
        if self.done || fixture_craft_choice(self.engine.session().fixture_craft()) != Some(choice)
            || !matches!(&self.transport, Transport::Direct)
            || self.engine.session().bundle_open()
        {
            return false;
        }
        let Some(_panel) = self.active_craft_pickup_panel() else {
            return false;
        };
        let Ok(bytes) = self.engine.session_mut().pickup_fixture_craft_output() else {
            return false;
        };
        if bytes.is_empty() {
            return false;
        }
        if let Err(error) = self.send_session_frames(&bytes) {
            self.settle(Err(error));
            return false;
        }
        true
    }

    fn send_fixture_craft_storage(&mut self, event: Event) -> bool {
        if self.done || self.craft_epoch(true).is_none()
            || !matches!(&self.transport, Transport::Direct)
            || !self.live.as_ref().is_some_and(|live| live.craft_storage_view)
            || !self.window.document().is_some_and(|doc| trusted_sandbox_button(&doc, &event, "local-store")) {
            return false;
        }
        let Ok(bytes) = self.engine.session_mut().store_fixture_craft_output() else { return false; };
        if let Err(error) = self.send_session_frames(&bytes) {
            self.settle(Err(error));
            return false;
        }
        true
    }

    fn close_fixture_craft_storage(&mut self, event: Event) -> bool {
        if self.done || self.craft_epoch(true).is_none()
            || !matches!(&self.transport, Transport::Direct)
            || !self.live.as_ref().is_some_and(|live| live.craft_storage_view)
            || !self.window.document().is_some_and(|doc| trusted_sandbox_button(&doc, &event, "local-close-crafting")) {
            return false;
        }
        let Ok(bytes) = self.engine.session_mut().close_fixture_craft_storage() else { return false; };
        if let Err(error) = self.send_session_frames(&bytes) {
            self.settle(Err(error));
            return false;
        }
        true
    }

    fn sync_craft_storage_view(&self) {
        let Some(live) = &self.live else { return; };
        if !live.craft_storage_view { return; }
        let Some(node) = self.window.document().and_then(|doc| doc.get_element_by_id("local-store-status")) else { return; };
        let session = self.engine.session();
        let craft = session.fixture_craft();
        let state = match craft.status() {
            FixtureCraftStatus::Closed if craft.storage_close_requested()
                && craft.close_proof() == FixtureCraftCloseProof::OwnerClosedAfterConfirmedPickup => "closed",
            FixtureCraftStatus::NotConfirmed | FixtureCraftStatus::Closed | FixtureCraftStatus::Disconnected => "unavailable",
            _ if craft.storage_close_requested() => "closing",
            FixtureCraftStatus::StoragePending => "pending",
            FixtureCraftStatus::StorageConfirmed => "confirmed",
            _ if session.check_fixture_craft_storage().is_ok() && self.craft_epoch(true).is_some() && !self.done => "ready",
            _ => "waiting",
        };
        if node.get_attribute("data-native-state").as_deref() != Some(state) {
            let _ = node.set_attribute("data-native-state", state);
        }
        let close_ready = state == "confirmed" && !self.done && self.craft_epoch(true).is_some()
            && session.check_fixture_craft_storage_close().is_ok();
        let close = if close_ready { "ready" } else { "unavailable" };
        if node.get_attribute("data-native-close").as_deref() != Some(close) {
            let _ = node.set_attribute("data-native-close", close);
        }
    }

    fn sync_sidebar(
        window: &Window,
        session: &OfflineSession,
        live: &mut LiveProbe,
    ) -> Result<(), JsValue> {
        if !live.started || !live.sidebar_probe {
            return Ok(());
        }
        let Some(revision) = session.fixture_sidebar_revision() else {
            live.sidebar_panel.take();
            live.sidebar_revision = None;
            return Ok(());
        };
        if live.sidebar_revision == Some(revision) {
            return Ok(());
        }
        if live.sidebar_panel.is_none() {
            let document = window.document().ok_or_else(|| JsValue::from_str("fixture sidebar requires a document"))?;
            let body = document.body().ok_or_else(|| JsValue::from_str("fixture sidebar requires a body"))?;
            live.sidebar_panel = Some(ScoreboardPanel::mount(&document, &body)?);
        }
        if let Some(panel) = live.sidebar_panel.as_ref() {
            let view = session.fixture_sidebar_view();
            panel.set(view.as_ref())?;
            live.sidebar_observed |= view.as_ref().is_some_and(|view| !view.rows.is_empty());
            live.sidebar_revision = Some(revision);
        }
        Ok(())
    }

    fn sync_system_chat(session: &OfflineSession, live: &mut LiveProbe) -> Result<(), JsValue> {
        if !live.system_chat_probe || session.bundle_open() {
            return Ok(());
        }
        let Some(panel) = live.system_chat_panel.as_ref().and_then(Weak::upgrade) else {
            return Ok(());
        };
        let Some(snapshot) = session.fixture_chat_snapshot() else {
            return Ok(());
        };
        panel.borrow_mut().render(
            snapshot.revision,
            snapshot.lines.iter().map(String::as_str),
            snapshot.overlay,
        ).map_err(|_| JsValue::from_str("could not render fixture system chat"))?;
        let visible = snapshot.lines.iter().any(|line| !line.trim().is_empty())
            || snapshot.overlay.is_some_and(|line| !line.trim().is_empty());
        if live.combined_play || live.door_probe {
            live.system_chat_observed = visible;
        } else {
            live.system_chat_observed |= !snapshot.lines.is_empty() || snapshot.overlay.is_some();
        }
        Ok(())
    }

    fn sync_readonly_inventory(
        window: &Window,
        session: &OfflineSession,
        live: &mut LiveProbe,
    ) -> Result<(), JsValue> {
        if !(live.readonly_inventory_probe || live.local_preview_inventory)
            || live.combined_play || live.door_probe
            || (live.local_preview_inventory && session.bundle_open())
        {
            return Ok(());
        }
        let preview_document = if live.local_preview_inventory {
            Some(window.document().ok_or_else(|| JsValue::from_str("preview inventory needs a document"))?)
        } else { None };
        let waiting = preview_document.as_ref()
            .and_then(|doc| doc.get_element_by_id("local-preview-inventory-status"));
        let next = if live.local_preview_inventory {
            session.local_preview_inventory_view()
        } else {
            session.readonly_inventory_view()
        };
        let Some(next) = next else {
            live.readonly_inventory_panel.take();
            if let Some(status) = waiting {
                status.remove_attribute("hidden")?;
            }
            return Ok(());
        };
        if let Some((panel, last)) = live.readonly_inventory_panel.as_mut() {
            if *last != next {
                panel.set(next);
                *last = next;
            }
        } else {
            let document = window.document().ok_or_else(|| JsValue::from_str("read-only inventory needs a document"))?;
            let parent: web_sys::Element = if live.local_preview_inventory {
                document.get_element_by_id("local-preview-inventory-view")
                    .ok_or_else(|| JsValue::from_str("Local Preview requires its inventory container"))?
            } else {
                document.body().ok_or_else(|| JsValue::from_str("read-only inventory needs a body"))?.into()
            };
            let panel = if live.terrain.borrow().secure_profile_view {
                ReadonlyInventoryPanel::mount_with_style(&document, &parent, true)?
            } else {
                ReadonlyInventoryPanel::mount(&document, &parent)?
            };
            panel.set(next);
            live.readonly_inventory_panel = Some((panel, next));
        }
        if let Some(status) = waiting {
            status.set_attribute("hidden", "")?;
        }
        Ok(())
    }

    fn sync_combined_inventory(
        window: &Window,
        session: &OfflineSession,
        live: &mut LiveProbe,
    ) -> Result<(), JsValue> {
        if !(live.combined_play || live.door_probe) || session.bundle_open() {
            return Ok(());
        }
        let Some(renderer) = &live.renderer else {
            return Ok(());
        };
        let Some(next) = session.readonly_inventory_view() else {
            renderer.clear_combined_inventory();
            live.combined_inventory = None;
            return Ok(());
        };
        if let Some((panel, last)) = &mut live.combined_inventory {
            if let Some(panel) = panel.upgrade() {
                if *last != next {
                    panel.set(next);
                    *last = next;
                }
            }
            return Ok(());
        }
        let document = window.document().ok_or_else(|| JsValue::from_str("combined inventory requires a document"))?;
        let panel = if live.door_probe {
            let hud = document.get_element_by_id("local-door-hud")
                .ok_or_else(|| JsValue::from_str("local door inventory requires the HUD"))?;
            ReadonlyInventoryPanel::mount(&document, &hud)?
        } else {
            let body = document.body().ok_or_else(|| JsValue::from_str("combined inventory requires a body"))?;
            ReadonlyInventoryPanel::mount(&document, &body)?
        };
        panel.set(next);
        if let Some(owner) = renderer.own_combined_inventory(panel) {
            live.combined_inventory = Some((owner, next));
        }
        Ok(())
    }

    fn update_live(&mut self, probe: &Weak<RefCell<Self>>) -> Result<(), JsValue> {
        let sandbox_time = self.sandbox_now();
        let Some(live) = self.live.as_mut() else {
            return Ok(());
        };
        Self::sync_readonly_inventory(&self.window, self.engine.session(), live)?;
        let updates = self.engine.session_mut().take_scene_updates();
        let sandbox_native = live.terrain.borrow().sandbox.as_ref().and_then(|_| {
            let now = sandbox_time?;
            let session = self.engine.session();
            let invalid_world = session.play_entry().is_some_and(|entry|
                entry.dimension != "minecraft:overworld");
            let replacement = invalid_world || updates.iter().any(|change| match change {
                SceneUpdate::Reset | SceneUpdate::Unload([0, 0]) => true,
                SceneUpdate::Column(column, _) => column.column == [0, 0],
                _ => false,
            });
            let blocks = updates.iter().filter_map(|u| match u {
                SceneUpdate::Blocks(changes) => Some(changes), _ => None,
            }).flatten().take(4097).map(|b| ([b.x, b.y, b.z], b.state_id)).collect::<Vec<_>>();
            Some((now, session.sandbox_raw_plot().cloned(), session.sandbox_creative_ready(), replacement,
                blocks, session.sandbox_creative_ack()))
        });
        let survival_native = live.terrain.borrow().survival_sandbox.as_ref().and_then(|_| {
            let now = sandbox_time?;
            let session = self.engine.session();
            let invalid_world = session.play_entry().is_some_and(|entry|
                entry.dimension != "minecraft:overworld");
            let replacement = invalid_world || updates.iter().any(|change| match change {
                SceneUpdate::Reset | SceneUpdate::Unload([0, 0]) => true,
                SceneUpdate::Column(column, _) => column.column == [0, 0],
                _ => false,
            });
            let blocks = updates.iter().filter_map(|u| match u {
                SceneUpdate::Blocks(changes) => Some(changes), _ => None,
            }).flatten().take(4097).map(|b| ([b.x,b.y,b.z],b.state_id)).collect::<Vec<_>>();
            Some((now,session.sandbox_raw_plot().cloned(),session.sandbox_survival_ready(),replacement,
                blocks,session.sandbox_survival_ack()))
        });
        let roundtrip_mutations = live.terrain.borrow().creative_roundtrip.as_ref().and_then(|scope| {
            scope.trial.as_ref()?;
            let mut blocks = updates.iter().filter_map(|u| match u {
                SceneUpdate::Blocks(changes) => Some(changes),
                _ => None
            });
            let changes = blocks.next()?;
            Some(if blocks.next().is_none() && changes.len() == 1
                && matches!(changes[0].state_id, crate::block_registry::AIR | crate::block_registry::STONE)
            { Some([changes[0].x, changes[0].y, changes[0].z]) } else { None })
        });
        let reset_scene = updates.iter().any(|update| matches!(update, SceneUpdate::Reset));
        let creative_authority = live.creative_trial.as_ref().is_some_and(|trial| updates.iter().any(|update| {
            let state = if trial.placement { crate::block_registry::STONE } else { crate::world::AIR };
            matches!(update, SceneUpdate::Blocks(changes) if (!trial.placement || changes.len() == 1)
                && changes.iter().any(|change| [change.x, change.y, change.z] == [8, 1, 8] && change.state_id == state))
        }));
        let dirt_scene_mutation = live.survival_stone_trial.as_ref().filter(|trial| trial.dirt).and_then(|trial| {
            use crate::scoped_survival_dirt::BLOCK;
            let mut relevant = updates.iter().filter(|update| match update {
                SceneUpdate::Reset | SceneUpdate::Unload([0, 0]) => true,
                SceneUpdate::Column(chunk, _) => trial.phase != ScopedStonePhase::Ready && chunk.column == [0, 0],
                SceneUpdate::Blocks(changes) => changes.iter().any(|c| [c.x, c.y, c.z] == BLOCK),
                _ => false,
            });
            let update = relevant.next()?;
            let exact_air = relevant.next().is_none() && matches!(update, SceneUpdate::Blocks(changes)
                if changes.len() == 1 && changes[0].state_id == crate::block_registry::AIR);
            Some(exact_air)
        });
        let stone_air = live.survival_stone_trial.is_some() && updates.iter().any(|update| {
            matches!(update, SceneUpdate::Blocks(changes) if changes.len() == 1 && changes.iter().any(|change|
                [change.x, change.y, change.z] == [8, 1, 8] && change.state_id == crate::world::AIR))
        });
        if reset_scene {
            if self.direct_preview_leaving == Some(false) {
                {
                    let mut world = live.terrain.borrow_mut();
                    world.preview_dimension_loaded = None;
                    world.preview_loaded_epoch = None;
                    world.preview_vitals = Default::default();
                }
                if let Some(renderer) = live.renderer.as_ref() {
                    renderer.clear_preview_status();
                }
            }
            if let Some(trial) = live.creative_trial.as_mut() {
                trial.invalidate();
            }
            live.door_passage = None;
            live.combined_anchor = None;
            live.combined_motion_observed = false;
            if live.craft_table_probe {
                live.craft_pickup_observed = false;
                live.craft_close_origin = None;
                live.craft_resume_observed = false;
            }
            if live.combined_play || live.door_probe {
                live.system_chat_observed = false;
            }
            // Respawn supersedes whole unsent local frames waiting for Wisp
            // credit. Keep mandatory control writes, any TCP tails and
            // transport credit intact (including teleport ACK and its echo).
            if let Transport::Wisp { outbox, .. } = &mut self.transport {
                outbox.discard_player_loaded();
                outbox.discard_local_movement();
            }
        }
        let reset_entity_visuals = reset_scene && (live.pickup_probe || live.head_yaw_probe || live.scoped_entity_motion);
        {
            let mut display = live.terrain.borrow_mut();
            if reset_entity_visuals {
                live.head_yaw_observed = false;
                if let Some(visual) = display.visual_entities.as_mut() {
                    visual.reset();
                }
            }
            display.preview_names = self.engine.session().local_preview_presence();
            display.preview_vitals = self.engine.session().local_preview_vitals().unwrap_or_default();
            display.hotbar = self.engine.session().hotbar();
            display.player_status = self.engine.session().status_snapshot();
            display.bundle_open = self.engine.session().bundle_open();
            display.layout = self.engine.session().play_entry().map(|entry| entry.layout);
            if reset_scene {
                display.sounds.clear();
            }
            let mut sounds = self.engine.session_mut().take_sounds();
            sounds.truncate(32usize.saturating_sub(display.sounds.len()));
            display.sounds.extend(sounds);
            let observations = self.engine.session_mut().take_combat_observations();
            let entity_revision = self.engine.session().entity_revision();
            let entities_changed = live.entities_revision != entity_revision;
            if entities_changed {
                let snap = self.engine.session_mut().take_entity_snaps();
                let hints = self.engine.session_mut().take_scoped_entity_pose_hints();
                let entities = self.engine.session().entities();
                if let Some(visual) = &mut display.visual_entities {
                    let now = self
                        .window
                        .performance()
                        .ok_or_else(|| {
                            JsValue::from_str(
                                "browser performance clock required for entity interpolation",
                            )
                        })?
                        .now();
                    let sync = if live.scoped_entity_motion {
                        use crate::entity_visual::RelativeVisualHint;
                        use crate::offline_session::ScopedEntityPoseHint;
                        visual.sync_authoritative_relative_only(entities, now, |id| {
                            hints.get(&id).map(|(generation, hint)| (*generation, match hint {
                                ScopedEntityPoseHint::Relative => RelativeVisualHint::Relative,
                                ScopedEntityPoseHint::Snap => RelativeVisualHint::Snap,
                            }))
                        })
                    } else {
                        visual.sync_authoritative_with(entities, now, |id| snap.contains(&id))
                    };
                    sync.map_err(|e| JsValue::from_str(&format!(
                        "invalid authoritative visual entity update: {e:?}"
                    )))?;
                    display.visual_update_ms = now;
                }
                display.entities = entities.iter().copied().collect();
                display.scene_stamp.bump(SceneLayer::Entities);
                display.revision = display.revision.wrapping_add(1);
                live.entities_revision = entity_revision;
            }

            if live.pickup_probe {
                if let Some(notice) = self.engine.session_mut().take_fixture_pickup() {
                    let visible = [notice.item.id, notice.collector.id].into_iter()
                        .all(|id| browser::entity_proxy_is_submitted(&display.entities, id));
                    if live.started && visible {
                        let now = self.window.performance()
                            .ok_or_else(|| JsValue::from_str("browser performance clock required for pickup fixture"))?
                            .now();
                        if let Some(visual) = display.visual_entities.as_mut() {
                            visual.observe_pickup(notice, now)
                                .map_err(|_| JsValue::from_str("invalid pickup presentation time"))?;
                            display.visual_update_ms = now;
                        }
                    }
                }
            }

            if live.head_yaw_probe && live.started {
                let notices = self.engine.session_mut().take_fixture_head_yaw();
                let mut changed = false;
                for (lifetime, yaw) in notices {
                    if !browser::entity_proxy_is_submitted(&display.entities, lifetime.id) {
                        continue;
                    }
                    if let Some(visual) = display.visual_entities.as_mut() {
                        changed |= visual.observe_head_yaw(lifetime, yaw)
                            .map_err(|_| JsValue::from_str("invalid head yaw presentation"))?;
                    }
                }
                if changed {
                    display.scene_stamp.bump(SceneLayer::Entities);
                    display.revision = display.revision.wrapping_add(1);
                    live.head_yaw_observed = true;
                }
            }

            // Only the explicit render fixture can consume these observations.
            // Simulated damage amounts, world state and gameplay never depend on them.
            let LiveTerrain {
                entities: displayed,
                hurt_flash,
                hurt_update_ms,
                ..
            } = &mut *display;
            if let Some(hurt) = hurt_flash.as_mut() {
                let entities = self.engine.session().entities();
                let candidates = observations.iter().filter_map(|notice| match (notice.victim, notice.packet) {
                    (CombatVictim::RemoteEntity { id, generation }, CombatPacket::Hurt(_))
                        if live.started && browser::entity_proxy_is_submitted(displayed, id) =>
                    {
                        Some(EntityLifetime { id, generation })
                    }
                    _ => None,
                });
                let mut candidates = candidates.peekable();
                if entities_changed || candidates.peek().is_some() {
                    let now = self.window.performance().ok_or_else(|| {
                        JsValue::from_str("browser performance clock required for entity hurt fixture")
                    })?.now();
                    *hurt_update_ms = now;
                    // Reject stale identities before considering a new packet.
                    // Expiry and repaint decisions for this tint stay in the renderer.
                    if entities_changed {
                        let _ = hurt.advance(now, |id| {
                            browser::entity_proxy_is_submitted(displayed, id)
                                .then(|| entities.generation(id))
                                .flatten()
                        });
                    }
                    for lifetime in candidates {
                        live.hurt_observed |=
                            hurt.observe(now, lifetime, entities.generation(lifetime.id));
                    }
                }
            }
        }
        if !updates.is_empty() {
            let mut state = live.terrain.borrow_mut();
            for update in updates {
                let delta = match update {
                    SceneUpdate::Reset => {
                        live.last_motion = None;
                        live.last_motion_ground = None;
                        live.last_entity_action = None;
                        state.motion_epoch = state.motion_epoch.wrapping_add(1);
                        state.motion_anchor_ready = false;
                        state.craft_lifetime_drawn_scene = None;
                        state.correction = None;
                        if let Some(hurt) = state.hurt_flash.as_mut() {
                            hurt.clear();
                        }
                        live.hurt_observed = false;
                        state.scene_stamp.bump(SceneLayer::Terrain);
                        state.cache = TerrainCache::new(4)
                            .map_err(|_| JsValue::from_str("invalid terrain cache"))?;
                        state.lighting = None;
                        None
                    }
                    SceneUpdate::Column(chunk, lighting) => {
                        state.scene_stamp.bump(SceneLayer::Terrain);
                        let evicted = state
                            .cache
                            .insert_with_policy(chunk, live.projection_policy)
                            .map_err(|e| {
                                JsValue::from_str(&format!("invalid cached terrain: {e:?}"))
                            })?;
                        if let Some((light, column)) = state.lighting.as_mut().zip(evicted) {
                            light.unload(column);
                        }
                        Some(lighting)
                    }
                    SceneUpdate::Unload(column) => {
                        if state.cache.unload(column) {
                            state.scene_stamp.bump(SceneLayer::Terrain);
                        }
                        if let Some(light) = state.lighting.as_mut() {
                            light.unload(column);
                        }
                        None
                    }
                    SceneUpdate::Light(value) => Some(value),
                    SceneUpdate::Blocks(changes) => {
                        let updates: Vec<_> = changes
                            .into_iter()
                            .map(|b| ([b.x, b.y, b.z], b.state_id))
                            .collect();
                        let report = state
                            .cache
                            .apply_blocks_with_policy(&updates, live.projection_policy)
                            .map_err(|e| {
                                JsValue::from_str(&format!("invalid block updates: {e:?}"))
                            })?;
                        if report.changed > 0 {
                            state.scene_stamp.bump(SceneLayer::Terrain);
                        }
                        None
                    }
                };
                if let Some(delta) =
                    delta.filter(|delta| state.cache.column(delta.column).is_some())
                {
                    if state.lighting.is_none() {
                        state.lighting = Some(LightCache::new(delta.layout, 4).map_err(|e| {
                            JsValue::from_str(&format!("light cache could not initialize: {e:?}"))
                        })?);
                    }
                    let values = delta
                        .sections()
                        .map_err(|e| JsValue::from_str(&format!("invalid light delta: {e:?}")))?;
                    let changed = state
                        .lighting
                        .as_mut()
                        .ok_or_else(|| JsValue::from_str("light cache missing"))?
                        .apply(delta.column, &values)
                        .map_err(|e| JsValue::from_str(&format!("light update failed: {e:?}")))?;
                    // A validated duplicate still counts as a scene receipt,
                    // but its existing baked light needs no new mesh upload.
                    if changed != 0 {
                        state.scene_stamp.bump(SceneLayer::Light);
                    }
                }
                state.revision = state.revision.wrapping_add(1);
            }
        }
        {
            let session = self.engine.session();
            let mut terrain = live.terrain.borrow_mut();
            terrain.player_load_request = session.player_load_request();
            if let Some(trial) = live.survival_hotbar_trial.as_mut() {
                if reset_scene || session.status_snapshot().mode.is_some_and(|mode| mode != GameMode::Survival) {
                    trial.invalid = true;
                }
                if !session.bundle_open() && !trial.invalid {
                    match (trial.sent, session.scoped_survival_hotbar_proof()) {
                        (Some((position, inventory)), Some((current, selected)))
                            if position == session.position_revision() && inventory == current => {
                            if trial.readback && selected != 1 { trial.invalid = true; }
                            trial.readback |= selected == 1;
                        }
                        (Some(_), _) | (None, Some((_, 1))) => { trial.invalid = true; }
                        _ => {}
                    }
                }
                terrain.hotbar_travel_ready = !trial.invalid && trial.readback;
            }
            if let Some(trial) = live.creative_trial.as_mut() {
                let revision = session.position_revision();
                if trial.sent_revision.is_some_and(|sent| sent != revision)
                    || trial.blocked_revision.is_some_and(|blocked| blocked != revision)
                {
                    trial.invalidate();
                }
                if trial.sent_revision == Some(revision) && !trial.invalid {
                    trial.exact_mutation_update |= creative_authority;
                    // A chunk snapshot never substitutes for the exact live block update.
                    let state = if trial.placement {
                        crate::terrain_view::PreviewMaterial::Stone as u32
                    } else {
                        crate::world::AIR
                    };
                    let verified_state = terrain.cache.column([0, 0]).is_some()
                        && terrain.cache.world().block(8, 1, 8) == state;
                    if trial.exact_mutation_update && !verified_state {
                        trial.invalidate();
                    }
                    terrain.creative_break_open_ready = !trial.invalid && trial.exact_mutation_update
                        && verified_state && session.fixture_block_action_acknowledged();
                } else {
                    terrain.creative_break_open_ready = false;
                }
                if !terrain.creative_break_open_ready {
                    terrain.creative_break_open_drawn = false;
                    trial.passage = None;
                }
            }
            if let Some(trial) = live.survival_stone_trial.as_mut() {
                let dirt_live = !trial.dirt || (session.scoped_dirt_mining_hand()
                    && session.status_snapshot().mode == Some(GameMode::Survival));
                if trial.dirt {
                    use crate::scoped_survival_dirt::{exact_aim, Stage};
                    terrain.survival_dirt_promotable = dirt_live && session.play_entry()
                        .filter(|entry| entry.dimension == "minecraft:overworld")
                        .and_then(|entry| entry.position)
                        .is_some_and(|pose| exact_aim(pose.position, pose.rotation.yaw, pose.rotation.pitch));
                    if dirt_scene_mutation.is_some_and(|exact_air|
                        !exact_air || trial.phase != ScopedStonePhase::Finished || trial.exact_air)
                        || (trial.phase != ScopedStonePhase::Ready
                            && (!dirt_live || session.fixture_mining_interrupted()))
                    {
                        trial.invalid = true;
                        terrain.survival_dirt_stage = Some(Stage::Retired);
                        return Err(JsValue::from_str("Scoped dirt received conflicting scene or hand authority"));
                    }
                }
                if reset_scene || trial.revision.is_some_and(|revision| revision != session.position_revision())
                    || (stone_air && trial.phase != ScopedStonePhase::Finished)
                    || (!trial.dirt && trial.phase != ScopedStonePhase::Ready && !session.scoped_stone_mining_hand())
                {
                    trial.invalid = true;
                }
                let air = terrain.cache.column([0, 0]).is_some()
                    && terrain.cache.world().block(8, 1, 8) == crate::world::AIR;
                trial.exact_air |= !trial.invalid && trial.phase == ScopedStonePhase::Finished && stone_air;
                if trial.exact_air && !air { trial.invalid = true; }
                if trial.dirt && trial.invalid {
                    terrain.survival_dirt_stage = Some(crate::scoped_survival_dirt::Stage::Retired);
                    return Err(JsValue::from_str("Scoped dirt lost its original scene and pose"));
                }
                terrain.creative_break_open_ready = !trial.invalid && trial.exact_air && air
                    && session.fixture_block_action_acknowledged();
                if !terrain.creative_break_open_ready {
                    terrain.creative_break_open_drawn = false;
                    trial.passage = None;
                }
            }
            if live.door_probe {
                let proof = session.fixture_door_open_proof();
                if terrain.door_open_proof != proof {
                    terrain.door_open_proof = proof;
                    terrain.door_rendered_open = None;
                    live.door_passage = None;
                }
            }
            if live.mining_probe {
                Self::sync_mining(session, &mut terrain);
            }
        }
        Self::sync_sidebar(&self.window, self.engine.session(), live)?;
        Self::sync_system_chat(self.engine.session(), live)?;
        Self::sync_combined_inventory(&self.window, self.engine.session(), live)?;
        let Some(entry) = self.engine.session().play_entry() else {
            return Ok(());
        };
        let Some(spawn) = entry.position else {
            return Ok(());
        };
        if live.inventory_probe && !live.inventory_armed {
            self.engine
                .session_mut()
                .enable_fixture_inventory_swaps()
                .map_err(|e| {
                    JsValue::from_str(&format!("could not arm fixture inventory: {e:?}"))
                })?;
            live.inventory_armed = true;
        }
        let revision = self.engine.session().position_revision();
        let camera =
            browser::camera_from_spawn(spawn.position, spawn.rotation.yaw, spawn.rotation.pitch)?;
        {
            let mut world = live.terrain.borrow_mut();
            world.motion_anchor_ready = true;
            let sandbox_view = crate::sandbox_action::View {
                epoch: world.motion_epoch, pose_revision: revision, terrain_revision: world.scene_stamp.terrain,
            };
            if !world.bundle_open {
                if let (Some(scope), Some((now, raw, hand, replacement, blocks, ack))) =
                    (world.sandbox.as_mut(), sandbox_native)
                {
                    scope.commit_native_view(sandbox_view, raw, hand, replacement, &blocks, ack, now);
                }
                if let (Some(scope), Some((now,raw,hand,replacement,blocks,ack))) =
                    (world.survival_sandbox.as_mut(),survival_native) {
                    scope.native(sandbox_view,raw,hand,replacement,&blocks,ack,now);
                    if scope.retire_optional() { self.engine.session_mut().retire_sandbox_survival(); }
                }
            }
            if world.creative_roundtrip.is_some() {
                let view = browser::creative_roundtrip_view(&world, revision);
                if let Some(scope) = world.creative_roundtrip.as_mut() {
                    let same_view = scope.view == Some(view);
                    scope.view = Some(view);
                    if !same_view { scope.draw = None; }
                    if let Some(trial) = scope.trial.as_mut() {
                        match roundtrip_mutations {
                            Some(Some(cell)) => trial.authoritative_change(view, &[cell]),
                            Some(None) => trial.retire(),
                            None => { trial.current_view(view); }
                        }
                    }
                }
            }
        }
        if live.started && live.correction_revision != revision {
            live.door_passage = None;
            if live.combined_play {
                live.combined_anchor = Some([camera.position[0], camera.position[2]]);
            }
            if live.craft_close_proof != FixtureCraftCloseProof::None
                && !live.craft_resume_observed
            {
                live.craft_close_origin = Some([spawn.position[0], spawn.position[2]]);
            }
            let mut world = live.terrain.borrow_mut();
            world.craft_lifetime_drawn_scene = None;
            world.correction = Some(camera);
            live.correction_revision = revision;
        } else if !live.started && live.terrain.borrow().cache.columns().len() > 0 {
            let weak = probe.clone();
            let weak_action = probe.clone();
            let weak_selection = probe.clone();
            let input_intent = live.player_input_probe.then(|| {
                let weak_input = probe.clone();
                let handle: browser::InputIntentHook = Box::new(move |mask| {
                    if let Some(probe) = weak_input.upgrade() {
                        // A retired fixture may cause blur while the close callback
                        // already owns the probe. Never re-enter settlement.
                        if let Ok(mut state) = probe.try_borrow_mut() {
                            if let Err(err) = state.send_player_input(mask) {
                                state.settle(Err(err));
                            }
                        }
                    }
                });
                handle
            });
            let mining = (live.mining_probe || self.survival_sandbox).then(|| {
                let weak = probe.clone();
                let hook: browser::MiningHook = Box::new(move |hit, action| {
                    let Some(probe) = weak.upgrade() else {
                        return false;
                    };
                    let Ok(mut state) = probe.try_borrow_mut() else {
                        return false;
                    };
                    match state.send_mining(hit, action) {
                        Ok(sent) => sent,
                        Err(error) => {
                            state.settle(Err(error));
                            false
                        }
                    }
                });
                hook
            });
            let weak_player_loaded = probe.clone();
            let renderer = browser::start_live_fixture(
                live.gpu.take(),
                live.jump_probe,
                live.touch_probe,
                live.placement_probe,
                Rc::clone(&live.terrain),
                camera,
                Box::new(move |time, camera, collided, grounded, force, trusted_directional_attempt,
                    trusted_preview_jump_motion| {
                    if let Some(state) = weak.upgrade() {
                        let mut state = state.borrow_mut();
                        if let Err(e) = state.send_motion(time, camera, collided, grounded, force,
                            trusted_directional_attempt, trusted_preview_jump_motion, &weak) {
                            state.settle(Err(e));
                        }
                    }
                }),
                Box::new(move |hit, command| {
                    if let Some(state) = weak_action.upgrade() {
                        let mut state = state.borrow_mut();
                        if let Err(e) = state.send_action(hit, command) {
                            state.settle(Err(e));
                        }
                    }
                }),
                Box::new(move |slot| {
                    if let Some(state) = weak_selection.upgrade() {
                        let mut state = state.borrow_mut();
                        if let Err(e) = state.send_selection(slot) {
                            state.settle(Err(e));
                        }
                    }
                }),
                input_intent,
                Box::new(move |proof| {
                    if let Some(probe) = weak_player_loaded.upgrade() {
                        if let Ok(mut state) = probe.try_borrow_mut() {
                            if let Err(error) = state.send_player_loaded(proof) {
                                state.settle(Err(error));
                            }
                        }
                    }
                }),
                mining,
                live.craft_table_probe,
                live.door_probe,
                live.half_step_probe,
                live.stair_ascent_probe,
                live.creative_trial.is_some(),
                live.creative_trial.as_ref().is_some_and(|trial| trial.placement),
                self.direct_observation.is_some() || self.direct_preview_leaving.is_some() || live.survival_hotbar_trial.is_some(),
                self.direct_preview_leaving.filter(|leaving| !leaving).and_then(|_| {
                    use crate::browser_preview_look::PreviewLookKind;
                    if self.window.navigator().max_touch_points() > 0
                        && self.window.match_media("(any-pointer: coarse)").ok().flatten()
                            .is_some_and(|query| query.matches())
                    {
                        Some(PreviewLookKind::Touch)
                    } else {
                        (!self.secure_profile).then_some(PreviewLookKind::Mouse)
                    }
                }),
                live.survival_hotbar_trial.is_some(),
                live.survival_stone_trial.is_some(),
                live.survival_stone_trial.as_ref().is_some_and(|trial| trial.dirt),
            )?;
            live.renderer = Some(renderer);
            live.started = true;
            if live.combined_play {
                live.combined_anchor = Some([camera.position[0], camera.position[2]]);
            }
            Self::sync_combined_inventory(&self.window, self.engine.session(), live)?;
            if live.system_chat_probe {
                let document = self.window.document().ok_or_else(|| JsValue::from_str("fixture system chat requires a document"))?;
                let panel = if live.door_probe {
                    let hud = document.get_element_by_id("local-door-hud")
                        .ok_or_else(|| JsValue::from_str("local door chat requires the HUD"))?;
                    SystemChatPanel::mount_in(&document, &hud)
                } else if self.direct_preview_leaving.is_some() {
                    let notices = document.get_element_by_id("local-preview-notices")
                        .ok_or_else(|| JsValue::from_str("local preview requires its notices container"))?;
                    SystemChatPanel::mount_in(&document, &notices)
                } else {
                    SystemChatPanel::mount(&document)
                }.map_err(|_| JsValue::from_str("could not mount fixture system chat"))?;
                let owner = live.renderer.as_ref().and_then(|renderer| renderer.own_system_chat(panel))
                    .ok_or_else(|| JsValue::from_str("fixture system chat renderer is not active"))?;
                live.system_chat_panel = Some(owner);
                Self::sync_system_chat(self.engine.session(), live)?;
            }
            if self.observation_minimum_ms.is_some() && self.direct_observation.is_none() {
                live.observation_started = self.window.performance().map(|clock| clock.now());
            }
            live.correction_revision = revision;
            Self::sync_sidebar(&self.window, self.engine.session(), live)?;
            if live.inventory_probe {
                let body = self
                    .window
                    .document()
                    .and_then(|doc| doc.body())
                    .ok_or_else(|| JsValue::from_str("fixture controls require a browser body"))?;
                let socket = probe.clone();
                live.swap_control = Some(InventorySwapControl::mount(&body, move || {
                    let state = socket
                        .upgrade()
                        .ok_or_else(|| JsValue::from_str("fixture session closed"))?;
                    let result = state.borrow_mut().send_inventory_swap();
                    result
                })?);
            }
        }
        if live.started && live.craft_probe && !live.craft_pickup_probe && live.craft_control.is_none() {
            let document = self
                .window
                .document()
                .ok_or_else(|| JsValue::from_str("fixture needs a document"))?;
            let body = document
                .body()
                .ok_or_else(|| JsValue::from_str("fixture needs a browser body"))?;
            let view = Rc::new(Cell::new(CraftPanelState::Waiting));
            let current = Rc::clone(&view);
            let session = probe.clone();
            let panel = CraftPanel::mount(
                &document,
                &body,
                "Oak planks",
                move || current.get(),
                move |choice| {
                    session
                        .upgrade()
                        .is_some_and(|session| session.borrow_mut().send_fixture_craft(choice))
                },
            )?;
            live.craft_control = Some((panel, view));
        }
        if let Some((panel, view)) = &live.craft_control {
            let fixture = self.engine.session().fixture_craft();
            view.set(match fixture.status() {
                FixtureCraftStatus::Ready => fixture_craft_choice(fixture)
                    .map_or(CraftPanelState::Waiting, CraftPanelState::Ready),
                FixtureCraftStatus::FillPending => CraftPanelState::Pending,
                FixtureCraftStatus::OutputAvailable => CraftPanelState::Confirmed(fixture.output()),
                FixtureCraftStatus::NotConfirmed => CraftPanelState::Unavailable,
                FixtureCraftStatus::Closed | FixtureCraftStatus::Disconnected => {
                    CraftPanelState::Closed
                }
                _ => CraftPanelState::Waiting,
            });
            panel.sync()?;
        }
        if live.started && live.craft_table_probe && !self.engine.session().bundle_open()
            && live.craft_close_proof == FixtureCraftCloseProof::None
        {
            let session = self.engine.session();
            let proof = session.fixture_craft().close_proof();
            if proof != FixtureCraftCloseProof::None {
                live.craft_close_proof = proof;
                live.craft_close_origin = session.play_entry().and_then(|entry| entry.position)
                    .map(|position| [position.position[0], position.position[2]]);
                // Remove old event authority before returning focus to the
                // original owner. Closed native state cannot mount it again.
                if let Some((_, view)) = live.craft_pickup_control.take() {
                    view.set(CraftPanelState::Closed);
                }
                if let Some(renderer) = &live.renderer {
                    renderer.retire_craft_pickup();
                }
            }
        }
        if live.started && live.craft_pickup_probe && !self.engine.session().bundle_open()
            && live.craft_close_proof == FixtureCraftCloseProof::None
        {
            if live.craft_pickup_control.is_none() {
                let document = self.window.document()
                    .ok_or_else(|| JsValue::from_str("craft pickup fixture needs a document"))?;
                let body = document.body()
                    .ok_or_else(|| JsValue::from_str("craft pickup fixture needs a browser body"))?;
                let view = Rc::new(Cell::new(CraftPanelState::Waiting));
                let current = Rc::clone(&view);
                let fill = probe.clone();
                let pickup = probe.clone();
                let panel = CraftPanel::mount_pickup(
                    &document,
                    &body,
                    "Oak planks",
                    move || current.get(),
                    move |choice| {
                        let Some(probe) = fill.upgrade() else { return false };
                        let Ok(mut state) = probe.try_borrow_mut() else { return false };
                        state.send_fixture_craft(choice)
                    },
                    move |choice| {
                        let Some(probe) = pickup.upgrade() else { return false };
                        let Ok(mut state) = probe.try_borrow_mut() else { return false };
                        state.send_fixture_craft_pickup(choice)
                    },
                )?;
                let owner = live.renderer.as_ref().and_then(|renderer| renderer.own_craft_pickup(panel))
                    .ok_or_else(|| JsValue::from_str("craft pickup fixture renderer is not active"))?;
                live.craft_pickup_control = Some((owner, view));
            }
            if let Some((panel, view)) = &live.craft_pickup_control {
                if let Some(panel) = panel.upgrade() {
                    let session = self.engine.session();
                    let fixture = session.fixture_craft();
                    view.set(match fixture.status() {
                        FixtureCraftStatus::Ready => fixture_craft_choice(fixture)
                            .map_or(CraftPanelState::Waiting, CraftPanelState::Ready),
                        FixtureCraftStatus::FillPending => CraftPanelState::Pending,
                        FixtureCraftStatus::OutputAvailable if session.check_fixture_craft_pickup().is_ok() => {
                            fixture_craft_choice(fixture).zip(fixture.output()).map_or(
                                CraftPanelState::Unavailable,
                                |(choice, stack)| CraftPanelState::PickupReady(choice, stack),
                            )
                        }
                        FixtureCraftStatus::PickupPending => CraftPanelState::PickupPending,
                        FixtureCraftStatus::PickupConfirmed => {
                            fixture.pickup_cursor().map_or(CraftPanelState::Unavailable, |stack| {
                                live.craft_pickup_observed = true;
                                CraftPanelState::PickupConfirmed(stack)
                            })
                        }
                        FixtureCraftStatus::OutputAvailable | FixtureCraftStatus::NotConfirmed => {
                            CraftPanelState::Unavailable
                        }
                        FixtureCraftStatus::Closed | FixtureCraftStatus::Disconnected => CraftPanelState::Closed,
                        _ => CraftPanelState::Waiting,
                    });
                    panel.sync()?;
                }
            }
        }
        if let Some(control) = &live.swap_control {
            let readiness = self
                .engine
                .session()
                .check_fixture_hotbar_swap(SWAP_SOURCE_SLOT, SWAP_HOTBAR_INDEX);
            let view = match readiness {
                Ok(()) => InventorySwapView::Ready,
                Err(SessionError::InventorySwap(InventorySwapError::MissingSnapshot)) => {
                    InventorySwapView::Waiting
                }
                Err(SessionError::InventorySwap(InventorySwapError::WaitingForSnapshot)) => {
                    InventorySwapView::Pending
                }
                Err(_) if self.engine.session().fixture_inventory_swap_pending() => {
                    InventorySwapView::Pending
                }
                Err(_) => InventorySwapView::Unavailable,
            };
            control.update(view)?;
        }
        Ok(())
    }

    fn receive(
        &mut self,
        event: MessageEvent,
        probe: &Weak<RefCell<Self>>,
    ) -> Result<bool, JsValue> {
        if self.direct_observation.as_ref().is_some_and(DirectObservationProof::is_closing)
            || self.direct_preview_leaving == Some(true) {
            return Err(JsValue::from_str("Direct operator received data during close"));
        }
        if self.sandbox_closing() { return Ok(false); }
        self.sandbox_active()?;
        if !self.opened {
            return Err(JsValue::from_str("login fixture sent data before opening"));
        }
        self.check_extended_craft_lifetime()?;
        if self.dirt_lease.as_ref().is_some_and(|lease| lease.phase() == DirtLeasePhase::Leaving) {
            return Ok(false); // No protocol replies once owned Leave begins.
        }
        self.check_dirt_deadline()?;
        let source = event
            .data()
            .dyn_into::<ArrayBuffer>()
            .map_err(|_| JsValue::from_str("login fixture sent non-binary data"))?;
        let size = source.byte_length() as usize;
        let limit = match &self.engine {
            Engine::Direct(direct) if direct.handshake_complete() => {
                direct_transport::MAX_MESSAGE_BYTES
            }
            Engine::Direct(_) => 1 + 2 + 2 + 2 * (1 + 255) + 4,
            Engine::Java(_) => MESSAGE_LIMIT,
        };
        let exchange_limit = if self.observation_minimum_ms.is_some() {
            OBSERVATION_EXCHANGE_LIMIT
        } else {
            EXCHANGE_LIMIT
        };
        if size == 0 || size > limit || size > exchange_limit.saturating_sub(self.received) {
            return Err(JsValue::from_str(
                "login fixture exceeded its receive limits",
            ));
        }
        self.received += size;
        let bytes = Uint8Array::new(&source).to_vec();
        let tcp_data = match &mut self.transport {
            Transport::Raw => bytes.as_slice(),
            Transport::Direct => {
                let roundtrip_ack = self.live.as_ref().is_some_and(|live|
                    live.terrain.borrow().creative_roundtrip.is_some())
                    && self.engine.session().phase == Phase::Play && bytes.first() == Some(&4);
                let Engine::Direct(direct) = &mut self.engine else {
                    return Err(JsValue::from_str("missing direct fixture engine"));
                };
                let replies = direct.receive(&bytes).map_err(|e| {
                    JsValue::from_str(&format!("invalid direct fixture exchange: {e:?}"))
                })?;
                if self.dirt_lease.as_ref().is_some_and(|lease| lease.phase() == DirtLeasePhase::Observing)
                    && !dirt_lease::only_matched_heartbeat(&bytes, &replies)
                {
                    return Err(JsValue::from_str("Unexpected write during Local Survival dirt observation"));
                }
                let heartbeat_sent = direct.take_play_keep_alive_reply();
                self.sandbox_active()?;
                for outgoing in replies {
                    send_bounded(&self.socket, &outgoing)?;
                }
                self.update_live(probe)?;
                self.sync_craft_storage_view();
                if self.secure_profile {
                    let epoch = self.secure_draw_epoch();
                    if self.direct_preview_leaving != Some(false) || epoch != self.secure_ready_epoch {
                        self.set_secure_ready(None);
                    }
                    if heartbeat_sent && self.direct_preview_leaving == Some(false) {
                        self.set_secure_ready(epoch);
                    }
                }
                if let Some(live) = &self.live {
                    let mut world = live.terrain.borrow_mut();
                    if let Some(scope) = world.creative_roundtrip.as_mut() {
                        if roundtrip_ack {
                            let Ok((sequence, used)) = crate::protocol::decode_varint(&bytes[1..]) else {
                                return Err(JsValue::from_str("invalid scoped Creative acknowledgment"));
                            };
                            if used + 1 != bytes.len() {
                                return Err(JsValue::from_str("invalid scoped Creative acknowledgment width"));
                            }
                            if let (Some(view), Some(trial)) = (scope.view, scope.trial.as_mut()) {
                                trial.acknowledge(view.anchor, sequence);
                            } else {
                                scope.retire();
                            }
                        }
                        if !scope.valid() {
                            return Err(JsValue::from_str("scoped Creative authority was lost"));
                        }
                    }
                }
                // The authority just accepted may retire the world that earned
                // extra time. Never carry that deadline to a replacement world.
                self.check_extended_craft_lifetime()?;
                if heartbeat_sent && self.direct_observation.is_some() {
                    let mark = self.direct_draw_mark();
                    if let Some(observation) = &mut self.direct_observation {
                        observation.sync_draw(mark);
                        if let Some((epoch, _)) = mark {
                            observation.heartbeat_sent(epoch);
                        }
                    }
                }
                return Ok(false);
            }
            Transport::Wisp {
                stream,
                pending,
                initial_drained,
                outbox,
            } => match stream.receive(&bytes).map_err(wisp_error)? {
                WispEvent::Greeting { .. } => {
                    let connect = stream
                        .connect(WISP_FIXTURE_HOST, WISP_FIXTURE_PORT)
                        .map_err(wisp_error)?;
                    self.socket.send_with_u8_array(&connect)?;
                    if let Some(initial) = pending.take() {
                        enqueue_wisp(outbox, &initial)?;
                    }
                    flush_wisp(&self.socket, stream, outbox)?;
                    *initial_drained = outbox.is_empty();
                    return Ok(false);
                }
                WispEvent::Credit { .. } => {
                    flush_wisp(&self.socket, stream, outbox)?;
                    *initial_drained |= outbox.is_empty();
                    return Ok(self.waiting_for_flush && outbox.is_empty());
                }
                WispEvent::Closed(WispServerClose::Voluntary)
                    if self.observation_minimum_ms.is_none()
                        && self.live
                        .as_ref()
                        .is_some_and(|live| live.started && live.last_motion.is_some() && live.creative_trial.is_none())
                        && outbox.is_empty() =>
                {
                    self.engine
                        .session_mut()
                        .finish_play_input()
                        .map_err(|error| {
                            JsValue::from_str(&format!("incomplete play stream: {error:?}"))
                        })?;
                    return Ok(true);
                }
                WispEvent::Closed(reason) => {
                    return Err(JsValue::from_str(&format!(
                        "Wisp fixture closed before completion: {reason:?}"
                    )));
                }
                WispEvent::Data(data) => {
                    if !*initial_drained || self.waiting_for_flush {
                        return Err(JsValue::from_str("Wisp fixture sent data before login"));
                    }
                    data
                }
            },
        };
        let mut unread = tcp_data;
        while !unread.is_empty() {
            let step = self.engine.session_mut().step(unread).map_err(|e| {
                JsValue::from_str(&format!("invalid login fixture exchange: {e:?}"))
            })?;
            if step.consumed == 0 || step.consumed > unread.len() {
                return Err(JsValue::from_str(
                    "login fixture decoder did not make progress",
                ));
            }
            unread = &unread[step.consumed..];
            if !step.send.is_empty() {
                self.send_session_frames(&step.send)?;
            }
            if self.live.is_some() {
                self.update_live(probe)?;
            } else if self.test_terrain
                && self.engine.session().play_entry().and_then(|entry| entry.position).is_some()
            {
                // A known chunk may precede the first authoritative pose.
                // Keep it queued; no browser terrain is valid before spawn.
                if let Some(chunk) = self
                    .engine
                    .session_mut()
                    .take_scene_updates()
                    .into_iter()
                    .find_map(|event| match event {
                        SceneUpdate::Column(chunk, _) => Some(chunk),
                        _ => None,
                    })
                {
                    let entry = self
                        .engine
                        .session()
                        .play_entry()
                        .ok_or_else(|| JsValue::from_str("fixture is missing a world entry"))?;
                    let spawn = entry
                        .position
                        .ok_or_else(|| JsValue::from_str("fixture is missing a spawn"))?;
                    crate::browser::start_network_fixture(
                        chunk.world,
                        chunk.column,
                        entry.layout.min_y(),
                        entry.layout.section_count(),
                        spawn.position,
                        spawn.rotation.yaw,
                        spawn.rotation.pitch,
                    )?;
                    return Ok(self.finish_when_writes_drain());
                }
            }
            match self.engine.session().phase {
                Phase::ConfigurationFinished if self.test_spawn => {
                    self.engine.session_mut().enter_play().map_err(|error| {
                        JsValue::from_str(&format!("fixture could not enter Play: {error:?}"))
                    })?;
                }
                Phase::ConfigurationFinished => return Ok(self.finish_when_writes_drain()),
                Phase::Play
                    if !self.test_terrain
                        && self
                            .engine
                            .session()
                            .play_entry()
                            .and_then(|entry| entry.position)
                            .is_some() =>
                {
                    return Ok(self.finish_when_writes_drain());
                }
                Phase::Stopped => {
                    return Err(JsValue::from_str("login fixture rejected the login"))
                }
                _ => {}
            }
        }
        Ok(false)
    }
}

/// Verify a loopback offline Login → Configuration exchange without authentication,
/// Eaglercraft transport, or entering Play. This is a fixture API, not a server list.
#[wasm_bindgen]
pub fn probe_local_login(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, false, false, false, false)
}

/// Test the Wisp v1 transport with a loopback relay and fixed synthetic target.
/// This does not resolve or connect to a public relay or Minecraft server.
#[wasm_bindgen]
pub fn probe_wisp_local_login(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, false, false, false)
}

/// Smoke-test an absolute spawn in a local synthetic Play exchange. This
/// does not load world terrain or establish playable connectivity.
#[wasm_bindgen]
pub fn probe_wisp_local_spawn(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, true, false, false)
}

/// Render one server-provided local fixture column, then close the exchange.
/// Keyboard controls operate on the captured terrain, not a live session.
#[wasm_bindgen]
pub fn probe_wisp_local_terrain(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, true, true, false)
}

/// Keep a controlled loopback fixture connected for interactive terrain tests.
#[wasm_bindgen]
pub fn probe_wisp_local_interactive(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_login(url, username, true, true, true, true)
}

/// Operator-only exact one-shot creative break on an owned disposable Wisp
/// test backend. This export does not accept an arbitrary page or relay.
#[wasm_bindgen]
pub fn probe_wisp_local_creative_break(url: &str, username: &str) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("creative break requires its exact loopback page, relay and RadioFixture profile");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    if username != "RadioFixture" || !wisp_creative_target_matches(&href, url) {
        return Err(invalid());
    }
    local_login_impl(url, username, true, true, true, true, None, true)
}

/// An explicit, movement-only Wisp observer for an isolated operator backend.
/// The TCP destination stays the same fixed virtual Wisp address; no public
/// host, credentials, or permission changes can be supplied here.
#[wasm_bindgen]
pub fn probe_wisp_local_observe(
    url: &str,
    username: &str,
    duration_ms: i32,
) -> Result<Object, JsValue> {
    if !(1_000..=600_000).contains(&duration_ms) {
        return Err(JsValue::from_str("read-only observation duration must be 1000 through 600000 milliseconds"));
    }
    let output = Object::new();
    let done = local_login_impl(url, username, true, true, true, true, Some((output.clone(), duration_ms)), false)?;
    Reflect::set(&output, &JsValue::from_str("done"), &done)?;
    Ok(output)
}

/// Exact one-shot Creative witness on a separate disposable Direct fixture.
#[wasm_bindgen]
pub fn probe_eagler_local_creative_break(proxy_port: JsValue) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("Direct Creative witness requires its exact numeric loopback page and separate proxy port");
    let port = proxy_port.as_f64().filter(|n| (1.0..=65535.0).contains(n) && n.fract() == 0.0)
        .ok_or_else(invalid)? as u16;
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = direct_creative_target_from_href(&href, port).ok_or_else(invalid)?;
    local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
        creative_trial: true,
        ..Default::default()
    })
}

/// One native stone placement on its distinct disposable Direct operator page.
#[wasm_bindgen]
pub fn probe_eagler_local_creative_place(proxy_port: JsValue) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("Direct placement requires its exact numeric loopback page and separate proxy port");
    let port = proxy_port.as_f64().filter(|n| (1.0..=65535.0).contains(n) && n.fract() == 0.0)
        .ok_or_else(invalid)? as u16;
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::direct_creative_place_target_from_href(&href, port).ok_or_else(invalid)?;
    local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
        creative_place: true,
        ..Default::default()
    })
}

/// One native Survival hotbar selection on the isolated operator page.
#[wasm_bindgen]
pub fn probe_eagler_local_survival_hotbar(proxy_port: JsValue) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("Direct hotbar requires its exact numeric loopback page and separate proxy port");
    let port = proxy_port.as_f64().filter(|n| (1.0..=65535.0).contains(n) && n.fract() == 0.0)
        .ok_or_else(invalid)? as u16;
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::direct_survival_hotbar_target_from_href(&href, port).ok_or_else(invalid)?;
    local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
        survival_hotbar: true, readonly_inventory_probe: true, ..Default::default()
    })
}

/// Exactly one native stone removal with an early abort, on a distinct operator page.
#[wasm_bindgen]
pub fn probe_eagler_local_survival_stone(proxy_port: JsValue) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("Direct Survival stone requires its exact numeric loopback page and separate proxy port");
    let port = proxy_port.as_f64().filter(|n| (1.0..=65535.0).contains(n) && n.fract() == 0.0)
        .ok_or_else(invalid)? as u16;
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::direct_survival_stone_target_from_href(&href, port).ok_or_else(invalid)?;
    local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
        mining_probe: true, durability_mining_probe: true, survival_stone: true, ..Default::default()
    })
}

/// A movement-only Direct observer for the exact disposable loopback page.
#[wasm_bindgen]
pub fn probe_eagler_local_observe(proxy_port: JsValue) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Direct observation requires its exact numeric loopback page and separate proxy port");
    let port = proxy_port.as_f64().filter(|n| (1.0..=65535.0).contains(n) && n.fract() == 0.0)
        .ok_or_else(invalid)? as u16;
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = direct_observer_target_from_href(&href, port).ok_or_else(invalid)?;
    let output = Object::new();
    let done = local_direct_live_impl(&url, "RadioFixture", DirectFixtureOptions {
        jump_probe: true, // Normal grounded collision; the observer ignores Space.
        ..Default::default()
    }, Some((output.clone(), DIRECT_OBSERVATION_MS)), None)?;
    Reflect::set(&output, &JsValue::from_str("done"), &done)?;
    Ok(output)
}

/// Read-only local preview. Only its built-in loopback relay path is dialed.
#[wasm_bindgen]
pub fn probe_eagler_local_preview() -> Result<Object, JsValue> {
    local_preview(None, None)
}

/// Use the already-prepared WebGPU renderer on the same fixed read-only route.
/// Hooks accept no endpoint, player name, or gameplay actions.
#[wasm_bindgen]
pub fn probe_eagler_local_preview_webgpu(
    draw: Function,
    replace_mesh: Function,
    signal: AbortSignal,
) -> Result<Object, JsValue> {
    local_preview(Some(LiveGpuHooks { draw, upload: replace_mesh }), Some(signal))
}

fn local_preview(
    gpu: Option<LiveGpuHooks>,
    abort_signal: Option<AbortSignal>,
) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Local preview requires the exact numeric-loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let target = preview_target_from_href(&href).ok_or_else(invalid)?;
    let output = Object::new();
    let done = local_direct_live_impl(&target, "RadioFixture", DirectFixtureOptions {
        jump_probe: true, // Grounded movement; separate trusted WASD gate disables Space.
        system_chat_probe: true, // Literal native server notices, never a composer or player chat.
        gpu,
        abort_signal,
        ..Default::default()
    }, None, Some(output.clone()))?;
    Reflect::set(&output, &JsValue::from_str("done"), &done)?;
    Ok(output)
}

/// Keep a synthetic no-auth EaglerX v5 Play fixture on loopback alive.
/// No public endpoints, account authentication, or real-world compatibility claim.
#[wasm_bindgen]
pub fn probe_eagler_local_interactive(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(url, username, DirectFixtureOptions::default())
}

/// Direct loopback Play using an explicitly initialized browser WebGPU
/// backend. Choose the ordinary probe when WebGPU startup is unavailable.
#[wasm_bindgen]
pub fn probe_eagler_local_interactive_webgpu(
    url: &str,
    username: &str,
    draw: Function,
    replace_mesh: Function,
) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            gpu: Some(LiveGpuHooks {
                draw,
                upload: replace_mesh,
            }),
            ..Default::default()
        },
    )
}

/// Opt in to one conservative, authoritative menu-0 test action. All other
/// browser probes leave inventory swaps disabled.
#[wasm_bindgen]
pub fn probe_eagler_local_inventory(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            inventory_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to bounded synthetic jumping/gravity with ground flags derived from
/// locally loaded fixture terrain. This is not a vanilla movement simulation.
#[wasm_bindgen]
pub fn probe_eagler_local_jump(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            jump_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to bounded half-step movement only on its dedicated loopback page.
#[wasm_bindgen]
pub fn probe_eagler_local_half_step(url: &str, username: &str) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("half-step requires its exact loopback page, peer and Radio profile");
    if username != "Radio" {
        return Err(invalid());
    }
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    if !half_step_target_matches(&href, url) {
        return Err(invalid());
    }
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            jump_probe: true,
            half_step_probe: true,
            ..Default::default()
        },
    )
}

/// Exercise two discrete lifts on one exact dry bottom oak stair route.
#[wasm_bindgen]
pub fn probe_eagler_local_stair_ascent(url: &str, username: &str) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("stair ascent requires its exact loopback page, peer and Radio profile");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    if username != "Radio" || !stair_ascent_target_matches(&href, url) {
        return Err(invalid());
    }
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            jump_probe: true,
            stair_ascent_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to trusted touch controls in a synthetic direct Play fixture.
/// Ordinary previews do not mount the touch surface.
#[wasm_bindgen]
pub fn probe_eagler_local_touch(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            jump_probe: true,
            touch_probe: true,
            ..Default::default()
        },
    )
}

/// Render and request a conservative fixture placement. Terrain and held
/// stacks still change only on authority packets from the loopback peer.
#[wasm_bindgen]
pub fn probe_eagler_local_placement(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            placement_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to trusted-input survival mining on a synthetic Direct v5 peer.
#[wasm_bindgen]
pub fn probe_eagler_local_mining_fixture(url: &str, username: &str) -> Result<Promise, JsValue> {
    if username != "Radio" {
        return Err(JsValue::from_str("mining fixture requires the Radio profile"));
    }
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            mining_probe: true,
            ..Default::default()
        },
    )
}

/// Exercise repeated survival mining with read-only durability authority
/// on its exact synthetic Direct fixture. No data or endpoints are saved.
#[wasm_bindgen]
pub fn probe_eagler_local_durability_mining(url: &str, username: &str) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("durability mining requires its exact loopback page, peer and Radio profile");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    if username != "Radio" || !durability_mining_target_matches(&href, url) {
        return Err(invalid());
    }
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            mining_probe: true,
            durability_mining_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to a single recipe-fill request for an explicitly controlled
/// crafting fixture. The read-only result requires an authoritative snapshot.
#[wasm_bindgen]
pub fn probe_eagler_local_craft(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            craft_probe: true,
            ..Default::default()
        },
    )
}

/// Display bounded server-authored text from a synthetic Direct v5 peer.
#[wasm_bindgen]
pub fn probe_eagler_local_system_chat(url: &str, username: &str) -> Result<Promise, JsValue> {
    if username != "Radio" {
        return Err(JsValue::from_str("system chat fixture requires the Radio profile"));
    }
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            system_chat_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to the single authoritative oak-plank pickup fixture.
#[wasm_bindgen]
pub fn probe_eagler_local_craft_pickup(url: &str, username: &str) -> Result<Promise, JsValue> {
    if username != "Radio" {
        return Err(JsValue::from_str("craft pickup fixture requires the Radio profile"));
    }
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            craft_probe: true,
            craft_pickup_probe: true,
            ..Default::default()
        },
    )
}

/// Use a trusted action on the standalone exact loopback crafting-table fixture.
#[wasm_bindgen]
pub fn probe_eagler_local_craft_table() -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("craft table requires the exact loopback fixture page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = craft_target_from_href(&href).ok_or_else(invalid)?;
    local_direct_live(
        &url,
        "Radio",
        DirectFixtureOptions {
            craft_probe: true,
            craft_pickup_probe: true,
            craft_table_probe: true,
            ..Default::default()
        },
    )
}

thread_local! { static USED_SECURE_CRAFT: Cell<bool> = const { Cell::new(false) }; }

/// Only the current trusted Join of the separately packaged owned test
/// may arm the existing bounded one-recipe and pickup state machine.
#[wasm_bindgen]
pub fn probe_eagler_local_secure_craft(event: Option<Event>) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("Secure crafting requires its exact HTTPS loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    if Reflect::get(window.as_ref(), &JsValue::from_str("isSecureContext")).ok()
        .and_then(|value| value.as_bool()) != Some(true) { return Err(invalid()); }
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let permit = crate::secure_profile::AdmittedSecureCraft::admit(&href).ok_or_else(invalid)?;
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document, event, "local-join")) {
        return Err(JsValue::from_str("Secure crafting Join requires a trusted current click"));
    }
    if USED_SECURE_CRAFT.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Secure crafting allows one Join per document"));
    }
    local_direct_live(&permit.endpoint(), permit.username(), DirectFixtureOptions {
        secure_craft: Some(permit), ..Default::default()
    })
}

thread_local! { static USED_SECURE_CRAFT_STORAGE: Cell<bool> = const { Cell::new(false) }; }

/// Explicitly separate from secure pickup and its read-only result custody.
#[wasm_bindgen]
pub fn probe_eagler_local_secure_craft_storage(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Secure crafting storage requires its exact HTTPS loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    if Reflect::get(window.as_ref(), &JsValue::from_str("isSecureContext")).ok()
        .and_then(|value| value.as_bool()) != Some(true) { return Err(invalid()); }
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()
        .and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let permit = crate::secure_profile::AdmittedSecureCraftStorage::admit(&href)
        .or_else(|| crate::secure_profile::AdmittedSecureCraftStorage::admit_advertised(&href))
        .ok_or_else(invalid)?;
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document, event, "local-join")) {
        return Err(JsValue::from_str("Secure crafting storage Join requires a trusted current click"));
    }
    if USED_SECURE_CRAFT_STORAGE.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Secure crafting storage allows one Join per document"));
    }
    let output = Object::new();
    let done = local_direct_live(&permit.endpoint(), permit.username(), DirectFixtureOptions {
        secure_craft_storage: Some((permit, output.clone())), ..Default::default()
    })?;
    if !Reflect::set(&output, &JsValue::from_str("done"), &done)? { return Err(invalid()); }
    Ok(output)
}

/// Exercise one authoritative oak-door passage on the exact loopback page.
#[wasm_bindgen]
pub fn probe_eagler_local_door() -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("door requires the exact loopback fixture page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = door_target_from_href(&href).ok_or_else(invalid)?;
    // Select soft controls only on the fixed local door route, with real
    // touchscreen capability. A coarse mouse/emulated query alone isn't enough.
    let touch_probe = window.navigator().max_touch_points() > 0
        && window.match_media("(any-pointer: coarse)").ok().flatten()
            .is_some_and(|query| query.matches());
    local_direct_live(
        &url,
        "Radio",
        DirectFixtureOptions {
            door_probe: true,
            touch_probe,
            system_chat_probe: true,
            readonly_inventory_probe: true,
            ..Default::default()
        },
    )
}

/// Start the strict combined fixture from its exact same-origin loopback page.
#[wasm_bindgen]
pub fn probe_eagler_local_combined_play() -> Result<Promise, JsValue> {
    local_combined_play(None, None)
}

/// Use the packaged WebGPU renderer on the exact same combined fixture route.
/// Renderer hooks do not supply a server address, profile, or gameplay input.
#[wasm_bindgen]
pub fn probe_eagler_local_combined_play_webgpu(
    draw: Function,
    replace_mesh: Function,
    signal: AbortSignal,
) -> Result<Promise, JsValue> {
    local_combined_play(
        Some(LiveGpuHooks { draw, upload: replace_mesh }),
        Some(signal),
    )
}

fn local_combined_play(
    gpu: Option<LiveGpuHooks>,
    abort_signal: Option<AbortSignal>,
) -> Result<Promise, JsValue> {
    let invalid = || JsValue::from_str("combined play requires the exact loopback fixture page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location"))
        .map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = combined_target_from_href(&href).ok_or_else(invalid)?;
    local_direct_live(
        &url,
        "Radio",
        DirectFixtureOptions {
            gpu,
            abort_signal,
            combined_play: true,
            system_chat_probe: true,
            readonly_inventory_probe: true,
            ..Default::default()
        },
    )
}

/// Exercise presentation-only entity interpolation on an isolated loopback
/// connection. Targeting and gameplay still use the authoritative snapshots.
#[wasm_bindgen]
pub fn probe_eagler_local_entities(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            entity_visual_probe: true,
            ..Default::default()
        },
    )
}

/// Exercise a capped presentation-only hurt tint on a known remote proxy.
/// Local victim and damage notices are ignored; this sends no extra packets.
#[wasm_bindgen]
pub fn probe_eagler_local_hurt(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            entity_visual_probe: true,
            hurt_probe: true,
            ..Default::default()
        },
    )
}

/// Show a bounded, inert sidebar for a synthetic Direct loopback session.
#[wasm_bindgen]
pub fn probe_eagler_local_sidebar(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions { sidebar_probe: true, ..Default::default() },
    )
}

/// Move an already-visible synthetic item proxy towards a known collector.
/// No inventory or authoritative position changes are made here.
#[wasm_bindgen]
pub fn probe_eagler_local_pickup(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            entity_visual_probe: true,
            pickup_probe: true,
            ..Default::default()
        },
    )
}

/// Render only the head of an eligible tracked proxy from a synthetic
/// server's absolute Rotate Head notice; body pose and camera are unaffected.
#[wasm_bindgen]
pub fn probe_eagler_local_head_yaw(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            entity_visual_probe: true,
            head_yaw_probe: true,
            ..Default::default()
        },
    )
}

/// Inspect a numeric-only server inventory summary on the fixed loopback
/// transport. The read-only path never generates inventory actions.
#[wasm_bindgen]
pub fn probe_eagler_local_readonly_inventory(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            readonly_inventory_probe: true,
            ..Default::default()
        },
    )
}

/// Report modern keyboard intent on an explicitly selected Direct loopback
/// probe. Pose flags and local crouch geometry are deliberately unchanged.
#[wasm_bindgen]
pub fn probe_eagler_local_player_input(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            player_input_probe: true,
            ..Default::default()
        },
    )
}

/// Explicit Direct loopback-only crouch and vertical collision probe.
/// This does not apply to normal offline previews or Wisp observation.
#[wasm_bindgen]
pub fn probe_eagler_local_crouch(url: &str, username: &str) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            jump_probe: true,
            player_input_probe: true,
            ..Default::default()
        },
    )
}

/// Opt in to conservative placeholder geometry for valid but not yet
/// supported 26.2 block states. The standard probe remains strict.
#[wasm_bindgen]
pub fn probe_eagler_local_placeholder_terrain(
    url: &str,
    username: &str,
) -> Result<Promise, JsValue> {
    local_direct_live(
        url,
        username,
        DirectFixtureOptions {
            projection_policy: ProjectionPolicy::IncludeUnverified,
            ..Default::default()
        },
    )
}

thread_local! {
    static USED_CREATIVE_ROUNDTRIP_DOCUMENT: Cell<bool> = const { Cell::new(false) };
    static USED_SURVIVAL_DIRT_DOCUMENT: Cell<bool> = const { Cell::new(false) };
    static SANDBOX_DOCUMENT_CYCLE: RefCell<Option<SandboxDocument>> = const { RefCell::new(None) };
}

/// One fixed numeric same-origin owned operator. No target, account, options
/// or gameplay action can be supplied to the binding.
#[wasm_bindgen]
pub fn probe_eagler_local_creative_roundtrip() -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Creative roundtrip requires its exact numeric loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::creative_roundtrip_target_from_href(&href).ok_or_else(invalid)?;
    if USED_CREATIVE_ROUNDTRIP_DOCUMENT.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Creative roundtrip allows one join per document"));
    }
    let output = Object::new();
    let done = local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
        creative_roundtrip: true,
        jump_probe: true, // Native grounded collision; scoped listeners never accept jump.
        ..Default::default()
    })?;
    Reflect::set(&output, &JsValue::from_str("done"), &done)?;
    Ok(output)
}

/// One explicitly armed, fixed same-origin disposable survival exercise.
#[wasm_bindgen]
pub fn probe_eagler_local_survival_dirt() -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Survival dirt requires its exact numeric loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::survival_dirt_target_from_href(&href).ok_or_else(invalid)?;
    if USED_SURVIVAL_DIRT_DOCUMENT.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Survival dirt allows one join per document"));
    }
    let output = Object::new();
    let done = local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
        survival_dirt: true, dirt_operator: Some(output.clone()), mining_probe: true, durability_mining_probe: true, ..Default::default()
    })?;
    Reflect::set(&output, &JsValue::from_str("done"), &done)?;
    Ok(output)
}

struct SandboxDocument {
    document: Document,
    cycle: DocumentCycle,
}

fn sandbox_clock(window: &Window) -> Option<u64> {
    let now = window.performance()?.now();
    (now.is_finite() && now >= 0.0 && now < u64::MAX as f64).then_some(now.floor() as u64)
}

fn trusted_sandbox_button(document: &Document, event: &Event, id: &str) -> bool {
    event.is_trusted() && event.type_() == "click"
        && document.get_element_by_id(id).is_some_and(|button| {
            button.is_connected() && button.tag_name() == "BUTTON" && !button.has_attribute("disabled")
                && event.current_target().is_some_and(|target| js_sys::Object::is(button.as_ref(), target.as_ref()))
                && event.target().is_some_and(|target| js_sys::Object::is(button.as_ref(), target.as_ref()))
        })
}

fn fail_sandbox_owner(ticket: SandboxTicket) {
    SANDBOX_DOCUMENT_CYCLE.with(|slot| {
        if let Some(owner) = slot.borrow_mut().as_mut() { owner.cycle.fail(ticket); }
    });
}

enum SandboxStart {
    Local(String),
    Tls(crate::secure_profile::AdmittedSecureCreative),
}

/// Only a synchronous trusted click on the exact document's current Join
/// button may open either of the two independently owned local sessions.
#[wasm_bindgen]
pub fn probe_eagler_local_sandbox(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Local sandbox requires its exact numeric loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::sandbox_target_from_href(&href).ok_or_else(invalid)?;
    start_owned_creative(window, event, SandboxStart::Local(url))
}

#[wasm_bindgen]
pub fn probe_eagler_local_secure_sandbox(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Secure local Creative sandbox requires its exact HTTPS loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    if Reflect::get(window.as_ref(), &JsValue::from_str("isSecureContext")).ok()
        .and_then(|value| value.as_bool()) != Some(true) {
        return Err(invalid());
    }
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let permit = crate::secure_profile::AdmittedSecureCreative::admit(&href).ok_or_else(invalid)?;
    start_owned_creative(window, event, SandboxStart::Tls(permit))
}

fn start_owned_creative(window: Window, event: Option<Event>, route: SandboxStart) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Local Sandbox requires the current owned document");
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document, event, "local-join")) {
        return Err(JsValue::from_str("Local Sandbox Join requires a trusted current button click"));
    }
    let now = sandbox_clock(&window)
        .ok_or_else(|| JsValue::from_str("Local Sandbox requires a monotonic clock"))?;
    let ticket = SANDBOX_DOCUMENT_CYCLE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let owner = slot.get_or_insert_with(|| SandboxDocument { document: document.clone(), cycle: DocumentCycle::default() });
        if !owner.document.is_same_node(Some(document.as_ref())) { return Err(invalid()); }
        owner.cycle.join(now).map_err(|error| JsValue::from_str(error.message()))
    })?;
    let start = (|| {
        let output = Object::new();
        let done = match route {
            SandboxStart::Local(url) => local_direct_live(&url, "RadioFixture", DirectFixtureOptions {
                sandbox_operator: Some((output.clone(), ticket)), jump_probe: true, ..Default::default()
            }),
            SandboxStart::Tls(permit) => local_direct_live(&permit.endpoint(), permit.username(), DirectFixtureOptions {
                secure_creative: Some((permit, output.clone(), ticket)), ..Default::default()
            }),
        }?;
        if !Reflect::set(&output, &JsValue::from_str("done"), &done)? {
            return Err(JsValue::from_str("Local Sandbox owner result could not be mounted"));
        }
        Ok(output)
    })();
    if start.is_err() { fail_sandbox_owner(ticket); }
    start
}

thread_local! { static USED_SURVIVAL_SANDBOX: Cell<bool> = const { Cell::new(false) }; }

#[wasm_bindgen]
pub fn probe_eagler_local_survival_sandbox(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Local Survival sandbox requires its exact numeric loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|v| v.as_string()).ok_or_else(invalid)?;
    let url = crate::loopback_fixture::survival_sandbox_target_from_href(&href).ok_or_else(invalid)?;
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document,event,"local-join")) {
        return Err(JsValue::from_str("Local Survival sandbox Join requires a trusted click"));
    }
    if USED_SURVIVAL_SANDBOX.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Local Survival sandbox allows one Join per document"));
    }
    let output = Object::new();
    let done = local_direct_live(&url,"RadioFixture",DirectFixtureOptions {
        survival_sandbox_operator:Some(output.clone()), jump_probe:true, ..Default::default()
    })?;
    if !Reflect::set(&output,&JsValue::from_str("done"),&done)? { return Err(invalid()); }
    Ok(output)
}

/// Reuse the existing bounded Survival state machine on its separate TLS
/// route, not the read-only secure profile or general Direct fixture.
#[wasm_bindgen]
pub fn probe_eagler_local_secure_survival(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Secure local Survival requires its exact HTTPS loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    if Reflect::get(window.as_ref(), &JsValue::from_str("isSecureContext")).ok()
        .and_then(|value| value.as_bool()) != Some(true) {
        return Err(invalid());
    }
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let permit = crate::secure_profile::AdmittedSecureSurvival::admit(&href).ok_or_else(invalid)?;
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document, event, "local-join")) {
        return Err(JsValue::from_str("Secure local Survival Join requires a trusted click"));
    }
    if USED_SURVIVAL_SANDBOX.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Secure local Survival allows one Join per document"));
    }
    let owner = Object::new();
    let done = local_direct_live(&permit.endpoint(), permit.username(), DirectFixtureOptions {
        secure_survival: Some((permit, owner.clone())), ..Default::default()
    })?;
    if !Reflect::set(&owner, &JsValue::from_str("done"), &done)? { return Err(invalid()); }
    Ok(owner)
}

thread_local! {
    static USED_SECURE_PROFILE_PICKER: Cell<bool> = const { Cell::new(false) };
    static SEALED_PROFILE_CYCLE: RefCell<Option<SandboxDocument>> = const { RefCell::new(None) };
}

fn sealed_profile_cycle<T>(document: &Document, action: impl FnOnce(&mut DocumentCycle) -> T) -> Option<T> {
    SEALED_PROFILE_CYCLE.with(|cell| cell.borrow_mut().as_mut()
        .filter(|state| state.document.is_same_node(Some(document.as_ref())))
        .map(|state| action(&mut state.cycle)))
}

fn current_sealed_profile(window: &Window) -> Option<crate::secure_profile::AdmittedSecureProfile> {
    if !Reflect::get(window.as_ref(), &JsValue::from_str("isSecureContext")).ok()?.as_bool()? {
        return None;
    }
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).ok()?;
    let href = Reflect::get(&location, &JsValue::from_str("href")).ok()?.as_string()?;
    crate::secure_profile::AdmittedSecureProfile::admit(&href)
}

/// The same sealed page, with no caller-controlled destination or options.
#[wasm_bindgen]
pub fn probe_eagler_local_secure_profile(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Secure local profile requires its exact HTTPS loopback page");
    let window = web_sys::window().ok_or_else(invalid)?;
    let profile = current_sealed_profile(&window).ok_or_else(invalid)?;
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document, event, "local-join")) {
        return Err(JsValue::from_str("Secure local profile Join requires a trusted click"));
    }
    let now = sandbox_clock(&window).ok_or_else(invalid)?;
    let ticket = SEALED_PROFILE_CYCLE.with(|cell| {
        let mut cell = cell.borrow_mut();
        let state = cell.get_or_insert_with(|| SandboxDocument{document:document.clone(),cycle:DocumentCycle::default()});
        if !state.document.is_same_node(Some(document.as_ref())) { return Err(invalid()); }
        state.cycle.join(now).map_err(|_| JsValue::from_str("Secure local profile Join is not available"))
    })?;
    let result = start_admitted_secure_profile(profile, Some(ticket));
    if result.is_err() { sealed_profile_cycle(&document, |cycle| cycle.fail(ticket)); }
    result
}

/// Observe rejoin availability without opening transport or reserving a ticket.
#[wasm_bindgen]
pub fn can_rejoin_local_secure_profile() -> bool {
    let Some(window) = web_sys::window() else { return false; };
    current_sealed_profile(&window).is_some() && window.document().zip(sandbox_clock(&window))
        .and_then(|(document, now)| sealed_profile_cycle(&document, |cycle| cycle.rejoin_ready(now)))
        .unwrap_or(false)
}

/// Read a current owned selection only during its original trusted Join event.
/// The exported function takes no host, path, username or credentials.
#[wasm_bindgen]
pub fn probe_eagler_local_profile_select(event: Option<Event>) -> Result<Object, JsValue> {
    let invalid = || JsValue::from_str("Local profile selection requires its exact HTTPS loopback page and an owned choice");
    let window = web_sys::window().ok_or_else(invalid)?;
    if Reflect::get(window.as_ref(), &JsValue::from_str("isSecureContext")).ok()
        .and_then(|value| value.as_bool()) != Some(true) {
        return Err(invalid());
    }
    let location = Reflect::get(window.as_ref(), &JsValue::from_str("location")).map_err(|_| invalid())?;
    let href = Reflect::get(&location, &JsValue::from_str("href"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let document = window.document().ok_or_else(invalid)?;
    if !event.as_ref().is_some_and(|event| trusted_sandbox_button(&document, event, "local-join")) {
        return Err(JsValue::from_str("Local profile selection Join requires a trusted click"));
    }
    let choice = document.get_element_by_id("local-profile-choice")
        .filter(|node| node.is_connected() && node.tag_name() == "SELECT" && !node.has_attribute("disabled"))
        .ok_or_else(invalid)?;
    let value = Reflect::get(choice.as_ref(), &JsValue::from_str("value"))
        .ok().and_then(|value| value.as_string()).ok_or_else(invalid)?;
    let profile = crate::secure_profile::AdmittedSecureProfile::admit_selected(&href, &value).ok_or_else(invalid)?;
    if USED_SECURE_PROFILE_PICKER.with(|used| used.replace(true)) {
        return Err(JsValue::from_str("Local profile selection allows one Join per document"));
    }
    start_admitted_secure_profile(profile, None)
}

fn start_admitted_secure_profile(profile: crate::secure_profile::AdmittedSecureProfile, ticket: Option<SandboxTicket>) -> Result<Object, JsValue> {
    let output = Object::new();
    let done = local_direct_live_impl(&profile.endpoint(), profile.username(),
        DirectFixtureOptions { secure_profile: Some(profile), sealed_profile_ticket: ticket, secure_passive_readbacks: ticket.is_some(), jump_probe: true, ..Default::default() },
        None, Some(output.clone()))?;
    if !Reflect::set(&output, &JsValue::from_str("done"), &done)? {
        return Err(JsValue::from_str("Could not mount the owned secure profile result"));
    }
    Ok(output)
}

#[derive(Default)]
struct DirectFixtureOptions {
    secure_profile: Option<crate::secure_profile::AdmittedSecureProfile>,
    sealed_profile_ticket: Option<SandboxTicket>,
    secure_passive_readbacks: bool,
    secure_craft: Option<crate::secure_profile::AdmittedSecureCraft>,
    secure_craft_storage: Option<(crate::secure_profile::AdmittedSecureCraftStorage, Object)>,
    craft_storage_operator: Option<Object>,
    craft_advertised_recipe: bool,
    secure_survival: Option<(crate::secure_profile::AdmittedSecureSurvival, Object)>,
    secure_creative: Option<(crate::secure_profile::AdmittedSecureCreative, Object, SandboxTicket)>,
    secure_creative_page: bool,
    survival_sandbox_operator: Option<Object>,
    sandbox_operator: Option<(Object, SandboxTicket)>,
    creative_roundtrip: bool,
    creative_trial: bool,
    creative_place: bool,
    survival_hotbar: bool,
    survival_stone: bool,
    survival_dirt: bool,
    dirt_operator: Option<Object>,
    gpu: Option<LiveGpuHooks>,
    abort_signal: Option<AbortSignal>,
    inventory_probe: bool,
    jump_probe: bool,
    half_step_probe: bool,
    stair_ascent_probe: bool,
    touch_probe: bool,
    placement_probe: bool,
    mining_probe: bool,
    durability_mining_probe: bool,
    craft_probe: bool,
    craft_pickup_probe: bool,
    craft_table_probe: bool,
    door_probe: bool,
    entity_visual_probe: bool,
    hurt_probe: bool,
    sidebar_probe: bool,
    system_chat_probe: bool,
    combined_play: bool,
    pickup_probe: bool,
    head_yaw_probe: bool,
    player_input_probe: bool,
    readonly_inventory_probe: bool,
    projection_policy: ProjectionPolicy,
}

fn local_direct_live(
    url: &str,
    username: &str,
    options: DirectFixtureOptions,
) -> Result<Promise, JsValue> {
    local_direct_live_impl(url, username, options, None, None)
}

fn local_direct_live_impl(
    url: &str,
    username: &str,
    options: DirectFixtureOptions,
    observation: Option<(Object, i32)>,
    preview: Option<Object>,
) -> Result<Promise, JsValue> {
    let (options, secure_profile) = if let Some((permit, owner)) = options.secure_craft_storage {
        if url != permit.endpoint() || username != permit.username() || preview.is_some()
            || observation.is_some() || options.secure_profile.is_some() || options.secure_craft.is_some()
            || options.secure_survival.is_some() || options.secure_creative.is_some()
            || options.abort_signal.is_some() || options.gpu.is_some() {
            return Err(JsValue::from_str("Secure crafting storage admission failed"));
        }
        (DirectFixtureOptions { craft_probe: true, craft_pickup_probe: true, craft_table_probe: true,
            craft_storage_operator: Some(owner), craft_advertised_recipe: permit.uses_advertised_recipe(),
            ..Default::default() }, false)
    } else if let Some(permit) = options.secure_craft {
        if url != permit.endpoint() || username != permit.username() || preview.is_some()
            || observation.is_some() || options.secure_profile.is_some()
            || options.secure_survival.is_some() || options.secure_creative.is_some()
            || options.abort_signal.is_some() || options.gpu.is_some() {
            return Err(JsValue::from_str("Secure crafting admission failed"));
        }
        // Do not inherit a caller's gameplay options or generic inventory.
        (DirectFixtureOptions { craft_probe: true, craft_pickup_probe: true, craft_table_probe: true,
            ..Default::default() }, false)
    } else if let Some((permit, owner, ticket)) = options.secure_creative {
        if url != permit.endpoint() || username != permit.username() || preview.is_some()
            || observation.is_some() || options.secure_profile.is_some() || options.secure_survival.is_some() {
            return Err(JsValue::from_str("Secure local Creative admission failed"));
        }
        (DirectFixtureOptions { sandbox_operator: Some((owner, ticket)), jump_probe: true, secure_creative_page: true,
            ..Default::default() }, false)
    } else if let Some((permit, owner)) = options.secure_survival {
        if url != permit.endpoint() || username != permit.username() || preview.is_some()
            || observation.is_some() || options.secure_profile.is_some() {
            return Err(JsValue::from_str("Secure local Survival admission failed"));
        }
        // Use only the same Survival scope as the existing local sandbox.
        (DirectFixtureOptions { survival_sandbox_operator: Some(owner), jump_probe: true,
            ..Default::default() }, false)
    } else if let Some(profile) = options.secure_profile {
        if url != profile.endpoint() || username != "RadioFixture" || preview.is_none()
            || observation.is_some() {
            return Err(JsValue::from_str("Secure local profile admission failed"));
        }
        // Reconstruct the fixed read-only options, rather than inheriting
        // any capability from other direct fixture callers.
        (DirectFixtureOptions { jump_probe: true, sealed_profile_ticket: options.sealed_profile_ticket,
            secure_passive_readbacks: options.secure_passive_readbacks,
            ..Default::default() }, true)
    } else {
        fixture_port(url)
            .ok_or_else(|| JsValue::from_str("direct fixture requires ws://127.0.0.1:<port>"))?;
        (options, false)
    };
    let mut session = DirectPlay::new_live(username)
        .map_err(|e| JsValue::from_str(&format!("invalid direct fixture request: {e:?}")))?;
    session
        .session_mut()
        .set_fixture_projection(options.projection_policy)
        .map_err(|e| JsValue::from_str(&format!("invalid fixture projection: {e:?}")))?;
    if options.door_probe {
        session.session_mut().arm_fixture_door_use_readonly_chat()
            .map_err(|_| JsValue::from_str("could not arm fixture oak-door use"))?;
    }
    if options.craft_storage_operator.is_some() {
        (if options.craft_advertised_recipe {
            session.session_mut().arm_fixture_table_with_advertised_recipe()
        } else {
            session.session_mut().arm_fixture_table_with_storage_and_close()
        })
            .map_err(|_| JsValue::from_str("could not arm scoped table storage"))?;
    } else if options.craft_table_probe {
        session.session_mut().arm_fixture_table_acquisition()
            .map_err(|_| JsValue::from_str("could not arm fixture crafting table acquisition"))?;
    } else if options.craft_pickup_probe {
        session.session_mut().arm_fixture_craft_pickup()
            .map_err(|e| JsValue::from_str(&format!("could not arm craft pickup fixture: {e:?}")))?;
    } else if options.craft_probe {
        session
            .session_mut()
            .arm_fixture_craft()
            .map_err(|e| JsValue::from_str(&format!("could not arm crafting fixture: {e:?}")))?;
    }
    if options.sidebar_probe {
        session.session_mut().arm_fixture_sidebar()
            .map_err(|_| JsValue::from_str("could not arm fixture sidebar"))?;
    }
    if options.pickup_probe {
        session.session_mut().arm_fixture_pickup()
            .map_err(|_| JsValue::from_str("could not arm fixture pickup"))?;
    }
    let local_preview_inventory = preview.is_some() && !secure_profile;
    if options.survival_sandbox_operator.is_some() {
        if options.sandbox_operator.is_some() || preview.is_some() || observation.is_some()
            || options.gpu.is_some() || options.creative_roundtrip || options.creative_trial
            || options.creative_place || options.survival_stone || options.survival_dirt
            || options.mining_probe || options.craft_probe || options.door_probe || options.touch_probe
        { return Err(JsValue::from_str("Local Survival sandbox cannot share fixture scopes")); }
        session.session_mut().arm_sandbox_survival().map_err(|_|JsValue::from_str("Cannot arm the owned Survival sandbox"))?;
    }
    if options.sandbox_operator.is_some() {
        if preview.is_some() || observation.is_some() || options.gpu.is_some()
            || options.creative_roundtrip || options.creative_trial || options.creative_place
            || options.survival_stone || options.survival_dirt || options.mining_probe
            || options.craft_probe || options.door_probe || options.touch_probe
        {
            return Err(JsValue::from_str("Local sandbox cannot share other fixture scopes"));
        }
        session.session_mut().arm_sandbox_creative()
            .map_err(|_| JsValue::from_str("Could not arm the disposable Creative sandbox"))?;
    }
    let passive_readbacks = local_preview_inventory || (secure_profile && options.secure_passive_readbacks);
    if passive_readbacks {
        session.session_mut().arm_local_preview_inventory()
            .map_err(|_| JsValue::from_str("could not arm optional read-only preview inventory"))?;
        session.session_mut().arm_local_preview_vitals()
            .map_err(|_| JsValue::from_str("could not arm optional read-only preview vitals"))?;
    } else if options.readonly_inventory_probe && !options.door_probe {
        session.session_mut().arm_fixture_readonly_inventory()
            .map_err(|_| JsValue::from_str("could not arm the read-only fixture inventory"))?;
    }
    if local_preview_inventory {
        session.session_mut().arm_local_preview_presence()
            .map_err(|_| JsValue::from_str("could not arm optional read-only preview presence"))?;
    }
    if options.head_yaw_probe {
        session.session_mut().arm_fixture_head_yaw()
            .map_err(|_| JsValue::from_str("could not arm the fixture head yaw"))?;
    }
    if options.durability_mining_probe {
        session.session_mut().enable_fixture_mining_readonly()
            .map_err(|e| JsValue::from_str(&format!("could not arm durability mining fixture: {e:?}")))?;
    } else if options.mining_probe {
        session.session_mut().enable_fixture_mining()
            .map_err(|e| JsValue::from_str(&format!("could not arm mining fixture: {e:?}")))?;
    }
    if options.system_chat_probe && !options.door_probe {
        session.session_mut().arm_fixture_system_chat()
            .map_err(|_| JsValue::from_str("could not arm fixture system chat"))?;
    }
    let first = session
        .begin()
        .map_err(|e| JsValue::from_str(&format!("could not start direct fixture: {e:?}")))?;
    let mut live = LiveProbe::new()?;
    if options.survival_stone || options.survival_dirt {
        if options.creative_trial || options.creative_place || options.survival_hotbar || options.creative_roundtrip
            || (options.survival_stone && options.survival_dirt)
            || !options.mining_probe || !options.durability_mining_probe || options.jump_probe
            || options.door_probe || options.craft_table_probe || observation.is_some() || preview.is_some()
        {
            return Err(JsValue::from_str("Direct Survival stone scope cannot overlap another fixture"));
        }
        live.survival_stone_trial = Some(SurvivalStoneTrial { dirt: options.survival_dirt, ..Default::default() });
        if options.survival_dirt {
            live.terrain.borrow_mut().survival_dirt_stage = Some(crate::scoped_survival_dirt::Stage::Waiting);
        }
    }
    if options.survival_hotbar {
        if options.creative_trial || options.creative_place || !options.readonly_inventory_probe
            || options.door_probe || options.craft_table_probe || observation.is_some() || preview.is_some()
        {
            return Err(JsValue::from_str("Direct Survival hotbar scope cannot overlap another fixture"));
        }
        live.survival_hotbar_trial = Some(SurvivalHotbarTrial::default());
    }
    if options.creative_trial || options.creative_place {
        if (options.creative_trial && options.creative_place) || observation.is_some() || preview.is_some() {
            return Err(JsValue::from_str("Direct Creative witness cannot share a read-only operator"));
        }
        live.creative_trial = Some(CreativeTrial { direct_only: true, placement: options.creative_place, ..Default::default() });
    }
    if options.creative_roundtrip {
        if options.creative_trial || options.creative_place || options.survival_hotbar || options.survival_stone
            || options.gpu.is_some() || options.craft_probe || options.door_probe || observation.is_some() || preview.is_some()
        {
            return Err(JsValue::from_str("scoped Creative roundtrip cannot share another fixture"));
        }
        live.terrain.borrow_mut().creative_roundtrip = Some(creative_roundtrip::Surface::default());
    }
    live.gpu = options.gpu;
    live.inventory_probe = options.inventory_probe;
    live.jump_probe = options.jump_probe;
    live.half_step_probe = options.half_step_probe;
    live.stair_ascent_probe = options.stair_ascent_probe;
    live.touch_probe = options.touch_probe;
    live.placement_probe = options.placement_probe;
    live.mining_probe = options.mining_probe;
    live.craft_probe = options.craft_probe;
    live.craft_pickup_probe = options.craft_pickup_probe;
    live.craft_table_probe = options.craft_table_probe;
    live.door_probe = options.door_probe;
    live.entity_visual_probe = options.entity_visual_probe;
    live.sidebar_probe = options.sidebar_probe;
    live.system_chat_probe = options.system_chat_probe;
    live.combined_play = options.combined_play;
    live.pickup_probe = options.pickup_probe;
    live.head_yaw_probe = options.head_yaw_probe;
    live.player_input_probe = options.player_input_probe;
    live.readonly_inventory_probe = options.readonly_inventory_probe;
    live.local_preview_inventory = passive_readbacks;
    live.craft_storage_view = options.craft_storage_operator.is_some();
    live.terrain.borrow_mut().secure_craft_touch_view = live.craft_storage_view;
    live.terrain.borrow_mut().pickup_probe = options.pickup_probe;
    // This admission belongs only to the distinct read-only Direct routes.
    live.scoped_entity_motion = observation.is_some() || preview.is_some();
    live.terrain.borrow_mut().secure_profile_view = secure_profile;
    live.terrain.borrow_mut().secure_passive_readbacks = secure_profile && options.secure_passive_readbacks;
    live.terrain.borrow_mut().secure_creative_view = options.secure_creative_page;
    if live.entity_visual_probe || live.scoped_entity_motion {
        live.terrain.borrow_mut().visual_entities = Some(EntityVisual::default());
    }
    if options.hurt_probe {
        live.terrain.borrow_mut().hurt_flash = Some(EntityHurtFlash::default());
    }
    live.projection_policy = options.projection_policy;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("browser window required"))?;
    if options.abort_signal.as_ref().is_some_and(AbortSignal::aborted) {
        return Err(JsValue::from_str(webgpu_abort_message(preview.is_some())));
    }
    if options.sandbox_operator.is_some() {
        let now = window.performance().map(|clock| clock.now())
            .filter(|n| n.is_finite() && *n >= 0.0 && *n < u64::MAX as f64)
            .ok_or_else(|| JsValue::from_str("Local sandbox requires a monotonic clock"))?;
        live.terrain.borrow_mut().sandbox = Some(SandboxSurface::new(now.floor() as u64));
    }
    if options.survival_sandbox_operator.is_some() {
        let now = sandbox_clock(&window).ok_or_else(||JsValue::from_str("Missing sandbox clock"))?;
        live.terrain.borrow_mut().survival_sandbox = Some(SurvivalSandbox::new(now));
    }
    let socket = WebSocket::new(url)?;
    socket.set_binary_type(BinaryType::Arraybuffer);
    start_probe(
        socket,
        window,
        Engine::Direct(Box::new(session)),
        Transport::Direct,
        Some(first),
        Some(live),
        true,
        true,
        observation,
        options.abort_signal,
        preview,
        options.dirt_operator,
        options.sandbox_operator,
        options.survival_sandbox_operator,
        secure_profile,
        options.sealed_profile_ticket,
        options.craft_storage_operator,
    )
}

fn local_login(
    url: &str,
    username: &str,
    wisp: bool,
    test_spawn: bool,
    test_terrain: bool,
    interactive: bool,
) -> Result<Promise, JsValue> {
    local_login_impl(url, username, wisp, test_spawn, test_terrain, interactive, None, false)
}

fn local_login_impl(
    url: &str,
    username: &str,
    wisp: bool,
    test_spawn: bool,
    test_terrain: bool,
    interactive: bool,
    observation: Option<(Object, i32)>,
    wisp_creative: bool,
) -> Result<Promise, JsValue> {
    let port = fixture_port(url)
        .ok_or_else(|| JsValue::from_str("login fixture requires ws://127.0.0.1:<port>"))?;
    let mut session = OfflineSession::default();
    let (host, java_port) = if wisp {
        (WISP_FIXTURE_HOST, WISP_FIXTURE_PORT)
    } else {
        (HOST, port)
    };
    let initial = session
        .begin(host, java_port, username, FIXTURE_PROFILE)
        .map_err(|e| JsValue::from_str(&format!("invalid login fixture request: {e:?}")))?;
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("browser window required"))?;
    let socket = WebSocket::new(url)?;
    socket.set_binary_type(BinaryType::Arraybuffer);

    let (transport, raw_initial) = if wisp {
        (
            Transport::Wisp {
                stream: WispTcpStream::new(1).map_err(wisp_error)?,
                pending: Some(initial),
                initial_drained: false,
                outbox: WispOutbox::new(),
            },
            None,
        )
    } else {
        (Transport::Raw, Some(initial))
    };
    let mut live = interactive.then(LiveProbe::new).transpose()?;
    if wisp_creative {
        let state = live.as_mut().ok_or_else(|| JsValue::from_str("creative probe needs its live owner"))?;
        state.creative_trial = Some(CreativeTrial::default());
    }
    start_probe(
        socket,
        window,
        Engine::Java(Box::new(session)),
        transport,
        raw_initial,
        live,
        test_spawn,
        test_terrain,
        observation,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
        None,
    )
}

fn webgpu_abort_message(preview: bool) -> &'static str {
    if preview { DIRECT_PREVIEW_WEBGPU_ABORTED } else { COMBINED_WEBGPU_ABORTED }
}

fn start_probe(
    socket: WebSocket,
    window: Window,
    engine: Engine,
    transport: Transport,
    raw_initial: Option<Vec<u8>>,
    live: Option<LiveProbe>,
    test_spawn: bool,
    test_terrain: bool,
    observation: Option<(Object, i32)>,
    abort_signal: Option<AbortSignal>,
    preview: Option<Object>,
    dirt_operator: Option<Object>,
    sandbox_operator: Option<(Object, SandboxTicket)>,
    survival_operator: Option<Object>,
    secure_profile: bool,
    sealed_profile_ticket: Option<SandboxTicket>,
    craft_storage_operator: Option<Object>,
) -> Result<Promise, JsValue> {
    let mut initialized = Some((engine, transport, raw_initial, live));
    Ok(Promise::new(&mut move |resolve, reject| {
        let (engine, transport, initial, live) = initialized
            .take()
            .expect("Promise initializer executes once");
        let interactive = live.is_some();
        let craft_lifetime = live.as_ref().filter(|live| live.craft_table_probe)
            .and_then(|_| window.performance().and_then(|clock| CraftLifetime::new(clock.now())));
        let dirt_lease = if dirt_operator.is_some() {
            let Some(lease) = window.performance().and_then(|clock| DirtLease::new(clock.now())) else {
                let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("Local Survival dirt needs a monotonic clock"));
                let _ = socket.close();
                return;
            };
            Some(lease)
        } else { None };
        let observation_minimum_ms = observation.as_ref().map(|(_, ms)| *ms);
        let creative_roundtrip = live.as_ref().is_some_and(|live| live.terrain.borrow().creative_roundtrip.is_some());
        let timeout_ms = observation_minimum_ms.map_or(
            if sandbox_operator.is_some() || survival_operator.is_some() { crate::sandbox_action::SETUP_MS as i32 }
            else if creative_roundtrip { 60_000 }
            else if dirt_lease.is_some() { dirt_lease::SETUP_MS }
            else if craft_lifetime.is_some() { craft_lifetime::INITIAL_MS }
            else if interactive { 15_000 } else { DEADLINE_MS },
            |ms| ms + OBSERVATION_JOIN_GRACE_MS,
        );
        let direct_observation = (matches!(transport, Transport::Direct) && observation_minimum_ms.is_some())
            .then(DirectObservationProof::default);
        let probe = Rc::new(RefCell::new(Probe {
            secure_profile,
            sealed_profile_ticket,
            secure_ready_epoch: None,
            sandbox_ticket: sandbox_operator.as_ref().map(|(_, ticket)| *ticket),
            survival_sandbox: survival_operator.is_some(),
            sandbox_clean_leave: false,
            transport,
            test_spawn,
            test_terrain,
            live,
            engine,
            socket: socket.clone(),
            window: window.clone(),
            timer: None,
            abort: None,
            received: 0,
            observation_minimum_ms,
            direct_observation,
            direct_preview_leaving: preview.as_ref().map(|_| false),
            craft_lifetime,
            dirt_lease,
            opened: false,
            done: false,
            waiting_for_flush: false,
            resolve,
            reject,
        }));

        if let Some(signal) = abort_signal.as_ref() {
            let abort_message = webgpu_abort_message(preview.is_some());
            let weak = Rc::downgrade(&probe);
            let signal_for_event = signal.clone();
            let window = window.clone();
            let callback = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
                if !signal_for_event.aborted() {
                    return;
                }
                // Device loss can be reported from within a renderer callback.
                // Retire only after that call releases any active Rust borrows.
                let weak = weak.clone();
                let settle = Closure::once_into_js(move || {
                    if let Some(probe) = weak.upgrade() {
                        probe.borrow_mut().settle(Err(JsValue::from_str(abort_message)));
                    }
                });
                window.queue_microtask(settle.unchecked_ref());
            });
            if signal.add_event_listener_with_callback("abort", callback.as_ref().unchecked_ref()).is_err() {
                probe.borrow_mut().settle(Err(JsValue::from_str(abort_message)));
                return;
            }
            probe.borrow_mut().abort = Some(ProbeAbort { signal: signal.clone(), callback });
            if signal.aborted() {
                probe.borrow_mut().settle(Err(JsValue::from_str(abort_message)));
                return;
            }
        }

        if let Some((output, _)) = observation.as_ref() {
            let weak = Rc::downgrade(&probe);
            let stop = Closure::<dyn FnMut()>::new(move || {
                if let Some(probe) = weak.upgrade() {
                    if let Ok(mut state) = probe.try_borrow_mut() {
                        state.stop_observation(&weak);
                    }
                }
            }).into_js_value();
            if !matches!(Reflect::set(output, &JsValue::from_str("stop"), &stop), Ok(true)) {
                probe.borrow_mut().settle(Err(JsValue::from_str("could not mount the observation stop control")));
                return;
            }
        }
        if let Some(output) = craft_storage_operator.as_ref() {
            let weak = Rc::downgrade(&probe);
            let store = Closure::<dyn FnMut(Event) -> bool>::new(move |event| {
                weak.upgrade().is_some_and(|state| state.try_borrow_mut().is_ok_and(|mut state|
                    state.send_fixture_craft_storage(event)))
            }).into_js_value();
            let weak = Rc::downgrade(&probe);
            let close = Closure::<dyn FnMut(Event) -> bool>::new(move |event| {
                weak.upgrade().is_some_and(|state| state.try_borrow_mut().is_ok_and(|mut state|
                    state.close_fixture_craft_storage(event)))
            }).into_js_value();
            if Reflect::set(output, &JsValue::from_str("store"), &store).ok() != Some(true)
                || Reflect::set(output, &JsValue::from_str("closeMenu"), &close).ok() != Some(true) {
                probe.borrow_mut().settle(Err(JsValue::from_str("Cannot bind owned crafting storage controls")));
                return;
            }
        }
        if let Some(output) = preview.as_ref() {
            let weak = Rc::downgrade(&probe);
            let leave = if secure_profile {
                Closure::<dyn FnMut(Event) -> bool>::new(move |event| {
                    weak.upgrade().is_some_and(|probe| probe.try_borrow_mut().is_ok_and(|mut state|
                        state.leave_secure_profile(&weak, event)))
                }).into_js_value()
            } else {
                Closure::<dyn FnMut()>::new(move || {
                    if let Some(owner) = weak.upgrade() {
                        if let Ok(mut state) = owner.try_borrow_mut() {
                            state.leave_preview(&weak);
                        }
                    }
                }).into_js_value()
            };
            if !matches!(Reflect::set(output, &JsValue::from_str("leave"), &leave), Ok(true)) {
                probe.borrow_mut().settle(Err(JsValue::from_str("could not mount preview Leave")));
                return;
            }
        }

        if let Some(output) = survival_operator.as_ref() {
            let weak = Rc::downgrade(&probe);
            let leave = Closure::<dyn FnMut(Event) -> bool>::new(move |event| {
                weak.upgrade().is_some_and(|probe| probe.try_borrow_mut().is_ok_and(|mut state|
                    state.leave_survival_sandbox(&weak,event)))
            }).into_js_value();
            if !matches!(Reflect::set(output, &JsValue::from_str("leave"), &leave), Ok(true)) {
                probe.borrow_mut().settle(Err(JsValue::from_str("Could not mount Survival sandbox Leave")));
                return;
            }
        }
        if let Some((output, _)) = sandbox_operator.as_ref() {
            let weak = Rc::downgrade(&probe);
            let leave = Closure::<dyn FnMut(Event) -> bool>::new(move |event| {
                weak.upgrade().is_some_and(|probe| probe.try_borrow_mut().is_ok_and(|mut state|
                    state.leave_sandbox(&weak, event)))
            }).into_js_value();
            if !matches!(Reflect::set(output, &JsValue::from_str("leave"), &leave), Ok(true)) {
                probe.borrow_mut().settle(Err(JsValue::from_str("Could not mount Local sandbox Leave")));
                return;
            }
        }
        if let Some(output) = dirt_operator.as_ref() {
            let weak = Rc::downgrade(&probe);
            let leave = Closure::<dyn FnMut(Event) -> bool>::new(move |event| {
                weak.upgrade().is_some_and(|probe| probe.try_borrow_mut().is_ok_and(|mut state|
                    state.leave_dirt(&weak, event)))
            }).into_js_value();
            if !matches!(Reflect::set(output, &JsValue::from_str("leave"), &leave), Ok(true)) {
                probe.borrow_mut().settle(Err(JsValue::from_str("could not mount Survival dirt Leave")));
                return;
            }
        }

        let state = Rc::clone(&probe);
        let open = Closure::wrap(Box::new(move |_: Event| {
            let mut state = state.borrow_mut();
            if state.done {
                return;
            }
            if let Err(error) = state.sandbox_active() {
                state.settle(Err(error));
                return;
            }
            state.opened = true;
            if let Some(bytes) = &initial {
                if let Err(error) = send_bounded(&state.socket, bytes) {
                    state.settle(Err(error));
                }
            }
        }) as Box<dyn FnMut(Event)>)
        .into_js_value();
        socket.set_onopen(Some(open.unchecked_ref()));

        let state = Rc::clone(&probe);
        let weak = Rc::downgrade(&probe);
        let message = Closure::wrap(Box::new(move |event: MessageEvent| {
            let mut state = state.borrow_mut();
            if state.done {
                return;
            }
            match state.receive(event, &weak) {
                Ok(false) => {}
                Ok(true) => state.settle(Ok(())),
                Err(e) => state.settle(Err(e)),
            }
        }) as Box<dyn FnMut(MessageEvent)>)
        .into_js_value();
        socket.set_onmessage(Some(message.unchecked_ref()));

        let state = Rc::clone(&probe);
        let closed = Closure::<dyn FnMut(CloseEvent)>::new(move |event: CloseEvent| {
            let mut state = state.borrow_mut();
            if state.done {
                return;
            }
            if state.survival_sandbox {
                let valid = state.sandbox_closing() && event.was_clean() && event.code()==1000
                    && event.is_trusted()
                    && event.current_target().is_some_and(|target| js_sys::Object::is(state.socket.as_ref(),target.as_ref()))
                    && event.target().is_some_and(|target| js_sys::Object::is(state.socket.as_ref(),target.as_ref()));
                let result = if valid {
                    match &mut state.engine {
                        Engine::Direct(direct) => direct.finish_play_input().map_err(|_|
                            JsValue::from_str("Incomplete Local Survival sandbox stream")),
                        _ => Err(JsValue::from_str("Missing Local Survival sandbox stream")),
                    }
                } else { Err(JsValue::from_str("Local Survival sandbox closed without requested Leave")) };
                state.sandbox_clean_leave = valid && result.is_ok();
                state.settle(result);
                return;
            }
            if let Some(ticket) = state.sandbox_ticket {
                let socket_event = event.is_trusted()
                    && event.current_target().is_some_and(|target|
                        js_sys::Object::is(state.socket.as_ref(), target.as_ref()))
                    && event.target().is_some_and(|target|
                        js_sys::Object::is(state.socket.as_ref(), target.as_ref()));
                let clean = socket_event && event.was_clean();
                let result = if state.sandbox_closing() && clean && event.code() == 1000 {
                    match &mut state.engine {
                        Engine::Direct(direct) => direct.finish_play_input().map_err(|_|
                            JsValue::from_str("Incomplete Local sandbox stream")),
                        _ => Err(JsValue::from_str("Missing Local sandbox stream")),
                    }
                } else {
                    Err(JsValue::from_str("Local sandbox closed without acknowledged operator Leave"))
                };
                let owned = state.window.document().zip(state.sandbox_now()).is_some_and(|(document, now)|
                    SANDBOX_DOCUMENT_CYCLE.with(|slot| slot.borrow_mut().as_mut()
                        .filter(|owner| owner.document.is_same_node(Some(document.as_ref())))
                        .is_some_and(|owner| owner.cycle.finish(ticket, now, clean, event.code(), result.is_ok()))));
                state.sandbox_clean_leave = owned;
                let result = if result.is_ok() && !owned {
                    Err(JsValue::from_str("Local Sandbox Leave ownership could not be confirmed"))
                } else { result };
                state.settle(result);
                return;
            }
            if let Some(lease) = state.dirt_lease.as_ref() {
                let result = if lease.phase() == DirtLeasePhase::Leaving && event.was_clean() && event.code() == 1000 {
                    match &mut state.engine {
                        Engine::Direct(direct) => direct.finish_play_input().map_err(|_|
                            JsValue::from_str("incomplete Local Survival dirt stream")),
                        _ => Err(JsValue::from_str("missing Local Survival dirt stream")),
                    }
                } else {
                    Err(JsValue::from_str("Local Survival dirt closed without acknowledged operator Leave"))
                };
                state.settle(result);
                return;
            }
            if let Some(leaving) = state.direct_preview_leaving {
                let owned_event = !state.secure_profile || (event.is_trusted()
                    && event.current_target().is_some_and(|target| js_sys::Object::is(state.socket.as_ref(), target.as_ref()))
                    && event.target().is_some_and(|target| js_sys::Object::is(state.socket.as_ref(), target.as_ref())));
                let result = if leaving && owned_event && event.was_clean() && event.code() == 1000 {
                    match &mut state.engine {
                        Engine::Direct(direct) => direct.finish_play_input().map_err(|_|
                            JsValue::from_str("incomplete local preview stream")),
                        _ => Err(JsValue::from_str("missing local preview stream")),
                    }
                } else {
                    Err(JsValue::from_str("Direct local preview disconnected without acknowledged Leave"))
                };
                let result = if let Some(ticket) = state.sealed_profile_ticket {
                    let verified = state.window.document().zip(state.sandbox_now()).and_then(|(document, now)|
                        sealed_profile_cycle(&document, |cycle|
                            cycle.finish(ticket, now, owned_event && event.was_clean(), event.code(), result.is_ok())))
                        .unwrap_or(false);
                    if result.is_ok() && !verified {
                        Err(JsValue::from_str("Secure local profile Leave ownership not confirmed"))
                    } else { result }
                } else { result };
                state.settle(result);
                return;
            }
            if let Some(observation) = &state.direct_observation {
                let result = if observation.clean_requested_close(event.was_clean(), event.code()) {
                    match &mut state.engine {
                        Engine::Direct(direct) => direct.finish_play_input().map_err(|error|
                            JsValue::from_str(&format!("incomplete Direct observation input: {error:?}"))),
                        _ => Err(JsValue::from_str("missing Direct observation engine")),
                    }
                } else {
                    Err(JsValue::from_str("Direct observation did not finish a requested clean close"))
                };
                state.settle(result);
                return;
            }
            let has_fixture_evidence = state.live.as_ref().is_some_and(|live| {
                live.started && if live.door_probe {
                    live.system_chat_observed
                        && live.system_chat_panel.as_ref().and_then(Weak::upgrade).is_some()
                        && live.combined_inventory.as_ref().is_some_and(|(panel, view)| {
                            panel.upgrade().is_some()
                                && view.cursor_count == 0
                                && !view.cursor_has_components
                                && view.selected_hotbar.is_some_and(|selected| {
                                    let selected = usize::from(selected);
                                    view.hotbar.get(selected).is_some_and(|slot| {
                                        slot.count == 0 && !slot.has_components
                                    }) && view.hotbar.iter().enumerate().any(|(index, slot)| {
                                        index != selected && slot.count != 0
                                    })
                                })
                        })
                        && live.door_passage.as_ref().is_some_and(|passage| {
                            let terrain = live.terrain.borrow();
                            passage.crossed
                                && live.renderer.as_ref().is_some_and(LiveFixtureHandle::is_active)
                                && terrain.door_open_proof == Some(passage.lower)
                                && terrain.door_rendered_open == Some(passage.lower)
                        })
                } else if let Some(scope) = &live.terrain.borrow().creative_roundtrip {
                    scope.current_stage() == Some(RoundtripStage::GameplayVerified)
                } else if live.combined_play {
                    live.combined_motion_observed
                        && live.system_chat_observed
                        && live.system_chat_panel.as_ref().and_then(Weak::upgrade).is_some()
                        && live.combined_inventory.as_ref().is_some_and(|(panel, view)| {
                            panel.upgrade().is_some()
                                && view.selected_hotbar.is_some()
                                && view.hotbar.iter().any(|slot| slot.count > 0)
                        })
                } else if live.craft_pickup_probe {
                    live.craft_pickup_observed && match live.craft_close_proof {
                        FixtureCraftCloseProof::None => true,
                        FixtureCraftCloseProof::OwnerClosed => false,
                        FixtureCraftCloseProof::OwnerClosedAfterConfirmedPickup => live.craft_resume_observed,
                    }
                } else if live.system_chat_probe {
                    live.system_chat_observed
                } else if live.sidebar_probe {
                    live.sidebar_observed
                } else if let Some(trial) = &live.survival_stone_trial {
                    trial.passed && !trial.invalid
                } else if let Some(trial) = &live.survival_hotbar_trial {
                    trial.finished && !trial.invalid
                } else if live.readonly_inventory_probe {
                    live.readonly_inventory_panel.is_some()
                } else if live.pickup_probe {
                    live.terrain.borrow().pickup_rendered
                } else {
                    live.last_motion.is_some() || live.hurt_observed || live.head_yaw_observed || live.input_observed
                }
            });
            let result = if let Engine::Direct(direct) = &mut state.engine {
                if event.was_clean() && event.code() == 1000 && has_fixture_evidence {
                    direct.finish_play_input().map_err(|error| {
                        JsValue::from_str(&format!(
                            "incomplete direct fixture play stream: {error:?}"
                        ))
                    })
                } else {
                    Err(JsValue::from_str(
                        if state.live.as_ref().is_some_and(|live| live.door_probe) {
                            "direct door fixture closed before authoritative passage"
                        } else if state.live.as_ref().is_some_and(|live| live.combined_play) {
                            "direct combined local fixture closed before complete evidence"
                        } else {
                            "direct fixture closed before clean interactive completion"
                        },
                    ))
                }
            } else {
                Err(JsValue::from_str(
                    "login fixture disconnected before completion",
                ))
            };
            state.settle(result);
        })
        .into_js_value();
        socket.set_onclose(Some(closed.unchecked_ref()));

        let state = Rc::clone(&probe);
        let error = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            state
                .borrow_mut()
                .settle(Err(JsValue::from_str("fixture socket failed")));
        })
        .into_js_value();
        socket.set_onerror(Some(error.unchecked_ref()));

        let state = Rc::clone(&probe);
        let timeout = Closure::wrap(Box::new(move || {
            let mut current = state.borrow_mut();
            if current.done {
                return;
            }
            if current.sandbox_ticket.is_some() || current.survival_sandbox {
                current.tick_sandbox_timer(&Rc::downgrade(&state));
                return;
            }
            if let Some(lease) = current.dirt_lease.as_ref() {
                if lease.phase() == DirtLeasePhase::Setup {
                    current.settle(Err(JsValue::from_str("Local Survival dirt setup and action deadline passed")));
                }
                return; // A queued setup callback cannot revoke an earned lease.
            }
            if current.craft_lifetime.is_some() {
                let epoch = current.craft_epoch(true);
                let now = current.window.performance().map_or(f64::NAN, |clock| clock.now());
                let remaining = current.craft_lifetime.as_mut()
                    .and_then(|lifetime| lifetime.at_initial_timeout(now, epoch));
                if let Some(delay) = remaining {
                    let owner = Rc::downgrade(&state);
                    let expire = Closure::once_into_js(move || {
                        if let Some(state) = owner.upgrade() {
                            state.borrow_mut().settle(Err(JsValue::from_str("Local Craft time limit reached")));
                        }
                    });
                    match current.window.set_timeout_with_callback_and_timeout_and_arguments_0(
                        expire.unchecked_ref(), delay,
                    ) {
                        Ok(timer) => current.timer = Some(timer),
                        Err(error) => current.settle(Err(error)),
                    }
                } else {
                    current.settle(Err(JsValue::from_str("login fixture timed out")));
                }
            } else if current.direct_preview_leaving == Some(false) && current.direct_draw_mark().is_some()
                && (!current.secure_profile || (current.secure_ready_epoch.is_some()
                    && current.secure_ready_epoch == current.secure_draw_epoch())) {
                let owner = Rc::downgrade(&state);
                let expire = Closure::once_into_js(move || {
                    if let Some(state) = owner.upgrade() {
                        state.borrow_mut().settle(Err(JsValue::from_str("Local preview time limit reached")));
                    }
                });
                match current.window.set_timeout_with_callback_and_timeout_and_arguments_0(
                    expire.unchecked_ref(), DIRECT_PREVIEW_OWNED_LIFETIME_MS - timeout_ms,
                ) {
                    Ok(timer) => current.timer = Some(timer),
                    Err(error) => current.settle(Err(error)),
                }
            } else {
                current.settle(Err(JsValue::from_str("login fixture timed out")));
            }
        }) as Box<dyn FnMut()>)
        .into_js_value();
        match window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            timeout_ms,
        ) {
            Ok(timer) => probe.borrow_mut().timer = Some(timer),
            Err(e) => probe.borrow_mut().settle(Err(e)),
        }
    }))
}
