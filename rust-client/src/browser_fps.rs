//! UI ownership for the standalone preview only. Never modifies localStorage.
use std::cell::Cell;

use wasm_bindgen::prelude::*;
use web_sys::Element;

use crate::{
    fps_meter::{DrawRate, FpsUpdate},
    legacy_fps_options::LegacyFpsOptions,
};

thread_local! {
    static SETTINGS: Cell<Option<LegacyFpsOptions>> = const { Cell::new(None) };
}

/// The browser supplies only the typed fields from one read-only legacy record.
#[wasm_bindgen]
pub fn configure_demo_fps(enabled: Option<bool>, corner: Option<String>, version: Option<f64>) {
    SETTINGS.with(|settings| settings.set(Some(LegacyFpsOptions::read(enabled, corner.as_deref(), version))));
}

pub(crate) struct DemoFps {
    target: Element,
    meter: DrawRate,
    last: Option<u16>,
}

impl DemoFps {
    pub(crate) fn mount(target: Element) -> Option<Self> {
        let profile = SETTINGS.with(Cell::get)
            .unwrap_or_else(|| LegacyFpsOptions::read(None, None, None));
        let _ = target.set_attribute("hidden", "");
        let _ = target.set_attribute("data-corner", profile.corner.as_str());
        target.set_text_content(None);
        profile.enabled.then(|| Self { target, meter: DrawRate::default(), last: None })
    }

    fn clear(&mut self) {
        if self.last.take().is_some() {
            let _ = self.target.set_attribute("hidden", "");
            self.target.set_text_content(None);
        }
    }

    pub(crate) fn observe(&mut self, now_ms: f64, ready: bool, submitted_terrain: bool) {
        if !ready {
            self.meter.reset();
            self.clear();
            return;
        }
        match self.meter.observe(now_ms, submitted_terrain) {
            FpsUpdate::Unchanged => {}
            FpsUpdate::Clear => self.clear(),
            FpsUpdate::Rate(rate) if self.last != Some(rate) => {
                self.last = Some(rate);
                self.target.set_text_content(Some(&format!("{rate} FPS")));
                let _ = self.target.remove_attribute("hidden");
            }
            FpsUpdate::Rate(_) => {}
        }
    }
}
