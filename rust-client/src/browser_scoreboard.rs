//! Read-only sidebar for the explicitly enabled synthetic Direct fixture.
//! Does not mount from either production renderer or normal connection path.

use crate::scoreboard_wire::SidebarView;
use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

const PANEL_ID: &str = "fixture-scoreboard";
const TITLE_ID: &str = "fixture-scoreboard-title";
const ROWS_ID: &str = "fixture-scoreboard-rows";
const MAX_ROWS: usize = 15;
const MAX_TEXT: usize = 64;

pub(crate) struct ScoreboardPanel {
    document: Document,
    root: Element,
    title: Element,
    rows: Element,
}

impl ScoreboardPanel {
    /// The fixture must choose a parent after or containing its normal controls;
    /// an aside appended here is in flow and cannot overlay the game canvas.
    pub(crate) fn mount(document: &Document, parent: &Element) -> Result<Self, JsValue> {
        if document.get_element_by_id(PANEL_ID).is_some() {
            return Err(JsValue::from_str("Fixture scoreboard already mounted."));
        }
        let root = document.create_element("aside")?;
        root.set_id(PANEL_ID);
        root.set_attribute("aria-label", "Fixture scoreboard")?;
        root.set_attribute("hidden", "")?;
        root.set_attribute("style", "box-sizing:border-box;width:min(100%,18rem);margin:0.75rem 0 0 auto;padding:0.55rem 0.75rem;border:1px solid #64748b;border-radius:0.35rem;background:#172236;color:#f8fafc;pointer-events:none;user-select:none;overflow:hidden")?;

        let title = document.create_element("h2")?;
        title.set_id(TITLE_ID);
        title.set_attribute("dir", "auto")?;
        title.set_attribute("style", "margin:0 0 0.35rem;font-size:1rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis")?;
        root.append_child(&title)?;

        let rows = document.create_element("ol")?;
        rows.set_id(ROWS_ID);
        rows.set_attribute("role", "list")?;
        rows.set_attribute(
            "style",
            "list-style:none;margin:0;padding:0;font-size:0.875rem",
        )?;
        root.append_child(&rows)?;
        parent.append_child(&root)?;
        Ok(Self {
            document: document.clone(),
            root,
            title,
            rows,
        })
    }

    /// Set only from the authoritative synthetic sidebar reducer. `None` hides
    /// and removes prior title/rows, including on reset or disconnect.
    pub(crate) fn set(&self, view: Option<&SidebarView<'_>>) -> Result<(), JsValue> {
        let Some(view) = view else {
            return self.clear();
        };
        if !valid_label(view.title)
            || view.rows.len() > MAX_ROWS
            || view.rows.iter().any(|row| !valid_label(row.owner))
        {
            self.clear()?;
            return Err(JsValue::from_str("Invalid fixture scoreboard view."));
        }
        let mut nodes = Vec::with_capacity(view.rows.len());
        for row in &view.rows {
            let line = self.document.create_element("li")?;
            line.set_attribute(
                "style",
                "display:grid;grid-template-columns:minmax(0,1fr) max-content;gap:0.6rem",
            )?;
            let owner = self.document.create_element("span")?;
            owner.set_attribute("class", "fixture-scoreboard-owner")?;
            owner.set_attribute("dir", "auto")?;
            owner.set_attribute(
                "style",
                "white-space:nowrap;overflow:hidden;text-overflow:ellipsis",
            )?;
            owner.set_text_content(Some(row.owner));
            line.append_child(&owner)?;
            let score = self.document.create_element("span")?;
            score.set_attribute("class", "fixture-scoreboard-score")?;
            score.set_attribute("dir", "ltr")?;
            score.set_attribute(
                "style",
                "font-variant-numeric:tabular-nums;white-space:nowrap",
            )?;
            score.set_text_content(Some(&row.score.to_string()));
            line.append_child(&score)?;
            nodes.push(line);
        }
        self.rows.set_text_content(None);
        for line in &nodes {
            self.rows.append_child(line)?;
        }
        self.title.set_text_content(Some(view.title));
        self.root.remove_attribute("hidden")?;
        Ok(())
    }

    fn clear(&self) -> Result<(), JsValue> {
        self.root.set_attribute("hidden", "")?;
        self.title.set_text_content(None);
        self.rows.set_text_content(None);
        Ok(())
    }
}

impl Drop for ScoreboardPanel {
    fn drop(&mut self) {
        let _ = self.clear();
        if let Some(parent) = self.root.parent_node() {
            let _ = parent.remove_child(&self.root);
        }
    }
}

fn valid_label(text: &str) -> bool {
    text.len() <= MAX_TEXT && text.bytes().all(|b| (b' '..=b'~').contains(&b))
}
