//! Numeric-only, read-only report for an explicitly selected Direct fixture.
use crate::inventory_wire::{
    ReadonlyInventoryView, ReadonlySlot, READONLY_EQUIPMENT_SIZE, READONLY_HOTBAR_SIZE,
};
use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

const PANEL_ID: &str = "fixture-readonly-inventory";
const EQUIPMENT_LABELS: [&str; READONLY_EQUIPMENT_SIZE] =
    ["Head", "Chest", "Legs", "Feet", "Offhand"];

pub(crate) struct ReadonlyInventoryPanel {
    root: Element,
    summary: Element,
    slots: Vec<Element>,
    equipment: Vec<Element>,
    external_style: bool,
}

impl ReadonlyInventoryPanel {
    pub(crate) fn mount(document: &Document, parent: &Element) -> Result<Self, JsValue> {
        Self::mount_with_style(document, parent, false)
    }

    pub(crate) fn mount_with_style(document: &Document, parent: &Element, external_style: bool) -> Result<Self, JsValue> {
        if document.get_element_by_id(PANEL_ID).is_some() {
            return Err(JsValue::from_str(
                "Read-only fixture inventory already mounted.",
            ));
        }
        let root = document.create_element("section")?;
        root.set_id(PANEL_ID);
        root.set_attribute("aria-label", "Read-only fixture inventory")?;
        if !external_style { root.set_attribute("style", "display:block;pointer-events:none")?; }
        let summary = document.create_element("output")?;
        summary.set_attribute("aria-label", "Inventory summary")?;
        root.append_child(&summary)?;

        let hotbar = document.create_element("ol")?;
        hotbar.set_id("fixture-readonly-hotbar");
        hotbar.set_attribute("aria-label", "Hotbar slots")?;
        hotbar.set_attribute("role", "list")?;
        if !external_style { hotbar.set_attribute(
            "style",
            "display:grid;grid-template-columns:repeat(auto-fit,minmax(min(9rem,100%),1fr));gap:.375rem;list-style:none;padding:0;margin:.5rem 0",
        )?; }
        let mut slots = Vec::with_capacity(READONLY_HOTBAR_SIZE);
        for index in 0..READONLY_HOTBAR_SIZE {
            let slot = document.create_element("li")?;
            slot.set_class_name("fixture-readonly-hotbar-slot");
            slot.set_attribute("data-slot", &(index + 1).to_string())?;
            hotbar.append_child(&slot)?;
            slots.push(slot);
        }
        root.append_child(&hotbar)?;

        let gear = document.create_element("ul")?;
        gear.set_id("fixture-readonly-equipment");
        gear.set_attribute("aria-label", "Armor and offhand")?;
        gear.set_attribute("role", "list")?;
        if !external_style { gear.set_attribute("style", "display:grid;grid-template-columns:repeat(auto-fit,minmax(min(9rem,100%),1fr));gap:.375rem;list-style:none;padding:0;margin:.5rem 0")?; }
        let mut equipment = Vec::with_capacity(READONLY_EQUIPMENT_SIZE);
        for _ in EQUIPMENT_LABELS {
            let slot = document.create_element("li")?;
            gear.append_child(&slot)?;
            equipment.push(slot);
        }
        root.append_child(&gear)?;
        parent.append_child(&root)?;
        Ok(Self {
            root,
            summary,
            slots,
            equipment,
            external_style,
        })
    }

    pub(crate) fn set(&self, view: ReadonlyInventoryView) {
        let selected = view
            .selected_hotbar
            .map_or_else(|| String::from("none"), |slot| (slot + 1).to_string());
        let cursor = if view.cursor_has_components {
            " (with components)"
        } else {
            ""
        };
        self.summary.set_text_content(Some(&format!(
            "Read-only inventory · revision {} · {} occupied slots · {} with components · {} items · cursor {}{} · selected {}",
            view.revision, view.occupied_slots, view.component_slots, view.total_items,
            view.cursor_count, cursor, selected
        )));
        for (index, (element, slot)) in self.slots.iter().zip(view.hotbar).enumerate() {
            set_slot_label(element, &format!("Slot {}", index + 1), slot);
            if view.selected_hotbar == Some(index as u8) {
                let _ = element.set_attribute("aria-current", "true");
                if !self.external_style { let _ = element.set_attribute("style", "font-weight:600"); }
            } else {
                let _ = element.remove_attribute("aria-current");
                if !self.external_style { let _ = element.remove_attribute("style"); }
            }
        }
        for ((element, label), slot) in self
            .equipment
            .iter()
            .zip(EQUIPMENT_LABELS)
            .zip(view.equipment)
        {
            set_slot_label(element, label, slot);
        }
    }
}

fn set_slot_label(element: &Element, label: &str, slot: ReadonlySlot) {
    let details = match slot.count {
        0 => "empty".to_owned(),
        1 => "1 item".to_owned(),
        count => format!("{count} items"),
    };
    let components = if slot.has_components {
        ", with components"
    } else {
        ""
    };
    element.set_text_content(Some(&format!("{label}: {details}{components}")));
}

impl Drop for ReadonlyInventoryPanel {
    fn drop(&mut self) {
        self.root.remove();
    }
}
