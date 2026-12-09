//! Opt-in controls for the isolated authoritative recipe-fill fixture.
//! Not a general crafting screen: one known recipe, no predicted items or extraction.

use crate::inventory_wire::ItemStack;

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
    Unavailable,
    Closed,
}

#[derive(Default)]
struct RequestGate {
    // A network callback may accept the request before the fixture's next
    // view update. Until that update, a second event must not resend it.
    in_flight: Option<CraftChoice>,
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
            state => {
                self.in_flight = None;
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
    use web_sys::{Document, Element, Event};

    const SECTION_ID: &str = "fixture-craft";
    const BUTTON_ID: &str = "fixture-craft-request";
    const STATUS_ID: &str = "fixture-craft-status";
    const RESULT_ID: &str = "fixture-craft-result";
    const HEADING_ID: &str = "fixture-craft-heading";
    const HELP_ID: &str = "fixture-craft-help";

    struct PanelState {
        root: Element,
        button: Element,
        status: Element,
        result: Element,
        current: Box<dyn Fn() -> CraftPanelState>,
        gate: RefCell<RequestGate>,
        displayed: Cell<Option<CraftPanelState>>,
    }

    impl PanelState {
        fn sync(&self) -> Result<(), JsValue> {
            let current = (self.current)();
            let view = self.gate.borrow_mut().view(current);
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

            if let CraftPanelState::Confirmed(stack) = view {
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
            self.displayed.set(Some(view));
            Ok(())
        }
    }

    pub(crate) struct CraftPanel {
        state: Rc<PanelState>,
        click: Closure<dyn FnMut(Event)>,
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
            mut request: impl FnMut(CraftChoice) -> bool + 'static,
        ) -> Result<Self, JsValue> {
            if document.get_element_by_id(SECTION_ID).is_some() {
                return Err(JsValue::from_str(
                    "Fixture crafting panel is already mounted.",
                ));
            }

            let root = document.create_element("section")?;
            root.set_id(SECTION_ID);
            root.set_attribute("aria-labelledby", HEADING_ID)?;
            root.set_attribute("style", "margin-block:1rem;padding:.75rem;border:1px solid currentColor;border-radius:.35rem")?;

            let heading = document.create_element("h2")?;
            heading.set_id(HEADING_ID);
            heading.set_text_content(Some("Fixture crafting"));
            root.append_child(&heading)?;

            let help = document.create_element("p")?;
            help.set_id(HELP_ID);
            help.set_text_content(Some(&format!(
                "Known fixture recipe: {recipe_label}. This requests one ingredient fill and never takes the result.",
            )));
            root.append_child(&help)?;

            let button = document.create_element("button")?;
            button.set_id(BUTTON_ID);
            button.set_attribute("type", "button")?;
            button.set_attribute("disabled", "")?;
            button.set_attribute("aria-describedby", &format!("{HELP_ID} {STATUS_ID}"))?;
            button.set_attribute("style", "font:inherit;padding:.4rem .65rem")?;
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

            let state = Rc::new(PanelState {
                root,
                button,
                status,
                result,
                current: Box::new(current),
                gate: RefCell::new(RequestGate::default()),
                displayed: Cell::new(None),
            });
            let observed = state.clone();
            let click = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                if !event.is_trusted() {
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
            let panel = Self { state, click };
            panel.sync()?;
            parent.append_child(&panel.state.root)?;
            Ok(panel)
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
