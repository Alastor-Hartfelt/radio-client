//! Numeric-only, read-only report for an explicitly selected Direct fixture.
use crate::inventory_wire::ReadonlyInventoryView;
use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

const PANEL_ID: &str = "fixture-readonly-inventory";

pub(crate) struct ReadonlyInventoryPanel {
    root: Element,
}

impl ReadonlyInventoryPanel {
    pub(crate) fn mount(document: &Document, parent: &Element) -> Result<Self, JsValue> {
        if document.get_element_by_id(PANEL_ID).is_some() {
            return Err(JsValue::from_str("Read-only fixture inventory already mounted."));
        }
        let root = document.create_element("output")?;
        root.set_id(PANEL_ID);
        root.set_attribute("aria-label", "Read-only fixture inventory")?;
        root.set_attribute("style", "display:block;pointer-events:none")?;
        parent.append_child(&root)?;
        Ok(Self { root })
    }

    pub(crate) fn set(&self, view: ReadonlyInventoryView) {
        let selected = view
            .selected_hotbar
            .map_or_else(|| String::from("none"), |slot| (slot + 1).to_string());
        let cursor = if view.cursor_has_components { " (with components)" } else { "" };
        self.root.set_text_content(Some(&format!(
            "Read-only inventory · revision {} · {} occupied slots · {} with components · {} items · cursor {}{} · selected {}",
            view.revision, view.occupied_slots, view.component_slots, view.total_items,
            view.cursor_count, cursor, selected
        )));
    }
}

impl Drop for ReadonlyInventoryPanel {
    fn drop(&mut self) {
        self.root.remove();
    }
}
