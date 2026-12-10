use std::{cell::{Cell, RefCell}, rc::{Rc, Weak}};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use web_sys::{
    Element, Event, EventTarget, HtmlCanvasElement, KeyboardEvent, MouseEvent, PointerEvent,
    WebGl2RenderingContext as Gl, WebGlBuffer, WebGlProgram, WebGlShader, WebGlUniformLocation,
};

use crate::{
    block_registry::{
        closed_oak_door_pair, ClosedOakDoorPair, FullTerrainMaterial, CRAFTING_TABLE_STATE,
        OAK_DOOR_LOWER_OPEN, OAK_DOOR_UPPER_OPEN,
    },
    browser_craft::CraftPanel,
    browser_player_presence::PresencePanel,
    preview_dimension::{DimensionPanel, PreviewDimension},
    preview_vitals::{Vitals, VitalsPanel},
    preview_player_presence,
    browser_preview_look::{PreviewLook, PreviewLookKind},
    browser_readonly_inventory::ReadonlyInventoryPanel,
    browser_system_chat::SystemChatPanel,
    browser_touch::{TouchControls, TouchInput},
    camera::Camera,
    creative_roundtrip::{self, Click as RoundtripClick, Direction as RoundtripDirection, Stage as RoundtripStage},
    dimension::DimensionLayout,
    entity_cache::EntitySnapshot,
    entity_hurt_visual::{EntityHurtFlash, EntityLifetime},
    entity_mesh::{
        entity_vertices_with_hurt_and_head, EntityProxy, ProxyKind, MAX_ENTITY_PROXIES, MAX_PROXY_COORDINATE,
    },
    entity_registry::{entity_type, EntityKind},
    entity_target::{self, EntityHit, TargetBounds},
    entity_visual::EntityVisual,
    fixture_mining_timing::{mining_supported, MiningHold, MAX_MINING_FRAME_GAP_MS},
    fixture_placement::preflight_placement,
    fixture_vertical::{ScopedPreviewJump, FixtureVertical, VerticalInput},
    input::{FixtureInputIntent, Input},
    interactions::{BlockFace, BlockHit, BlockPosition, DigAction},
    light_cache::LightCache,
    live_mesh_cache::{LiveMeshCache, MAX_LIVE_MESH_FLOATS},
    mesh_upload::{MeshUploadPlanner, TerrainPrefix, UploadKind},
    offline_session::{FixtureMiningHand, HotbarSnapshot, PlayerLoadRequest, SoundCue, StatusSnapshot},
    player_status::GameMode,
    scene,
    scene_revisions::SceneRevisions,
    sound_preview::browser::{AudioState, PlayOutcome, PreviewAudio},
    terrain_cache::TerrainCache,
    terrain_view::PreviewMaterial,
    voxel_collision::{self, PlayerStance, EYE_HEIGHT},
    voxel_target::{self, Hit},
    world::World,
};

const VERTEX_SHADER: &str = r#"#version 300 es
layout(location=0) in vec3 position;
layout(location=1) in vec3 normal;
layout(location=2) in vec3 color;
uniform mat4 view;
uniform vec2 scale;
uniform vec2 depth;
out vec3 lit_color;
void main() {
    vec3 p = (view * vec4(position, 1.0)).xyz;
    gl_Position = vec4(p.xy * scale, p.z * depth.x + depth.y, p.z);
    float light = 0.62 + 0.38 * max(dot(normal, normalize(vec3(0.5, 1.0, 0.35))), 0.0);
    lit_color = color * light;
}
"#;

const FRAGMENT_SHADER: &str = r#"#version 300 es
precision mediump float;
in vec3 lit_color;
out vec4 pixel;
void main() {
    pixel = vec4(lit_color, 1.0);
}
"#;

fn err(message: &str) -> JsValue {
    JsValue::from_str(message)
}

fn shader(gl: &Gl, kind: u32, source: &str) -> Result<WebGlShader, JsValue> {
    let result = gl
        .create_shader(kind)
        .ok_or_else(|| err("Could not allocate a shader."))?;
    gl.shader_source(&result, source);
    gl.compile_shader(&result);
    if !gl
        .get_shader_parameter(&result, Gl::COMPILE_STATUS)
        .as_bool()
        .unwrap_or(false)
    {
        let log = gl.get_shader_info_log(&result).unwrap_or_default();
        gl.delete_shader(Some(&result));
        return Err(err(&format!("WebGL2 shader compilation failed: {log}")));
    }
    Ok(result)
}

type LiveTerrainPrefix = TerrainPrefix<(u64, u64)>;

struct WebGlRenderer {
    gl: Gl,
    upload_plan: MeshUploadPlanner<(u64, u64)>,
    count: i32,
    view: WebGlUniformLocation,
    scale: WebGlUniformLocation,
    depth: WebGlUniformLocation,
    _program: WebGlProgram,
    _vertices: WebGlBuffer,
}

impl Drop for WebGlRenderer {
    fn drop(&mut self) {
        self.gl.delete_buffer(Some(&self._vertices));
        self.gl.delete_program(Some(&self._program));
    }
}

impl WebGlRenderer {
    fn new(canvas: &HtmlCanvasElement, data: &[f32]) -> Result<Self, JsValue> {
        let gl = canvas
            .get_context("webgl2")?
            .ok_or_else(|| err("WebGL2 is unavailable."))?
            .dyn_into::<Gl>()?;
        let vertex = shader(&gl, Gl::VERTEX_SHADER, VERTEX_SHADER)?;
        let fragment = shader(&gl, Gl::FRAGMENT_SHADER, FRAGMENT_SHADER)?;
        let program = gl
            .create_program()
            .ok_or_else(|| err("Could not allocate a shader program."))?;
        gl.attach_shader(&program, &vertex);
        gl.attach_shader(&program, &fragment);
        gl.link_program(&program);
        gl.delete_shader(Some(&vertex));
        gl.delete_shader(Some(&fragment));
        if !gl
            .get_program_parameter(&program, Gl::LINK_STATUS)
            .as_bool()
            .unwrap_or(false)
        {
            let log = gl.get_program_info_log(&program).unwrap_or_default();
            return Err(err(&format!("WebGL2 program link failed: {log}")));
        }
        gl.use_program(Some(&program));
        let location = |name: &str| {
            gl.get_uniform_location(&program, name)
                .ok_or_else(|| err(&format!("Missing WebGL2 uniform: {name}")))
        };
        let (view, scale, depth) = (location("view")?, location("scale")?, location("depth")?);

        let count = i32::try_from(data.len() / 9).map_err(|_| err("Terrain mesh is too large."))?;
        let vertices = gl
            .create_buffer()
            .ok_or_else(|| err("Could not allocate the terrain buffer."))?;
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&vertices));
        let typed_data = js_sys::Float32Array::from(data);
        gl.buffer_data_with_array_buffer_view(Gl::ARRAY_BUFFER, &typed_data, Gl::STATIC_DRAW);
        for index in 0..3 {
            gl.enable_vertex_attrib_array(index);
            gl.vertex_attrib_pointer_with_i32(index, 3, Gl::FLOAT, false, 36, (index * 12) as i32);
        }
        gl.enable(Gl::DEPTH_TEST);
        gl.enable(Gl::CULL_FACE);
        gl.clear_color(0.39, 0.59, 0.765, 1.0);
        Ok(Self {
            gl,
            upload_plan: MeshUploadPlanner::default(),
            count,
            view,
            scale,
            depth,
            _program: program,
            _vertices: vertices,
        })
    }

    fn replace_mesh(
        &mut self,
        data: &[f32],
        prefix: Option<LiveTerrainPrefix>,
    ) -> Result<(), JsValue> {
        let plan = self.upload_plan.plan(prefix, data.len())
            .map_err(|error| err(&format!("Invalid WebGL2 mesh upload: {error:?}")))?;
        let count = plan.draw_vertices();
        match plan.kind() {
            UploadKind::Full => {
                self.gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&self._vertices));
                self.gl.buffer_data_with_array_buffer_view(
                    Gl::ARRAY_BUFFER,
                    &js_sys::Float32Array::from(data),
                    Gl::DYNAMIC_DRAW,
                );
            }
            UploadKind::Suffix { from_float, byte_offset } => {
                self.gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&self._vertices));
                self.gl.buffer_sub_data_with_i32_and_array_buffer_view(
                    Gl::ARRAY_BUFFER,
                    byte_offset,
                    &js_sys::Float32Array::from(&data[from_float..]),
                );
            }
            UploadKind::DrawOnly => {}
        }
        if self.gl.get_error() != Gl::NO_ERROR {
            return Err(err("WebGL2 rejected a terrain mesh update."));
        }
        self.upload_plan.commit(plan)
            .map_err(|error| err(&format!("Invalid WebGL2 mesh upload state: {error:?}")))?;
        self.count = count;
        Ok(())
    }

    fn draw(&self, camera: &Camera, width: u32, height: u32) {
        let gl = &self.gl;
        gl.viewport(0, 0, width as i32, height as i32);
        gl.clear(Gl::COLOR_BUFFER_BIT | Gl::DEPTH_BUFFER_BIT);
        gl.uniform_matrix4fv_with_f32_array(Some(&self.view), false, &scene::view_matrix(camera));
        let y = 1.0 / (65.0_f32.to_radians() / 2.0).tan();
        gl.uniform2f(Some(&self.scale), y * height as f32 / width as f32, y);
        let (near, far) = (0.1_f32, 120.0_f32);
        gl.uniform2f(
            Some(&self.depth),
            (far + near) / (far - near),
            -2.0 * far * near / (far - near),
        );
        gl.draw_arrays(Gl::TRIANGLES, 0, self.count);
    }
}

enum Renderer {
    WebGl(WebGlRenderer),
    WebGpu {
        draw: js_sys::Function,
        upload: Option<js_sys::Function>,
        count: u32,
    },
}

impl Renderer {
    fn label(&self) -> (&'static str, &'static str) {
        match self {
            Self::WebGl(_) => ("webgl2", "WebGL2"),
            Self::WebGpu { .. } => ("webgpu", "WebGPU"),
        }
    }

    fn count(&self) -> u32 {
        match self {
            Self::WebGl(gl) => gl.count as u32,
            Self::WebGpu { count, .. } => *count,
        }
    }

    fn replace_mesh(
        &mut self,
        data: &[f32],
        prefix: Option<LiveTerrainPrefix>,
    ) -> Result<(), JsValue> {
        match self {
            Self::WebGl(renderer) => renderer.replace_mesh(data, prefix),
            Self::WebGpu {
                upload: Some(upload),
                count,
                ..
            } => {
                if data.len() % 27 != 0 {
                    return Err(err("WebGPU terrain mesh must contain complete triangles."));
                }
                let updated_count = u32::try_from(data.len() / 9)
                    .map_err(|_| err("WebGPU terrain vertex count is too large."))?;
                upload.call1(&JsValue::UNDEFINED, &js_sys::Float32Array::from(data))?;
                *count = updated_count;
                Ok(())
            }
            Self::WebGpu { upload: None, .. } => {
                Err(err("Static WebGPU preview cannot replace its mesh."))
            }
        }
    }

    fn draw(&self, camera: &Camera, width: u32, height: u32, first: bool) -> Result<(), JsValue> {
        match self {
            Self::WebGl(renderer) => {
                if renderer.gl.is_context_lost() {
                    return Err(err("WebGL2 context was lost."));
                }
                renderer.draw(camera, width, height);
                if first {
                    let error = renderer.gl.get_error();
                    if error != Gl::NO_ERROR {
                        return Err(err(&format!(
                            "WebGL2 could not draw the terrain (error 0x{error:04x})."
                        )));
                    }
                }
            }
            Self::WebGpu { draw, .. } => {
                // WGSL uses the 0..1 clip-depth range (WebGL2 uses -1..1).
                let y = 1.0 / (65.0_f32.to_radians() / 2.0).tan();
                let (near, far) = (0.1_f32, 120.0_f32);
                let mut uniform = [0.0_f32; 20];
                uniform[..16].copy_from_slice(&scene::view_matrix(camera));
                uniform[16..].copy_from_slice(&[
                    y * height as f32 / width as f32,
                    y,
                    far / (far - near),
                    -far * near / (far - near),
                ]);
                draw.call3(
                    &JsValue::UNDEFINED,
                    &js_sys::Float32Array::from(uniform.as_slice()),
                    &JsValue::from(width),
                    &JsValue::from(height),
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct DemoVideo {
    fixed: crate::legacy_resolution::LegacyResolution,
    adaptive: crate::adaptive_resolution::AdaptivePolicy,
}

impl Default for DemoVideo {
    fn default() -> Self {
        let fixed = crate::legacy_resolution::LegacyResolution::default();
        Self { fixed, adaptive: crate::adaptive_resolution::AdaptivePolicy::read(fixed.percentage(), None, None) }
    }
}

thread_local! {
    static DEMO_RESOLUTION: Cell<DemoVideo> = Cell::new(DemoVideo::default());
}

/// Set only the offline demo's drawing-buffer options before its renderer starts.
#[wasm_bindgen]
pub fn configure_demo_resolution(scale: Option<f64>, high_dpi: Option<bool>, adaptive: Option<bool>, target: Option<f64>) {
    let fixed = crate::legacy_resolution::LegacyResolution::read(scale, high_dpi);
    let adaptive = crate::adaptive_resolution::AdaptivePolicy::read(fixed.percentage(), adaptive, target);
    DEMO_RESOLUTION.with(|value| value.set(DemoVideo { fixed, adaptive }));
}

#[wasm_bindgen]
pub fn current_demo_resolution() -> js_sys::Array {
    let current = DEMO_RESOLUTION.with(Cell::get);
    let values = js_sys::Array::new();
    values.push(&JsValue::from_f64(current.fixed.scale()));
    values.push(&JsValue::from_bool(current.fixed.high_dpi()));
    values.push(&JsValue::from_bool(current.adaptive.enabled()));
    values.push(&JsValue::from_f64(f64::from(current.adaptive.target())));
    values
}


#[wasm_bindgen]
pub fn terrain_vertices() -> Vec<f32> {
    scene::demo_vertices()
}

#[wasm_bindgen]
pub fn start_webgl() -> Result<(), JsValue> {
    start(None, None, None)
}

#[wasm_bindgen]
pub fn start_webgpu(draw: js_sys::Function, count: u32) -> Result<(), JsValue> {
    if count == 0 || count % 3 != 0 {
        return Err(err("WebGPU terrain mesh must contain complete triangles."));
    }
    start(
        Some(Renderer::WebGpu {
            draw,
            upload: None,
            count,
        }),
        None,
        None,
    )
}

/// Retire the isolated demo frame, never a live fixture. Delay releasing
/// the callback so a rendering error can unwind its active Wasm call.
#[wasm_bindgen]
pub fn stop_demo() -> bool {
    let retired = FRAME.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|frame| frame.fixture.is_none()) { slot.take() } else { None }
    });
    let Some(mut retired) = retired else { return false; };
    if let Some(id) = retired.pending.take() {
        let _ = retired.window.cancel_animation_frame(id);
    }
    retired.listeners.clear();
    let callback = std::panic::AssertUnwindSafe(retired.callback);
    let release = Closure::once_into_js(move || drop(callback));
    retired.window.queue_microtask(release.unchecked_ref());
    true
}

#[derive(Default)]
struct Controls {
    input: Input,
    fixture_intent: FixtureInputIntent,
    pointer: Option<(i32, i32, i32)>,
    door_touch_aim: bool,
    door_touch_delta: [f64; 2],
    click_origin: Option<(i32, i32, i32, FixtureAction)>,
    action: Option<FixtureAction>,
    selection: Option<u8>,
    jump_held: bool,
    preview_jump: ScopedPreviewJump,
    mining_contact: Option<u64>,
    mining_serial: u64,
    roundtrip_serial: u64,
    roundtrip_contact: Option<(i32, i32, i32, RoundtripClick, u64)>,
    roundtrip_queued: Option<(RoundtripClick, u64)>,
}

struct EventListener {
    target: EventTarget,
    name: &'static str,
    callback: Closure<dyn FnMut(JsValue)>,
}

impl Drop for EventListener {
    fn drop(&mut self) {
        let _ = self
            .target
            .remove_event_listener_with_callback(self.name, self.callback.as_ref().unchecked_ref());
    }
}

fn listen<E: JsCast + 'static>(
    listeners: &mut Vec<EventListener>,
    target: &EventTarget,
    name: &'static str,
    mut listener: impl FnMut(E) + 'static,
) -> Result<(), JsValue> {
    let callback = Closure::<dyn FnMut(JsValue)>::new(move |value: JsValue| {
        listener(value.unchecked_into::<E>());
    });
    target.add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())?;
    listeners.push(EventListener {
        target: target.clone(),
        name,
        callback,
    });
    Ok(())
}

pub(crate) type InputIntentHook = Box<dyn FnMut(u8)>;
type SharedInputIntentHook = Rc<RefCell<InputIntentHook>>;

const FIXTURE_INPUT_MASK: &str = "data-fixture-input-mask";

fn send_input_intent(canvas: &HtmlCanvasElement, hook: &SharedInputIntentHook, mask: u8) {
    let _ = canvas.set_attribute(FIXTURE_INPUT_MASK, &mask.to_string());
    (hook.borrow_mut())(mask);
}

fn blur_controls(
    control: &RefCell<Controls>,
    canvas: &HtmlCanvasElement,
    hook: Option<&SharedInputIntentHook>,
    event: &Event,
) {
    if hook.is_some() && !event.is_trusted() {
        return;
    }
    let changed = clear_fixture_controls(control);
    if let (Some(hook), Some(mask)) = (hook, changed) {
        send_input_intent(canvas, hook, mask);
    }
}

fn clear_fixture_controls(control: &RefCell<Controls>) -> Option<u8> {
    let mut control = control.borrow_mut();
    control.input.clear();
    control.pointer = None;
    control.door_touch_aim = false;
    control.door_touch_delta = [0.0; 2];
    control.click_origin = None;
    control.mining_contact = None;
    control.action = None;
    control.roundtrip_contact = None;
    control.roundtrip_queued = None;
    control.selection = None;
    control.jump_held = false;
    control.preview_jump.clear();
    control.fixture_intent.clear()
}

fn fixture_canvas_active(document: &web_sys::Document, canvas: &HtmlCanvasElement) -> bool {
    !document.hidden()
        && document.has_focus().unwrap_or(false)
        && document.get_element_by_id("game").is_some_and(|current|
            current.is_same_node(Some(canvas.as_ref())))
        && document.active_element().is_some_and(|active|
            active.is_same_node(Some(canvas.as_ref())))
}

fn readonly_preview_page_inventory(document: &web_sys::Document, read_only: bool) -> bool {
    read_only && document.get_element_by_id("local-preview-inventory-view").is_some()
}

fn attach_controls(
    window: &web_sys::Window,
    canvas: &HtmlCanvasElement,
    controls: &Rc<RefCell<Controls>>,
    interactive: bool,
    jump_enabled: bool,
    mining_enabled: bool,
    aimed_use_only: bool,
    door_touch_enabled: bool,
    creative_break_fixture: bool,
    creative_place_fixture: bool,
    readonly_direct_observer: bool,
    secure_navigation: bool,
    desktop_preview_jump: bool,
    scoped_survival_hotbar: bool,
    scoped_survival_stone: bool,
    scoped_survival_dirt: bool,
    input_intent: Option<SharedInputIntentHook>,
    listeners: &mut Vec<EventListener>,
) -> Result<(), JsValue> {
    let trusted_pointer_only = mining_enabled || aimed_use_only || creative_break_fixture || readonly_direct_observer;
    let break_document = window.document();
    let creative_button = if creative_place_fixture { 2 } else { 0 };
    let creative_mask = if creative_place_fixture { 2 } else { 1 };
    for (name, pressed) in [("keydown", true), ("keyup", false)] {
        let control = controls.clone();
        let target = canvas.clone();
        let input_intent = input_intent.clone();
        let observer_document = break_document.clone();
        listen(listeners, canvas, name, move |event: KeyboardEvent| {
            if scoped_survival_dirt {
                if event.is_trusted() && event.code() == "KeyW" {
                    let plain = !(event.alt_key() || event.ctrl_key() || event.meta_key() || event.shift_key());
                    if !pressed || (!event.repeat() && plain && observer_document.as_ref()
                        .is_some_and(|doc| fixture_canvas_active(doc, &target)))
                    {
                        control.borrow_mut().input.key("KeyW", pressed);
                    }
                    event.prevent_default();
                } else if event.is_trusted() && pressed {
                    control.borrow_mut().input.key("KeyW", false);
                }
                return;
            }
            if readonly_direct_observer {
                if !event.is_trusted() {
                    return;
                }
                let code = event.code();
                if !observer_document.as_ref().is_some_and(|document|
                    fixture_canvas_active(document, &target))
                {
                    clear_fixture_controls(&control);
                    return;
                }
                if desktop_preview_jump && code == "Space" {
                    let plain = !event.alt_key() && !event.ctrl_key() && !event.meta_key() && !event.shift_key();
                    if control.borrow_mut().preview_jump.key(pressed, event.repeat(), plain) {
                        event.prevent_default();
                    }
                    return;
                }
                if scoped_survival_hotbar && code == "Digit2" && pressed && !event.repeat()
                    && !event.alt_key() && !event.ctrl_key() && !event.meta_key() && !event.shift_key()
                {
                    control.borrow_mut().selection = Some(1);
                    event.prevent_default();
                    return;
                }
                if secure_navigation {
                    let plain = !event.alt_key() && !event.ctrl_key() && !event.meta_key() && !event.shift_key();
                    if control.borrow_mut().input.secure_direction(&code, pressed, event.repeat(), plain)
                        || (pressed && event.repeat() && plain
                            && matches!(code.as_str(), "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"))
                    {
                        event.prevent_default();
                    }
                    return;
                }
                if !matches!(code.as_str(), "KeyW" | "KeyA" | "KeyS" | "KeyD") {
                    return;
                }
                if !pressed || !event.repeat() {
                    control.borrow_mut().input.key(&code, pressed);
                }
                event.prevent_default();
                return;
            }
            if (aimed_use_only || creative_break_fixture || scoped_survival_stone) && !event.is_trusted() {
                return;
            }
            let code = event.code();
            // A browser key repeat after a world reset is not a new press.
            // Do not re-arm movement from a key that belonged to the old world.
            if interactive && pressed && event.repeat() && FixtureInputIntent::supports(&code) {
                event.prevent_default();
                return;
            }
            if let Some(intent) = input_intent.as_ref().filter(|_| FixtureInputIntent::supports(&code)) {
                if !event.is_trusted() {
                    return;
                }
                event.prevent_default();
                let changed = {
                    let mut state = control.borrow_mut();
                    if matches!(code.as_str(), "KeyW" | "KeyA" | "KeyS" | "KeyD") {
                        state.input.key(&code, pressed);
                    } else if jump_enabled && code == "Space" {
                        state.jump_held = pressed;
                    }
                    state.fixture_intent.set(&code, pressed)
                };
                if let Some(mask) = changed {
                    send_input_intent(&target, intent, mask);
                }
                return;
            }
            if matches!(code.as_str(), "KeyW" | "KeyA" | "KeyS" | "KeyD") {
                control.borrow_mut().input.key(&code, pressed);
                event.prevent_default();
            } else if jump_enabled && code == "Space" {
                control.borrow_mut().jump_held = pressed;
                event.prevent_default();
            } else if interactive && !aimed_use_only && !creative_break_fixture && !scoped_survival_stone && pressed && !event.repeat() {
                if let [b'D', b'i', b'g', b'i', b't', digit @ b'1'..=b'9'] = code.as_bytes() {
                    control.borrow_mut().selection = Some(*digit - b'1');
                    event.prevent_default();
                }
            }
        })?;
    }

    let control = controls.clone();
    let target = canvas.clone();
    let hook = input_intent.clone();
    listen(listeners, canvas, "blur", move |event: Event| {
        if !trusted_pointer_only || event.is_trusted() {
            blur_controls(&control, &target, hook.as_ref(), &event);
        }
    })?;
    if input_intent.is_some() || trusted_pointer_only {
        let control = controls.clone();
        let target = canvas.clone();
        listen(listeners, window, "blur", move |event: Event| {
            if !trusted_pointer_only || event.is_trusted() {
                blur_controls(&control, &target, input_intent.as_ref(), &event);
            }
        })?;
    }

    if trusted_pointer_only {
        if let Some(document) = window.document() {
            let control = controls.clone();
            let doc = document.clone();
            listen(listeners, &document, "visibilitychange", move |event: Event| {
                if event.is_trusted() && doc.hidden() {
                    clear_fixture_controls(&control);
                }
            })?;
        }
    }

    let control = controls.clone();
    let target = canvas.clone();
    if readonly_direct_observer {
        return Ok(());
    }
    let doc = break_document.clone();
    listen(
        listeners,
        canvas,
        "pointerdown",
        move |event: PointerEvent| {
            if door_touch_enabled && event.pointer_type() == "touch" {
                // One look contact can coexist with movement controls. The
                // canvas never turns a touch release into an interaction.
                if !event.is_trusted() || event.button() != 0 || event.buttons() != 1
                    || control.borrow().pointer.is_some()
                    || target.set_pointer_capture(event.pointer_id()).is_err()
                {
                    return;
                }
                let _ = target.focus();
                let mut state = control.borrow_mut();
                state.pointer = Some((event.pointer_id(), event.client_x(), event.client_y()));
                state.door_touch_aim = true;
                state.click_origin = None;
                event.prevent_default();
                return;
            }
            if (mining_enabled || creative_break_fixture) && (!event.is_trusted()
                || event.pointer_type() != "mouse" || !event.is_primary()
                || event.button() != creative_button || event.buttons() != creative_mask)
            {
                return;
            }
            if aimed_use_only && (!event.is_trusted()
                || event.pointer_type() != "mouse" || !event.is_primary()
                || !matches!((event.button(), event.buttons()), (0, 1) | (2, 2)))
            {
                return;
            }
            if !matches!(event.button(), 0 | 2) || control.borrow().pointer.is_some() {
                return;
            }
            if event.button() == 2 && !interactive {
                return;
            }
            let _ = target.focus();
            if creative_break_fixture && !doc.as_ref().is_some_and(|doc|
                fixture_canvas_active(doc, &target))
            {
                return;
            }
            let capture = target.set_pointer_capture(event.pointer_id());
            if trusted_pointer_only && capture.is_err() {
                return;
            }
            let mut state = control.borrow_mut();
            state.pointer = Some((event.pointer_id(), event.client_x(), event.client_y()));
            state.door_touch_aim = false;
            if mining_enabled {
                state.mining_serial = state.mining_serial.wrapping_add(1);
                state.mining_contact = Some(state.mining_serial);
            } else if interactive && (!aimed_use_only || event.button() == 2) {
                let action = if event.button() == 0 {
                    FixtureAction::Break
                } else {
                    FixtureAction::Use
                };
                state.click_origin = Some((
                    event.pointer_id(),
                    event.client_x(),
                    event.client_y(),
                    action,
                ));
            }
            event.prevent_default();
        },
    )?;

    let control = controls.clone();
    let target = canvas.clone();
    listen(
        listeners,
        canvas,
        "pointermove",
        move |event: PointerEvent| {
            let door_aim = door_touch_enabled && event.pointer_type() == "touch";
            if trusted_pointer_only && (!event.is_trusted() || (!door_aim && event.pointer_type() != "mouse")) {
                return;
            }
            let mut state = control.borrow_mut();
            if let Some((id, x, y)) = state.pointer {
                if id == event.pointer_id() && state.door_touch_aim == door_aim {
                    if door_aim {
                        if event.buttons() != 1 || !target.has_pointer_capture(id) {
                            state.pointer = None;
                            state.door_touch_aim = false;
                            state.door_touch_delta = [0.0; 2];
                            return;
                        }
                        let (nx, ny) = (event.client_x(), event.client_y());
                        // A fixed per-frame CSS-pixel bound, even if several
                        // trusted moves arrive before the same RAF.
                        let dx = f64::from(nx) - f64::from(x);
                        let dy = f64::from(ny) - f64::from(y);
                        state.door_touch_delta[0] = (state.door_touch_delta[0] + dx).clamp(-96.0, 96.0);
                        state.door_touch_delta[1] = (state.door_touch_delta[1] + dy).clamp(-96.0, 96.0);
                        state.pointer = Some((id, nx, ny));
                        event.prevent_default();
                        return;
                    }
                    if mining_enabled && event.buttons() != 1 {
                        state.pointer = None;
                        state.mining_contact = None;
                        return;
                    }
                    let (new_x, new_y) = (event.client_x(), event.client_y());
                    if scoped_survival_stone {
                        if x.abs_diff(new_x) >= 5 || y.abs_diff(new_y) >= 5 {
                            state.mining_contact = None;
                        }
                        return;
                    }
                    if aimed_use_only || creative_break_fixture {
                        if (creative_break_fixture && (event.buttons() != creative_mask || !target.has_pointer_capture(id)))
                            || (!creative_break_fixture && !matches!(event.buttons(), 1 | 2)) {
                            state.pointer = None;
                            state.click_origin = None;
                            return;
                        }
                        // An actual drag consumes aimed use even if the cursor
                        // returns to its original coordinates before release.
                        if state.click_origin.is_some_and(|(_, start_x, start_y, _)| {
                            let click_button = if creative_break_fixture { creative_mask } else { 2 };
                            event.buttons() != click_button
                                || start_x.abs_diff(new_x) >= 5
                                || start_y.abs_diff(new_y) >= 5
                        }) {
                            state.click_origin = None;
                        }
                    }
                    if !creative_place_fixture {
                        state.input.mouse_delta(
                            f64::from(new_x) - f64::from(x),
                            f64::from(new_y) - f64::from(y),
                        );
                    }
                    state.pointer = Some((id, new_x, new_y));
                }
            }
        },
    )?;

    if interactive {
        listen(listeners, canvas, "contextmenu", move |event: Event| {
            event.prevent_default()
        })?;
    }

    for name in ["pointerup", "pointercancel", "lostpointercapture"] {
        let control = controls.clone();
        let target = canvas.clone();
        let doc = break_document.clone();
        listen(listeners, canvas, name, move |event: PointerEvent| {
            let door_aim = door_touch_enabled && event.pointer_type() == "touch";
            if trusted_pointer_only && (!event.is_trusted() || (!door_aim && event.pointer_type() != "mouse")) {
                return;
            }
            let mut state = control.borrow_mut();
            if state.door_touch_aim == door_aim
                && state.pointer.is_some_and(|(id, _, _)| id == event.pointer_id())
            {
                state.pointer = None;
                state.door_touch_aim = false;
                if door_aim {
                    if name != "pointerup" {
                        state.door_touch_delta = [0.0; 2];
                    }
                    return;
                }
                state.mining_contact = None;
                if let Some((_, x, y, action)) = state.click_origin.take() {
                    if name == "pointerup"
                        && (!aimed_use_only || (event.button() == 2 && event.buttons() == 0))
                        && (!creative_break_fixture || (event.is_primary()
                            && event.button() == creative_button && event.buttons() == 0
                            && target.has_pointer_capture(event.pointer_id())
                            && doc.as_ref().is_some_and(|doc|
                                fixture_canvas_active(doc, &target))))
                        && x.abs_diff(event.client_x()) < 5
                        && y.abs_diff(event.client_y()) < 5
                    {
                        state.action = Some(action);
                    }
                }
            }
        })?;
    }
    Ok(())
}

// Frame diagnostics are single-writer values. Cache the typed fact before
// encoding so stationary samples do not allocate strings or touch the DOM.
fn publish_changed<T: Copy + PartialEq, V: AsRef<str>>(
    canvas: &HtmlCanvasElement,
    name: &str,
    last: &mut Option<T>,
    next: T,
    encode: impl FnOnce(T) -> V,
) {
    if *last != Some(next) && canvas.set_attribute(name, encode(next).as_ref()).is_ok() {
        *last = Some(next);
    }
}

fn bool_attr(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn set_failed(status: &Element, message: &str) {
    let _ = status.set_attribute("data-state", "error");
    status.set_text_content(Some(message));
}

type Frame = Closure<dyn FnMut(f64)>;

#[derive(Default)]
struct DiagnosticNodes(Vec<Element>);
impl Drop for DiagnosticNodes {
    fn drop(&mut self) {
        for node in &self.0 {
            node.remove();
        }
    }
}


#[derive(Clone, Copy)]
struct SandboxDraw {
    camera: Camera,
    epoch: u64,
    scene: SceneRevisions,
}

impl SandboxDraw {
    fn matches(self, other: Self) -> bool {
        self.epoch == other.epoch && self.scene == other.scene
            && crate::sandbox_surface::same_camera(self.camera, other.camera)
    }
}

#[derive(Clone, Copy)]
struct SandboxGesture {
    id: i32,
    button: i16,
    start: [i32; 2],
    previous: [i32; 2],
    started_ms: f64,
    serial: u64,
    draw: SandboxDraw,
}

#[derive(Default)]
struct SandboxControls {
    keys: Input,
    serial: u64,
    delta: [f64; 2],
    contact: Option<SandboxGesture>,
    click: Option<(FixtureAction, SandboxDraw)>,
    drawn: Option<SandboxDraw>,
}

fn sandbox_visible(window: &web_sys::Window, canvas: &HtmlCanvasElement) -> bool {
    let bounds = canvas.get_bounding_client_rect();
    let width = window.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
    let height = window.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
    canvas.is_connected() && bounds.width() >= 120.0 && bounds.height() >= 67.0
        && bounds.left() < width && bounds.top() < height
        && bounds.right() > 0.0 && bounds.bottom() > 0.0
}

fn cancel_sandbox_input(
    canvas: &HtmlCanvasElement,
    input: &RefCell<SandboxControls>,
    state: &RefCell<LiveTerrain>,
) {
    let pointer = {
        let mut control = input.borrow_mut();
        control.keys.clear();
        control.delta = [0.0; 2];
        control.click = None;
        control.drawn = None;
        control.contact.take().map(|contact| contact.id)
    };
    if let Some(id) = pointer.filter(|&id| canvas.has_pointer_capture(id)) {
        let _ = canvas.release_pointer_capture(id);
    }
    let mut world = state.borrow_mut();
    if let Some(surface) = world.sandbox.as_mut() { surface.clear_click(); }
    if let Some(surface) = world.survival_sandbox.as_mut() { surface.release_contact(); }
}

fn sandbox_event_ready(
    window: &web_sys::Window,
    document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    state: &RefCell<LiveTerrain>,
    draw: SandboxDraw,
) -> bool {
    if !fixture_canvas_active(document, canvas) || !sandbox_visible(window, canvas) {
        return false;
    }
    let world = state.borrow();
    world.connected && world.motion_anchor_ready && !world.bundle_open
        && world.correction.is_none() && world.motion_epoch == draw.epoch
        && world.scene_stamp == draw.scene
        && (world.sandbox.as_ref().is_some_and(|scope| scope.motion_ready())
                    || world.survival_sandbox.as_ref().is_some_and(|scope| scope.motion_ready()))
}

fn attach_sandbox_controls(
    window: &web_sys::Window,
    document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    state: &Rc<RefCell<LiveTerrain>>,
    listeners: &mut Vec<EventListener>,
) -> Result<Rc<RefCell<SandboxControls>>, JsValue> {
    let input = Rc::new(RefCell::new(SandboxControls::default()));
    let survival = state.borrow().survival_sandbox.is_some();
    for (name, pressed) in [("keydown", true), ("keyup", false)] {
        let (window, document, target, state, input) =
            (window.clone(), document.clone(), canvas.clone(), state.clone(), input.clone());
        listen(listeners, canvas, name, move |event: KeyboardEvent| {
            let code = event.code();
            if !event.is_trusted() || !matches!(code.as_str(), "KeyW" | "KeyA" | "KeyS" | "KeyD") {
                return;
            }
            if !pressed {
                input.borrow_mut().keys.key(&code, false);
                return;
            }
            let draw = input.borrow().drawn;
            if !draw.is_some_and(|draw| sandbox_event_ready(&window, &document, &target, &state, draw)) {
                cancel_sandbox_input(&target, &input, &state);
                return;
            }
            if event.alt_key() || event.ctrl_key() || event.meta_key() || event.shift_key() {
                return;
            }
            event.prevent_default();
            if !event.repeat() {
                let mut control = input.borrow_mut();
                control.click = None;
                control.keys.key(&code, true);
            }
        })?;
    }
    for name in ["pointerdown", "pointermove", "pointerup", "pointercancel", "lostpointercapture"] {
        let (window, document, target, state, input) =
            (window.clone(), document.clone(), canvas.clone(), state.clone(), input.clone());
        listen(listeners, canvas, name, move |event: PointerEvent| {
            if !event.is_trusted() || !event.is_primary() || event.pointer_type() != "mouse" {
                return;
            }
            let id = event.pointer_id();
            let plain = !(event.alt_key() || event.ctrl_key() || event.meta_key() || event.shift_key());
            let point = [event.client_x(), event.client_y()];
            let time = event.time_stamp();
            let arena = || {
                input.borrow().drawn.is_some_and(|draw|
                    sandbox_event_ready(&window, &document, &target, &state, draw))
            };
            if name == "pointerdown" {
                if !plain || !time.is_finite()
                    || !matches!((event.button(), event.buttons()), (0, 1) | (1, 4) | (2, 2))
                    || (survival && event.button() == 2)
                    || input.borrow().contact.is_some() || !arena()
                {
                    cancel_sandbox_input(&target, &input, &state);
                    return;
                }
                let draw = input.borrow().drawn;
                if let (Some(draw), Ok(())) = (draw, target.set_pointer_capture(id)) {
                    let mut control = input.borrow_mut();
                    control.click = None;
                    let Some(serial) = control.serial.checked_add(1) else { return; };
                    control.serial = serial;
                    control.contact = Some(SandboxGesture {
                        id, button: event.button(), start: point, previous: point, started_ms: time, serial, draw,
                    });
                    event.prevent_default(); // In particular, suppress middle-button autoscroll.
                    event.stop_propagation();
                }
                return;
            }
            let Some(contact) = input.borrow().contact.filter(|contact| contact.id == id) else { return; };
            if matches!(name, "pointercancel" | "lostpointercapture") {
                cancel_sandbox_input(&target, &input, &state);
                return;
            }
            let near = |origin: [i32; 2]| origin[0].abs_diff(point[0]) < 5 && origin[1].abs_diff(point[1]) < 5;
            let mask = match contact.button { 0 => 1, 1 => 4, _ => 2 };
            if !plain || !arena() || !target.has_pointer_capture(id)
                || (if name == "pointermove" { event.buttons() != mask }
                    else { event.button() != contact.button || event.buttons() != 0 })
                || (contact.button != 1 && (!near(contact.start)
                    || !(0.0..=(if survival { 6_000.0 } else { 500.0 })).contains(&(time - contact.started_ms))))
            {
                cancel_sandbox_input(&target, &input, &state);
                return;
            }
            let bounds = target.get_bounding_client_rect();
            if contact.button != 1 && (f64::from(point[0]) < bounds.left() || f64::from(point[0]) > bounds.right()
                || f64::from(point[1]) < bounds.top() || f64::from(point[1]) > bounds.bottom())
            {
                cancel_sandbox_input(&target, &input, &state);
                return;
            }
            let mut control = input.borrow_mut();
            if name == "pointermove" && contact.button == 1 {
                for i in 0..2 {
                    let delta = f64::from(point[i]) - f64::from(contact.previous[i]);
                    control.delta[i] = (control.delta[i] + delta).clamp(-96.0, 96.0);
                }
                if let Some(contact) = &mut control.contact { contact.previous = point; }
            } else if name == "pointerup" {
                control.contact = None;
                // Middle-button movement is view only. A click must remain on
                // the exact last pose and scene seen when its press began.
                if !survival && contact.button != 1 && control.keys.movement() == [0.0, 0.0]
                    && control.drawn.is_some_and(|draw| draw.matches(contact.draw))
                {
                    let action = if contact.button == 0 { FixtureAction::Break } else { FixtureAction::Use };
                    control.click = Some((action, contact.draw));
                }
                drop(control);
                let _ = target.release_pointer_capture(id);
                if survival && contact.button == 0 {
                    if let Some(surface) = state.borrow_mut().survival_sandbox.as_mut() { surface.release_contact(); }
                }
            }
            event.prevent_default();
            event.stop_propagation();
        })?;
    }
    for name in ["contextmenu", "auxclick"] {
        listen(listeners, canvas, name, move |event: Event| {
            event.prevent_default();
        })?;
    }
    for (target, name) in [
        (canvas.clone().unchecked_into::<EventTarget>(), "blur"),
        (window.clone().unchecked_into::<EventTarget>(), "blur"),
        (window.clone().unchecked_into::<EventTarget>(), "pagehide"),
        (document.clone().unchecked_into::<EventTarget>(), "visibilitychange"),
    ] {
        let (document, canvas, state, input) = (document.clone(), canvas.clone(), state.clone(), input.clone());
        listen(listeners, &target, name, move |event: Event| {
            if event.is_trusted() && (name != "visibilitychange" || document.hidden()) {
                cancel_sandbox_input(&canvas, &input, &state);
            }
        })?;
    }
    Ok(input)
}

fn sandbox_hit(world: &LiveTerrain, command: FixtureAction, camera: Camera) -> Option<Hit> {
    use crate::block_registry::{AIR, STONE};
    let scope = world.sandbox.as_ref()?;
    let ActionTarget::Block(hit) = aim_target(world, camera)? else { return None; };
    if !hit.distance.is_finite() || hit.distance <= 0.0 || hit.distance > 4.5
        || scope.raw_at(hit.block) != Some(STONE)
    {
        return None;
    }
    // A clear-looking projected fallback isn't authoritative line of sight.
    let from = camera.position.map(|axis| axis.floor() as i32);
    for cx in from[0].min(hit.block[0]).div_euclid(16)..=from[0].max(hit.block[0]).div_euclid(16) {
        for cz in from[2].min(hit.block[2]).div_euclid(16)..=from[2].max(hit.block[2]).div_euclid(16) {
            if !resident_cell(&world.cache, [cx * 16, from[1], cz * 16])
                || !resident_cell(&world.cache, [cx * 16, hit.block[1], cz * 16])
            {
                return None;
            }
        }
    }
    match command {
        FixtureAction::Break => crate::sandbox_action::in_plot(hit.block).then_some(hit),
        FixtureAction::Use => {
            if hit.face != voxel_target::Face::Up || !scope.has_stone() { return None; }
            let [x, y, z] = hit.block;
            let destination = [x, y.checked_add(1)?, z];
            if !crate::sandbox_action::in_plot(destination) || scope.raw_at(destination) != Some(AIR) {
                return None;
            }
            let result = preflight_placement(
                &world.cache, world.layout?,
                BlockHit { position: BlockPosition { x, y, z }, face: BlockFace::Up,
                    cursor: hit.cursor, inside_block: false, world_border: false },
                Some(crate::inventory_wire::ItemStack { item_id: crate::fixture_placement::STONE_ITEM_ID, count: 1 }),
                camera.position,
            ).ok()?;
            ([result.target.x, result.target.y, result.target.z] == destination).then_some(hit)
        }
    }
}

struct FixtureResources {
    canvas: HtmlCanvasElement,
    controls: Rc<RefCell<Controls>>,
    sandbox: Option<(Rc<RefCell<LiveTerrain>>, Rc<RefCell<SandboxControls>>)>,
    mouse_look: Option<Rc<PreviewLook>>,
    secure_touch_look: Option<Rc<PreviewLook>>,
    preview_jump_diagnostics: Option<(&'static str, &'static str)>,
    audio: Option<(Element, Rc<RefCell<PreviewAudio>>)>,
    system_chat: Option<Rc<RefCell<SystemChatPanel>>>,
    craft_pickup: Option<Rc<CraftPanel>>,
    combined_inventory: Option<Rc<ReadonlyInventoryPanel>>,
    presence: Option<Rc<RefCell<PresencePanel>>>,
    dimension_panel: Option<Rc<RefCell<DimensionPanel>>>,
    vitals_panel: Option<Rc<RefCell<VitalsPanel>>>,
}

struct RunningFrame {
    owner: Rc<()>,
    callback: Rc<Frame>,
    pending: Option<i32>,
    window: web_sys::Window,
    listeners: Vec<EventListener>,
    touch: Option<TouchControls>,
    diagnostics: DiagnosticNodes,
    fixture: Option<FixtureResources>,
}

thread_local! {
    static FRAME: RefCell<Option<RunningFrame>> = const { RefCell::new(None) };
    static RETIRED_DEBUG: RefCell<Option<DiagnosticNodes>> = const { RefCell::new(None) };
}

pub(crate) struct LiveFixtureHandle(Rc<()>);

impl LiveFixtureHandle {
    pub(crate) fn own_system_chat(
        &self,
        panel: SystemChatPanel,
    ) -> Option<Weak<RefCell<SystemChatPanel>>> {
        FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot.as_mut().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let resources = frame.fixture.as_mut()?;
            if resources.system_chat.is_some() {
                return None;
            }
            let panel = Rc::new(RefCell::new(panel));
            let weak = Rc::downgrade(&panel);
            resources.system_chat = Some(panel);
            Some(weak)
        })
    }

    pub(crate) fn own_craft_pickup(&self, panel: CraftPanel) -> Option<Weak<CraftPanel>> {
        FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot.as_mut().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let resources = frame.fixture.as_mut()?;
            if resources.craft_pickup.is_some() {
                return None;
            }
            let panel = Rc::new(panel);
            let weak = Rc::downgrade(&panel);
            resources.craft_pickup = Some(panel);
            Some(weak)
        })
    }

    /// Retire the owned crafting panel without stopping its canvas, frame, or socket.
    pub(crate) fn retire_craft_pickup(&self) {
        let mounted = FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot.as_mut().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let resources = frame.fixture.as_mut()?;
            let panel = resources.craft_pickup.take()?;
            Some((panel, resources.canvas.clone(), resources.controls.clone()))
        });
        if let Some((panel, canvas, controls)) = mounted {
            let pointer = controls.borrow().pointer.map(|(id, _, _)| id);
            clear_fixture_controls(&controls);
            // DOM operations can fire events synchronously; do neither
            // while holding the frame slot or controls borrow.
            if let Some(id) = pointer {
                let _ = canvas.release_pointer_capture(id);
            }
            panel.retire_if_focused(&canvas);
            let _ = canvas.set_attribute("data-fixture-craft-closed", "true");
        }
    }

    pub(crate) fn own_combined_inventory(
        &self,
        panel: ReadonlyInventoryPanel,
    ) -> Option<Weak<ReadonlyInventoryPanel>> {
        FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot.as_mut().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let resources = frame.fixture.as_mut()?;
            if resources.combined_inventory.is_some() {
                return None;
            }
            let panel = Rc::new(panel);
            let weak = Rc::downgrade(&panel);
            resources.combined_inventory = Some(panel);
            Some(weak)
        })
    }

    pub(crate) fn clear_combined_inventory(&self) {
        let retired = FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot.as_mut().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            frame.fixture.as_mut()?.combined_inventory.take()
        });
        drop(retired);
    }

    pub(crate) fn mute_preview_audio(&self) {
        let audio = FRAME.with(|slot| {
            let slot = slot.borrow();
            let frame = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            frame.fixture.as_ref()?.audio.as_ref().cloned()
        });
        if let Some((button, sink)) = audio {
            let _ = sink.borrow_mut().disable();
            let _ = button.set_attribute("disabled", "");
            let _ = button.set_attribute("aria-pressed", "false");
            let _ = button.set_attribute("data-state", "disabled");
            button.set_text_content(Some("Enable preview sound"));
        }
    }

    pub(crate) fn retire_preview_mouse_look(&self) {
        let look = FRAME.with(|slot| {
            let slot = slot.borrow();
            let frame = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            frame.fixture.as_ref()?.mouse_look.clone()
        });
        if let Some(look) = look {
            look.retire();
        }
    }

    pub(crate) fn revoke_secure_touch(&self) {
        let owned = FRAME.with(|slot| {
            let slot = slot.borrow();
            let frame = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let fixture = frame.fixture.as_ref()?;
            let look = fixture.secure_touch_look.clone()?;
            Some((look, frame.touch.as_ref().map(TouchControls::handle)))
        });
        if let Some((look, input)) = owned {
            look.set_enabled(false);
            if let Some(input) = input { input.set_secure_ready(false); }
        }
    }

    pub(crate) fn retire_preview_jump(&self) {
        let owned = FRAME.with(|slot| {
            let slot = slot.borrow();
            let frame = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let resources = frame.fixture.as_ref()?;
            let diagnostics = resources.preview_jump_diagnostics?;
            let input = frame.touch.as_ref().map(TouchControls::handle);
            Some((resources.canvas.clone(), resources.controls.clone(), diagnostics, input))
        });
        if let Some((canvas, controls, diagnostics, input)) = owned {
            if let Some(input) = input {
                input.retire_preview_jump();
            }
            retire_scoped_preview_jump(&canvas, &controls, diagnostics);
        }
    }

    pub(crate) fn retire_preview_presence(&self) {
        let panel = FRAME.with(|slot| {
            let slot = slot.borrow();
            let frame = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            frame.fixture.as_ref()?.presence.clone()
        });
        if let Some(panel) = panel { panel.borrow_mut().retire(); }
    }

    pub(crate) fn clear_preview_status(&self) {
        let panels = FRAME.with(|slot| {
            let slot = slot.borrow();
            let frame = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))?;
            let fixture = frame.fixture.as_ref()?;
            Some((fixture.dimension_panel.clone(), fixture.vitals_panel.clone()))
        });
        if let Some((dimension, vitals)) = panels {
            if let Some(panel) = dimension { panel.borrow_mut().set(None); }
            if let Some(panel) = vitals { panel.borrow_mut().set(Vitals::default()); }
        }
    }

    pub(crate) fn retire_survival_dirt_marker(&self) {
        FRAME.with(|slot| {
            let slot = slot.borrow();
            if let Some(fixture) = slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))
                .and_then(|frame| frame.fixture.as_ref()) {
                let _ = fixture.canvas.set_attribute("data-survival-dirt-stage", crate::scoped_survival_dirt::Stage::Retired.label());
            }
        });
    }

    pub(crate) fn stop(&self) {
        retire_fixture(&self.0);
    }

    pub(crate) fn is_active(&self) -> bool {
        frame_is_current(&self.0)
    }

    pub(crate) fn owns_nonempty_canvas(&self) -> bool {
        FRAME.with(|slot| {
            let slot = slot.borrow();
            slot.as_ref().filter(|frame| Rc::ptr_eq(&frame.owner, &self.0))
                .and_then(|frame| frame.fixture.as_ref())
                .is_some_and(|fixture| fixture.canvas.is_connected()
                    && fixture.canvas.client_width() > 0 && fixture.canvas.client_height() > 0)
        })
    }
}

impl Drop for LiveFixtureHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn frame_is_current(owner: &Rc<()>) -> bool {
    FRAME.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|f| Rc::ptr_eq(&f.owner, owner))
    })
}

fn retire_scoped_preview_jump(canvas: &HtmlCanvasElement, controls: &RefCell<Controls>,
    (enabled, active): (&str, &str))
{
    controls.borrow_mut().preview_jump.retire();
    let _ = canvas.set_attribute(enabled, "false");
    let _ = canvas.set_attribute(active, "false");
}

fn retire_fixture(owner: &Rc<()>) {
    let retired = FRAME.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|f| f.fixture.is_some() && Rc::ptr_eq(&f.owner, owner))
        {
            slot.take()
        } else {
            None
        }
    });
    let Some(mut retired) = retired else {
        return;
    };
    if let Some(id) = retired.pending.take() {
        let _ = retired.window.cancel_animation_frame(id);
    }
    retired.listeners.clear();
    drop(retired.touch.take());
    let fixture = retired.fixture.take().unwrap();
    if let Some((state, input)) = fixture.sandbox.as_ref() {
        cancel_sandbox_input(&fixture.canvas, input, state);
        let _ = fixture.canvas.set_attribute("data-sandbox-input-ready", "false");
        let _ = fixture.canvas.set_attribute("data-sandbox-state", "retired");
        let _ = fixture.canvas.set_attribute("data-sandbox-action-state", "retired");
    }
    if let Some(panel) = fixture.presence.as_ref() { panel.borrow_mut().retire(); }
    if let Some(panel) = fixture.dimension_panel.as_ref() { panel.borrow_mut().set(None); }
    if let Some(panel) = fixture.vitals_panel.as_ref() { panel.borrow_mut().set(Vitals::default()); }
    if let Some(diagnostics) = fixture.preview_jump_diagnostics {
        retire_scoped_preview_jump(&fixture.canvas, &fixture.controls, diagnostics);
    }
    let _ = fixture.canvas.remove_attribute("data-secure-profile-chunk");
    let controls = std::mem::take(&mut *fixture.controls.borrow_mut());
    let _ = fixture
        .canvas
        .set_attribute("data-fixture-render-active", "false");
    let _ = fixture.canvas.remove_attribute("data-fixture-craft-closed");
    let _ = fixture.canvas.remove_attribute("data-entity-pickup-id");
    let _ = fixture.canvas.remove_attribute("data-entity-head-yaw");
    let _ = fixture.canvas.remove_attribute(FIXTURE_INPUT_MASK);
    let _ = fixture.canvas.remove_attribute("data-preview-stance");
    if fixture.canvas.has_attribute("data-touch-active") {
        let _ = fixture.canvas.set_attribute("data-touch-active", "false");
    }
    if let Some(look) = fixture.mouse_look {
        look.retire();
    }
    if let Some((button, sink)) = fixture.audio {
        let _ = sink.borrow_mut().disable();
        let _ = button.set_attribute("disabled", "");
        let _ = button.set_attribute("data-state", "disabled");
        button.set_text_content(Some("Enable preview sound"));
        if button.has_attribute("aria-pressed") {
            let _ = button.set_attribute("aria-pressed", "false");
            if let Some(parent) = button.parent_node() {
                let _ = parent.remove_child(&button);
            }
        }
    }
    RETIRED_DEBUG.with(|debug| {
        *debug.borrow_mut() = Some(std::mem::take(&mut retired.diagnostics));
    });
    // A fixture send hook can settle synchronously from inside this very frame.
    // Keep that callable alive until JS unwinds it, but never schedule it again.
    let callback = std::panic::AssertUnwindSafe(retired.callback.clone());
    let release = Closure::once_into_js(move || drop(callback));
    retired.window.queue_microtask(release.unchecked_ref());
    if let Some((id, _, _)) = controls.pointer {
        let _ = fixture.canvas.release_pointer_capture(id);
    }
}

pub(crate) struct LiveTerrain {
    pub cache: TerrainCache,
    pub layout: Option<DimensionLayout>,
    pub lighting: Option<LightCache>,
    pub hotbar: HotbarSnapshot,
    pub player_status: StatusSnapshot,
    pub preview_audio_retired: bool,
    pub(crate) preview_names: Option<Vec<(i32, String)>>,
    pub(crate) preview_dimension_loaded: Option<(u64, PreviewDimension)>,
    pub(crate) preview_loaded_epoch: Option<u64>,
    pub(crate) survival_dirt_stage: Option<crate::scoped_survival_dirt::Stage>,
    pub(crate) survival_dirt_promotable: bool,
    pub(crate) survival_dirt_loaded_epoch: Option<u64>,
    pub(crate) preview_vitals: Vitals,
    pub sounds: Vec<SoundCue>,
    pub connected: bool,
    pub bundle_open: bool,
    pub entities: Vec<EntitySnapshot>,
    pub visual_entities: Option<EntityVisual>,
    pub visual_update_ms: f64,
    pub pickup_probe: bool,
    pub pickup_rendered: bool,
    pub hurt_flash: Option<EntityHurtFlash>,
    pub hurt_update_ms: f64,
    pub scene_stamp: SceneRevisions,
    pub revision: u64,
    pub correction: Option<Camera>,
    pub motion_anchor_ready: bool,
    pub motion_epoch: u64,
    pub player_load_request: Option<PlayerLoadRequest>,
    pub mining_hand: Option<FixtureMiningHand>,
    pub mining_continuation: bool,
    pub mining_attempt_interrupted: bool,
    pub door_open_proof: Option<BlockPosition>,
    pub door_rendered_open: Option<BlockPosition>,
    pub hotbar_travel_ready: bool,
    pub creative_break_open_ready: bool,
    pub creative_break_open_drawn: bool,
    pub(crate) readonly_observer_drawn_at: Option<(u64, f64)>,
    pub(crate) secure_profile_view: bool,
    pub(crate) secure_passive_readbacks: bool,
    pub(crate) secure_craft_touch_view: bool,
    pub(crate) secure_creative_view: bool,
    pub(crate) secure_profile_epoch: Option<u64>,
    pub(crate) craft_lifetime_drawn_scene: Option<(u64, SceneRevisions)>,
    pub(crate) creative_roundtrip: Option<creative_roundtrip::Surface>,
    pub(crate) sandbox: Option<crate::sandbox_surface::SandboxSurface>,
    pub(crate) survival_sandbox: Option<crate::survival_sandbox_surface::Surface>,
}

#[path = "browser_roundtrip.rs"]
mod roundtrip_browser;

pub(crate) fn creative_roundtrip_view(world: &LiveTerrain, correction: u64) -> creative_roundtrip::View {
    roundtrip_browser::authority_view(world, correction)
}

#[derive(Clone, Copy)]
pub(crate) enum FixtureAction {
    Break,
    Use,
}

type SelectionHook = Box<dyn FnMut(u8)>;
pub(crate) enum ActionTarget {
    Block(Hit),
    Entity(EntityHit),
}
type ActionHook = Box<dyn FnMut(ActionTarget, FixtureAction)>;
type MotionHook = Box<dyn FnMut(f64, Camera, bool, bool, bool, bool, bool)>;
pub(crate) type PlayerLoadHook = Box<dyn FnMut(PlayerLoadRequest)>;
pub(crate) type MiningHook = Box<dyn FnMut(Hit, DigAction) -> bool>;

enum TerrainPreview {
    Captured(World),
    Live {
        state: Rc<RefCell<LiveTerrain>>,
        motion: MotionHook,
        vertical: Option<FixtureVertical>,
        touch_enabled: bool,
        placement_enabled: bool,
        action: ActionHook,
        select: SelectionHook,
        input_intent: Option<InputIntentHook>,
        player_load: PlayerLoadHook,
        mining: Option<MiningHook>,
        craft_table_use: bool,
        oak_door_use: bool,
        half_step_enabled: bool,
        stair_ascent_enabled: bool,
        creative_break_fixture: bool,
        creative_place_fixture: bool,
        readonly_direct_observer: bool,
        preview_look_kind: Option<PreviewLookKind>,
        scoped_survival_hotbar: bool,
        scoped_survival_stone: bool,
        scoped_survival_dirt: bool,
        initial_compiled_scene: (u64, SceneRevisions),
    },
}

type BrowserMesh = LiveMeshCache<(u64, u64)>;

struct NetworkPreview {
    source: TerrainPreview,
    vertices: Vec<f32>,
    mesh_cache: Option<(BrowserMesh, scene::ColumnMeshCache)>,
    camera: Camera,
}

pub(crate) fn camera_from_spawn(spawn: [f64; 3], yaw: f32, pitch: f32) -> Result<Camera, JsValue> {
    if spawn
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 1_000_000.0)
        || !yaw.is_finite()
        || !pitch.is_finite()
    {
        return Err(err("Network fixture spawn is outside preview bounds."));
    }
    Ok(Camera {
        position: [
            spawn[0] as f32,
            spawn[1] as f32 + EYE_HEIGHT,
            spawn[2] as f32,
        ],
        yaw: std::f32::consts::PI + yaw.to_radians(),
        pitch: -pitch.to_radians(),
    })
}

fn resident_cell(cache: &TerrainCache, [x, y, z]: [i32; 3]) -> bool {
    cache
        .column([x.div_euclid(16), z.div_euclid(16)])
        .is_some_and(|column| {
            let section = y.div_euclid(16);
            section >= column.first_section_y
                && section < column.first_section_y + column.section_count as i32
        })
}

fn submitted_entities(entities: &[EntitySnapshot]) -> impl Iterator<Item = &EntitySnapshot> {
    entities
        .iter()
        .filter(|entity| {
            entity
                .position
                .iter()
                .all(|p| p.abs() <= MAX_PROXY_COORDINATE)
        })
        .take(MAX_ENTITY_PROXIES)
}

pub(crate) fn entity_proxy_is_submitted(entities: &[EntitySnapshot], id: i32) -> bool {
    submitted_entities(entities).any(|entity| entity.id == id && entity_type(entity.kind).is_some())
}

fn live_entity_vertices(
    entities: &[EntitySnapshot],
    hurt_id: Option<i32>,
    visual: Option<&EntityVisual>,
) -> Result<(Vec<f32>, Option<i32>, Option<f32>), JsValue> {
    let mut hurt_index = None;
    let mut head_angles = [None; MAX_ENTITY_PROXIES];
    let mut first_head = None;
    let proxies: Vec<_> = submitted_entities(entities)
        .enumerate()
        .map(|(index, entity)| {
            let kind = entity_type(entity.kind);
            if hurt_id == Some(entity.id) && kind.is_some() {
                hurt_index = Some(index);
            }
            if let Some(angle) = visual.and_then(|view| view.head_yaw(entity.id)) {
                head_angles[index] = Some(angle);
                first_head.get_or_insert(angle);
            }
            EntityProxy {
                kind: match kind {
                    Some(EntityKind::Player) => ProxyKind::Player,
                    Some(EntityKind::Pig | EntityKind::Cow) => ProxyKind::Pig,
                    Some(EntityKind::Item) => ProxyKind::Item,
                    _ => ProxyKind::Other,
                },
                position: entity.position,
                yaw: entity.yaw,
                pitch: entity.pitch,
            }
        })
        .collect();
    entity_vertices_with_hurt_and_head(&proxies, hurt_index, |index| head_angles[index])
        .map(|vertices| (vertices, hurt_index.and(hurt_id), first_head))
        .map_err(|e| err(&format!("invalid entity projection: {e:?}")))
}

fn mining_target(
    live: &LiveTerrain, camera: Camera, view: Camera, stance: PlayerStance,
) -> Option<(Hit, u32)> {
    let ActionTarget::Block(hit) = aim_target(live, view)? else { return None; };
    if hit.distance > 4.5 || !resident_cell(&live.cache, hit.block) {
        return None;
    }
    let world = live.cache.world();
    let [x, y, z] = hit.block;
    let material = world.block(x, y, z);
    if material != PreviewMaterial::Soil as u32 && material != PreviewMaterial::Stone as u32 {
        return None;
    }
    let support = voxel_collision::move_vertical_stance(world, camera.position, -0.001, stance,
        |cell| resident_cell(&live.cache, cell));
    if support.contact != voxel_collision::VerticalContact::Floor {
        return None;
    }
    // The timer is scoped to dry movement. Unknown cells are not proof of air.
    for sample_y in [camera.position[1] - EYE_HEIGHT + 0.01, view.position[1]] {
        let cell = [view.position[0].floor() as i32, sample_y.floor() as i32, view.position[2].floor() as i32];
        if !resident_cell(&live.cache, cell) || world.block(cell[0], cell[1], cell[2]) != 0 {
            return None;
        }
    }
    Some((hit, material))
}

pub(crate) fn verified_crafting_table_state(live: &LiveTerrain, hit: Hit) -> Option<u32> {
    let [x, y, z] = hit.block;
    (live.connected
        && live.motion_anchor_ready
        && !live.bundle_open
        && hit.distance > 0.0
        && hit.distance <= 4.5
        && resident_cell(&live.cache, hit.block)
        && live.cache.world().block(x, y, z) == FullTerrainMaterial::CraftingTable.world_state())
        .then_some(CRAFTING_TABLE_STATE)
}

pub(crate) fn verified_oak_door_pair(live: &LiveTerrain, hit: Hit) -> Option<ClosedOakDoorPair> {
    if !live.connected || !live.motion_anchor_ready || live.bundle_open
        || !(hit.distance > 0.0 && hit.distance <= 4.5)
    {
        return None;
    }
    closed_oak_door_pair(hit.block, |cell| known_door_cell(live, cell))
}

fn known_door_cell(live: &LiveTerrain, [x, y, z]: [i32; 3]) -> Option<u32> {
    resident_cell(&live.cache, [x, y, z]).then(|| live.cache.world().block(x, y, z))
}

fn oak_door_target(live: &LiveTerrain, view: Camera) -> Option<Hit> {
    let ActionTarget::Block(hit) = aim_target(live, view)? else { return None; };
    verified_oak_door_pair(live, hit)?;
    // Unknown columns are not proof of a clear line of sight. Conservatively
    // cover every column the bounded ray's envelope could enter.
    let [x0, y0, z0] = view.position.map(|axis| axis.floor() as i32);
    let [x1, y1, z1] = hit.block;
    for cx in x0.min(x1).div_euclid(16)..=x0.max(x1).div_euclid(16) {
        for cz in z0.min(z1).div_euclid(16)..=z0.max(z1).div_euclid(16) {
            if !resident_cell(&live.cache, [cx * 16, y0, cz * 16])
                || !resident_cell(&live.cache, [cx * 16, y1, cz * 16])
            {
                return None;
            }
        }
    }
    Some(hit)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DoorRenderKey {
    epoch: u64,
    terrain: u64,
    light: u64,
    lower: BlockPosition,
}

fn door_render_key(live: &LiveTerrain) -> Option<DoorRenderKey> {
    if !live.connected || !live.motion_anchor_ready || live.bundle_open {
        return None;
    }
    let lower = live.door_open_proof?;
    let upper_y = lower.y.checked_add(1)?;
    if known_door_cell(live, [lower.x, lower.y, lower.z]) != Some(OAK_DOOR_LOWER_OPEN)
        || known_door_cell(live, [lower.x, upper_y, lower.z]) != Some(OAK_DOOR_UPPER_OPEN)
    {
        return None;
    }
    Some(DoorRenderKey {
        epoch: live.motion_epoch,
        terrain: live.scene_stamp.terrain,
        light: live.scene_stamp.light,
        lower,
    })
}

fn craft_table_target(live: &LiveTerrain, view: Camera) -> Option<Hit> {
    let ActionTarget::Block(hit) = aim_target(live, view)? else { return None; };
    verified_crafting_table_state(live, hit)?;
    Some(hit)
}

fn aim_target(world: &LiveTerrain, camera: Camera) -> Option<ActionTarget> {
    if !world.connected || !world.motion_anchor_ready {
        return None;
    }
    let block = voxel_target::target(world.cache.world(), camera.position, camera.forward(), 5.0);
    let entity = entity_target::nearest(
        camera.position,
        camera.forward(),
        block.map_or(5.0, |hit| hit.distance),
        world.entities.iter().filter_map(|entity| {
            let bounds = entity_type(entity.kind)?.default_dimensions()?;
            Some(TargetBounds {
                id: entity.id,
                origin: entity.position,
                width: f64::from(bounds.width),
                height: f64::from(bounds.height),
            })
        }),
    );
    if let Some(hit) =
        entity.filter(|hit| block.is_none_or(|block| hit.distance < f64::from(block.distance)))
    {
        Some(ActionTarget::Entity(hit))
    } else {
        block.map(ActionTarget::Block)
    }
}

fn placement_target(scene: &LiveTerrain, camera: Camera) -> Option<(Hit, [i32; 3])> {
    if !scene.connected || scene.bundle_open {
        return None;
    }
    let ActionTarget::Block(hit) = aim_target(scene, camera)? else {
        return None;
    };
    let [x, y, z] = hit.block;
    let face = match hit.face {
        voxel_target::Face::Down => BlockFace::Down,
        voxel_target::Face::Up => BlockFace::Up,
        voxel_target::Face::North => BlockFace::North,
        voxel_target::Face::South => BlockFace::South,
        voxel_target::Face::West => BlockFace::West,
        voxel_target::Face::East => BlockFace::East,
    };
    let placement = preflight_placement(
        &scene.cache,
        scene.layout?,
        BlockHit {
            position: BlockPosition { x, y, z },
            face,
            cursor: hit.cursor,
            inside_block: false,
            world_border: false,
        },
        scene
            .hotbar
            .slots
            .get(scene.hotbar.selected)
            .copied()
            .flatten(),
        camera.position,
    )
    .ok()?;
    Some((
        hit,
        [placement.target.x, placement.target.y, placement.target.z],
    ))
}

fn compose_live_mesh<'a>(
    cache: &'a mut BrowserMesh,
    columns: &mut scene::ColumnMeshCache,
    state: &LiveTerrain,
    entities: &[EntitySnapshot],
    desired_outline: Option<[i32; 3]>,
    hurt_id: Option<i32>,
) -> Result<(&'a [f32], Option<i32>, Option<f32>, LiveTerrainPrefix), JsValue> {
    let (figures, tinted, head_angle) = live_entity_vertices(entities, hurt_id, state.visual_entities.as_ref())?;
    let outline = desired_outline
        .and_then(scene::placement_outline_vertices)
        .unwrap_or_default();
    let stamp = state.scene_stamp;
    let key = (stamp.terrain, stamp.light);
    let new_terrain = if cache.terrain_revision() == Some(key) {
        None
    } else {
        Some(
            columns
                .refresh(
                    stamp.terrain,
                    &state.cache,
                    state.lighting.as_ref(),
                    MAX_LIVE_MESH_FLOATS - figures.len(),
                )
                .ok_or_else(|| err("Live terrain mesh exceeds the display budget."))?,
        )
    };
    let terrain_len = new_terrain
        .as_ref()
        .map_or(cache.terrain_float_count(), Vec::len);
    let outline = if terrain_len + figures.len() + outline.len() <= MAX_LIVE_MESH_FLOATS {
        outline.as_slice()
    } else {
        &[]
    };
    cache
        .compose(
            key,
            || new_terrain.ok_or_else(|| err("missing changed terrain mesh")),
            &[figures.as_slice(), outline],
        )
        .map(|vertices| {
            let prefix = TerrainPrefix { identity: key, floats: terrain_len };
            (vertices, tinted, head_angle, prefix)
        })
        .map_err(|e| err(&format!("invalid live preview mesh: {e:?}")))
}

pub(crate) struct LiveGpuHooks {
    pub draw: js_sys::Function,
    pub upload: js_sys::Function,
}

pub(crate) fn start_live_fixture(
    gpu: Option<LiveGpuHooks>,
    jump_enabled: bool,
    touch_enabled: bool,
    placement_enabled: bool,
    state: Rc<RefCell<LiveTerrain>>,
    camera: Camera,
    motion: MotionHook,
    action: ActionHook,
    select: SelectionHook,
    input_intent: Option<InputIntentHook>,
    player_load: PlayerLoadHook,
    mining: Option<MiningHook>,
    craft_table_use: bool,
    oak_door_use: bool,
    half_step_enabled: bool,
    stair_ascent_enabled: bool,
    creative_break_fixture: bool,
    creative_place_fixture: bool,
    readonly_direct_observer: bool,
    preview_look_kind: Option<PreviewLookKind>,
    scoped_survival_hotbar: bool,
    scoped_survival_stone: bool,
    scoped_survival_dirt: bool,
) -> Result<LiveFixtureHandle, JsValue> {
    // An already-running preview must not upload a second fixture's mesh
    // into the caller's renderer before the normal one-frame-loop guard.
    if FRAME.with(|frame| frame.borrow().is_some()) {
        return Err(err("Terrain preview is already running."));
    }
    let mut mesh_cache = BrowserMesh::default();
    let mut column_cache = scene::ColumnMeshCache::default();
    let initial_compiled_scene = {
        let current = state.borrow();
        compose_live_mesh(
            &mut mesh_cache,
            &mut column_cache,
            &current,
            &current.entities,
            None,
            None,
        )?;
        (current.motion_epoch, current.scene_stamp)
    };
    let renderer = if let Some(LiveGpuHooks { draw, upload }) = gpu {
        let mut renderer = Renderer::WebGpu {
            draw,
            upload: Some(upload),
            count: 0,
        };
        renderer.replace_mesh(mesh_cache.vertices(), None)?;
        Some(renderer)
    } else {
        None
    };
    let owner = Rc::new(());
    start(
        renderer,
        Some(NetworkPreview {
            source: TerrainPreview::Live {
                state,
                motion,
                vertical: jump_enabled.then(FixtureVertical::default),
                touch_enabled,
                placement_enabled,
                action,
                select,
                input_intent,
                player_load,
                mining,
                craft_table_use,
                oak_door_use,
                half_step_enabled,
                stair_ascent_enabled,
                creative_break_fixture,
                creative_place_fixture,
                readonly_direct_observer,
                preview_look_kind,
                scoped_survival_hotbar,
                scoped_survival_stone,
                scoped_survival_dirt,
                initial_compiled_scene,
            },
            vertices: Vec::new(),
            mesh_cache: Some((mesh_cache, column_cache)),
            camera,
        }),
        Some(owner.clone()),
    )?;
    Ok(LiveFixtureHandle(owner))
}

pub(crate) fn start_network_fixture(
    world: World,
    column: [i32; 2],
    min_y: i32,
    section_count: usize,
    spawn: [f64; 3],
    yaw: f32,
    pitch: f32,
) -> Result<(), JsValue> {
    let vertices = scene::network_vertices(&world, None, column, min_y, section_count)
        .filter(|vertices| !vertices.is_empty())
        .ok_or_else(|| err("Network fixture terrain is missing or exceeds preview limits."))?;
    let camera = camera_from_spawn(spawn, yaw, pitch)?;
    start(
        None,
        Some(NetworkPreview {
            source: TerrainPreview::Captured(world),
            vertices,
            mesh_cache: None,
            camera,
        }),
        None,
    )
}

fn start(
    renderer: Option<Renderer>,
    mut preview: Option<NetworkPreview>,
    live_owner: Option<Rc<()>>,
) -> Result<(), JsValue> {
    if FRAME.with(|frame| frame.borrow().is_some()) {
        return Err(err("Terrain preview is already running."));
    }
    let window = web_sys::window().ok_or_else(|| err("No browser window."))?;
    let document = window
        .document()
        .ok_or_else(|| err("No browser document."))?;
    let status = document
        .get_element_by_id("status")
        .ok_or_else(|| err("Missing status element."))?;
    let canvas = document
        .get_element_by_id("game")
        .ok_or_else(|| err("Missing terrain canvas."))?
        .dyn_into::<HtmlCanvasElement>()?;
    let mut renderer = match renderer {
        Some(renderer) => renderer,
        None => {
            let owned;
            let vertices = if let Some(data) = preview.as_ref() {
                data.mesh_cache
                    .as_ref()
                    .map_or(data.vertices.as_slice(), |(cache, _)| cache.vertices())
            } else {
                owned = scene::demo_vertices();
                &owned
            };
            let webgl = WebGlRenderer::new(&canvas, vertices)?;
            if preview.as_ref().is_some_and(|data| data.mesh_cache.is_some())
                && webgl.gl.get_error() != Gl::NO_ERROR
            {
                return Err(err("WebGL2 rejected the initial terrain mesh."));
            }
            Renderer::WebGl(webgl)
        }
    };
    let controls = Rc::new(RefCell::new(Controls::default()));
    let mut listeners = Vec::new();
    let mut diagnostics = DiagnosticNodes::default();
    let interactive = preview
        .as_ref()
        .is_some_and(|p| matches!(p.source, TerrainPreview::Live { .. }));
    let jump_enabled = preview.as_ref().is_some_and(|p| {
        matches!(
            p.source,
            TerrainPreview::Live {
                vertical: Some(_),
                ..
            }
        )
    });
    let input_intent = preview.as_mut().and_then(|data| match &mut data.source {
        TerrainPreview::Live { input_intent, .. } => input_intent.take(),
        _ => None,
    });
    let input_intent = input_intent.map(|hook| Rc::new(RefCell::new(hook)));
    let intent_enabled = input_intent.is_some();
    // Only the distinct crouch loopback probe opts into both keyboard intent
    // and verified synthetic vertical collision. Legacy probes stay unchanged.
    let crouch_enabled = intent_enabled && jump_enabled;
    let mining_enabled = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { mining: Some(_), state, .. }
            if state.borrow().survival_sandbox.is_none()));
    let door_use_enabled = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { oak_door_use: true, .. }));
    let craft_table_enabled = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { craft_table_use: true, .. }));
    let aimed_use_only = door_use_enabled || craft_table_enabled;
    let touch_enabled = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { touch_enabled: true, .. }));
    let door_touch_enabled = door_use_enabled && touch_enabled;
    let creative_break_fixture = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { creative_break_fixture: true, .. }));
    let creative_place_fixture = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { creative_place_fixture: true, .. }));
    let readonly_direct_observer = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { readonly_direct_observer: true, .. }));
    let secure_navigation = readonly_direct_observer && preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { state, .. } if state.borrow().secure_profile_view));
    let preview_look_kind = preview.as_ref().and_then(|p| match &p.source {
        TerrainPreview::Live { preview_look_kind, .. } => *preview_look_kind,
        _ => None,
    });
    let readonly_preview_touch = preview_look_kind == Some(PreviewLookKind::Touch);
    let secure_preview_touch = secure_navigation && readonly_preview_touch;
    let media = |query| window.match_media(query).ok().flatten().is_some_and(|value| value.matches());
    let desktop_preview_jump = jump_enabled && !secure_navigation && preview_look_kind == Some(PreviewLookKind::Mouse)
        && window.navigator().max_touch_points() == 0
        && media("(hover: hover) and (pointer: fine)") && !media("(any-pointer: coarse)");
    let touch_preview_jump = jump_enabled && readonly_preview_touch && !secure_navigation;
    let preview_jump_diagnostics = if desktop_preview_jump {
        Some(("data-desktop-jump-enabled", "data-desktop-jump-active"))
    } else if touch_preview_jump {
        Some(("data-touch-jump-enabled", "data-touch-jump-active"))
    } else {
        None
    };
    let scoped_survival_hotbar = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { scoped_survival_hotbar: true, .. }));
    let scoped_survival_dirt = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { scoped_survival_dirt: true, .. }));
    let scoped_survival_stone = preview.as_ref().is_some_and(|p|
        matches!(&p.source, TerrainPreview::Live { scoped_survival_stone: true, .. }));
    if (scoped_survival_stone && (!mining_enabled || readonly_direct_observer || creative_break_fixture))
        || ((preview_look_kind.is_some() || scoped_survival_hotbar) && !readonly_direct_observer)
        || (preview_look_kind.is_some() && scoped_survival_hotbar) || (creative_place_fixture && !creative_break_fixture)
        || (readonly_direct_observer && (touch_enabled || intent_enabled || mining_enabled
            || aimed_use_only || creative_break_fixture))
    {
        return Err(err("Invalid read-only Direct input configuration."));
    }
    let roundtrip = preview.as_ref().and_then(|preview| match &preview.source {
        TerrainPreview::Live { state, .. } if state.borrow().creative_roundtrip.is_some() => Some(state.clone()),
        _ => None,
    });
    let sandbox_state = preview.as_ref().and_then(|preview| match &preview.source {
        TerrainPreview::Live { state, .. } if {
            let state = state.borrow();
            state.sandbox.is_some() || state.survival_sandbox.is_some()
        } => Some(state.clone()),
        _ => None,
    });
    if sandbox_state.is_some() && (live_owner.is_none() || !jump_enabled || roundtrip.is_some()
        || readonly_direct_observer || preview_look_kind.is_some() || touch_enabled || mining_enabled
        || intent_enabled || aimed_use_only || creative_break_fixture || scoped_survival_stone)
    {
        return Err(err("Invalid local Sandbox input configuration."));
    }
    let sandbox = if let Some(state) = sandbox_state {
        Some((state.clone(), attach_sandbox_controls(&window, &document, &canvas, &state, &mut listeners)?))
    } else {
        if let Some(state) = roundtrip.as_ref() {
            roundtrip_browser::attach(&window, &canvas, &controls, state, &mut listeners)?;
        } else {
            attach_controls(
                &window, &canvas, &controls, interactive, jump_enabled, mining_enabled, aimed_use_only,
                door_touch_enabled, creative_break_fixture, creative_place_fixture, readonly_direct_observer,
                secure_navigation, desktop_preview_jump, scoped_survival_hotbar, scoped_survival_stone, scoped_survival_dirt, input_intent.clone(), &mut listeners,
            )?;
        }
        None
    };

    let secure_creative_touch = sandbox.as_ref().is_some_and(|(state, _)| {
        state.borrow().secure_creative_view
            && window.navigator().max_touch_points() > 0
            && media("(any-pointer: coarse)")
    });
    let secure_craft_touch = craft_table_enabled && window.navigator().max_touch_points() > 0
        && media("(any-pointer: coarse)") && preview.as_ref().is_some_and(|p|
            matches!(&p.source, TerrainPreview::Live { state, .. } if state.borrow().secure_craft_touch_view));
    let touch_controls = if secure_craft_touch {
        let mount = document.get_element_by_id("local-secure-craft-touch")
            .ok_or_else(|| err("Missing owned secure craft touch mount."))?;
        let owned = TouchControls::mount_secure_craft_use(&mount, &canvas)?;
        mount.remove_attribute("hidden")?;
        Some(owned)
    } else if secure_creative_touch {
        let mount = document.get_element_by_id("local-secure-sandbox-touch")
            .ok_or_else(|| err("Missing secure Creative movement mount."))?;
        let control = TouchControls::mount_secure_creative_movement(&mount, &canvas)?;
        mount.remove_attribute("hidden")?;
        Some(control)
    } else if secure_preview_touch {
        let parent = document.get_element_by_id("local-secure-profile-touch")
            .ok_or_else(|| err("Missing Secure Profile touch controls container."))?;
        Some(TouchControls::mount_secure_readonly_profile(&parent, &canvas)?)
    } else if readonly_preview_touch {
        let parent = document.get_element_by_id("local-preview-touch")
            .ok_or_else(|| err("Missing Local Preview touch controls container."))?;
        Some(TouchControls::mount_readonly_preview(&parent)?)
    } else if door_touch_enabled {
        let parent = document.get_element_by_id("local-door-touch")
            .ok_or_else(|| err("Missing Local Door touch controls container."))?;
        Some(TouchControls::mount_door(&parent)?)
    } else if touch_enabled {
        let body = document
            .body()
            .ok_or_else(|| err("Missing document body for touch controls."))?;
        Some(TouchControls::mount(&body)?)
    } else {
        None
    };
    let touch_input = touch_controls.as_ref().map(TouchControls::handle);
    let preview_look = preview_look_kind.or(secure_creative_touch.then_some(PreviewLookKind::Touch))
        .map(|kind| PreviewLook::mount(&canvas, kind).map(Rc::new))
        .transpose()?;
    let mut live_mesh_cache = preview.as_mut().and_then(|p| p.mesh_cache.take());
    let mut terrain_mesh_builds = u64::from(live_mesh_cache.is_some());
    let mut last_reported_remesh = None;
    let preview_demo = preview.is_none();
    let (mut terrain, mut camera) = match preview {
        Some(preview) => (Some(preview.source), preview.camera),
        None => (
            None,
            Camera {
                position: [11.0, 9.0, 18.0],
                yaw: -0.55,
                pitch: -0.30,
            },
        ),
    };
    let preview_has_own_inventory =
        readonly_preview_page_inventory(&document, readonly_direct_observer);
    let hotbar = if interactive && !preview_has_own_inventory {
        let bar = document.create_element("output")?;
        bar.set_id("fixture-hotbar");
        bar.set_attribute("aria-label", "Fixture hotbar")?;
        canvas.after_with_node_1(&bar)?;
        diagnostics.0.push(bar.clone());
        Some(bar)
    } else {
        None
    };
    let stats = if interactive {
        let output = document.create_element("output")?;
        output.set_id("fixture-player-status");
        output.set_attribute("aria-label", "Fixture player status")?;
        canvas.before_with_node_1(&output)?;
        diagnostics.0.push(output.clone());
        Some(output)
    } else {
        None
    };
    let scoped_preview_audio = readonly_direct_observer && document.get_element_by_id("local-preview-status").is_some();
    let audio = if let Some(TerrainPreview::Live { state, .. }) = &terrain {
        let button = document.create_element("button")?;
        button.set_id("fixture-audio");
        if scoped_preview_audio {
            button.set_attribute("type", "button")?;
            button.set_attribute("aria-pressed", "false")?;
            button.set_attribute("disabled", "")?;
        }
        button.set_text_content(Some("Enable preview sound"));
        button.set_attribute("data-state", "disabled")?;
        button.set_attribute("data-played", "0")?;
        button.set_attribute("data-discarded", "0")?;
        canvas.after_with_node_1(&button)?;
        diagnostics.0.push(button.clone());
        let sink = Rc::new(RefCell::new(PreviewAudio::default()));
        let sink_for_click = Rc::clone(&sink);
        let state = Rc::clone(state);
        let feedback = button.clone();
        listen(
            &mut listeners,
            button.as_ref(),
            "click",
            move |event: Event| {
                if scoped_preview_audio {
                    if !event.is_trusted() {
                        return;
                    }
                    let mut world = state.borrow_mut();
                    if !world.connected || !world.motion_anchor_ready || world.bundle_open
                        || world.preview_audio_retired
                        || world.readonly_observer_drawn_at.is_none_or(|(epoch, _)| epoch != world.motion_epoch)
                    {
                        return;
                    }
                    // Cues from the previous consent state are never replayed.
                    world.sounds.clear();
                }
                let mut audio = sink_for_click.borrow_mut();
                if !state.borrow().connected {
                    let _ = feedback.set_attribute("data-state", "disabled");
                    return;
                }
                if audio.state() == AudioState::Ready {
                    let _ = audio.disable();
                    if scoped_preview_audio {
                        let _ = feedback.set_attribute("aria-pressed", "false");
                    }
                } else if audio.enable_from_gesture(&event).is_err() {
                    let _ = feedback.set_attribute("data-state", "locked");
                }
            },
        )?;
        Some((button, sink))
    } else {
        None
    };
    let mut played = 0_u32;
    let mut discarded = 0_u32;
    let mut last_stats = None;
    let mut last_hotbar = None;
    let mut blocked = false;
    let mut grounded = None;
    let mut stance = PlayerStance::Standing;
    let mut last_stance = None;
    let mut last_motion_epoch = match &terrain {
        Some(TerrainPreview::Live { state, .. }) => state.borrow().motion_epoch,
        _ => 0,
    };
    let mut past_destination = None;
    let (mut applied_motion_epoch, mut applied_scene) = match &terrain {
        Some(TerrainPreview::Live { initial_compiled_scene: (epoch, stamp), .. }) =>
            (*epoch, Some(*stamp)),
        _ => (0, None),
    };
    let mut reported_player_load = None;
    let mut drawn_door = None;
    let mut door_controls_released = None;
    let presence = match &terrain {
        Some(TerrainPreview::Live { state, .. }) if state.borrow().preview_names.is_some()
            && readonly_direct_observer => document.get_element_by_id("local-preview-players")
                .and_then(|section| PresencePanel::mount(&document, section)).map(|p| Rc::new(RefCell::new(p))),
        _ => None,
    };
    let passive_readbacks = readonly_direct_observer && matches!(&terrain,
        Some(TerrainPreview::Live { state, .. }) if {
            let world = state.borrow();
            world.preview_names.is_some() || world.secure_passive_readbacks
        });
    let dimension_panel = passive_readbacks.then(|| document.get_element_by_id("local-preview-dimension")
        .map(|element| Rc::new(RefCell::new(DimensionPanel::new(element))))).flatten();
    let vitals_panel = passive_readbacks.then(|| VitalsPanel::mount(&document)
        .map(|panel| Rc::new(RefCell::new(panel)))).flatten();
    let mut submitted_presence = Vec::new();
    let mut drawn_presence: Option<(u64, SceneRevisions, Vec<i32>)> = None;
    let mut last_survival_dirt_stage = None;
    let mut rendered_lead_x = None;
    let mut last_hurt_requested: Option<EntityLifetime> = None;
    let mut rendered_hurt_id = None;
    let mut rendered_pickup_id = None;
    let mut rendered_head_yaw = None;
    let mut last_head_yaw = None;
    let mut hotbar_motion_armed = false;
    let mut motion_was_held = false;
    let mut revision = match &terrain {
        Some(TerrainPreview::Live { state, .. }) => state.borrow().revision,
        _ => 0,
    };
    let mut last_time = None::<f64>;
    let mut mining_hold: Option<MiningHold> = None;
    let mut consumed_contact = None;
    let mut demo_adaptive = preview_demo.then(|| crate::adaptive_resolution::AdaptiveResolution::new(
        DEMO_RESOLUTION.with(Cell::get).adaptive));
    let mut demo_fps = if preview_demo {
        document.get_element_by_id("radio-fps-hud").and_then(crate::browser_fps::DemoFps::mount)
    } else { None };
    let mut frame_index = 0_u64;
    let mut last_touch_active = None;
    let mut last_preview_look_enabled = None;
    let mut last_preview_look_active = None;
    let mut last_preview_jump_enabled = None;
    let mut last_preview_jump_active = None;
    let mut last_bundle_open = None;
    let mut last_diagnostic_revision = None;
    let mut last_diagnostic_mesh_builds = None;
    let mut last_authoritative_lead_x = None;
    let mut last_diagnostic_rendered_x = None;
    let mut last_diagnostic_entity_count = None;
    let mut last_diagnostic_vertex_count = None;
    let mut last_diagnostic_collision = None;
    let mut secure_drawn_column = None;
    let mut last_secure_column = None;
    let mounted_canvas = canvas.clone();
    let fixture = live_owner.as_ref().map(|_| FixtureResources {
        system_chat: None,
        craft_pickup: None,
        combined_inventory: None,
        presence: presence.clone(),
        dimension_panel: dimension_panel.clone(),
        vitals_panel: vitals_panel.clone(),
        canvas: canvas.clone(),
        controls: Rc::clone(&controls),
        sandbox: sandbox.clone(),
        mouse_look: preview_look.as_ref().filter(|look| look.kind() == PreviewLookKind::Mouse).cloned(),
        secure_touch_look: preview_look.as_ref().filter(|_| secure_preview_touch || secure_creative_touch).cloned(),
        preview_jump_diagnostics,
        audio: audio.clone(),
    });
    let owner = live_owner.unwrap_or_else(|| Rc::new(()));
    let frame_owner = owner.clone();
    let browser = window.clone();
    let callback = Frame::new(move |timestamp| {
        let Some(active_callback) = FRAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            let frame = slot
                .as_mut()
                .filter(|f| Rc::ptr_eq(&f.owner, &frame_owner))?;
            frame.pending = None;
            Some(frame.callback.clone())
        }) else {
            return;
        };
        let mut elapsed_ms = last_time
            .replace(timestamp)
            .map_or(0.0, |last| timestamp - last);
        let mut refreshed = false;
        let mut motion_ready = true;
        let mut needed_door_draw = None;
        let mut release_door_controls = false;
        if let Some(TerrainPreview::Live { state, oak_door_use: true, .. }) = &terrain {
            let mut live = state.borrow_mut();
            let key = door_render_key(&live);
            if key != drawn_door || live.door_rendered_open != key.map(|proof| proof.lower) {
                live.door_rendered_open = None;
                needed_door_draw = key;
            }
            if let Some(proof) = key {
                // A key held at the closed door must not carry through to
                // the open doorway before the first confirmed open draw.
                release_door_controls = door_controls_released != Some((proof.epoch, proof.lower));
            } else if !live.bundle_open {
                door_controls_released = None;
            }
        }
        if let Some(TerrainPreview::Live { state, vertical, .. }) = &mut terrain {
            let (epoch, ready, correction) = {
                let mut world = state.borrow_mut();
                (world.motion_epoch, world.connected && world.motion_anchor_ready, world.correction.take())
            };
            motion_ready = ready;
            if readonly_direct_observer && !ready {
                state.borrow_mut().readonly_observer_drawn_at = None;
            }
            let reset = epoch != last_motion_epoch;
            if reset {
                // Never send a terminal action for a different Play world.
                mining_hold = None;
                last_motion_epoch = epoch;
                stance = PlayerStance::Standing;
                grounded = None;
                blocked = false;
                if readonly_direct_observer {
                    state.borrow_mut().readonly_observer_drawn_at = None;
                }
                motion_was_held = false;
                elapsed_ms = 0.0;
                if let Some(vertical) = vertical.as_mut() {
                    vertical.reset();
                }
                let _ = canvas.remove_attribute("data-grounded");
            }
            if reset || !motion_ready || release_door_controls {
                if let Some((state, input)) = &sandbox { cancel_sandbox_input(&canvas, input, state); }
                if let Some(look) = &preview_look { look.clear(); }
                let pointer = controls.borrow().pointer.map(|(id, _, _)| id);
                let neutral = clear_fixture_controls(&controls);
                if let Some(pointer) = pointer {
                    let _ = canvas.release_pointer_capture(pointer);
                }
                if let Some(input) = &touch_input {
                    input.clear();
                }
                if let (Some(mask), Some(hook)) = (neutral, input_intent.as_ref()) {
                    send_input_intent(&canvas, hook, mask);
                    if !frame_is_current(&frame_owner) {
                        return;
                    }
                }
            }
            if let Some(corrected) = correction {
                if let Some((state, input)) = &sandbox { cancel_sandbox_input(&canvas, input, state); }
                if let Some(look) = &preview_look { look.clear(); }
                if let Some(vertical) = vertical.as_mut() {
                    vertical.reset();
                    grounded = None;
                }
                if let Some(input) = &touch_input {
                    // Apply an ordinary correction before sampling controls.
                    // Desktop intent is retained until an actual world reset.
                    input.clear();
                }
                if door_touch_enabled {
                    let pointer = {
                        let mut input = controls.borrow_mut();
                        input.door_touch_delta = [0.0; 2];
                        if input.door_touch_aim {
                            input.door_touch_aim = false;
                            input.pointer.take().map(|(id, _, _)| id)
                        } else {
                            None
                        }
                    };
                    if let Some(pointer) = pointer {
                        let _ = canvas.release_pointer_capture(pointer);
                    }
                }
                camera = corrected;
                if readonly_direct_observer {
                    clear_fixture_controls(&controls);
                }
                refreshed = true;
            }
        }
        let mut creative_open_frame = None;
        if let Some(TerrainPreview::Live { state, .. }) = terrain.as_ref()
            .filter(|_| creative_break_fixture || scoped_survival_stone) {
            let mut live = state.borrow_mut();
            if !live.creative_break_open_ready || !live.connected || !live.motion_anchor_ready {
                live.creative_break_open_drawn = false;
            } else if !live.creative_break_open_drawn {
                if !live.bundle_open {
                    creative_open_frame = Some((live.motion_epoch, live.scene_stamp));
                }
                drop(live);
                // Old held controls do not carry through to the first open draw.
                let pointer = controls.borrow().pointer.map(|(id, _, _)| id);
                clear_fixture_controls(&controls);
                if let Some(pointer) = pointer {
                    let _ = canvas.release_pointer_capture(pointer);
                }
            }
        }
        let observer_focused = readonly_direct_observer && fixture_canvas_active(&document, &canvas);
        let sandbox_focused = sandbox.is_some() && fixture_canvas_active(&document, &canvas)
            && sandbox_visible(&browser, &canvas);
        let sandbox_motion_ready = sandbox.as_ref().is_some_and(|(state, _)| {
            let world = state.borrow();
            sandbox_focused && world.connected && world.motion_anchor_ready && !world.bundle_open
                && world.correction.is_none()
                && (world.sandbox.as_ref().is_some_and(|scope| scope.motion_ready())
                    || world.survival_sandbox.as_ref().is_some_and(|scope| scope.motion_ready()))
        });
        if let Some((state,input)) = &sandbox {
            if !sandbox_motion_ready {
                cancel_sandbox_input(&canvas, input, state);
            }
        }
        let sandbox_touch_ready = if secure_creative_touch {
            let mounted = document.get_element_by_id("local-secure-sandbox-touch")
                .and_then(|mount| mount.query_selector("[data-mode='secure-creative-movement']").ok().flatten());
            let visible = mounted.is_some_and(|panel| {
                let bounds = panel.get_bounding_client_rect();
                let width = browser.inner_width().ok().and_then(|n| n.as_f64()).unwrap_or(0.0);
                let height = browser.inner_height().ok().and_then(|n| n.as_f64()).unwrap_or(0.0);
                panel.is_connected() && bounds.width() >= 44.0 && bounds.height() >= 44.0
                    && bounds.left() < width && bounds.top() < height && bounds.right() > 0.0 && bounds.bottom() > 0.0
            });
            let drawn = sandbox.as_ref().is_some_and(|(state, input)| {
                let world = state.borrow();
                input.borrow().drawn.is_some_and(|proof| proof.epoch == world.motion_epoch && proof.scene == world.scene_stamp)
            });
            let ready = sandbox_motion_ready && grounded == Some(true) && drawn && visible;
            if let Some(input) = &touch_input { input.set_secure_ready(ready); }
            ready
        } else {
            false
        };
        let look_ready = if secure_creative_touch {
            sandbox_touch_ready
        } else if let Some(look) = &preview_look {
            let bounds = canvas.get_bounding_client_rect();
            let width = browser.inner_width().ok().and_then(|size| size.as_f64()).unwrap_or(0.0);
            let height = browser.inner_height().ok().and_then(|size| size.as_f64()).unwrap_or(0.0);
            let controls_visible = look.kind() != PreviewLookKind::Touch
                || document.get_element_by_id(if secure_preview_touch { "local-secure-profile-touch" } else { "local-preview-touch" })
                    .is_some_and(|panel| {
                        if !secure_preview_touch { return panel.client_width() > 0 && panel.client_height() > 0; }
                        let Some(owner) = panel.query_selector("[data-mode='secure-readonly-profile']").ok().flatten() else { return false; };
                        let bounds = owner.get_bounding_client_rect();
                        bounds.width() >= 44.0 && bounds.height() >= 44.0
                            && bounds.right() > 0.0 && bounds.bottom() > 0.0
                            && bounds.left() < width && bounds.top() < height
                    });
            let visible = controls_visible && canvas.client_width() >= 120 && canvas.client_height() >= 67
                && bounds.right() > 0.0 && bounds.bottom() > 0.0
                && bounds.left() < width && bounds.top() < height;
            observer_focused && motion_ready && visible && matches!(&terrain,
                Some(TerrainPreview::Live { state, .. }) if {
                    let live = state.borrow();
                    !live.bundle_open
                        && live.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == live.motion_epoch)
                        && (!secure_preview_touch || (live.correction.is_none()
                            && live.preview_loaded_epoch == Some(live.motion_epoch)
                            && live.secure_profile_epoch == Some(live.motion_epoch)))
                })
        } else {
            false
        };
        // Layout/readiness of the secure touch panel must not suppress the
        // separately gated trusted keyboard controls on a hybrid device.
        let touch_ready = !readonly_preview_touch || look_ready;
        let keyboard_ready = touch_ready || secure_navigation;
        if secure_preview_touch {
            if let Some(input) = &touch_input { input.set_secure_ready(look_ready); }
        }
        if secure_craft_touch {
            let visible = document.get_element_by_id("fixture-touch-use-table").is_some_and(|button| {
                let bounds = button.get_bounding_client_rect();
                let width = browser.inner_width().ok().and_then(|n| n.as_f64()).unwrap_or(0.0);
                let height = browser.inner_height().ok().and_then(|n| n.as_f64()).unwrap_or(0.0);
                button.is_connected() && bounds.width() >= 44.0 && bounds.height() >= 44.0
                    && bounds.left() < width && bounds.top() < height && bounds.right() > 0.0 && bounds.bottom() > 0.0
            });
            let current = matches!(&terrain, Some(TerrainPreview::Live { state, .. }) if {
                let world = state.borrow();
                world.connected && world.motion_anchor_ready && !world.bundle_open && world.correction.is_none()
                    && world.craft_lifetime_drawn_scene == Some((world.motion_epoch, world.scene_stamp))
                    && applied_scene == Some(world.scene_stamp)
            });
            if let Some(input) = &touch_input {
                input.set_secure_ready(visible && current && !document.hidden() && document.has_focus().unwrap_or(false));
            }
        }
        // A Local Preview drag is visual only. The existing trusted
        // directional-motion gate remains the sole optional wire path.
        let [look_dx, look_dy] = if let Some(look) = &preview_look {
            let enabled_now = look.set_enabled(look_ready);
            let (enabled, active) = look.kind().diagnostics();
            publish_changed(&canvas, enabled, &mut last_preview_look_enabled, enabled_now, bool_attr);
            publish_changed(&canvas, active, &mut last_preview_look_active, look.is_active(), bool_attr);
            look.take_delta()
        } else {
            [0.0, 0.0]
        };
        if readonly_direct_observer && (!observer_focused || !keyboard_ready) {
            clear_fixture_controls(&controls);
            if let Some(input) = &touch_input {
                input.clear();
            }
        }
        if let Some((enabled, _)) = preview_jump_diagnostics {
            let can_advance = controls.borrow_mut().preview_jump.set_ready(look_ready,
                grounded == Some(true));
            let eligible = if touch_preview_jump {
                let looking = preview_look.as_ref().is_some_and(|look| look.is_active());
                touch_input.as_ref().is_some_and(|input| {
                    let ready = can_advance && grounded == Some(true) && !looking && !input.sample().active;
                    let width = browser.inner_width().ok().and_then(|size| size.as_f64()).unwrap_or(0.0);
                    let height = browser.inner_height().ok().and_then(|size| size.as_f64()).unwrap_or(0.0);
                    input.set_preview_jump_ready(ready, [width, height])
                })
            } else {
                can_advance
            };
            publish_changed(&canvas, enabled, &mut last_preview_jump_enabled, eligible, bool_attr);
        }
        let hotbar_motion_ready = scoped_survival_hotbar && observer_focused && motion_ready && matches!(&terrain,
            Some(TerrainPreview::Live { state, .. }) if {
                let scene = state.borrow();
                scene.hotbar_travel_ready && !scene.bundle_open
                    && scene.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == scene.motion_epoch)
            });
        let stone_motion_ready = scoped_survival_stone && motion_ready && matches!(&terrain,
            Some(TerrainPreview::Live { state, .. }) if {
                let world = state.borrow();
                world.creative_break_open_drawn
                    && world.survival_dirt_stage != Some(crate::scoped_survival_dirt::Stage::GameplayVerified)
            });
        let discard_scoped_motion = (scoped_survival_hotbar && (!hotbar_motion_ready || !hotbar_motion_armed))
            || (scoped_survival_stone && !stone_motion_ready);
        hotbar_motion_armed = hotbar_motion_ready;
        let dt = (elapsed_ms * 0.001).clamp(0.0, 0.05) as f32;
        let (dx, dy, side, forward, requested_action, selection, jump_held, sneak_held) = {
            let mut controls = controls.borrow_mut();
            let [dx, dy] = controls.input.take_mouse();
            let [touch_dx, touch_dy] = std::mem::take(&mut controls.door_touch_delta);
            let touch = touch_input.as_ref().filter(|_| touch_ready).map(|input| input.sample());
            if touch_input.is_some() {
                publish_changed(&canvas, "data-touch-active", &mut last_touch_active,
                    touch.is_some_and(|sample| sample.active), bool_attr);
            }
            let [side, forward] = if discard_scoped_motion {
                controls.input.clear();
                [0.0, 0.0]
            } else {
                controls.input.movement_with_touch(touch.as_ref().map_or([0.0; 2], |input| input.movement))
            };
            (
                dx + touch_dx + look_dx,
                dy + touch_dy + look_dy,
                side,
                forward,
                controls.action.take(),
                controls.selection.take(),
                controls.jump_held || touch.is_some_and(|input| input.jump),
                crouch_enabled && controls.fixture_intent.sneak_held(),
            )
        };
        if let (Some(slot), Some(TerrainPreview::Live { select, .. })) =
            (selection.filter(|_| motion_ready), &mut terrain)
        {
            select(slot);
            if !frame_is_current(&frame_owner) {
                return;
            }
        }
        if let Some(TerrainPreview::Live { state, .. }) = &mut terrain {
            let mut world = state.borrow_mut();
            if !world.connected {
                if let Some(input) = touch_input.as_ref().filter(|input| input.enabled()) {
                    input.disconnect();
                }
            }
            publish_changed(&canvas, "data-bundle-open", &mut last_bundle_open,
                world.bundle_open, bool_attr);
            if let Some((button, sink)) = &audio {
                let mut sink = sink.borrow_mut();
                if (!world.connected || world.preview_audio_retired) && sink.state() != AudioState::Disabled {
                    let _ = sink.disable();
                }
                if scoped_preview_audio {
                    let ready = world.connected && world.motion_anchor_ready && !world.bundle_open
                        && !world.preview_audio_retired
                        && world.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == world.motion_epoch);
                    if ready && button.has_attribute("disabled") {
                        let _ = button.remove_attribute("disabled");
                    } else if !ready && !button.has_attribute("disabled") {
                        let _ = button.set_attribute("disabled", "");
                    }
                    let pressed = if sink.state() == AudioState::Ready { "true" } else { "false" };
                    if button.get_attribute("aria-pressed").as_deref() != Some(pressed) {
                        let _ = button.set_attribute("aria-pressed", pressed);
                    }
                }
                let state = sink.state();
                let state_name = match state {
                    AudioState::Disabled => "disabled",
                    AudioState::Locked => "locked",
                    AudioState::Ready => "ready",
                };
                if button.get_attribute("data-state").as_deref() != Some(state_name) {
                    let _ = button.set_attribute("data-state", state_name);
                    button.set_text_content(Some(if state == AudioState::Ready {
                        "Disable preview sound"
                    } else {
                        "Enable preview sound"
                    }));
                }
                for sound in std::mem::take(&mut world.sounds) {
                    let distance = sound
                        .position
                        .iter()
                        .zip([camera.position[0],
                            camera.position[1] + (stance.eye_height() - EYE_HEIGHT),
                            camera.position[2]])
                        .map(|(x, y)| (*x - f64::from(y)).powi(2))
                        .sum::<f64>()
                        .sqrt();
                    let volume = sound.volume
                        * (1.0 - (distance / f64::from(sound.range)) as f32).clamp(0.0, 1.0);
                    if matches!(
                        sink.play(sound.sample, volume, sound.pitch),
                        Ok(PlayOutcome::Played)
                    ) {
                        played = played.wrapping_add(1);
                        let _ = button.set_attribute("data-played", &played.to_string());
                    } else {
                        discarded = discarded.wrapping_add(1);
                        let _ = button.set_attribute("data-discarded", &discarded.to_string());
                    }
                }
            }
            if let Some(element) = &stats {
                let snapshot = world.player_status;
                if last_stats != Some(snapshot) {
                    let health = snapshot.health.map_or_else(
                        || "Health unavailable".to_owned(),
                        |status| format!("Health {:.1} · Food {}", status.health, status.food),
                    );
                    let experience = snapshot.xp.map_or_else(
                        || "XP unavailable".to_owned(),
                        |status| format!("XP level {}", status.level),
                    );
                    let mode = snapshot
                        .mode
                        .map_or_else(|| "Mode unavailable".to_owned(), |mode| format!("{mode:?}"));
                    element.set_text_content(Some(&format!("{health} · {experience} · {mode}")));
                    last_stats = Some(snapshot);
                }
            }
            if let Some(element) = &hotbar {
                let snapshot = world.hotbar;
                if last_hotbar != Some(snapshot) {
                    let label = snapshot
                        .slots
                        .iter()
                        .enumerate()
                        .map(|(i, slot)| {
                            let item = slot.map_or_else(
                                || "empty".to_owned(),
                                |stack| format!("item {} ×{}", stack.item_id, stack.count),
                            );
                            if i == snapshot.selected {
                                format!("[{}: {}]", i + 1, item)
                            } else {
                                format!("{}: {}", i + 1, item)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("  ");
                    element.set_text_content(Some(&label));
                    let _ = element
                        .set_attribute("data-selected", &(snapshot.selected + 1).to_string());
                    last_hotbar = Some(snapshot);
                }
            }
            if revision != world.revision {
                revision = world.revision;
                refreshed = true;
            }
        }
        let mut sandbox_mouse_look = false;
        let (dx, dy, side, forward) = if let Some((_, input)) = &sandbox {
            let mut control = input.borrow_mut();
            let [x, y] = std::mem::take(&mut control.delta);
            sandbox_mouse_look = x != 0.0 || y != 0.0;
            let stick = secure_creative_touch.then(|| touch_input.as_ref().map(TouchInput::sample)).flatten();
            let [s, f] = stick.filter(|held| held.active).map_or_else(|| control.keys.movement(), |held| held.movement);
            if sandbox_motion_ready {
                let [lx, ly] = if sandbox_touch_ready { [look_dx, look_dy] } else { [0.0, 0.0] };
                (x + lx, y + ly, s, f)
            } else {
                (0.0, 0.0, 0.0, 0.0)
            }
        } else if let Some(state) = roundtrip.as_ref() {
            (dx, dy, 0.0, roundtrip_browser::direction(state, fixture_canvas_active(&document, &canvas), motion_ready))
        } else { (dx, dy, side, forward) };
        let motion_held = side != 0.0 || forward != 0.0;
        if crouch_enabled && (sneak_held || stance == PlayerStance::Crouching || refreshed) {
            if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                let world = state.borrow();
                if world.connected && world.motion_anchor_ready && world.cache.columns().len() != 0 {
                    let next = voxel_collision::preview_stance(
                        world.cache.world(), camera.position, stance, sneak_held,
                        |cell| resident_cell(&world.cache, cell),
                    );
                    refreshed |= next != stance;
                    stance = next;
                }
            }
        }
        let released_touch_motion = touch_input.is_some() && motion_was_held && !motion_held;
        motion_was_held = motion_held;
        let moved = motion_ready && ((dt > 0.0 && motion_held) || dx != 0.0 || dy != 0.0);
        let scoped_directional_focus = observer_focused
            || ((creative_place_fixture || scoped_survival_stone || roundtrip.is_some()) && fixture_canvas_active(&document, &canvas));
        let trusted_directional_attempt = if sandbox.is_some() {
            // A touch drag alone changes the local view; a real held
            // direction or the prior mouse aim can send the current pose.
            sandbox_motion_ready && ((dt > 0.0 && motion_held) || sandbox_mouse_look)
        } else {
            scoped_directional_focus && keyboard_ready && motion_ready && dt > 0.0 && motion_held
        };
        let mut stepped_up = false;
        if moved {
            camera.look(dx as f32, dy as f32);
            let mut target = camera;
            let speed = if stance == PlayerStance::Crouching { 1.5 } else { 5.0 };
            target.move_horizontal(side, forward, speed * dt);
            if sandbox.is_some() {
                target.position[0] = target.position[0].clamp(2.0, 14.0);
                target.position[2] = target.position[2].clamp(2.0, 14.0);
            }
            if roundtrip.is_some() && forward < 0.0 { target.position[2] = target.position[2].min(12.5); }
            if scoped_survival_dirt && forward > 0.0 {
                // Keep the camera inside the final grounded proof window even
                // if the next movement packet is delayed by the throttle.
                target.position[2] = target.position[2].max(7.55);
            }
            let delta = [
                target.position[0] - camera.position[0],
                target.position[2] - camera.position[2],
            ];
            match &mut terrain {
                Some(TerrainPreview::Captured(world)) => {
                    (camera.position, blocked) =
                        voxel_collision::move_horizontal(world, camera.position, delta);
                }
                Some(TerrainPreview::Live {
                    state,
                    touch_enabled,
                    half_step_enabled,
                    stair_ascent_enabled,
                    vertical,
                    ..
                }) => {
                    let world = state.borrow();
                    if world.connected && world.motion_anchor_ready && world.cache.columns().len() != 0 {
                        if *touch_enabled || crouch_enabled || *half_step_enabled || *stair_ascent_enabled
                            || roundtrip.is_some() || sandbox.is_some()
                        {
                            // Don't try to step during an explicit or already queued
                            // jump, in the air, or after focus/readiness is lost.
                            let step = if (*half_step_enabled || *stair_ascent_enabled)
                                && grounded == Some(true)
                                && stance == PlayerStance::Standing
                                && !jump_held
                                && !sneak_held
                                && vertical.as_ref().is_some_and(FixtureVertical::ready_for_half_step)
                                && !document.hidden()
                                && document.has_focus().unwrap_or(false)
                                && document.active_element().is_some_and(|element|
                                    element.is_same_node(Some(canvas.as_ref())))
                            {
                                if *stair_ascent_enabled {
                                    voxel_collision::try_step_dry_oak_stair(
                                        world.cache.world(), camera.position, delta,
                                        |cell| resident_cell(&world.cache, cell),
                                    )
                                } else {
                                    voxel_collision::try_step_half_block(
                                        world.cache.world(), camera.position, delta,
                                        |cell| resident_cell(&world.cache, cell),
                                    )
                                }
                            } else {
                                None
                            };
                            stepped_up = step.is_some();
                            let next = step.unwrap_or_else(|| voxel_collision::move_horizontal_stance(
                                world.cache.world(),
                                camera.position,
                                delta,
                                stance,
                                |cell| resident_cell(&world.cache, cell),
                            ));
                            camera.position = next.eye;
                            blocked = next.horizontal_collision;
                            let unknown = if next.blocked_by_unknown {
                                "true"
                            } else {
                                "false"
                            };
                            if canvas.get_attribute("data-residency-blocked").as_deref()
                                != Some(unknown)
                            {
                                let _ = canvas.set_attribute("data-residency-blocked", unknown);
                            }
                        } else {
                            (camera.position, blocked) = voxel_collision::move_horizontal(
                                world.cache.world(),
                                camera.position,
                                delta,
                            );
                        }
                    }
                }
                None => {
                    for axis in &mut target.position {
                        *axis = axis.clamp(-48.0, 48.0);
                    }
                    camera = target;
                }
            }
        }
        if let Some(TerrainPreview::Live {
            state,
            motion,
            vertical,
            ..
        }) = &mut terrain
        {
            let world = state.borrow();
            if world.connected && world.motion_anchor_ready && world.cache.columns().len() != 0 {
                if let Some(vertical) = vertical {
                    let focused = document.has_focus().unwrap_or(false)
                        && (touch_input.as_ref().is_some_and(|input| input.enabled())
                            || document.active_element().is_some_and(|element| {
                                element.is_same_node(Some(canvas.as_ref()))
                            }));
                    let previous_height = camera.position[1];
                    let jump_held = if preview_jump_diagnostics.is_some() {
                        let mut control = controls.borrow_mut();
                        let jump = &mut control.preview_jump;
                        if touch_preview_jump {
                            let (tap, cancel) = touch_input.as_ref().map_or((false, false),
                                TouchInput::take_preview_jump);
                            if cancel || motion_held {
                                jump.cancel_unstarted();
                            }
                            if tap && !motion_held {
                                jump.touch_tap();
                            }
                        }
                        jump.sample(vertical)
                    } else {
                        jump_held
                    };
                    let frame = vertical.advance_stance(
                        world.cache.world(),
                        camera.position,
                        elapsed_ms,
                        VerticalInput { focused, jump_held },
                        stance,
                        |cell| resident_cell(&world.cache, cell),
                    );
                    camera.position = frame.eye;
                    let changed_y = camera.position[1] != previous_height;
                    let lower_support = frame.settled_on_lower_support(previous_height, grounded);
                    let changed_ground = grounded != Some(frame.on_ground);
                    let report_ground = changed_ground && (frame.on_ground || grounded.is_some());
                    let trusted_preview_jump_motion = if preview_jump_diagnostics.is_some() {
                        controls.borrow_mut().preview_jump.observe(frame, previous_height, grounded)
                    } else {
                        false
                    };
                    grounded = Some(frame.on_ground);
                    if changed_ground {
                        let _ = canvas.set_attribute(
                            "data-grounded",
                            if frame.on_ground { "true" } else { "false" },
                        );
                    }
                    refreshed |= changed_y;
                    if focused && (moved || changed_y || report_ground || released_touch_motion) {
                        drop(world);
                        motion(
                            timestamp,
                            camera,
                            blocked && moved,
                            frame.on_ground,
                            // A same-frame grounded height change may be the
                            // last movement; don't discard it in the throttle.
                            released_touch_motion || lower_support || (stepped_up && frame.on_ground),
                            trusted_directional_attempt,
                            trusted_preview_jump_motion,
                        );
                    }
                } else if moved {
                    drop(world);
                    motion(timestamp, camera, blocked, true, false, trusted_directional_attempt, false);
                }
            }
        }
        if !frame_is_current(&frame_owner) {
            return;
        }
        if let Some((_, name)) = preview_jump_diagnostics {
            let active = controls.borrow().preview_jump.active();
            publish_changed(&canvas, name, &mut last_preview_jump_active, active, bool_attr);
        }
        // Motion reports above intentionally retain their standing-equivalent
        // anchor. Camera and local rays use the separate view height.
        let mut view = camera;
        view.position[1] += stance.eye_height() - EYE_HEIGHT;
        if crouch_enabled {
            publish_changed(&canvas, "data-preview-stance", &mut last_stance, stance,
                |stance| match stance {
                    PlayerStance::Standing => "standing",
                    PlayerStance::Crouching => "crouching",
                }.to_owned());
        }
        if scoped_survival_stone {
            let has_floor = matches!(&terrain, Some(TerrainPreview::Live { state, .. }) if {
                let world = state.borrow();
                world.connected && world.motion_anchor_ready && !world.bundle_open &&
                    voxel_collision::move_vertical_stance(world.cache.world(), camera.position, -0.001, stance,
                        |cell| resident_cell(&world.cache, cell)).contact == voxel_collision::VerticalContact::Floor
            });
            if grounded != Some(has_floor) {
                grounded = Some(has_floor);
                let _ = canvas.set_attribute("data-grounded", if has_floor { "true" } else { "false" });
            }
        }
        if let Some(TerrainPreview::Live { state, mining: Some(mine), .. }) = &mut terrain {
            let contact = controls.borrow().mining_contact;
            let focused = document.has_focus().unwrap_or(false)
                && document.active_element().is_some_and(|element| element.is_same_node(Some(canvas.as_ref())));
            let (can_send, target, ready) = {
                let world = state.borrow();
                let can_send = world.connected && world.motion_anchor_ready && !world.bundle_open;
                let target = if can_send && focused && contact.is_some()
                    && world.player_status.mode == Some(GameMode::Survival)
                    && !world.mining_attempt_interrupted
                {
                    world.mining_hand.and_then(|hand| {
                        let (hit, material) = mining_target(&world, camera, view, stance)?;
                        mining_supported(material, hand)
                            .then_some((hit, material, (hand, world.hotbar.selected)))
                    })
                } else {
                    None
                };
                (can_send, target, world.mining_continuation)
            };
            if let Some(hold) = mining_hold.as_mut() {
                hold.advance(contact, target, elapsed_ms, ready);
                // A temporary open bundle may delay a cancellation. The
                // contact is spent and can never return to the hold state.
                if let Some(command) = hold.next().filter(|_| can_send) {
                    let sent = mine(hold.hit, command);
                    if command == DigAction::Abort || sent {
                        mining_hold = None;
                    }
                }
                consumed_contact = contact.or(consumed_contact);
            } else if let Some(contact) = contact.filter(|contact| Some(*contact) != consumed_contact) {
                consumed_contact = Some(contact);
                if let Some((hit, material, hand)) = target.filter(|_| (0.0..=MAX_MINING_FRAME_GAP_MS).contains(&elapsed_ms)) {
                    if mine(hit, DigAction::Start) {
                        mining_hold = Some(MiningHold::new(contact, hit, material, hand));
                    }
                }
            }
            if !frame_is_current(&frame_owner) {
                return;
            }
        }
        if let Some(TerrainPreview::Live {
            state,
            action,
            placement_enabled,
            craft_table_use,
            oak_door_use,
            creative_break_fixture,
            creative_place_fixture,
            ..
        }) = &mut terrain
        {
            if roundtrip.is_some() {
                let queued = controls.borrow_mut().roundtrip_queued.take();
                if let Some((button, serial)) = queued.filter(|_| fixture_canvas_active(&document, &canvas)) {
                    if let Some((hit, command)) = roundtrip_browser::claim_ray(state, button, serial, view, applied_scene) {
                        action(hit, command);
                    }
                }
            } else if *creative_place_fixture {
                if matches!(requested_action, Some(FixtureAction::Use))
                    && fixture_canvas_active(&document, &canvas)
                {
                    let hit = {
                        let scene = state.borrow();
                        if scene.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == scene.motion_epoch)
                            && applied_scene == Some(scene.scene_stamp)
                        {
                            placement_target(&scene, view).filter(|(hit, dest)|
                                hit.block == [8, 0, 8] && hit.face == voxel_target::Face::Up && *dest == [8, 1, 8])
                                .map(|(hit, _)| hit)
                        } else {
                            None
                        }
                    };
                    if let Some(hit) = hit {
                        action(ActionTarget::Block(hit), FixtureAction::Use);
                    }
                }
            } else if *creative_break_fixture {
                if matches!(requested_action, Some(FixtureAction::Break))
                    && fixture_canvas_active(&document, &canvas)
                {
                    let target = {
                        let scene = state.borrow();
                        if scene.bundle_open { None } else { aim_target(&scene, view) }
                    };
                    if let Some(ActionTarget::Block(hit)) = target {
                        action(ActionTarget::Block(hit), FixtureAction::Break);
                    }
                }
            } else if *craft_table_use || *oak_door_use {
                let touch_use = ((*oak_door_use && door_touch_enabled) || (*craft_table_use && secure_craft_touch))
                    && touch_input.as_ref().is_some_and(TouchInput::take_door_use);
                let mouse_use = matches!(requested_action, Some(FixtureAction::Use))
                    && document.active_element().is_some_and(|element|
                        element.is_same_node(Some(canvas.as_ref())));
                if (mouse_use || touch_use) && !document.hidden()
                    && document.has_focus().unwrap_or(false)
                {
                    let hit = if *oak_door_use {
                        oak_door_target(&state.borrow(), view)
                    } else {
                        craft_table_target(&state.borrow(), view)
                    };
                    if let Some(hit) = hit {
                        action(ActionTarget::Block(hit), FixtureAction::Use);
                    }
                }
            } else if *placement_enabled {
                let scene = state.borrow();
                let placement = placement_target(&scene, view);
                let destination = placement.map(|(_, dest)| dest);
                drop(scene);
                if state
                    .borrow_mut()
                    .scene_stamp
                    .update_preview_marker(&mut past_destination, destination)
                {
                    let label =
                        destination.map_or_else(String::new, |[x, y, z]| format!("{x},{y},{z}"));
                    let _ = canvas.set_attribute("data-placement-outline", &label);
                }
                match requested_action {
                    Some(FixtureAction::Use) => {
                        if let Some((hit, _)) = placement {
                            action(ActionTarget::Block(hit), FixtureAction::Use);
                        }
                    }
                    Some(FixtureAction::Break) => {
                        // Building mode still uses the ordinary block ray to
                        // remove an existing block. Do not require an empty
                        // placement destination or route Break to an entity.
                        let hit = {
                            let scene = state.borrow();
                            if scene.bundle_open {
                                None
                            } else {
                                match aim_target(&scene, view) {
                                    Some(ActionTarget::Block(hit)) => Some(hit),
                                    _ => None,
                                }
                            }
                        };
                        if let Some(hit) = hit {
                            action(ActionTarget::Block(hit), FixtureAction::Break);
                        }
                    }
                    None => {}
                }
            } else if let Some(command) = requested_action {
                let target = aim_target(&state.borrow(), view);
                if let Some(target) = target {
                    action(target, command);
                }
            }
        }
        if !frame_is_current(&frame_owner) {
            return;
        }
        if let (Some((cache, columns)), Some(TerrainPreview::Live { state, .. })) =
            (&mut live_mesh_cache, &terrain)
        {
            let mut world = state.borrow_mut();
            let stamp = world.scene_stamp;
            let work = stamp.plan_since(applied_scene);
            let sample_at = timestamp.max(world.visual_update_ms);
            let hurt_at = timestamp.max(world.hurt_update_ms);
            let active = world.hurt_flash.as_ref().and_then(EntityHurtFlash::active);
            // The network bridge checks generations on every authoritative
            // entity change. Recheck submission bounds here before recoloring.
            let current =
                active.filter(|actor| entity_proxy_is_submitted(&world.entities, actor.id));
            let requested_hurt = if let Some(flash) = world.hurt_flash.as_mut() {
                flash.advance(hurt_at, |id| {
                    current
                        .filter(|actor| actor.id == id)
                        .map(|actor| actor.generation)
                });
                flash.active()
            } else {
                None
            };
            let hurt_changed = requested_hurt != last_hurt_requested;
            let animating = world
                .visual_entities
                .as_ref()
                .is_some_and(|visual| visual.is_animating(sample_at));
            if work.needs_upload() || animating || hurt_changed {
                let visual = match world.visual_entities.as_mut() {
                    Some(visual) => visual
                        .sample(sample_at)
                        .map_err(|e| err(&format!("could not sample entity view: {e:?}"))),
                    None => Ok(world.entities.clone()),
                };
                let updated = visual.and_then(|entities| {
                    rendered_lead_x = entities.first().map(|entity| entity.position[0]);
                    let pickup_id = world.visual_entities.as_ref()
                        .and_then(EntityVisual::active_pickup)
                        .filter(|id| entity_proxy_is_submitted(&entities, *id));
                    compose_live_mesh(
                        cache,
                        columns,
                        &world,
                        &entities,
                        past_destination,
                        requested_hurt.map(|actor| actor.id),
                    )
                    .and_then(|(vertices, tinted, head_angle, prefix)| {
                        renderer.replace_mesh(vertices, Some(prefix))?;
                        if presence.is_some() {
                            submitted_presence = submitted_entities(&entities)
                                .filter(|actor| actor.kind == crate::entity_registry::PLAYER).copied().collect();
                        }
                        rendered_hurt_id = tinted;
                        rendered_pickup_id = pickup_id;
                        rendered_head_yaw = head_angle;
                        Ok(())
                    })
                });
                if !frame_is_current(&frame_owner) {
                    return;
                }
                if let Err(error) = updated {
                    set_failed(&status, &error.as_string().unwrap_or_default());
                    retire_fixture(&frame_owner);
                    return;
                }
                if work.rebuild_terrain {
                    terrain_mesh_builds = terrain_mesh_builds.wrapping_add(1);
                }
                applied_motion_epoch = world.motion_epoch;
                applied_scene = Some(stamp);
                last_hurt_requested = requested_hurt;
                refreshed = true;
            } else if frame_index == 0 {
                rendered_lead_x = world.entities.first().map(|entity| entity.position[0]);
                if presence.is_some() {
                    submitted_presence = submitted_entities(&world.entities)
                        .filter(|actor| actor.kind == crate::entity_registry::PLAYER).copied().collect();
                }
            }
        }
        if let Some(TerrainPreview::Live { state, player_load, .. }) = &mut terrain {
            let ready = {
                let world = state.borrow();
                world.player_load_request.filter(|request| {
                    let [x, y, z] = request.section;
                    // The successfully assembled prefix processes every section in
                    // every resident column's layout, even with zero output faces.
                    // Only inspect that residency when it still matches the exact
                    // accepted prefix and its world generation.
                    world.connected
                        && world.motion_anchor_ready
                        && !world.bundle_open
                        && world.motion_epoch == applied_motion_epoch
                        && applied_scene.is_some_and(|stamp|
                            stamp.terrain == world.scene_stamp.terrain
                                && stamp.light == world.scene_stamp.light)
                        && world.cache.column([x, z])
                            .is_some_and(|column| column.contains_section_y(y))
                })
            };
            if let Some(request) = ready.filter(|request| Some(*request) != reported_player_load) {
                reported_player_load = Some(request);
                // The bridge may stop this fixture. Never call it during a state
                // borrow or proceed into draw after it retires the current frame.
                player_load(request);
                if !frame_is_current(&frame_owner) {
                    return;
                }
            }
        }
        let ratio = browser.device_pixel_ratio();
        let [width, height] = if let Some(adaptive) = &mut demo_adaptive {
            let current = DEMO_RESOLUTION.with(Cell::get);
            adaptive.update_policy(current.adaptive);
            current.fixed.with_effective_percentage(adaptive.percentage())
                .drawing_buffer([canvas.client_width(), canvas.client_height()], ratio)
        } else {
            let ratio = ratio.clamp(1.0, 2.0);
            [
                (f64::from(canvas.client_width()) * ratio).min(2048.0) as u32,
                (f64::from(canvas.client_height()) * ratio).min(1536.0) as u32,
            ]
        };
        let resized = width != canvas.width() || height != canvas.height();
        let observer_draw = if (readonly_direct_observer || creative_place_fixture || scoped_survival_stone) && renderer.count() > 0 {
            match &terrain {
                Some(TerrainPreview::Live { state, .. }) => {
                    let scene = state.borrow();
                    (scene.connected && scene.motion_anchor_ready && !scene.bundle_open
                        && scene.readonly_observer_drawn_at.map(|(epoch, _)| epoch) != Some(scene.motion_epoch)
                        && timestamp.is_finite() && timestamp >= 0.0
                        && applied_motion_epoch == scene.motion_epoch
                        && applied_scene == Some(scene.scene_stamp))
                        .then_some((scene.motion_epoch, scene.scene_stamp))
                }
                _ => None,
            }
        } else {
            None
        };
        // Only Local Craft earns time from this independent draw marker.
        let craft_draw = if craft_table_enabled && renderer.count() > 0 {
            match &terrain {
                Some(TerrainPreview::Live { state, .. }) => {
                    let scene = state.borrow();
                    let current = (scene.motion_epoch, scene.scene_stamp);
                    (scene.connected && scene.motion_anchor_ready && !scene.bundle_open
                        && scene.correction.is_none() && scene.craft_lifetime_drawn_scene != Some(current)
                        && applied_motion_epoch == current.0 && applied_scene == Some(current.1))
                        .then_some(current)
                }
                _ => None,
            }
        } else {
            None
        };
        let roundtrip_draw = roundtrip.as_ref().is_some_and(|state| {
            let world = state.borrow();
            world.creative_roundtrip.as_ref().is_some_and(|scope| scope.needs_draw(world.scene_stamp))
                && renderer.count() > 0 && world.motion_anchor_ready && !world.bundle_open
                && world.correction.is_none() && applied_motion_epoch == world.motion_epoch
                && applied_scene == Some(world.scene_stamp) && grounded == Some(true)
        });
        let sandbox_draw = sandbox.as_ref().and_then(|(state, _)| {
            let world = state.borrow();
            (sandbox_focused && renderer.count() > 0 && world.connected && world.motion_anchor_ready
                && !world.bundle_open && world.correction.is_none() && applied_motion_epoch == world.motion_epoch
                && applied_scene == Some(world.scene_stamp) && grounded == Some(true)
                && (world.sandbox.as_ref().is_some_and(|scope| scope.motion_ready())
                    || world.survival_sandbox.as_ref().is_some_and(|scope| scope.motion_ready())))
                .then_some(SandboxDraw { camera: view, epoch: world.motion_epoch, scene: world.scene_stamp })
        });
        let sandbox_redraw = sandbox.as_ref().zip(sandbox_draw).is_some_and(|((state, input), draw)| {
            let control = input.borrow();
            control.click.is_some() || control.drawn.is_none_or(|last| !last.matches(draw))
                || (state.borrow().survival_sandbox.is_some()
                    && control.contact.is_some_and(|held| held.button == 0))
        });
        let mut submitted_terrain = false;
        if width > 0 && height > 0
            && (frame_index == 0 || moved || resized || refreshed || needed_door_draw.is_some()
                || creative_open_frame.is_some() || observer_draw.is_some() || craft_draw.is_some() || roundtrip_draw || sandbox_redraw)
        {
            if resized {
                canvas.set_width(width);
                canvas.set_height(height);
            }
            let drawn = renderer.draw(
                &view, width, height, frame_index == 0 || needed_door_draw.is_some() || creative_open_frame.is_some()
                    || observer_draw.is_some() || craft_draw.is_some() || roundtrip_draw || sandbox_redraw,
            );
            if !frame_is_current(&frame_owner) {
                return;
            }
            if let Err(error) = drawn {
                if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                    if door_use_enabled {
                        state.borrow_mut().door_rendered_open = None;
                    }
                    if creative_break_fixture || scoped_survival_stone {
                        state.borrow_mut().creative_break_open_drawn = false;
                    }
                    if readonly_direct_observer {
                        state.borrow_mut().readonly_observer_drawn_at = None;
                    }
                }
                set_failed(
                    &status,
                    &format!(
                        "Terrain rendering stopped: {} Reload to retry.",
                        error.as_string().unwrap_or_default()
                    ),
                );
                retire_fixture(&frame_owner);
                return;
            }
            submitted_terrain = renderer.count() > 0;
            if let (Some(proof), Some(TerrainPreview::Live { state, .. })) =
                (needed_door_draw, &terrain)
            {
                let mut live = state.borrow_mut();
                if door_render_key(&live) == Some(proof)
                    && applied_motion_epoch == proof.epoch
                    && applied_scene.is_some_and(|stamp| stamp.terrain == proof.terrain && stamp.light == proof.light)
                {
                    live.door_rendered_open = Some(proof.lower);
                    drawn_door = Some(proof);
                    door_controls_released = Some((proof.epoch, proof.lower));
                }
            }
            if let (Some((epoch, stamp)), Some(TerrainPreview::Live { state, .. })) =
                (creative_open_frame, &terrain)
            {
                let mut live = state.borrow_mut();
                if live.creative_break_open_ready && live.connected && live.motion_anchor_ready
                    && !live.bundle_open && live.motion_epoch == epoch && live.scene_stamp == stamp
                    && applied_motion_epoch == epoch && applied_scene == Some(stamp)
                {
                    live.creative_break_open_drawn = true;
                    if live.survival_dirt_stage == Some(crate::scoped_survival_dirt::Stage::AwaitingAuthority) {
                        live.survival_dirt_stage = Some(crate::scoped_survival_dirt::Stage::Passage);
                    }
                }
            }
            if let (Some((epoch, stamp)), Some(TerrainPreview::Live { state, .. })) =
                (observer_draw, &terrain)
            {
                let mut live = state.borrow_mut();
                if live.connected && live.motion_anchor_ready && !live.bundle_open
                    && live.motion_epoch == epoch && live.scene_stamp == stamp
                {
                    live.readonly_observer_drawn_at = Some((epoch, timestamp));
                }
            }
            if let (Some((epoch, stamp)), Some(TerrainPreview::Live { state, .. })) =
                (craft_draw, &terrain)
            {
                let mut live = state.borrow_mut();
                if live.connected && live.motion_anchor_ready && !live.bundle_open && live.correction.is_none()
                    && live.motion_epoch == epoch && live.scene_stamp == stamp
                {
                    live.craft_lifetime_drawn_scene = Some((epoch, stamp));
                }
            }
            if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                let world = state.borrow();
                secure_drawn_column = if world.secure_profile_view && world.connected
                    && world.motion_anchor_ready && !world.bundle_open && world.correction.is_none()
                    && applied_motion_epoch == world.motion_epoch && applied_scene == Some(world.scene_stamp)
                    && !document.hidden() && renderer.count() > 0
                {
                    crate::secure_profile::view_column(camera.position)
                        .filter(|column| world.cache.column(*column).is_some())
                        .map(|column| (world.motion_epoch, world.scene_stamp, column))
                } else { None };
            }
            if presence.is_some() {
                if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                    let world = state.borrow();
                    if world.connected && world.motion_anchor_ready && !world.bundle_open
                        && applied_motion_epoch == world.motion_epoch && applied_scene == Some(world.scene_stamp)
                    {
                        let ids = submitted_presence.iter().filter(|actor| {
                            let [x, y, z] = actor.position.map(|v| v as f32);
                            preview_player_presence::visible(view, [x, y + 0.9, z], width, height, |cell| {
                                resident_cell(&world.cache, cell)
                                    && world.cache.world().block(cell[0], cell[1], cell[2]) == crate::world::AIR
                            })
                        }).map(|actor| actor.id).collect::<Vec<_>>();
                        drawn_presence = Some((world.motion_epoch, world.scene_stamp, ids));
                    } else {
                        drawn_presence = None;
                    }
                }
            }
            if roundtrip_draw {
                if let Some(state) = roundtrip.as_ref() { roundtrip_browser::record_draw(state, camera, blocked); }
            }
            if let (Some((state, input)), Some(draw)) = (&sandbox, sandbox_draw) {
                if sandbox_event_ready(&browser, &document, &canvas, state, draw) {
                    if let Some(now) = browser.performance().map(|clock| clock.now())
                        .filter(|now| now.is_finite() && *now >= 0.0).map(|now| now.floor() as u64)
                    {
                        {
                            let mut control = input.borrow_mut();
                            control.drawn = Some(draw);
                        }
                        let is_survival = state.borrow().survival_sandbox.is_some();
                        if is_survival {
                            let pressed = input.borrow().contact.filter(|contact| contact.button == 0
                                && canvas.has_pointer_capture(contact.id) && draw.matches(contact.draw));
                            let send = {
                                let mut world = state.borrow_mut();
                                let held = pressed.and_then(|press| match aim_target(&world, draw.camera) {
                                    Some(ActionTarget::Block(hit)) => Some((press.serial, hit)),
                                    _ => None,
                                });
                                world.survival_sandbox.as_mut().and_then(|scope|
                                    scope.note_frame(draw.camera, held, now))
                            };
                            if let (Some(command), Some(TerrainPreview::Live { mining: Some(mining), .. })) =
                                (send, &mut terrain)
                            {
                                if !mining(command.hit, command.stage) {
                                    if let Some(scope) = state.borrow_mut().survival_sandbox.as_mut() {
                                        scope.invalidate();
                                    }
                                }
                                if !frame_is_current(&frame_owner) { return; }
                            }
                        }
                        let draft = input.borrow_mut().click.take();
                        let claimed = {
                            let mut world = state.borrow_mut();
                            if let Some(surface) = world.sandbox.as_mut() {
                                surface.note_draw(draw.camera, true, now);
                            }
                            draft.filter(|(_, pressed)| draw.matches(*pressed)).and_then(|(command, _)| {
                                let hit = sandbox_hit(&world, command, draw.camera)?;
                                world.sandbox.as_mut()?.queue_click(hit, command, draw.camera, now).then_some((hit, command))
                            })
                        };
                        if let (Some((hit, command)), Some(TerrainPreview::Live { action, .. })) =
                            (claimed, &mut terrain)
                        {
                            action(ActionTarget::Block(hit), command);
                            if !frame_is_current(&frame_owner) { return; }
                        }
                    }
                } else {
                    cancel_sandbox_input(&canvas, input, state);
                }
            }
            if frame_index == 0 {
                let (backend, label) = renderer.label();

                let _ = status.set_attribute("data-renderer", backend);
                let _ = status.set_attribute("data-state", "ready");
                let source = if terrain.is_some() {
                    "synthetic-network"
                } else {
                    "generated-demo"
                };
                let _ = canvas.set_attribute("data-terrain-source", source);
                status.set_text_content(Some(&format!(
                    "Rust/WebAssembly terrain running on {label}. Multiplayer is pending."
                )));
            }
            frame_index += 1;
            let _ = canvas.set_attribute("data-frame", &frame_index.to_string());
            publish_changed(&canvas, "data-terrain-revision", &mut last_diagnostic_revision,
                revision, |n| n.to_string());
            if let Some((_, columns)) = &live_mesh_cache {
                // Only update potentially allocating diagnostics when a base
                // refresh actually ran (not during camera or entity animation).
                let serial = columns.remesh_serial();
                if last_reported_remesh != Some(serial) {
                    last_reported_remesh = Some(serial);
                    let rebuilt = columns
                        .last_built()
                        .iter()
                        .map(|[x, z]| format!("{x},{z}"))
                        .collect::<Vec<_>>()
                        .join(";");
                    let _ = canvas.set_attribute("data-terrain-remesh-serial", &serial.to_string());
                    let _ = canvas.set_attribute(
                        "data-terrain-column-builds",
                        &columns.build_count().to_string(),
                    );
                    let _ = canvas.set_attribute("data-terrain-remeshed-columns", &rebuilt);
                    let _ = canvas.set_attribute(
                        "data-terrain-mesh-cache",
                        if columns.full_fallback() {
                            "full"
                        } else {
                            "cached"
                        },
                    );
                }
            }
            if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                let mut scene = state.borrow_mut();
                publish_changed(&canvas, "data-terrain-mesh-builds", &mut last_diagnostic_mesh_builds,
                    terrain_mesh_builds, |n| n.to_string());
                publish_changed(&canvas, "data-entity-render-x", &mut last_diagnostic_rendered_x,
                    rendered_lead_x.map(f64::to_bits),
                    |x| x.map_or_else(String::new, |v| format!("{:.5}", f64::from_bits(v))));
                if scene.hurt_flash.is_some() || canvas.has_attribute("data-entity-hurt-id") {
                    let value = rendered_hurt_id.map_or_else(String::new, |id| id.to_string());
                    if canvas.get_attribute("data-entity-hurt-id").as_deref()
                        != Some(value.as_str())
                    {
                        let _ = canvas.set_attribute("data-entity-hurt-id", &value);
                    }
                }
                if rendered_head_yaw.is_some() || last_head_yaw.is_some() {
                    publish_changed(&canvas, "data-entity-head-yaw", &mut last_head_yaw,
                        rendered_head_yaw, |angle| angle.map_or_else(String::new, |value| format!("{value:.3}")));
                }
                if scene.pickup_probe {
                    scene.pickup_rendered |= rendered_pickup_id.is_some();
                    let value = rendered_pickup_id.map_or_else(String::new, |id| id.to_string());
                    if canvas.get_attribute("data-entity-pickup-id").as_deref() != Some(&value) {
                        let _ = canvas.set_attribute("data-entity-pickup-id", &value);
                    }
                }
                publish_changed(&canvas, "data-entities", &mut last_diagnostic_entity_count,
                    scene.entities.len(), |n| n.to_string());
                publish_changed(&canvas, "data-entity-lead-x", &mut last_authoritative_lead_x,
                    scene.entities.first().map(|entity| entity.position[0].to_bits()),
                    |x| x.map_or_else(String::new, |v| format!("{:.3}", f64::from_bits(v))));
            }
            publish_changed(&canvas, "data-vertices", &mut last_diagnostic_vertex_count,
                renderer.count(), |n| n.to_string());
            publish_changed(&canvas, "data-collision", &mut last_diagnostic_collision,
                blocked, |value| if value { "blocked" } else { "clear" });
            let _ = canvas.set_attribute(
                "data-camera",
                &format!(
                    "{:.3},{:.3},{:.3};{:.3},{:.3}",
                    view.position[0],
                    view.position[1],
                    view.position[2],
                    view.yaw,
                    view.pitch
                ),
            );
        }
        if !frame_is_current(&frame_owner) {
            return;
        }
        if scoped_survival_dirt {
            use crate::scoped_survival_dirt::{Stage, BLOCK};
            if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                let mut world = state.borrow_mut();
                if matches!(world.survival_dirt_stage, Some(Stage::Waiting | Stage::Ready)) {
                    let current = world.survival_dirt_promotable && world.connected && world.motion_anchor_ready
                        && !world.bundle_open && world.correction.is_none() && world.survival_dirt_loaded_epoch == Some(world.motion_epoch)
                        && applied_motion_epoch == world.motion_epoch && applied_scene == Some(world.scene_stamp)
                        && world.readonly_observer_drawn_at.is_some_and(|(epoch, _)| epoch == world.motion_epoch)
                        && renderer.count() > 0 && width > 0 && height > 0 && !document.hidden()
                        && grounded == Some(true) && mining_target(&world, camera, view, stance).is_some_and(|(hit, mat)|
                            hit.block == BLOCK && hit.face == voxel_target::Face::South
                                && mat == PreviewMaterial::Soil as u32);
                    world.survival_dirt_stage = Some(if current { Stage::Ready } else { Stage::Waiting });
                }
                publish_changed(&canvas, "data-survival-dirt-stage", &mut last_survival_dirt_stage,
                    world.survival_dirt_stage, |stage| stage.map_or("", Stage::label).to_owned());
            }
        }
        if let Some(TerrainPreview::Live { state, .. }) = &terrain {
            let world = state.borrow();
            if world.secure_profile_view {
                let column = secure_drawn_column.filter(|(epoch, stamp, _)| {
                    width > 0 && height > 0 && !document.hidden() && world.connected
                        && !world.bundle_open && world.correction.is_none() && world.motion_anchor_ready
                        && world.secure_profile_epoch == Some(*epoch)
                        && world.motion_epoch == *epoch && world.scene_stamp == *stamp
                        && world.preview_loaded_epoch == Some(*epoch)
                }).map(|(_, _, column)| column);
                // Avoid allocating strings or mutating the DOM on each RAF.
                if column != last_secure_column {
                    last_secure_column = column;
                    if let Some([x, z]) = column {
                        let _ = canvas.set_attribute("data-secure-profile-chunk", &format!("{x},{z}"));
                    } else {
                        let _ = canvas.remove_attribute("data-secure-profile-chunk");
                    }
                }
            }
        }
        if let Some(adaptive) = demo_adaptive.as_mut() {
            // Do not learn from idle, a layout resize, draw-only HUD work, or a
            // hidden tab. Initial and policy-change resizes settle next tick.
            let moving = frame_index > 0 && moved && !resized && !document.hidden()
                && document.has_focus().unwrap_or(false) && width > 0 && height > 0
                && status.get_attribute("data-state").as_deref() == Some("ready");
            adaptive.observe(timestamp, moving, submitted_terrain);
        }
        if let Some(fps) = demo_fps.as_mut() {
            let ready = frame_index > 0 && !document.hidden() && width > 0 && height > 0
                && status.get_attribute("data-state").as_deref() == Some("ready");
            fps.observe(timestamp, ready, submitted_terrain);
        }
        if dimension_panel.is_some() || vitals_panel.is_some() {
            if let Some(TerrainPreview::Live { state, .. }) = &terrain {
                let world = state.borrow();
                let current_epoch = world.preview_loaded_epoch.filter(|epoch| {
                    width > 0 && height > 0 && !document.hidden() && renderer.count() > 0
                        && world.connected && world.motion_anchor_ready && !world.bundle_open
                        && world.correction.is_none() && *epoch == world.motion_epoch
                        && (!world.secure_profile_view || world.secure_profile_epoch == Some(*epoch))
                        && world.readonly_observer_drawn_at.is_some_and(|(drawn, _)| drawn == *epoch)
                });
                if let Some(panel) = &dimension_panel {
                    let label = world.preview_dimension_loaded
                        .filter(|(epoch, _)| Some(*epoch) == current_epoch).map(|(_, label)| label);
                    panel.borrow_mut().set(label);
                }
                if let Some(panel) = &vitals_panel {
                    panel.borrow_mut().set(if current_epoch.is_some() { world.preview_vitals } else { Vitals::default() });
                }
            }
        }
        if let (Some(panel), Some(TerrainPreview::Live { state, .. })) = (&presence, &terrain) {
            let world = state.borrow();
            let ids = drawn_presence.as_ref().filter(|(epoch, stamp, _)| {
                width > 0 && height > 0 && !document.hidden()
                    && world.connected && world.motion_anchor_ready && !world.bundle_open
                    && *epoch == world.motion_epoch && *stamp == world.scene_stamp
            }).map(|(_, _, ids)| ids.as_slice()).unwrap_or(&[]);
            let names = world.preview_names.as_deref().unwrap_or(&[]);
            let visible_names = ids.iter().filter_map(|id| {
                names.iter().find(|(actor, _)| actor == id).map(|(_, name)| name.as_str())
            }).take(8).collect::<Vec<_>>();
            panel.borrow_mut().set(&document, &visible_names);
        }
        if let Some((state, input)) = &sandbox {
            let drawn = input.borrow().drawn;
            let ready = drawn.is_some_and(|draw| sandbox_event_ready(&browser, &document, &canvas, state, draw));
            let world = state.borrow();
            if let Some(surface) = world.survival_sandbox.as_ref() {
                for (name, value) in [
                    ("data-survival-sandbox-input-ready", bool_attr(ready)),
                    ("data-survival-sandbox-state", surface.phase().label()),
                ] {
                    if canvas.get_attribute(name).as_deref() != Some(value) {
                        let _ = canvas.set_attribute(name, value);
                    }
                }
                let confirmed = surface.confirmed().to_string();
                if canvas.get_attribute("data-survival-sandbox-confirmed").as_deref() != Some(&confirmed) {
                    let _ = canvas.set_attribute("data-survival-sandbox-confirmed", &confirmed);
                }
            }
            if let Some(surface) = world.sandbox.as_ref() {
                for (name, value) in [
                    ("data-sandbox-input-ready", bool_attr(ready)),
                    ("data-sandbox-state", surface.phase_label()),
                    ("data-sandbox-action-state", surface.detail_label()),
                ] {
                    if canvas.get_attribute(name).as_deref() != Some(value) {
                        let _ = canvas.set_attribute(name, value);
                    }
                }
                let confirmed = surface.confirmed().to_string();
                if canvas.get_attribute("data-sandbox-confirmed").as_deref() != Some(&confirmed) {
                    let _ = canvas.set_attribute("data-sandbox-confirmed", &confirmed);
                }
            }
        }
        if let Some(state) = roundtrip.as_ref() {
            let world = state.borrow();
            if let Some(stage) = world.creative_roundtrip.as_ref().and_then(creative_roundtrip::Surface::current_stage) {
                if canvas.get_attribute("data-creative-roundtrip-stage").as_deref() != Some(stage.label()) {
                    let _ = canvas.set_attribute("data-creative-roundtrip-stage", stage.label());
                }
            }
        }
        match browser.request_animation_frame(active_callback.as_ref().as_ref().unchecked_ref()) {
            Ok(id) => {
                let kept = FRAME.with(|slot| {
                    let mut slot = slot.borrow_mut();
                    if let Some(frame) =
                        slot.as_mut().filter(|f| Rc::ptr_eq(&f.owner, &frame_owner))
                    {
                        frame.pending = Some(id);
                        true
                    } else {
                        false
                    }
                });
                if !kept {
                    let _ = browser.cancel_animation_frame(id);
                }
            }
            Err(_) => {
                if frame_is_current(&frame_owner) {
                    set_failed(&status, "The browser stopped scheduling terrain frames.");
                    retire_fixture(&frame_owner);
                }
            }
        }
    });
    let pending = window.request_animation_frame(callback.as_ref().unchecked_ref())?;
    if fixture.is_some() {
        let retired = RETIRED_DEBUG.with(|debug| debug.borrow_mut().take());
        drop(retired);
        for attr in [
            "data-frame",
            "data-camera",
            "data-vertices",
            "data-terrain-source",
            "data-terrain-revision",
            "data-terrain-remesh-serial",
            "data-terrain-column-builds",
            "data-terrain-remeshed-columns",
            "data-terrain-mesh-cache",
            "data-terrain-mesh-builds",
            "data-bundle-open",
            "data-entities",
            "data-entity-lead-x",
            "data-entity-render-x",
            "data-entity-hurt-id",
            "data-entity-pickup-id",
            "data-entity-head-yaw",
            "data-touch-active",
            "data-touch-look-enabled",
            "data-touch-look-active",
            "data-mouse-look-enabled",
            "data-mouse-look-active",
            "data-desktop-jump-enabled",
            "data-desktop-jump-active",
            "data-touch-jump-enabled",
            "data-touch-jump-active",
            "data-selected",
            "data-residency-blocked",
            "data-grounded",
            "data-collision",
            "data-placement-outline",
            "data-sandbox-state",
            "data-sandbox-action-state",
            "data-sandbox-input-ready",
            "data-sandbox-confirmed",
            "data-survival-sandbox-state",
            "data-survival-sandbox-input-ready",
            "data-survival-sandbox-confirmed",
        ] {
            let _ = mounted_canvas.remove_attribute(attr);
        }
        if intent_enabled {
            let _ = mounted_canvas.set_attribute(FIXTURE_INPUT_MASK, "0");
        }
        let _ = mounted_canvas.set_attribute("data-fixture-render-active", "true");
    }
    FRAME.with(|slot| {
        *slot.borrow_mut() = Some(RunningFrame {
            owner,
            callback: Rc::new(callback),
            pending: Some(pending),
            window,
            listeners,
            touch: touch_controls,
            diagnostics,
            fixture,
        });
    });
    Ok(())
}
