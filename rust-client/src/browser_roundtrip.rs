//! Only used by the fixed roundtrip operator, never by general preview controls.
use super::*;
use crate::voxel_target::Face;

pub(super) fn attach(
    window: &web_sys::Window,
    canvas: &HtmlCanvasElement,
    controls: &Rc<RefCell<Controls>>,
    state: &Rc<RefCell<LiveTerrain>>,
    listeners: &mut Vec<EventListener>,
) -> Result<(), JsValue> {
    let document = window
        .document()
        .ok_or_else(|| err("Creative roundtrip needs a document"))?;
    for (name, down) in [("keydown", true), ("keyup", false)] {
        let controls = controls.clone();
        let target = canvas.clone();
        let state = state.clone();
        let document = document.clone();
        listen(listeners, canvas, name, move |event: KeyboardEvent| {
            if !event.is_trusted() || !fixture_canvas_active(&document, &target) {
                return;
            }
            let direction = match event.code().as_str() {
                "KeyW" => RoundtripDirection::Forward,
                "KeyS" => RoundtripDirection::Back,
                "KeyA" => RoundtripDirection::Left,
                "KeyD" => RoundtripDirection::Right,
                _ => return,
            };
            event.prevent_default();
            let mut world = state.borrow_mut();
            let Some(scope) = world.creative_roundtrip.as_mut() else {
                return;
            };
            let (Some(view), Some(trial)) = (scope.view, scope.trial.as_mut()) else {
                return;
            };
            if down {
                let mut input = controls.borrow_mut();
                let Some(serial) = input.roundtrip_serial.checked_add(1) else {
                    trial.retire();
                    return;
                };
                input.roundtrip_serial = serial;
                input.roundtrip_contact = None;
                input.roundtrip_queued = None;
                trial.key_down(
                    view.anchor,
                    direction,
                    serial,
                    true,
                    event.repeat(),
                    event.alt_key() || event.ctrl_key() || event.meta_key() || event.shift_key(),
                );
            } else {
                trial.key_up(direction, true);
            }
        })?;
    }
    let blur_targets: [(&EventTarget, &'static str); 3] = [
        (canvas.as_ref(), "blur"),
        (window.as_ref(), "blur"),
        (document.as_ref(), "visibilitychange"),
    ];
    for (on, name) in blur_targets {
        let controls = controls.clone();
        let state = state.clone();
        let document = document.clone();
        let canvas = canvas.clone();
        listen(listeners, on, name, move |event: Event| {
            if !event.is_trusted() || (name == "visibilitychange" && !document.hidden()) {
                return;
            }
            let id = controls.borrow().roundtrip_contact.map(|(id, ..)| id);
            clear_fixture_controls(&controls);
            if let Some(id) = id {
                let _ = canvas.release_pointer_capture(id);
            }
            if let Some(scope) = state.borrow_mut().creative_roundtrip.as_mut() {
                scope.click = None;
                if let Some(trial) = scope.trial.as_mut() {
                    trial.clear_input();
                }
            }
        })?;
    }
    let control = controls.clone();
    let canvas_target = canvas.clone();
    let doc = document.clone();
    let world = state.clone();
    listen(
        listeners,
        canvas,
        "pointerdown",
        move |event: PointerEvent| {
            if !event.is_trusted()
                || event.pointer_type() != "mouse"
                || !event.is_primary()
                || !fixture_canvas_active(&doc, &canvas_target)
                || event.alt_key()
                || event.ctrl_key()
                || event.meta_key()
                || event.shift_key()
            {
                return;
            }
            let button = match (event.button(), event.buttons()) {
                (0, 1) => RoundtripClick::Left,
                (2, 2) => RoundtripClick::Right,
                _ => {
                    control.borrow_mut().roundtrip_contact = None;
                    return;
                }
            };
            let stage = world
                .borrow()
                .creative_roundtrip
                .as_ref()
                .and_then(creative_roundtrip::Surface::current_stage);
            if !matches!(
                (stage, button),
                (Some(RoundtripStage::BreakAim), RoundtripClick::Left)
                    | (Some(RoundtripStage::PlaceAim), RoundtripClick::Right)
            ) {
                return;
            }
            let mut input = control.borrow_mut();
            if input.roundtrip_contact.is_some() || input.roundtrip_queued.is_some() {
                return;
            }
            if canvas_target
                .set_pointer_capture(event.pointer_id())
                .is_err()
            {
                return;
            }
            let Some(serial) = input.roundtrip_serial.checked_add(1) else {
                return;
            };
            input.roundtrip_serial = serial;
            input.roundtrip_contact = Some((
                event.pointer_id(),
                event.client_x(),
                event.client_y(),
                button,
                serial,
            ));
            // Keep compatibility events: a second mouse button can emit mousedown
            // without a new PointerEvent, and still invalidates the contact.
        },
    )?;
    for name in [
        "pointermove",
        "pointerup",
        "pointercancel",
        "lostpointercapture",
    ] {
        let control = controls.clone();
        let doc = document.clone();
        let target = canvas.clone();
        listen(listeners, canvas, name, move |event: PointerEvent| {
            if !event.is_trusted() || event.pointer_type() != "mouse" || !event.is_primary() {
                return;
            }
            let mut input = control.borrow_mut();
            let Some((id, x, y, button, serial)) = input.roundtrip_contact else {
                return;
            };
            if event.pointer_id() != id {
                return;
            }
            let (expected_button, mask) = match button {
                RoundtripClick::Left => (0, 1),
                RoundtripClick::Right => (2, 2),
            };
            let ok = fixture_canvas_active(&doc, &target)
                && target.has_pointer_capture(id)
                && x.abs_diff(event.client_x()) < 5
                && y.abs_diff(event.client_y()) < 5
                && !(event.alt_key() || event.ctrl_key() || event.meta_key() || event.shift_key());
            if name != "pointermove" || !ok || event.buttons() != mask {
                input.roundtrip_contact = None;
            }
            if name == "pointerup"
                && ok
                && event.button() == expected_button
                && event.buttons() == 0
            {
                input.roundtrip_queued = Some((button, serial));
                event.prevent_default();
            }
        })?;
    }
    for name in ["mousedown", "mouseup"] {
        let control = controls.clone();
        listen(listeners, canvas, name, move |event: MouseEvent| {
            if !event.is_trusted() {
                return;
            }
            let mut input = control.borrow_mut();
            if input.roundtrip_contact.is_some_and(|(_, _, _, button, _)| {
                event.buttons() != if button == RoundtripClick::Left { 1 } else { 2 }
            }) {
                input.roundtrip_contact = None;
            }
        })?;
    }
    listen(
        listeners,
        canvas,
        "contextmenu",
        move |event: MouseEvent| {
            if event.is_trusted() {
                event.prevent_default();
            }
        },
    )?;
    Ok(())
}

pub(super) fn authority_view(world: &LiveTerrain, correction: u64) -> creative_roundtrip::View {
    let col = world.cache.column([0, 0]);
    let exact = world.connected
        && world.motion_anchor_ready
        && col.is_some_and(|c| c.contains_section_y(0))
        && world.cache.columns().len() == 1;
    let kind = |[x, y, z]: [i32; 3]| {
        if !exact {
            return creative_roundtrip::Tile::Unknown;
        }
        match world.cache.world().block(x, y, z) {
            crate::world::AIR => creative_roundtrip::Tile::Air,
            id if id == crate::terrain_view::PreviewMaterial::Stone as u32 => {
                creative_roundtrip::Tile::Stone
            }
            _ => creative_roundtrip::Tile::Unknown,
        }
    };
    creative_roundtrip::View {
        anchor: creative_roundtrip::Anchor {
            epoch: world.motion_epoch,
            correction,
        },
        terrain: world.scene_stamp.terrain,
        target: kind(creative_roundtrip::TARGET),
        floor: kind(creative_roundtrip::FLOOR),
        exact_owned_lane: exact,
        creative_mode: world.player_status.mode == Some(GameMode::Creative),
        unbundled: !world.bundle_open,
    }
}

pub(super) fn direction(state: &RefCell<LiveTerrain>, focus: bool, motion_ready: bool) -> f32 {
    let mut world = state.borrow_mut();
    let Some(scope) = world.creative_roundtrip.as_mut() else {
        return 0.0;
    };
    if !focus || !motion_ready || scope.draw.is_none() {
        if let Some(trial) = scope.trial.as_mut() {
            trial.clear_input();
        }
    }
    match scope.input().map(|(direction, _)| direction) {
        Some(RoundtripDirection::Forward) => 1.0,
        Some(RoundtripDirection::Back) => -1.0,
        _ => 0.0,
    }
}

pub(super) fn claim_ray(
    state: &RefCell<LiveTerrain>,
    button: RoundtripClick,
    serial: u64,
    camera: Camera,
    applied_scene: Option<SceneRevisions>,
) -> Option<(ActionTarget, FixtureAction)> {
    let mut world = state.borrow_mut();
    let stamp = world.scene_stamp;
    let ready = world
        .creative_roundtrip
        .as_ref()
        .is_some_and(|scope| scope.valid() && scope.draw == Some(stamp))
        && applied_scene == Some(stamp);
    if !ready {
        return None;
    }
    let hit = match button {
        RoundtripClick::Left => match aim_target(&world, camera) {
            Some(ActionTarget::Block(hit)) => Some(hit),
            _ => None,
        },
        RoundtripClick::Right => placement_target(&world, camera)
            .filter(|(_, destination)| *destination == creative_roundtrip::TARGET)
            .map(|(hit, _)| hit),
    }?;
    world.creative_roundtrip.as_mut()?.click = Some((
        button,
        serial,
        creative_roundtrip::Aim {
            block: hit.block,
            face: match hit.face {
                Face::South => creative_roundtrip::HitFace::South,
                Face::Up => creative_roundtrip::HitFace::Up,
                _ => creative_roundtrip::HitFace::Other,
            },
            cursor: hit.cursor,
            distance: hit.distance,
            yaw: camera.yaw.to_degrees() - 180.0,
            pitch: -camera.pitch.to_degrees(),
            exact_plain_stone_selected: false,
        },
    ));
    Some((
        ActionTarget::Block(hit),
        match button {
            RoundtripClick::Left => FixtureAction::Break,
            RoundtripClick::Right => FixtureAction::Use,
        },
    ))
}

pub(super) fn record_draw(state: &RefCell<LiveTerrain>, camera: Camera, blocked: bool) {
    let mut world = state.borrow_mut();
    let stamp = world.scene_stamp;
    if let Some(scope) = world
        .creative_roundtrip
        .as_mut()
        .filter(|scope| scope.valid())
    {
        if let Some(view) = scope.view {
            scope.draw = Some(stamp);
            if let Some(trial) = scope.trial.as_mut() {
                trial.drawn(view, true);
            } else {
                scope.trial = creative_roundtrip::Roundtrip::new(
                    view,
                    creative_roundtrip::Pose {
                        x: camera.position[0],
                        feet_y: camera.position[1] - EYE_HEIGHT,
                        z: camera.position[2],
                        grounded: true,
                        collided: blocked,
                    },
                    true,
                );
            }
        }
    }
}
