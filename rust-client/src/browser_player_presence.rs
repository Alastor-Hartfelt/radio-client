//! Text-only display attached to the current, exact Local Preview renderer.
use web_sys::{Document, Element};

pub(crate) struct PresencePanel {
    section: Element,
    list: Element,
    values: Vec<String>,
    retired: bool,
}

impl PresencePanel {
    pub(crate) fn mount(document: &Document, section: Element) -> Option<Self> {
        let list = document.create_element("ul").ok()?;
        list.set_id("fixture-visible-players");
        section.append_child(&list).ok()?;
        Some(Self {
            section,
            list,
            values: Vec::new(),
            retired: false,
        })
    }

    pub(crate) fn set(&mut self, document: &Document, values: &[&str]) {
        if self.retired {
            return;
        }
        if self.values.len() == values.len() && self.values.iter().zip(values).all(|(a, b)| a == *b)
        {
            return;
        }
        self.list.set_text_content(None);
        self.values.clear();
        for value in values {
            let Ok(line) = document.create_element("li") else {
                break;
            };
            line.set_text_content(Some(value));
            if self.list.append_child(&line).is_err() {
                break;
            }
            self.values.push((*value).to_owned());
        }
        if self.values.is_empty() {
            let _ = self.section.set_attribute("hidden", "");
        } else {
            let _ = self.section.remove_attribute("hidden");
        }
    }

    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.values.clear();
        self.list.remove();
        let _ = self.section.set_attribute("hidden", "");
    }
}

impl Drop for PresencePanel {
    fn drop(&mut self) {
        if !self.retired {
            self.retire();
        }
    }
}
