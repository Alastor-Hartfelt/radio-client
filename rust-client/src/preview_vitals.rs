//! Presentation values from fresh, complete Local Preview status receipts.
use crate::player_status::{ExperienceStatus, HealthStatus};
#[cfg(any(target_arch = "wasm32", test))]
use crate::player_status::MAX_FOOD;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Vitals {
    pub(crate) health: Option<HealthStatus>,
    pub(crate) xp: Option<ExperienceStatus>,
}

#[cfg(any(target_arch = "wasm32", test))]
impl Vitals {
    fn health_text(status: HealthStatus) -> [String; 2] {
        let health = if status.health == 0.0 {
            // Signed zero here is the legitimate numeric endpoint, not a placeholder.
            "0".into()
        } else if status.health < 0.01 {
            "<0.01".into()
        } else {
            format!("{:.2}", status.health).trim_end_matches('0').trim_end_matches('.').into()
        };
        [health, format!("{} / {MAX_FOOD}", status.food)]
    }

    fn xp_text(status: ExperienceStatus) -> String {
        let percent = (f64::from(status.progress) * 100.0).floor() as u8;
        format!("Level {} · {percent}% progress", status.level)
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use web_sys::{Document, Element};

    struct Row {
        row: Element,
        value: Element,
    }

    impl Row {
        fn find(document: &Document, id: &str) -> Option<Self> {
            let row = document.get_element_by_id(id)?;
            let value = row.query_selector("dd").ok()??;
            Some(Self { row, value })
        }

        fn set(&self, text: Option<&str>) {
            if text.is_some() {
                self.value.set_text_content(text);
                let _ = self.row.remove_attribute("hidden");
            } else {
                let _ = self.row.set_attribute("hidden", "");
                self.value.set_text_content(None);
            }
        }
    }

    pub(crate) struct VitalsPanel {
        section: Element,
        health: Row,
        food: Row,
        xp: Row,
        shown: Vitals,
    }

    impl VitalsPanel {
        pub(crate) fn mount(document: &Document) -> Option<Self> {
            Some(Self {
                section: document.get_element_by_id("local-preview-vitals")?,
                health: Row::find(document, "local-preview-health")?,
                food: Row::find(document, "local-preview-food")?,
                xp: Row::find(document, "local-preview-xp")?,
                shown: Vitals::default(),
            })
        }

        pub(crate) fn set(&mut self, next: Vitals) {
            if next == self.shown {
                return;
            }
            if next.health != self.shown.health {
                let health = next.health.map(Vitals::health_text);
                self.health.set(health.as_ref().map(|s| s[0].as_str()));
                self.food.set(health.as_ref().map(|s| s[1].as_str()));
            }
            if next.xp != self.shown.xp {
                self.xp.set(next.xp.map(Vitals::xp_text).as_deref());
            }
            let has_rows = |value: Vitals| value.health.is_some() || value.xp.is_some();
            if has_rows(next) != has_rows(self.shown) {
                if has_rows(next) {
                    let _ = self.section.remove_attribute("hidden");
                } else {
                    let _ = self.section.set_attribute("hidden", "");
                }
            }
            self.shown = next;
        }
    }

    impl Drop for VitalsPanel {
        fn drop(&mut self) { self.set(Vitals::default()); }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use browser::VitalsPanel;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_only_received_values_without_a_guessed_health_maximum() {
        assert_eq!(Vitals::default(), Vitals { health: None, xp: None });
        let status = HealthStatus { health: 14.25, food: 13, saturation: 2.0 };
        assert_eq!(Vitals::health_text(status), ["14.25", "13 / 20"]);
        assert_eq!(Vitals::health_text(HealthStatus { health: -0.0, food: 0, ..status }), ["0", "0 / 20"]);
        assert_eq!(Vitals::health_text(HealthStatus { health: 0.0001, ..status })[0], "<0.01");
        let xp = ExperienceStatus { progress: 0.25, level: 7, total: 55 };
        assert_eq!(Vitals::xp_text(xp), "Level 7 · 25% progress");
        assert_eq!(Vitals::xp_text(ExperienceStatus { progress: 0.999, ..xp }), "Level 7 · 99% progress");
    }
}
