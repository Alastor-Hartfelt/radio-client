//! UI ownership for the standalone preview only. Never modifies localStorage.
use std::cell::RefCell;

use wasm_bindgen::prelude::*;
use web_sys::Element;

use crate::{
    fps_meter::{DrawRate, FpsUpdate},
    legacy_fps_draft::FpsDraft,
    legacy_fps_options::{FpsCorner, LegacyFpsOptions},
};

thread_local! {
    static SETTINGS: RefCell<Option<FpsDraft>> = const { RefCell::new(None) };
}

/// The browser supplies only the typed fields from one read-only legacy record.
#[wasm_bindgen]
pub fn configure_demo_fps(enabled: Option<bool>, corner: Option<String>, version: Option<f64>) {
    SETTINGS.with(|settings| {
        let mut settings = settings.borrow_mut();
        if settings.is_none() {
            *settings = Some(FpsDraft::new(LegacyFpsOptions::read(enabled, corner.as_deref(), version)));
        }
    });
}

fn fallback_options() -> LegacyFpsOptions {
    LegacyFpsOptions::read(None, None, None)
}

fn current() -> (LegacyFpsOptions, bool) {
    SETTINGS.with(|settings| settings.borrow().as_ref()
        .map_or_else(|| (fallback_options(), false), |draft| (draft.applied(), draft.draft().is_some())))
}

#[wasm_bindgen]
pub fn open_demo_fps_settings() -> JsValue {
    SETTINGS.with(|settings| {
        let mut settings = settings.borrow_mut();
        let draft = settings.get_or_insert_with(|| FpsDraft::new(fallback_options()));
        if !draft.open() { return JsValue::UNDEFINED; }
        let Some(values) = draft.draft() else { return JsValue::UNDEFINED; };
        let view = js_sys::Array::new();
        view.push(&JsValue::from_bool(values.enabled));
        view.push(&JsValue::from_str(values.corner.as_str()));
        view.into()
    })
}

#[wasm_bindgen]
pub fn update_demo_fps_draft(enabled: bool, corner: &str) -> bool {
    let corner = match corner {
        "left" => FpsCorner::Left, "right" => FpsCorner::Right,
        _ => return false,
    };
    SETTINGS.with(|settings| settings.borrow_mut().as_mut()
        .is_some_and(|draft| draft.set_enabled(enabled) && draft.set_corner(corner)))
}

#[wasm_bindgen]
pub fn close_demo_fps_settings(apply: bool) -> bool {
    SETTINGS.with(|settings| settings.borrow_mut().as_mut()
        .is_some_and(|draft| if apply { draft.apply().is_some() } else { draft.cancel() }))
}

pub(crate) struct DemoFps {
    target: Element,
    meter: DrawRate,
    last: Option<u16>,
    options: LegacyFpsOptions,
}

impl DemoFps {
    pub(crate) fn mount(target: Element) -> Option<Self> {
        let (profile, _) = current();
        let _ = target.set_attribute("hidden", "");
        let _ = target.set_attribute("data-corner", profile.corner.as_str());
        target.set_text_content(None);
        Some(Self { target, meter: DrawRate::default(), last: None, options: profile })
    }

    fn clear(&mut self) {
        if self.last.take().is_some() {
            let _ = self.target.set_attribute("hidden", "");
            self.target.set_text_content(None);
        }
    }

    pub(crate) fn observe(&mut self, now_ms: f64, ready: bool, submitted_terrain: bool) {
        let (next, menu_open) = current();
        if next != self.options {
            self.options = next;
            let _ = self.target.set_attribute("data-corner", next.corner.as_str());
        }
        if !ready || menu_open || !next.enabled {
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
