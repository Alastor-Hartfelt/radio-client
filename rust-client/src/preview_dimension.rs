//! Exact world names for the fixed Local Preview; never expose packet text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewDimension {
    Overworld,
    Nether,
    End,
}

impl PreviewDimension {
    pub(crate) fn from_world_key(key: &str) -> Option<Self> {
        match key {
            "minecraft:overworld" => Some(Self::Overworld),
            "minecraft:the_nether" => Some(Self::Nether),
            "minecraft:the_end" => Some(Self::End),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Overworld => "Overworld",
            Self::Nether => "Nether",
            Self::End => "The End",
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct DimensionPanel {
    element: web_sys::Element,
    shown: Option<PreviewDimension>,
}

#[cfg(target_arch = "wasm32")]
impl DimensionPanel {
    pub(crate) fn new(element: web_sys::Element) -> Self {
        Self { element, shown: None }
    }

    pub(crate) fn set(&mut self, value: Option<PreviewDimension>) {
        if value == self.shown {
            return;
        }
        if let Some(dimension) = value {
            self.element.set_text_content(Some(dimension.label()));
            let _ = self.element.remove_attribute("hidden");
        } else {
            let _ = self.element.set_attribute("hidden", "");
            self.element.set_text_content(None);
        }
        self.shown = value;
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for DimensionPanel {
    fn drop(&mut self) { self.set(None); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_only_exact_canonical_world_keys() {
        for (world, label) in [
            ("minecraft:overworld", "Overworld"),
            ("minecraft:the_nether", "Nether"),
            ("minecraft:the_end", "The End"),
        ] {
            assert_eq!(PreviewDimension::from_world_key(world).map(PreviewDimension::label), Some(label));
        }
        for bogus in ["Overworld", "minecraft:nether", "minecraft:end", "minecraft:Overworld",
            "other:overworld", "minecraft:overworld ", "<img onerror=alert(1)>", ""] {
            assert_eq!(PreviewDimension::from_world_key(bogus), None, "{bogus}");
        }
    }
}
