//! Read-only drag look for the fixed Local Preview canvas. No network handles
//! or movement/action hooks live in these event listeners.

use std::{cell::RefCell, rc::Rc};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, MouseEvent, PointerEvent};

const MAX_DELTA: f64 = 96.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PreviewLookKind {
    Touch,
    Mouse,
}

impl PreviewLookKind {
    fn accepts(self, event: &PointerEvent) -> bool {
        event.is_trusted()
            && match self {
                Self::Touch => event.pointer_type() == "touch",
                Self::Mouse => event.pointer_type() == "mouse" && event.is_primary(),
            }
    }

    fn uses_capture(self) -> bool {
        self == Self::Touch
    }

    pub(crate) fn diagnostics(self) -> (&'static str, &'static str) {
        match self {
            Self::Touch => ("data-touch-look-enabled", "data-touch-look-active"),
            Self::Mouse => ("data-mouse-look-enabled", "data-mouse-look-active"),
        }
    }
}

fn focused_mouse(document: &Document, canvas: &HtmlCanvasElement) -> bool {
    !document.hidden()
        && document.has_focus().unwrap_or(false)
        && document
            .active_element()
            .is_some_and(|active| active.is_same_node(Some(canvas.as_ref())))
}

#[derive(Clone, Copy, Debug)]
struct Contact {
    id: i32,
    point: [i32; 2],
}

#[derive(Debug, Default)]
struct LookInput {
    enabled: bool,
    retired: bool,
    contact: Option<Contact>,
    delta: [f64; 2],
}

impl LookInput {
    fn begin(&mut self, id: i32, point: [i32; 2]) {
        if self.enabled && self.contact.is_none() {
            self.contact = Some(Contact { id, point });
        }
    }

    fn contains(&self, id: i32) -> bool {
        self.contact.is_some_and(|contact| contact.id == id)
    }

    fn move_to(&mut self, id: i32, point: [i32; 2]) {
        if !self.enabled || !self.contains(id) {
            return;
        }
        let previous = self.contact.replace(Contact { id, point }).unwrap().point;
        for i in 0..2 {
            let step = f64::from(point[i]) - f64::from(previous[i]);
            self.delta[i] = (self.delta[i] + step).clamp(-MAX_DELTA, MAX_DELTA);
        }
    }

    fn release(&mut self, id: i32) {
        if self.contains(id) {
            // Normal pointerup leaves the last motion available for this RAF.
            self.contact = None;
        }
    }

    fn clear(&mut self) -> Option<i32> {
        self.delta = [0.0; 2];
        self.contact.take().map(|contact| contact.id)
    }

    fn take_delta(&mut self) -> [f64; 2] {
        std::mem::take(&mut self.delta)
    }
}

fn clear_capture(state: &RefCell<LookInput>, canvas: &HtmlCanvasElement, disable: bool) {
    let cleared = {
        let mut input = state.borrow_mut();
        if disable {
            input.enabled = false;
        }
        input.clear()
    };
    if let Some(id) = cleared {
        if canvas.has_pointer_capture(id) {
            let _ = canvas.release_pointer_capture(id);
        }
    }
}

struct Listener {
    target: EventTarget,
    name: &'static str,
    callback: Closure<dyn FnMut(JsValue)>,
}

impl Listener {
    fn install<T: JsCast + 'static>(
        target: &EventTarget,
        name: &'static str,
        mut handle: impl FnMut(T) + 'static,
    ) -> Result<Self, JsValue> {
        let callback = Closure::<dyn FnMut(JsValue)>::new(move |value: JsValue| {
            if let Ok(event) = value.dyn_into::<T>() {
                handle(event);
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

pub(crate) struct PreviewLook {
    state: Rc<RefCell<LookInput>>,
    canvas: HtmlCanvasElement,
    kind: PreviewLookKind,
    listeners: Vec<Listener>,
}

impl PreviewLook {
    pub(crate) fn mount(
        canvas: &HtmlCanvasElement,
        kind: PreviewLookKind,
    ) -> Result<Self, JsValue> {
        let document = canvas
            .owner_document()
            .ok_or_else(|| JsValue::from_str("preview look requires a document"))?;
        let window = document
            .default_view()
            .ok_or_else(|| JsValue::from_str("preview look requires a window"))?;
        let mut this = Self {
            state: Rc::new(RefCell::new(LookInput::default())),
            canvas: canvas.clone(),
            kind,
            listeners: Vec::new(),
        };

        let state = this.state.clone();
        let target = canvas.clone();
        let focus = document.clone();
        this.listeners.push(Listener::install(
            canvas.as_ref(),
            "pointerdown",
            move |event: PointerEvent| {
                if !kind.accepts(&event) {
                    return;
                }
                if kind == PreviewLookKind::Mouse
                    && (!focused_mouse(&focus, &target)
                        || event.alt_key()
                        || event.ctrl_key()
                        || event.meta_key()
                        || event.shift_key())
                {
                    clear_capture(&state, &target, false);
                    return;
                }
                let id = event.pointer_id();
                let (enabled, occupied, same) = {
                    let input = state.borrow();
                    (input.enabled, input.contact.is_some(), input.contains(id))
                };
                if !enabled || event.button() != 0 || event.buttons() != 1 || same {
                    // A malformed/duplicate down cannot retain this owned contact.
                    // Another finger does not cancel the active canvas gesture.
                    if !occupied || same {
                        clear_capture(&state, &target, false);
                    }
                    return;
                }
                if occupied {
                    return;
                }
                if kind.uses_capture() && target.set_pointer_capture(id).is_err() {
                    clear_capture(&state, &target, false);
                    return;
                }
                state
                    .borrow_mut()
                    .begin(id, [event.client_x(), event.client_y()]);
                // Keep compatibility mouse up/down events for button chords;
                // only touch needs to suppress native panning and capture.
                if kind.uses_capture() {
                    event.prevent_default();
                }
                event.stop_propagation();
            },
        )?);

        let state = this.state.clone();
        let target = canvas.clone();
        let focus = document.clone();
        this.listeners.push(Listener::install(
            canvas.as_ref(),
            "pointermove",
            move |event: PointerEvent| {
                let id = event.pointer_id();
                if !kind.accepts(&event) || !state.borrow().contains(id) {
                    return;
                }
                let still_owned = if kind.uses_capture() {
                    target.has_pointer_capture(id)
                } else {
                    focused_mouse(&focus, &target)
                };
                if event.buttons() != 1 || !still_owned {
                    clear_capture(&state, &target, false);
                    return;
                }
                state
                    .borrow_mut()
                    .move_to(id, [event.client_x(), event.client_y()]);
                event.prevent_default();
                event.stop_propagation();
            },
        )?);

        let state = this.state.clone();
        let target = canvas.clone();
        this.listeners.push(Listener::install(
            canvas.as_ref(),
            "pointerup",
            move |event: PointerEvent| {
                let id = event.pointer_id();
                if !kind.accepts(&event) || !state.borrow().contains(id) {
                    return;
                }
                if event.button() == 0
                    && event.buttons() == 0
                    && (!kind.uses_capture() || target.has_pointer_capture(id))
                {
                    state.borrow_mut().release(id);
                    if kind.uses_capture() {
                        let _ = target.release_pointer_capture(id);
                    }
                } else {
                    clear_capture(&state, &target, false);
                }
                event.prevent_default();
                event.stop_propagation();
            },
        )?);

        for name in ["pointercancel", "lostpointercapture"] {
            let state = this.state.clone();
            let target = canvas.clone();
            this.listeners.push(Listener::install(
                canvas.as_ref(),
                name,
                move |event: PointerEvent| {
                    if kind.accepts(&event) && state.borrow().contains(event.pointer_id()) {
                        clear_capture(&state, &target, false);
                    }
                },
            )?);
        }

        if kind == PreviewLookKind::Mouse {
            let state = this.state.clone();
            let target = canvas.clone();
            this.listeners.push(Listener::install(
                canvas.as_ref(),
                "pointerleave",
                move |event: PointerEvent| {
                    if kind.accepts(&event) && state.borrow().contains(event.pointer_id()) {
                        clear_capture(&state, &target, false);
                    }
                },
            )?);
            // In a button chord, primary mouseup can precede the final
            // pointerup. Retire now, without waiting for another move.
            for name in ["mousedown", "mouseup"] {
                let state = this.state.clone();
                let target = canvas.clone();
                this.listeners.push(Listener::install(
                    canvas.as_ref(),
                    name,
                    move |event: MouseEvent| {
                        if event.is_trusted()
                            && event.buttons() != 1
                            && state.borrow().contact.is_some()
                        {
                            clear_capture(&state, &target, false);
                        }
                    },
                )?);
            }
        }

        for (target, name) in [
            (canvas.as_ref(), "blur"),
            (window.as_ref(), "blur"),
            (window.as_ref(), "pagehide"),
        ] {
            let state = this.state.clone();
            let canvas = canvas.clone();
            this.listeners
                .push(Listener::install(target, name, move |event: Event| {
                    if event.is_trusted() {
                        clear_capture(&state, &canvas, true);
                    }
                })?);
        }
        let state = this.state.clone();
        let target = canvas.clone();
        let visibility = document.clone();
        this.listeners.push(Listener::install(
            document.as_ref(),
            "visibilitychange",
            move |event: Event| {
                if event.is_trusted() && visibility.hidden() {
                    clear_capture(&state, &target, true);
                }
            },
        )?);
        Ok(this)
    }

    pub(crate) fn set_enabled(&self, enabled: bool) -> bool {
        if enabled && !self.state.borrow().retired {
            self.state.borrow_mut().enabled = true;
            true
        } else {
            clear_capture(&self.state, &self.canvas, true);
            false
        }
    }

    pub(crate) fn retire(&self) {
        self.state.borrow_mut().retired = true;
        clear_capture(&self.state, &self.canvas, true);
        let (enabled, active) = self.kind.diagnostics();
        let _ = self.canvas.set_attribute(enabled, "false");
        let _ = self.canvas.set_attribute(active, "false");
    }

    pub(crate) fn kind(&self) -> PreviewLookKind {
        self.kind
    }

    pub(crate) fn is_active(&self) -> bool {
        let state = self.state.borrow();
        state.enabled && state.contact.is_some()
    }

    pub(crate) fn take_delta(&self) -> [f64; 2] {
        self.state.borrow_mut().take_delta()
    }

    pub(crate) fn clear(&self) {
        clear_capture(&self.state, &self.canvas, false);
    }
}

impl Drop for PreviewLook {
    fn drop(&mut self) {
        self.listeners.clear();
        clear_capture(&self.state, &self.canvas, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_contact_owns_motion_and_deltas_are_bounded_and_consumed() {
        let mut input = LookInput {
            enabled: true,
            ..LookInput::default()
        };
        input.begin(42, [i32::MIN, i32::MAX]);
        input.begin(43, [1, 2]);
        input.move_to(43, [100, 100]);
        assert_eq!(input.take_delta(), [0.0, 0.0]);
        input.move_to(42, [i32::MAX, i32::MIN]);
        assert_eq!(input.take_delta(), [96.0, -96.0]);
        assert_eq!(input.take_delta(), [0.0, 0.0]);
    }

    #[test]
    fn normal_release_preserves_delta_but_cancellation_discards_it() {
        let mut input = LookInput {
            enabled: true,
            ..LookInput::default()
        };
        input.begin(6, [0, 0]);
        input.move_to(6, [5, 7]);
        input.release(7);
        assert!(input.contains(6));
        input.release(6);
        assert_eq!(input.take_delta(), [5.0, 7.0]);
        input.begin(8, [0, 0]);
        input.move_to(8, [20, -10]);
        assert_eq!(input.clear(), Some(8));
        input.move_to(8, [50, 50]);
        assert_eq!(input.take_delta(), [0.0, 0.0]);
        input.enabled = false;
        input.begin(8, [0, 0]);
        assert!(!input.contains(8));
    }
}
