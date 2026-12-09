//! Opt-in soft controls for the controlled local preview, not desktop input.
//! A clone of TouchInput contains no transport, so DOM cannot retain a socket.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Document, Element, Event, EventTarget, KeyboardEvent, PointerEvent};

const PANEL_ID: &str = "fixture-touch-controls";
const MAX_POINTERS: usize = 10;
const MAX_DOOR_TAP_DRAG_PX: i32 = 10;
const CSS: &str = r#"
#fixture-touch-controls {
    position:fixed; z-index:10; box-sizing:border-box;
    left:max(.5rem, env(safe-area-inset-left));
    right:max(.5rem, env(safe-area-inset-right));
    bottom:max(.5rem, env(safe-area-inset-bottom));
    display:flex; justify-content:space-between; align-items:flex-end; pointer-events:none;
    --fixture-control-size:clamp(48px, 12vh, 64px);
}
#fixture-touch-controls .fixture-dpad {
    display:grid; grid-template-columns:repeat(3, var(--fixture-control-size)); gap:4px;
}
#fixture-touch-controls button {
    width:var(--fixture-control-size); height:var(--fixture-control-size);
    pointer-events:auto; touch-action:none; user-select:none; -webkit-user-select:none;
    background:#182236; border:2px solid #a9bfd7; border-radius:.6rem;
    color:#fff; font:bold 1.1rem system-ui,sans-serif;
    padding:0;
}
#fixture-touch-controls button[data-held="true"] { background:#334f72; }
#fixture-touch-controls button:focus-visible { outline:3px solid #7dd3fc; outline-offset:2px; }
#fixture-touch-controls button:disabled { opacity:.55; pointer-events:none; }
#fixture-touch-controls [data-action="forward"] { grid-row:1; grid-column:2; }
#fixture-touch-controls [data-action="back"] { grid-row:2; grid-column:2; }
#fixture-touch-controls [data-action="left"] { grid-row:2; grid-column:1; }
#fixture-touch-controls [data-action="right"] { grid-row:2; grid-column:3; }
#fixture-touch-controls [data-action="jump"] { border-radius:50%; }
#fixture-touch-controls[data-mode="readonly-preview"] {
    position:static; z-index:auto; justify-content:center; margin-block-start:.75rem;
    --fixture-control-size:clamp(44px, 14vw, 56px);
}
"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
enum Action {
    Forward = 0,
    Back,
    Left,
    Right,
    Jump,
    DoorUse,
}

const BUTTONS: [(Action, &str, &str, &str); 6] = [
    (Action::Forward, "forward", "Hold to move forward", "▲"),
    (Action::Back, "back", "Hold to move backward", "▼"),
    (Action::Left, "left", "Hold to move left", "◀"),
    (Action::Right, "right", "Hold to move right", "▶"),
    (Action::Jump, "jump", "Jump", "Jump"),
    (Action::DoorUse, "use-door", "Use door", "Use door"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TouchSample {
    /// Normalized [right minus left, forward minus back].
    pub(crate) movement: [f32; 2],
    pub(crate) jump: bool,
    pub(crate) active: bool,
}

#[derive(Clone, Copy)]
struct DoorPress {
    pointer: i32,
    origin: [i32; 2],
}

impl DoorPress {
    fn matches(self, event: &PointerEvent) -> bool {
        self.pointer == event.pointer_id()
    }

    fn within_drag_limit(self, event: &PointerEvent) -> bool {
        let dx = event.client_x().abs_diff(self.origin[0]);
        let dy = event.client_y().abs_diff(self.origin[1]);
        let limit = MAX_DOOR_TAP_DRAG_PX as u32;
        dx <= limit && dy <= limit && dx * dx + dy * dy <= limit * limit
    }
}

struct State {
    enabled: bool,
    pointers: BTreeMap<i32, Action>,
    keys: [u8; BUTTONS.len()],
    door_press: Option<DoorPress>,
    door_use_pending: bool,
}

impl State {
    fn held(&self, action: Action) -> bool {
        if action == Action::DoorUse {
            return self.enabled && self.door_press.is_some();
        }
        self.enabled
            && (self.keys[action as usize] != 0 || self.pointers.values().any(|a| *a == action))
    }
}

struct Contents {
    state: RefCell<State>,
    panel: Element,
    buttons: [Option<Element>; BUTTONS.len()],
}

impl Contents {
    fn refresh(&self) {
        let state = self.state.borrow();
        for (action, ..) in BUTTONS {
            let Some(button) = &self.buttons[action as usize] else {
                continue;
            };
            let pressed = if state.held(action) { "true" } else { "false" };
            let _ = button.set_attribute("aria-pressed", pressed);
            let _ = button.set_attribute("data-held", pressed);
        }
    }

    fn clear(&self) {
        let (pointers, door_press) = {
            let mut state = self.state.borrow_mut();
            state.keys.fill(0);
            state.door_use_pending = false;
            (std::mem::take(&mut state.pointers), state.door_press.take())
        };
        for (pointer, action) in pointers.into_iter().chain(
            door_press
                .into_iter()
                .map(|press| (press.pointer, Action::DoorUse)),
        ) {
            if let Some(button) = &self.buttons[action as usize] {
                if button.has_pointer_capture(pointer) {
                    let _ = button.release_pointer_capture(pointer);
                }
            }
        }
        self.refresh();
    }
}

/// Cloneable reader and lifecycle gate. Disconnect is terminal for this mount.
#[derive(Clone)]
pub(crate) struct TouchInput(Rc<Contents>);

impl TouchInput {
    pub(crate) fn enabled(&self) -> bool {
        self.0.state.borrow().enabled
    }

    pub(crate) fn sample(&self) -> TouchSample {
        let state = self.0.state.borrow();
        let held = |action| i32::from(state.held(action));
        let side = held(Action::Right) - held(Action::Left);
        let forward = held(Action::Forward) - held(Action::Back);
        let scale = ((side * side + forward * forward) as f32).sqrt().max(1.0);
        TouchSample {
            movement: [side as f32 / scale, forward as f32 / scale],
            jump: state.held(Action::Jump),
            active: state.enabled
                && (!state.pointers.is_empty() || state.keys.iter().any(|&key| key != 0)),
        }
    }

    /// Consume one completed trusted door tap; DOM never retains transport.
    pub(crate) fn take_door_use(&self) -> bool {
        let mut state = self.0.state.borrow_mut();
        state.enabled && std::mem::take(&mut state.door_use_pending)
    }

    pub(crate) fn clear(&self) {
        self.0.clear();
    }

    pub(crate) fn disconnect(&self) {
        self.0.state.borrow_mut().enabled = false;
        self.clear();
        let _ = self.0.panel.set_attribute("data-state", "disconnected");
        for button in self.0.buttons.iter().flatten() {
            let _ = button.set_attribute("disabled", "");
        }
    }
}

struct Listener {
    target: EventTarget,
    name: &'static str,
    callback: Closure<dyn FnMut(JsValue)>,
}

impl Listener {
    fn install<E: JsCast + 'static>(
        target: &EventTarget,
        name: &'static str,
        mut f: impl FnMut(E) + 'static,
    ) -> Result<Self, JsValue> {
        let callback = Closure::<dyn FnMut(JsValue)>::new(move |value: JsValue| {
            if let Ok(event) = value.dyn_into::<E>() {
                f(event);
            }
        });
        target.add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())?;
        Ok(Self {
            target: target.clone(),
            name,
            callback,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self
            .target
            .remove_event_listener_with_callback(self.name, self.callback.as_ref().unchecked_ref());
    }
}

pub(crate) struct TouchControls {
    input: TouchInput,
    listeners: Vec<Listener>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MountMode {
    Standard,
    Door,
    ReadonlyPreview,
}

impl MountMode {
    fn includes(self, action: Action) -> bool {
        match action {
            Action::Jump => self == Self::Standard,
            Action::DoorUse => self == Self::Door,
            _ => true,
        }
    }
}

impl TouchControls {
    pub(crate) fn mount(parent: &Element) -> Result<Self, JsValue> {
        Self::mount_mode(parent, MountMode::Standard)
    }

    pub(crate) fn mount_door(parent: &Element) -> Result<Self, JsValue> {
        Self::mount_mode(parent, MountMode::Door)
    }

    /// The Local Preview mount has no route or input beyond directional touch.
    pub(crate) fn mount_readonly_preview(parent: &Element) -> Result<Self, JsValue> {
        Self::mount_mode(parent, MountMode::ReadonlyPreview)
    }

    fn mount_mode(parent: &Element, mode: MountMode) -> Result<Self, JsValue> {
        let touch_only = mode == MountMode::ReadonlyPreview;
        let document = parent
            .owner_document()
            .ok_or_else(|| JsValue::from_str("touch controls require a document"))?;
        let window = document
            .default_view()
            .ok_or_else(|| JsValue::from_str("touch controls require a window"))?;
        if touch_only && !document.get_element_by_id("local-preview-touch")
            .is_some_and(|mount| mount.is_same_node(Some(parent.as_ref())))
        {
            return Err(JsValue::from_str("read-only touch controls require the Local Preview mount"));
        }
        if document.get_element_by_id(PANEL_ID).is_some() {
            return Err(JsValue::from_str(
                "fixture touch controls are already mounted",
            ));
        }
        let panel = document.create_element("section")?;
        panel.set_id(PANEL_ID);
        panel.set_attribute("data-state", "enabled")?;
        panel.set_attribute("aria-label", "Fixture movement controls")?;
        if touch_only {
            panel.set_attribute("data-mode", "readonly-preview")?;
        }
        let css = document.create_element("style")?;
        css.set_text_content(Some(CSS));
        panel.append_child(&css)?;

        let dpad = document.create_element("div")?;
        dpad.set_class_name("fixture-dpad");
        dpad.set_attribute("role", "group")?;
        dpad.set_attribute("aria-label", "Movement directions")?;
        panel.append_child(&dpad)?;

        let mut buttons = std::array::from_fn(|_| None);
        for (action, name, label, text) in BUTTONS {
            if !mode.includes(action) {
                continue;
            }
            let button = document.create_element("button")?;
            button.set_id(&format!("fixture-touch-{name}"));
            button.set_attribute("type", "button")?;
            button.set_attribute("data-action", name)?;
            button.set_attribute("aria-label", label)?;
            if touch_only {
                // Hardware keyboard stays on the canvas; these buttons are
                // only for genuine held touch contacts.
                button.set_attribute("tabindex", "-1")?;
            }
            button.set_text_content(Some(text));
            let container = if matches!(action, Action::Jump | Action::DoorUse) {
                &panel
            } else {
                &dpad
            };
            container.append_child(&button)?;
            buttons[action as usize] = Some(button);
        }

        let contents = Rc::new(Contents {
            state: RefCell::new(State {
                enabled: true,
                pointers: BTreeMap::new(),
                keys: [0; BUTTONS.len()],
                door_press: None,
                door_use_pending: false,
            }),
            panel,
            buttons,
        });
        contents.refresh();
        let mut control = Self {
            input: TouchInput(contents),
            listeners: Vec::new(),
        };
        for (action, ..) in BUTTONS {
            if let Some(button) = control.input.0.buttons[action as usize].clone() {
                if action == Action::DoorUse {
                    control.attach_door_button(&document, &button)?;
                } else {
                    control.attach_button(action, &button, touch_only)?;
                }
            }
        }
        for event in ["blur", "pagehide"] {
            let input = control.handle();
            control.listeners.push(Listener::install(
                window.as_ref(),
                event,
                move |_: Event| input.clear(),
            )?);
        }
        let input = control.handle();
        let visibility = document.clone();
        control.listeners.push(Listener::install(
            document.as_ref(),
            "visibilitychange",
            move |_: Event| {
                if visibility.hidden() {
                    input.clear();
                }
            },
        )?);
        parent.append_child(&control.input.0.panel)?;
        Ok(control)
    }

    pub(crate) fn handle(&self) -> TouchInput {
        self.input.clone()
    }

    fn attach_door_button(&mut self, document: &Document, button: &Element) -> Result<(), JsValue> {
        let target = button.clone();
        let input = self.handle();
        self.listeners.push(Listener::install(
            button.as_ref(),
            "pointerdown",
            move |event: PointerEvent| {
                if !event.is_trusted() || event.pointer_type() != "touch" || event.button() != 0 {
                    return;
                }
                let pointer = event.pointer_id();
                {
                    let state = input.0.state.borrow();
                    if !state.enabled
                        || state.door_press.is_some()
                        || state.door_use_pending
                        || state.pointers.len() >= MAX_POINTERS
                        || state.pointers.contains_key(&pointer)
                    {
                        return;
                    }
                }
                if target.set_pointer_capture(pointer).is_err() {
                    return;
                }
                input.0.state.borrow_mut().door_press = Some(DoorPress {
                    pointer,
                    origin: [event.client_x(), event.client_y()],
                });
                input.0.refresh();
                event.prevent_default();
                event.stop_propagation();
            },
        )?);

        let target = button.clone();
        let input = self.handle();
        self.listeners.push(Listener::install(
            button.as_ref(),
            "pointermove",
            move |event: PointerEvent| {
                if !event.is_trusted() {
                    return;
                }
                let cancelled = {
                    let mut state = input.0.state.borrow_mut();
                    if state.door_press.is_some_and(|press| {
                        press.matches(&event) && !press.within_drag_limit(&event)
                    }) {
                        state.door_press.take();
                        true
                    } else {
                        false
                    }
                };
                if cancelled {
                    let pointer = event.pointer_id();
                    if target.has_pointer_capture(pointer) {
                        let _ = target.release_pointer_capture(pointer);
                    }
                    input.0.refresh();
                }
            },
        )?);

        let target = button.clone();
        let doc = document.clone();
        let input = self.handle();
        self.listeners.push(Listener::install(
            button.as_ref(),
            "pointerup",
            move |event: PointerEvent| {
                if !event.is_trusted() || event.pointer_type() != "touch" {
                    return;
                }
                let press = {
                    let mut state = input.0.state.borrow_mut();
                    if !state.enabled
                        || !state.door_press.is_some_and(|press| press.matches(&event))
                    {
                        return;
                    }
                    state.door_press.take()
                };
                if press.is_some_and(|press| press.within_drag_limit(&event))
                    && target.has_pointer_capture(event.pointer_id())
                    && doc
                        .element_from_point(event.client_x() as f32, event.client_y() as f32)
                        .is_some_and(|element| element.is_same_node(Some(target.as_ref())))
                {
                    input.0.state.borrow_mut().door_use_pending = true;
                }
                input.0.refresh();
                event.prevent_default();
                event.stop_propagation();
            },
        )?);

        for name in ["pointercancel", "lostpointercapture"] {
            let input = self.handle();
            self.listeners.push(Listener::install(
                button.as_ref(),
                name,
                move |event: PointerEvent| {
                    if !event.is_trusted() {
                        return;
                    }
                    let cancelled = {
                        let mut state = input.0.state.borrow_mut();
                        if state.door_press.is_some_and(|press| press.matches(&event)) {
                            state.door_press.take();
                            true
                        } else {
                            false
                        }
                    };
                    if cancelled {
                        input.0.refresh();
                    }
                },
            )?);
        }
        self.listeners.push(Listener::install(
            button.as_ref(),
            "contextmenu",
            move |event: Event| event.prevent_default(),
        )?);
        Ok(())
    }

    fn attach_button(
        &mut self,
        action: Action,
        button: &Element,
        touch_only: bool,
    ) -> Result<(), JsValue> {
        let target = button.clone();
        let input = self.handle();
        self.listeners.push(Listener::install(
            button.as_ref(),
            "pointerdown",
            move |event: PointerEvent| {
                if !event.is_trusted() || event.button() != 0
                    || (touch_only && (event.pointer_type() != "touch" || event.buttons() != 1))
                {
                    return;
                }
                let pointer = event.pointer_id();
                {
                    let state = input.0.state.borrow();
                    if !state.enabled
                        || state.pointers.len() + usize::from(state.door_press.is_some())
                            >= MAX_POINTERS
                        || state.pointers.contains_key(&pointer)
                        || state
                            .door_press
                            .is_some_and(|press| press.pointer == pointer)
                    {
                        return;
                    }
                }
                if target.set_pointer_capture(pointer).is_ok() {
                    input.0.state.borrow_mut().pointers.insert(pointer, action);
                    input.0.refresh();
                    // Prevent default scroll and keyboard-focus stealing.
                    event.prevent_default();
                    event.stop_propagation();
                }
            },
        )?);

        for event in ["pointerup", "pointercancel", "lostpointercapture"] {
            let input = self.handle();
            self.listeners.push(Listener::install(
                button.as_ref(),
                event,
                move |event: PointerEvent| {
                    if !event.is_trusted() || (touch_only && event.pointer_type() != "touch") {
                        return;
                    }
                    let released = {
                        let mut state = input.0.state.borrow_mut();
                        let pointer = event.pointer_id();
                        if state.pointers.get(&pointer) == Some(&action) {
                            state.pointers.remove(&pointer);
                            true
                        } else {
                            false
                        }
                    };
                    if released {
                        input.0.refresh();
                    }
                },
            )?);
        }

        if touch_only {
            // No key listeners and no click-to-activate path. Prevent the
            // secondary button activation generated by a touch or keyboard.
            for event in ["click", "contextmenu"] {
                self.listeners.push(Listener::install(
                    button.as_ref(),
                    event,
                    move |event: Event| {
                        event.prevent_default();
                        event.stop_propagation();
                    },
                )?);
            }
            return Ok(());
        }
        for (event, pressed) in [("keydown", true), ("keyup", false)] {
            let input = self.handle();
            self.listeners.push(Listener::install(
                button.as_ref(),
                event,
                move |event: KeyboardEvent| {
                    if !event.is_trusted() {
                        return;
                    }
                    let key = match event.code().as_str() {
                        "Space" => 1,
                        "Enter" => 2,
                        "NumpadEnter" => 4,
                        _ => return,
                    };
                    if !input.enabled() {
                        return;
                    }
                    {
                        let mut state = input.0.state.borrow_mut();
                        if pressed {
                            state.keys[action as usize] |= key;
                        } else {
                            state.keys[action as usize] &= !key;
                        }
                    }
                    input.0.refresh();
                    event.prevent_default();
                    event.stop_propagation();
                },
            )?);
        }
        let input = self.handle();
        self.listeners.push(Listener::install(
            button.as_ref(),
            "blur",
            move |_: Event| {
                input.0.state.borrow_mut().keys[action as usize] = 0;
                input.0.refresh();
            },
        )?);
        self.listeners.push(Listener::install(
            button.as_ref(),
            "contextmenu",
            move |event: Event| {
                event.prevent_default();
            },
        )?);
        Ok(())
    }
}

impl Drop for TouchControls {
    fn drop(&mut self) {
        self.listeners.clear();
        self.input.disconnect();
        self.input.0.panel.remove();
    }
}
