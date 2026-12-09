//! Opt-in controls for a single synthetic fixture swap, not a player inventory.
//! Mount only inside the controlled loopback fixture. The caller rechecks core
//! and transport state before sending, and must use a weak session reference
//! in the callback so the DOM cannot extend a socket's lifetime.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Element, Event};

const PANEL_ID: &str = "fixture-inventory-swap-controls";
const BUTTON_ID: &str = "fixture-inventory-swap";
const STATUS_ID: &str = "fixture-inventory-swap-status";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InventorySwapView {
    Waiting,
    Ready,
    Pending,
    Unavailable,
    Disconnected,
}

impl InventorySwapView {
    fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::Waiting => ("waiting", "Waiting for the fixture inventory."),
            Self::Ready => ("ready", "The fixture inventory is ready for a swap."),
            Self::Pending => ("pending", "Waiting for the server's inventory snapshot."),
            Self::Unavailable => ("unavailable", "Swap is unavailable for this fixture."),
            Self::Disconnected => ("disconnected", "The fixture is disconnected."),
        }
    }
}

type SwapCallback = Box<dyn FnMut() -> Result<(), JsValue>>;

struct Contents {
    panel: Element,
    button: Element,
    status: Element,
    view: Cell<InventorySwapView>,
    on_swap: RefCell<Option<SwapCallback>>,
}

impl Contents {
    fn render(&self, next: InventorySwapView) -> Result<(), JsValue> {
        // A completed control cannot be resurrected by a delayed view update.
        if self.view.get() == InventorySwapView::Disconnected {
            return Ok(());
        }
        self.view.set(next);
        if next == InventorySwapView::Disconnected {
            self.on_swap.borrow_mut().take();
        }
        if next != InventorySwapView::Ready {
            self.button.set_attribute("disabled", "")?;
        }
        let (state, description) = next.presentation();
        self.button.set_attribute("data-state", state)?;
        self.panel.set_attribute("data-state", state)?;
        if self.status.text_content().as_deref() != Some(description) {
            self.status.set_text_content(Some(description));
        }
        if next == InventorySwapView::Ready {
            self.button.remove_attribute("disabled")?;
        }
        Ok(())
    }

    fn activate(&self) {
        if self.view.get() != InventorySwapView::Ready {
            return;
        }
        // Lock before handing off even if the transport has not yet updated
        // its view. A second event cannot enqueue a duplicate swap.
        if self.render(InventorySwapView::Pending).is_err() {
            return;
        }
        let callback = self.on_swap.borrow_mut().take();
        let Some(mut callback) = callback else {
            let _ = self.render(InventorySwapView::Unavailable);
            return;
        };
        let result = callback();
        if self.view.get() != InventorySwapView::Disconnected {
            self.on_swap.borrow_mut().replace(callback);
            if result.is_err() && self.view.get() == InventorySwapView::Pending {
                // Do not display a transport error that might include details
                // unrelated to this UI; the caller owns session reporting.
                let _ = self.render(InventorySwapView::Unavailable);
            }
        }
    }
}

pub(crate) struct InventorySwapControl {
    contents: Rc<Contents>,
    listener: Closure<dyn FnMut(Event)>,
}

impl InventorySwapControl {
    pub(crate) fn mount(
        parent: &Element,
        on_swap: impl FnMut() -> Result<(), JsValue> + 'static,
    ) -> Result<Self, JsValue> {
        let document = parent
            .owner_document()
            .ok_or_else(|| JsValue::from_str("fixture controls require a document"))?;

        if [PANEL_ID, BUTTON_ID, STATUS_ID]
            .iter()
            .any(|id| document.get_element_by_id(id).is_some())
        {
            return Err(JsValue::from_str(
                "fixture inventory controls are already mounted",
            ));
        }
        let panel = document.create_element("section")?;
        panel.set_id(PANEL_ID);
        panel.set_attribute("aria-label", "Synthetic inventory fixture")?;
        let button = document.create_element("button")?;
        button.set_id(BUTTON_ID);
        button.set_attribute("type", "button")?;
        button.set_attribute("aria-describedby", STATUS_ID)?;
        // Hotbar index zero is shown to the player as hotbar slot one.
        button.set_text_content(Some("Swap inventory slot 9 with hotbar slot 1"));
        let status = document.create_element("p")?;
        status.set_id(STATUS_ID);
        status.set_attribute("role", "status")?;
        status.set_attribute("aria-live", "polite")?;
        status.set_attribute("aria-atomic", "true")?;
        panel.append_child(&button)?;
        panel.append_child(&status)?;

        let contents = Rc::new(Contents {
            panel,
            button,
            status,
            view: Cell::new(InventorySwapView::Waiting),
            on_swap: RefCell::new(Some(Box::new(on_swap))),
        });
        contents.render(InventorySwapView::Waiting)?;
        let state = Rc::clone(&contents);
        let listener = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if event.is_trusted() {
                state.activate();
            }
        });
        contents
            .button
            .add_event_listener_with_callback("click", listener.as_ref().unchecked_ref())?;
        let control = Self { contents, listener };
        // From this point Drop also removes the installed listener if append fails.
        parent.append_child(&control.contents.panel)?;
        Ok(control)
    }

    /// Ready must represent a fresh authoritative, sendable fixture state.
    /// Disconnected is terminal; drop and remount for a separate session.
    pub(crate) fn update(&self, view: InventorySwapView) -> Result<(), JsValue> {
        self.contents.render(view)
    }
}

impl Drop for InventorySwapControl {
    fn drop(&mut self) {
        let _ = self
            .contents
            .button
            .remove_event_listener_with_callback("click", self.listener.as_ref().unchecked_ref());
        let _ = self.contents.render(InventorySwapView::Disconnected);
        self.contents.panel.remove();
    }
}
