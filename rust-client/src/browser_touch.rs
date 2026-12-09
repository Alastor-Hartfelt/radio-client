//! Opt-in soft controls for the controlled local preview, not desktop input.
//! A clone of TouchInput contains no transport, so DOM cannot retain a socket.

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Element, Event, EventTarget, KeyboardEvent, PointerEvent};

const PANEL_ID: &str = "fixture-touch-controls";
const MAX_POINTERS: usize = 10;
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
"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
enum Action {
    Forward = 0,
    Back,
    Left,
    Right,
    Jump,
}

const BUTTONS: [(Action, &str, &str, &str); 5] = [
    (Action::Forward, "forward", "Hold to move forward", "▲"),
    (Action::Back, "back", "Hold to move backward", "▼"),
    (Action::Left, "left", "Hold to move left", "◀"),
    (Action::Right, "right", "Hold to move right", "▶"),
    (Action::Jump, "jump", "Jump", "Jump"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TouchSample {
    /// Normalized [right minus left, forward minus back].
    pub(crate) movement: [f32; 2],
    pub(crate) jump: bool,
    pub(crate) active: bool,
}

struct State {
    enabled: bool,
    pointers: BTreeMap<i32, Action>,
    keys: [u8; BUTTONS.len()],
}

impl State {
    fn held(&self, action: Action) -> bool {
        self.enabled
            && (self.keys[action as usize] != 0 || self.pointers.values().any(|a| *a == action))
    }
}

struct Contents {
    state: RefCell<State>,
    panel: Element,
    buttons: Vec<Element>,
}

impl Contents {
    fn refresh(&self) {
        let state = self.state.borrow();
        for (action, ..) in BUTTONS {
            let button = &self.buttons[action as usize];
            let pressed = if state.held(action) { "true" } else { "false" };
            let _ = button.set_attribute("aria-pressed", pressed);
            let _ = button.set_attribute("data-held", pressed);
        }
    }

    fn clear(&self) {
        let pointers = {
            let mut state = self.state.borrow_mut();
            state.keys.fill(0);
            std::mem::take(&mut state.pointers)
        };
        for (pointer, action) in pointers {
            let button = &self.buttons[action as usize];
            if button.has_pointer_capture(pointer) {
                let _ = button.release_pointer_capture(pointer);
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

    pub(crate) fn clear(&self) {
        self.0.clear();
    }

    pub(crate) fn disconnect(&self) {
        self.0.state.borrow_mut().enabled = false;
        self.clear();
        let _ = self.0.panel.set_attribute("data-state", "disconnected");
        for button in &self.0.buttons {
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

impl TouchControls {
    pub(crate) fn mount(parent: &Element) -> Result<Self, JsValue> {
        let document = parent
            .owner_document()
            .ok_or_else(|| JsValue::from_str("touch controls require a document"))?;
        let window = document
            .default_view()
            .ok_or_else(|| JsValue::from_str("touch controls require a window"))?;
        if document.get_element_by_id(PANEL_ID).is_some() {
            return Err(JsValue::from_str(
                "fixture touch controls are already mounted",
            ));
        }
        let panel = document.create_element("section")?;
        panel.set_id(PANEL_ID);
        panel.set_attribute("data-state", "enabled")?;
        panel.set_attribute("aria-label", "Fixture movement controls")?;
        let css = document.create_element("style")?;
        css.set_text_content(Some(CSS));
        panel.append_child(&css)?;

        let dpad = document.create_element("div")?;
        dpad.set_class_name("fixture-dpad");
        dpad.set_attribute("role", "group")?;
        dpad.set_attribute("aria-label", "Movement directions")?;
        panel.append_child(&dpad)?;

        let mut buttons = Vec::with_capacity(BUTTONS.len());
        for (action, name, label, text) in BUTTONS {
            let button = document.create_element("button")?;
            button.set_id(&format!("fixture-touch-{name}"));
            button.set_attribute("type", "button")?;
            button.set_attribute("data-action", name)?;
            button.set_attribute("aria-label", label)?;
            button.set_text_content(Some(text));
            let container = if action == Action::Jump {
                &panel
            } else {
                &dpad
            };
            container.append_child(&button)?;
            buttons.push(button);
        }

        let contents = Rc::new(Contents {
            state: RefCell::new(State {
                enabled: true,
                pointers: BTreeMap::new(),
                keys: [0; BUTTONS.len()],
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
            control.attach_button(action)?;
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

    fn attach_button(&mut self, action: Action) -> Result<(), JsValue> {
        let button = self.input.0.buttons[action as usize].clone();
        let target = button.clone();
        let input = self.handle();
        self.listeners.push(Listener::install(
            button.as_ref(),
            "pointerdown",
            move |event: PointerEvent| {
                if !event.is_trusted() || event.button() != 0 {
                    return;
                }
                let pointer = event.pointer_id();
                {
                    let state = input.0.state.borrow();
                    if !state.enabled
                        || state.pointers.len() >= MAX_POINTERS
                        || state.pointers.contains_key(&pointer)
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
                    if !event.is_trusted() {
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
