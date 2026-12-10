//! Opt-in controls for the isolated authoritative recipe-fill fixture.
//! Optional separate pickup path for one confirmed recipe. No predicted items.

use crate::{fixture_craft::OAK_PLANKS_ID, inventory_wire::ItemStack};

fn fixture_planks(stack: ItemStack) -> bool {
    stack.item_id == OAK_PLANKS_ID && stack.count == 4
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CraftChoice {
    pub(crate) menu_id: i32,
    pub(crate) recipe_id: i32,
}

impl CraftChoice {
    fn is_valid(self) -> bool {
        self.menu_id > 0 && self.recipe_id >= 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CraftPanelState {
    /// Menu or approved recipe is not yet known and authoritative.
    Waiting,
    Ready(CraftChoice),
    Pending,
    /// The caller observed authoritative contents after the fill request.
    Confirmed(Option<ItemStack>),
    PickupReady(CraftChoice, ItemStack),
    PickupPending,
    PickupConfirmed(ItemStack),
    Unavailable,
    Closed,
}

#[derive(Default)]
struct RequestGate {
    // A network callback may accept the request before the fixture's next
    // view update. Until that update, a second event must not resend it.
    in_flight: Option<CraftChoice>,
    pickup_in_flight: Option<CraftChoice>,
}

impl RequestGate {
    fn view(&mut self, state: CraftPanelState) -> CraftPanelState {
        match state {
            CraftPanelState::Ready(choice) if !choice.is_valid() => {
                self.in_flight = None;
                CraftPanelState::Waiting
            }
            CraftPanelState::Ready(choice) if self.in_flight == Some(choice) => {
                CraftPanelState::Pending
            }
            CraftPanelState::PickupReady(choice, stack)
                if !choice.is_valid() || !fixture_planks(stack) =>
            {
                self.pickup_in_flight = None;
                CraftPanelState::Unavailable
            }
            CraftPanelState::PickupReady(choice, _) if self.pickup_in_flight == Some(choice) => {
                CraftPanelState::PickupPending
            }
            CraftPanelState::PickupConfirmed(stack) if !fixture_planks(stack) => {
                self.pickup_in_flight = None;
                CraftPanelState::Unavailable
            }
            state => {
                self.in_flight = None;
                self.pickup_in_flight = None;
                state
            }
        }
    }

    fn begin(&mut self, state: CraftPanelState) -> Option<CraftChoice> {
        let CraftPanelState::Ready(choice) = self.view(state) else {
            return None;
        };
        self.in_flight = Some(choice);
        Some(choice)
    }

    fn begin_pickup(&mut self, state: CraftPanelState) -> Option<CraftChoice> {
        let CraftPanelState::PickupReady(choice, _) = self.view(state) else {
            return None;
        };
        self.pickup_in_flight = Some(choice);
        Some(choice)
    }

    fn cancel_pickup(&mut self, choice: CraftChoice) {
        if self.pickup_in_flight == Some(choice) {
            self.pickup_in_flight = None;
        }
    }

    fn cancel(&mut self, choice: CraftChoice) {
        if self.in_flight == Some(choice) {
            self.in_flight = None;
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod dom {
    use super::{CraftChoice, CraftPanelState, RequestGate};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    use wasm_bindgen::{closure::Closure, JsCast, JsValue};
    use web_sys::{Document, Element, Event, HtmlCanvasElement};

    const SECTION_ID: &str = "fixture-craft";
    const BUTTON_ID: &str = "fixture-craft-request";
    const STATUS_ID: &str = "fixture-craft-status";
    const RESULT_ID: &str = "fixture-craft-result";
    const HEADING_ID: &str = "fixture-craft-heading";
    const HELP_ID: &str = "fixture-craft-help";
    const PICKUP_ID: &str = "fixture-craft-pickup";
    const CURSOR_ID: &str = "fixture-craft-cursor";

    type PickupRequest = Box<dyn FnMut(CraftChoice) -> bool>;

    struct PanelState {
        root: Element,
        button: Element,
        status: Element,
        result: Element,
        pickup: Option<(Element, Element)>,
        current: Box<dyn Fn() -> CraftPanelState>,
        gate: RefCell<RequestGate>,
        displayed: Cell<Option<CraftPanelState>>,
        retired: Cell<bool>,
    }

    impl PanelState {
        fn sync(&self) -> Result<(), JsValue> {
            if self.retired.get() {
                return Ok(());
            }
            let current = (self.current)();
            let view = if self.pickup.is_none()
                && matches!(
                    current,
                    CraftPanelState::PickupReady(..)
                        | CraftPanelState::PickupPending
                        | CraftPanelState::PickupConfirmed(_)
                ) {
                CraftPanelState::Unavailable
            } else {
                self.gate.borrow_mut().view(current)
            };
            if self.displayed.get() == Some(view) {
                return Ok(());
            }

            let (key, label, enabled) = match view {
                CraftPanelState::Waiting => {
                    ("waiting", "Waiting for the fixture menu and recipe.", false)
                }
                CraftPanelState::Ready(_) => ("ready", "Ready to request one recipe fill.", true),
                CraftPanelState::Pending => (
                    "pending",
                    "Fill requested. Waiting for server contents.",
                    false,
                ),
                CraftPanelState::Confirmed(_) => ("confirmed", "Server contents received.", false),
                CraftPanelState::PickupReady(..) => (
                    "pickup-ready",
                    "Server confirmed the result. Ready to request one pickup.",
                    false,
                ),
                CraftPanelState::PickupPending => (
                    "pickup-pending",
                    "Pickup requested. Waiting for server confirmation.",
                    false,
                ),
                CraftPanelState::PickupConfirmed(_) => {
                    ("pickup-confirmed", "Server confirmed the pickup.", false)
                }
                CraftPanelState::Unavailable => {
                    ("unavailable", "No recipe result was confirmed.", false)
                }
                CraftPanelState::Closed => ("closed", "Fixture crafting menu closed.", false),
            };
            if enabled {
                self.button.remove_attribute("disabled")?;
            } else {
                self.button.set_attribute("disabled", "")?;
            }
            self.root.set_attribute("data-state", key)?;
            self.status.set_text_content(Some(label));

            let result = match view {
                CraftPanelState::Confirmed(stack) => Some(stack),
                CraftPanelState::PickupReady(_, stack) => Some(Some(stack)),
                _ => None,
            };
            if let Some(stack) = result {
                let text = match stack {
                    Some(stack) => format!(
                        "Read-only result slot: item #{} × {}.",
                        stack.item_id, stack.count
                    ),
                    None => "Read-only result slot: empty.".to_owned(),
                };
                self.result.set_text_content(Some(&text));
                self.result.remove_attribute("hidden")?;
            } else {
                self.result.set_attribute("hidden", "")?;
                self.result.set_text_content(None);
            }
            if let Some((button, cursor)) = self.pickup.as_ref() {
                if matches!(view, CraftPanelState::PickupReady(..)) {
                    button.remove_attribute("disabled")?;
                } else {
                    button.set_attribute("disabled", "")?;
                }
                if matches!(view, CraftPanelState::PickupConfirmed(_)) {
                    cursor.set_text_content(Some("Server-confirmed cursor: oak planks × 4."));
                    cursor.remove_attribute("hidden")?;
                } else {
                    cursor.set_attribute("hidden", "")?;
                    cursor.set_text_content(None);
                }
            }
            self.displayed.set(Some(view));
            Ok(())
        }
    }

    pub(crate) struct CraftPanel {
        state: Rc<PanelState>,
        click: Closure<dyn FnMut(Event)>,
        pickup_click: Option<Closure<dyn FnMut(Event)>>,
    }

    impl CraftPanel {
        /// Mount only in the explicitly enabled loopback fixture. `current`
        /// must read the live authoritative view; `request` must recheck the
        /// menu and chosen recipe and return true only if the request was sent.
        pub(crate) fn mount(
            document: &Document,
            parent: &Element,
            recipe_label: &str,
            current: impl Fn() -> CraftPanelState + 'static,
            request: impl FnMut(CraftChoice) -> bool + 'static,
        ) -> Result<Self, JsValue> {
            Self::mount_inner(document, parent, recipe_label, current, request, None)
        }

        pub(crate) fn mount_pickup(
            document: &Document,
            parent: &Element,
            recipe_label: &str,
            current: impl Fn() -> CraftPanelState + 'static,
            request_fill: impl FnMut(CraftChoice) -> bool + 'static,
            request_pickup: impl FnMut(CraftChoice) -> bool + 'static,
        ) -> Result<Self, JsValue> {
            Self::mount_inner(
                document,
                parent,
                recipe_label,
                current,
                request_fill,
                Some(Box::new(request_pickup)),
            )
        }

        fn mount_inner(
            document: &Document,
            parent: &Element,
            recipe_label: &str,
            current: impl Fn() -> CraftPanelState + 'static,
            mut request: impl FnMut(CraftChoice) -> bool + 'static,
            mut request_pickup: Option<PickupRequest>,
        ) -> Result<Self, JsValue> {
            if document.get_element_by_id(SECTION_ID).is_some() {
                return Err(JsValue::from_str(
                    "Fixture crafting panel is already mounted.",
                ));
            }

            let root = document.create_element("section")?;
            root.set_id(SECTION_ID);
            let external_css = document.get_element_by_id("local-secure-craft-shell").is_some();
            root.set_attribute("aria-labelledby", HEADING_ID)?;
            if !external_css { root.set_attribute("style", "margin-block:1rem;padding:.75rem;border:1px solid currentColor;border-radius:.35rem")?; }

            let heading = document.create_element("h2")?;
            heading.set_id(HEADING_ID);
            heading.set_text_content(Some("Fixture crafting"));
            root.append_child(&heading)?;

            let help = document.create_element("p")?;
            help.set_id(HELP_ID);
            let explanation = if request_pickup.is_some() {
                "Fill once, then request one pickup after a server-confirmed result."
            } else {
                "This requests one ingredient fill and never takes the result."
            };
            help.set_text_content(Some(&format!(
                "Known fixture recipe: {recipe_label}. {explanation}"
            )));
            root.append_child(&help)?;

            let button = document.create_element("button")?;
            button.set_id(BUTTON_ID);
            button.set_attribute("type", "button")?;
            button.set_attribute("disabled", "")?;
            button.set_attribute("aria-describedby", &format!("{HELP_ID} {STATUS_ID}"))?;
            if !external_css { button.set_attribute("style", "font:inherit;padding:.4rem .65rem")?; }
            button.set_text_content(Some("Request one recipe fill"));
            root.append_child(&button)?;

            let status = document.create_element("p")?;
            status.set_id(STATUS_ID);
            status.set_attribute("role", "status")?;
            status.set_attribute("aria-atomic", "true")?;
            root.append_child(&status)?;

            let result = document.create_element("p")?;
            result.set_id(RESULT_ID);
            result.set_attribute("hidden", "")?;
            root.append_child(&result)?;

            let pickup = if request_pickup.is_some() {
                let button = document.create_element("button")?;
                button.set_id(PICKUP_ID);
                button.set_attribute("type", "button")?;
                button.set_attribute("disabled", "")?;
                button.set_attribute("aria-describedby", &format!("{HELP_ID} {STATUS_ID}"))?;
                if !external_css { button.set_attribute("style", "font:inherit;padding:.4rem .65rem")?; }
                button.set_text_content(Some("Take one confirmed result"));
                root.append_child(&button)?;

                let cursor = document.create_element("p")?;
                cursor.set_id(CURSOR_ID);
                cursor.set_attribute("hidden", "")?;
                root.append_child(&cursor)?;
                Some((button, cursor))
            } else {
                None
            };

            let state = Rc::new(PanelState {
                root,
                button,
                status,
                result,
                pickup,
                current: Box::new(current),
                gate: RefCell::new(RequestGate::default()),
                displayed: Cell::new(None),
                retired: Cell::new(false),
            });
            let observed = state.clone();
            let click = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                if !event.is_trusted() || observed.retired.get() {
                    return;
                }
                let current = (observed.current)();
                let chosen = observed.gate.borrow_mut().begin(current);
                if let Some(choice) = chosen {
                    if !request(choice) {
                        observed.gate.borrow_mut().cancel(choice);
                    }
                }
                // Single event listener on a native button; keyboard activation
                // arrives as a trusted click too. Never infer an input or result.
                let _ = observed.sync();
            });
            state
                .button
                .add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
            let mut panel = Self {
                state,
                click,
                pickup_click: None,
            };
            if let Some((button, _)) = panel.state.pickup.as_ref() {
                let observed = panel.state.clone();
                let pickup_click = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                    if !event.is_trusted() || observed.retired.get() {
                        return;
                    }
                    let current = (observed.current)();
                    let choice = observed.gate.borrow_mut().begin_pickup(current);
                    if let Some(choice) = choice {
                        if !request_pickup
                            .as_mut()
                            .is_some_and(|request| request(choice))
                        {
                            observed.gate.borrow_mut().cancel_pickup(choice);
                        }
                    }
                    let _ = observed.sync();
                });
                button.add_event_listener_with_callback(
                    "click",
                    pickup_click.as_ref().unchecked_ref(),
                )?;
                panel.pickup_click = Some(pickup_click);
            }
            panel.sync()?;
            parent.append_child(&panel.state.root)?;
            Ok(panel)
        }

        /// Make a server-dismissed panel inert before restoring focus. A
        /// player currently using different controls must keep that focus.
        pub(crate) fn retire_if_focused(&self, canvas: &HtmlCanvasElement) -> bool {
            if self.state.retired.replace(true) {
                return false;
            }
            let root = &self.state.root;
            let owned_focus = root.owner_document().and_then(|document| document.active_element())
                .is_some_and(|active| root.contains(Some(active.as_ref())));
            let _ = root.set_attribute("inert", "");
            let _ = self.state.button.set_attribute("disabled", "");
            self.state.result.set_text_content(None);
            if let Some((button, cursor)) = self.state.pickup.as_ref() {
                let _ = button.set_attribute("disabled", "");
                cursor.set_text_content(None);
            }
            *self.state.gate.borrow_mut() = RequestGate::default();
            root.remove();
            if owned_focus && canvas.is_connected() {
                let _ = canvas.focus();
            }
            owned_focus
        }

        /// Refresh after authoritative updates, including close/disconnect.
        pub(crate) fn sync(&self) -> Result<(), JsValue> {
            self.state.sync()
        }
    }

    impl Drop for CraftPanel {
        fn drop(&mut self) {
            let _ = self
                .state
                .button
                .remove_event_listener_with_callback("click", self.click.as_ref().unchecked_ref());
            if let (Some((button, _)), Some(click)) =
                (self.state.pickup.as_ref(), self.pickup_click.as_ref())
            {
                let _ = button
                    .remove_event_listener_with_callback("click", click.as_ref().unchecked_ref());
            }
            self.state.root.remove();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use dom::CraftPanel;

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: CraftChoice = CraftChoice {
        menu_id: 4,
        recipe_id: 3,
    };
    const NEXT: CraftChoice = CraftChoice {
        menu_id: 9,
        recipe_id: 3,
    };

    #[test]
    fn ready_only_and_same_choice_cannot_be_dispatched_twice() {
        let mut gate = RequestGate::default();
        assert_eq!(gate.begin(CraftPanelState::Waiting), None);
        assert_eq!(gate.begin(CraftPanelState::Ready(FIRST)), Some(FIRST));
        assert_eq!(
            gate.view(CraftPanelState::Ready(FIRST)),
            CraftPanelState::Pending
        );
        assert_eq!(gate.begin(CraftPanelState::Ready(FIRST)), None);
        assert_eq!(gate.begin(CraftPanelState::Pending), None);
        assert_eq!(gate.begin(CraftPanelState::Confirmed(None)), None);
        assert_eq!(gate.begin(CraftPanelState::Closed), None);
        assert_eq!(gate.begin(CraftPanelState::Unavailable), None);
        assert_eq!(gate.begin(CraftPanelState::Ready(NEXT)), Some(NEXT));
    }

    #[test]
    fn pickup_requires_exact_confirmed_result_and_cannot_repeat() {
        let mut gate = RequestGate::default();
        let planks = ItemStack {
            item_id: OAK_PLANKS_ID,
            count: 4,
        };
        let wrong_count = ItemStack { count: 3, ..planks };
        assert_eq!(
            gate.begin_pickup(CraftPanelState::Confirmed(Some(planks))),
            None
        );
        assert_eq!(
            gate.begin_pickup(CraftPanelState::PickupReady(FIRST, wrong_count)),
            None
        );
        assert_eq!(
            gate.view(CraftPanelState::PickupConfirmed(wrong_count)),
            CraftPanelState::Unavailable
        );
        let ready = CraftPanelState::PickupReady(FIRST, planks);
        assert_eq!(gate.begin_pickup(ready), Some(FIRST));
        assert_eq!(gate.view(ready), CraftPanelState::PickupPending);
        assert_eq!(gate.begin_pickup(ready), None);
        assert_eq!(
            gate.begin_pickup(CraftPanelState::PickupConfirmed(planks)),
            None
        );
    }

    #[test]
    fn pickup_local_denial_releases_only_its_own_unsent_choice() {
        let ready = CraftPanelState::PickupReady(
            FIRST,
            ItemStack {
                item_id: OAK_PLANKS_ID,
                count: 4,
            },
        );
        let mut gate = RequestGate::default();
        assert_eq!(gate.begin_pickup(ready), Some(FIRST));
        gate.cancel_pickup(NEXT);
        assert_eq!(gate.view(ready), CraftPanelState::PickupPending);
        assert_eq!(gate.begin_pickup(ready), None);
        // The safe bridge can deny before any bytes are sent (such as
        // while a bundle is open). A later trusted click may try again.
        gate.cancel_pickup(FIRST);
        assert_eq!(gate.view(ready), ready);
        assert_eq!(gate.begin_pickup(ready), Some(FIRST));
        assert_eq!(gate.begin_pickup(ready), None);
    }

    #[test]
    fn invalid_choice_and_unaccepted_request_are_not_latched() {
        let mut gate = RequestGate::default();
        assert_eq!(
            gate.begin(CraftPanelState::Ready(CraftChoice {
                menu_id: 0,
                recipe_id: 1
            })),
            None
        );
        assert_eq!(
            gate.begin(CraftPanelState::Ready(CraftChoice {
                menu_id: 1,
                recipe_id: -1
            })),
            None
        );
        assert_eq!(gate.begin(CraftPanelState::Ready(FIRST)), Some(FIRST));
        gate.cancel(NEXT);
        assert_eq!(gate.begin(CraftPanelState::Ready(FIRST)), None);
        gate.cancel(FIRST);
        assert_eq!(gate.begin(CraftPanelState::Ready(FIRST)), Some(FIRST));
    }
}
