//! In-flow, literal-only HUD for the explicitly armed synthetic Direct fixture.

use crate::{offline_session::FIXTURE_CHAT_MAX_LINES, system_chat_wire::MAX_LITERAL_CHAT_BYTES};
use wasm_bindgen::JsValue;
use web_sys::{Document, Element};

const CHAT_ID: &str = "fixture-system-chat";
const BAR_ID: &str = "fixture-action-bar";
const TEXT_STYLE: &str = "white-space:pre-wrap;overflow-wrap:anywhere;overflow:hidden;max-block-size:4.5em";

pub(crate) struct SystemChatPanel {
    document: Document,
    root: Element,
    chat: Element,
    bar: Element,
    revision: Option<u64>,
}

impl SystemChatPanel {
    pub(crate) fn mount(document: &Document) -> Result<Self, JsValue> {
        let body = document.body().ok_or_else(|| JsValue::from_str("Fixture chat requires a body."))?;
        Self::mount_in(document, &body)
    }

    pub(crate) fn mount_in(document: &Document, parent: &Element) -> Result<Self, JsValue> {
        if [CHAT_ID, BAR_ID].iter().any(|id| document.get_element_by_id(id).is_some()) {
            return Err(JsValue::from_str("Fixture chat already mounted."));
        }
        let root = document.create_element("section")?;
        root.set_attribute("aria-label", "Fixture server messages")?;
        root.set_attribute("style", "display:block;box-sizing:border-box;max-inline-size:100%;margin-block:0.75rem;pointer-events:none")?;

        let chat = document.create_element("ol")?;
        chat.set_id(CHAT_ID);
        chat.set_attribute("role", "list")?;
        chat.set_attribute("aria-label", "Fixture system chat")?;
        chat.set_attribute("style", "list-style:none;margin:0;padding:0")?;
        chat.set_attribute("hidden", "")?;
        root.append_child(&chat)?;

        let bar = document.create_element("p")?;
        bar.set_id(BAR_ID);
        bar.set_attribute("role", "status")?;
        bar.set_attribute("aria-label", "Fixture action bar")?;
        bar.set_attribute("aria-live", "off")?;
        bar.set_attribute("dir", "auto")?;
        bar.set_attribute("style", TEXT_STYLE)?;
        bar.set_attribute("hidden", "")?;
        root.append_child(&bar)?;

        // One detached subtree is mounted in flow, never on top of the canvas.
        parent.append_child(&root)?;
        Ok(Self { document: document.clone(), root, chat, bar, revision: None })
    }

    pub(crate) fn render<'a>(
        &mut self,
        revision: u64,
        lines: impl IntoIterator<Item = &'a str>,
        bar: Option<&str>,
    ) -> Result<(), JsValue> {
        if self.revision == Some(revision) {
            return Ok(());
        }
        let lines: Vec<_> = lines.into_iter().take(FIXTURE_CHAT_MAX_LINES + 1).collect();
        if lines.len() > FIXTURE_CHAT_MAX_LINES
            || lines.iter().any(|line| line.len() > MAX_LITERAL_CHAT_BYTES)
            || bar.is_some_and(|text| text.len() > MAX_LITERAL_CHAT_BYTES)
        {
            return Err(JsValue::from_str("Fixture chat exceeds its display budget."));
        }

        let mut nodes = Vec::with_capacity(lines.len());
        for text in lines {
            let line = self.document.create_element("li")?;
            line.set_attribute("dir", "auto")?;
            line.set_attribute("style", TEXT_STYLE)?;
            line.set_text_content(Some(text));
            nodes.push(line);
        }
        self.chat.set_text_content(None);
        for node in &nodes {
            self.chat.append_child(node)?;
        }
        set_hidden(&self.chat, nodes.is_empty())?;
        self.bar.set_text_content(bar);
        set_hidden(&self.bar, bar.is_none())?;
        self.revision = Some(revision);
        Ok(())
    }
}

fn set_hidden(element: &Element, hidden: bool) -> Result<(), JsValue> {
    if hidden {
        element.set_attribute("hidden", "")
    } else {
        element.remove_attribute("hidden")
    }
}

impl Drop for SystemChatPanel {
    fn drop(&mut self) {
        if let Some(parent) = self.root.parent_node() {
            let _ = parent.remove_child(&self.root);
        }
    }
}
