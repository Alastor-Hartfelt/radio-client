//! Admission for the one explicitly owned, read-only TLS fixture.
//! The input is the browser's serialized href, not raw navigational input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedSecureProfile {
    port: u16,
}

impl AdmittedSecureProfile {
    pub(crate) fn admit(href: &str) -> Option<Self> {
        explicit_loopback_port(href, "/local-secure-profile.html").map(|port| Self { port })
    }

    /// Admit only the compiled row selected on its distinct owned picker page.
    /// The caller still checks secure context and owns the actual Join event.
    pub(crate) fn admit_selected(href: &str, profile_id: &str) -> Option<Self> {
        if profile_id != "owned-26-2" {
            return None;
        }
        explicit_loopback_port(href, "/local-profile-select.html").map(|port| Self { port })
    }

    /// Both owned surfaces use the same established disposable identity.
    pub(crate) const fn username(self) -> &'static str {
        "RadioFixture"
    }

    pub(crate) fn endpoint(self) -> String {
        format!("wss://127.0.0.1:{}/local-direct-secure-profile", self.port)
    }
}

/// The TLS-only Survival experiment is a distinct capability. Neither
/// secure read-only page can construct it or influence its destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedSecureSurvival {
    port: u16,
}

impl AdmittedSecureSurvival {
    pub(crate) fn admit(href: &str) -> Option<Self> {
        explicit_loopback_port(href, "/local-secure-survival.html").map(|port| Self { port })
    }

    pub(crate) const fn username(self) -> &'static str {
        "RadioFixture"
    }

    pub(crate) fn endpoint(self) -> String {
        format!("wss://127.0.0.1:{}/local-direct-secure-survival", self.port)
    }
}

/// Separate typed scope for the existing two-cycle Creative fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedSecureCreative {
    port: u16,
}

impl AdmittedSecureCreative {
    pub(crate) fn admit(href: &str) -> Option<Self> {
        explicit_loopback_port(href, "/local-secure-sandbox.html").map(|port| Self { port })
    }

    pub(crate) const fn username(self) -> &'static str { "RadioFixture" }

    pub(crate) fn endpoint(self) -> String {
        format!("wss://127.0.0.1:{}/local-direct-secure-sandbox", self.port)
    }
}

/// Distinct capability for the owned one-table, one-recipe experiment.
/// Its endpoint is derived from exactly one canonical TLS document and
/// cannot be constructed through any of the read-only or sandbox routes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedSecureCraft {
    port: u16,
}

impl AdmittedSecureCraft {
    pub(crate) fn admit(href: &str) -> Option<Self> {
        explicit_loopback_port(href, "/local-secure-craft.html").map(|port| Self { port })
    }

    pub(crate) const fn username(self) -> &'static str { "Radio" }

    pub(crate) fn endpoint(self) -> String {
        format!("wss://127.0.0.1:{}/local-direct-secure-craft", self.port)
    }
}

/// An explicit upgrade to the owned crafting fixture. The original
/// one-pickup page cannot use this additional storage capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedSecureCraftStorage {
    port: u16,
    advertised: bool,
}

impl AdmittedSecureCraftStorage {
    pub(crate) fn admit(href: &str) -> Option<Self> {
        explicit_loopback_port(href, "/local-secure-craft-storage.html").map(|port| Self { port, advertised: false })
    }

    pub(crate) fn admit_advertised(href: &str) -> Option<Self> {
        explicit_loopback_port(href, "/local-secure-craft-recipes.html")
            .map(|port| Self { port, advertised: true })
    }

    pub(crate) const fn uses_advertised_recipe(self) -> bool { self.advertised }

    pub(crate) const fn username(self) -> &'static str { "Radio" }

    pub(crate) fn endpoint(self) -> String {
        let path = if self.advertised { "local-direct-secure-craft-recipes" }
            else { "local-direct-secure-craft-storage" };
        format!("wss://127.0.0.1:{}/{path}", self.port)
    }
}

fn explicit_loopback_port(href: &str, path: &str) -> Option<u16> {
    let port = href.strip_prefix("https://127.0.0.1:")?.strip_suffix(path)?;
    if !(1..=5).contains(&port.len()) || port.starts_with('0')
        || !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let port = port.parse().ok()?;
    // Canonical serialized hrefs omit the default HTTPS port.
    (port != 443).then_some(port)
}

/// A rendered camera labels the horizontal region it occupies, never a
/// guessed server position. Euclidean division matches chunk addressing.
pub(crate) fn view_column([x, _, z]: [f32; 3]) -> Option<[i32; 2]> {
    let cell = |coordinate: f32| {
        (coordinate.is_finite() && coordinate.abs() <= 30_000_000.0)
            .then(|| (coordinate.floor() as i32).div_euclid(16))
    };
    Some([cell(x)?, cell(z)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_capability_is_distinct_even_from_the_secure_pickup_page() {
        let good = "https://127.0.0.1:30290/local-secure-craft-storage.html";
        let storage = AdmittedSecureCraftStorage::admit(good).unwrap();
        assert_eq!(storage.endpoint(), "wss://127.0.0.1:30290/local-direct-secure-craft-storage");
        assert_eq!(storage.username(), "Radio");
        assert!(AdmittedSecureCraft::admit(good).is_none());
        assert!(AdmittedSecureProfile::admit(good).is_none());
        assert!(AdmittedSecureCraftStorage::admit("https://127.0.0.1:30290/local-secure-craft.html").is_none());
        assert!(AdmittedSecureCraftStorage::admit("https://127.0.0.1:30290/local-craft.html").is_none());
        assert!(AdmittedSecureCraftStorage::admit("https://127.0.0.1:30290/local-secure-craft-storage.html#x").is_none());
    }

    #[test]
    fn advertised_craft_admission_cannot_be_selected_with_query_parameters() {
        let ordinary = "https://127.0.0.1:30290/local-secure-craft-storage.html";
        let recipes = "https://127.0.0.1:30290/local-secure-craft-recipes.html";
        assert!(!AdmittedSecureCraftStorage::admit(ordinary).unwrap().uses_advertised_recipe());
        assert!(AdmittedSecureCraftStorage::admit(recipes).is_none());
        assert!(AdmittedSecureCraftStorage::admit_advertised(ordinary).is_none());
        assert!(AdmittedSecureCraftStorage::admit_advertised(&format!("{ordinary}?recipes=1")).is_none());
        assert!(AdmittedSecureCraftStorage::admit_advertised(&format!("{recipes}#recipes")).is_none());
        assert!(AdmittedSecureCraftStorage::admit_advertised("http://127.0.0.1:30290/local-secure-craft-recipes.html").is_none());
        assert_eq!(AdmittedSecureCraftStorage::admit_advertised(recipes).unwrap().endpoint(),
                   "wss://127.0.0.1:30290/local-direct-secure-craft-recipes");
    }

    #[test]
    fn secure_craft_capability_is_not_interchangeable() {
        let href = "https://127.0.0.1:30290/local-secure-craft.html";
        let craft = AdmittedSecureCraft::admit(href).unwrap();
        assert_eq!(craft.endpoint(), "wss://127.0.0.1:30290/local-direct-secure-craft");
        assert_eq!(craft.username(), "Radio");
        assert_eq!(AdmittedSecureProfile::admit(href), None);
        assert_eq!(AdmittedSecureProfile::admit_selected(href, "owned-26-2"), None);
        assert_eq!(AdmittedSecureSurvival::admit(href), None);
        assert_eq!(AdmittedSecureCreative::admit(href), None);
        for bad_href in [
            "http://127.0.0.1:30290/local-secure-craft.html",
            "https://example.test:30290/local-secure-craft.html",
            "https://127.0.0.1:443/local-secure-craft.html",
            "https://127.0.0.1:030290/local-secure-craft.html",
            "https://127.0.0.1:30290/local-secure-craft.html?scope=other",
            "https://127.0.0.1:30290/local-secure-craft.html#other",
            "https://127.0.0.1:30290/local-craft.html",
            "https://127.0.0.1:30290/local-secure-profile.html",
            "https://127.0.0.1:30290/local-secure-survival.html",
            "https://127.0.0.1:30290/local-secure-sandbox.html",
            "https://127.0.0.1:30290/local-profile-select.html",
        ] {
            assert!(AdmittedSecureCraft::admit(bad_href).is_none(), "{bad_href}");
        }
    }


    #[test]
    fn separate_secure_creative_scope_cannot_admit_other_exact_pages() {
        let good = "https://127.0.0.1:30290/local-secure-sandbox.html";
        let permit = AdmittedSecureCreative::admit(good).unwrap();
        assert_eq!(permit.endpoint(), "wss://127.0.0.1:30290/local-direct-secure-sandbox");
        assert_eq!(permit.username(), "RadioFixture");
        for path in ["local-sandbox", "local-secure-profile", "local-profile-select", "local-secure-survival"] {
            assert_eq!(AdmittedSecureCreative::admit(&format!("https://127.0.0.1:30290/{path}.html")), None);
        }
        for href in [
            "http://127.0.0.1:30290/local-secure-sandbox.html",
            "https://127.0.0.1:443/local-secure-sandbox.html",
            "https://127.0.0.1:030290/local-secure-sandbox.html",
            "https://127.0.0.1:30290/local-secure-sandbox.html?other",
            "https://127.0.0.1:30290/local-secure-sandbox.html#settings",
            "https://localhost:30290/local-secure-sandbox.html",
        ] {
            assert_eq!(AdmittedSecureCreative::admit(href), None);
        }
        assert_eq!(AdmittedSecureSurvival::admit(good), None);
        assert_eq!(AdmittedSecureProfile::admit(good), None);
    }

    #[test]
    fn secure_survival_is_a_separate_fixed_page_and_endpoint() {
        let permit = AdmittedSecureSurvival::admit("https://127.0.0.1:30267/local-secure-survival.html").unwrap();
        assert_eq!(permit.username(), "RadioFixture");
        assert_eq!(permit.endpoint(), "wss://127.0.0.1:30267/local-direct-secure-survival");
        for href in [
            "http://127.0.0.1:30267/local-secure-survival.html",
            "https://127.0.0.1/local-secure-survival.html",
            "https://127.0.0.1:443/local-secure-survival.html",
            "https://127.0.0.1:030267/local-secure-survival.html",
            "https://127.0.0.1:65536/local-secure-survival.html",
            "https://127.0.0.1:0/local-secure-survival.html",
            "https://localhost:30267/local-secure-survival.html",
            "https://127.0.0.2:30267/local-secure-survival.html",
            "https://127.0.0.1:30267/local-secure-survival.html?x=1",
            "https://127.0.0.1:30267/local-secure-survival.html#",
            "https://127.0.0.1:30267/local-survival-sandbox.html",
            "https://127.0.0.1:30267/local-secure-profile.html",
            "https://127.0.0.1:30267/local-profile-select.html",
        ] {
            assert_eq!(AdmittedSecureSurvival::admit(href), None, "{href}");
        }
        let href = "https://127.0.0.1:30267/local-secure-survival.html";
        assert_eq!(AdmittedSecureProfile::admit(href), None);
        assert_eq!(AdmittedSecureProfile::admit_selected(href, "owned-26-2"), None);
    }

    #[test]
    fn only_numeric_explicit_nondefault_port_maps_to_fixed_wss_route() {
        for port in [1, 444, 30269, 65535] {
            let href = format!("https://127.0.0.1:{port}/local-secure-profile.html");
            assert_eq!(AdmittedSecureProfile::admit(&href).unwrap().endpoint(),
                format!("wss://127.0.0.1:{port}/local-direct-secure-profile"));
        }
    }

    #[test]
    fn compiled_row_admits_only_the_owned_picker_and_derives_fixed_target_and_name() {
        for port in [1, 444, 30269, 65535] {
            let picker = format!("https://127.0.0.1:{port}/local-profile-select.html");
            let original = format!("https://127.0.0.1:{port}/local-secure-profile.html");
            let permit = AdmittedSecureProfile::admit_selected(&picker, "owned-26-2").unwrap();
            assert_eq!(permit.username(), "RadioFixture");
            assert_eq!(
                permit.endpoint(),
                format!("wss://127.0.0.1:{port}/local-direct-secure-profile")
            );
            assert_eq!(AdmittedSecureProfile::admit(&original), Some(permit));
            assert_eq!(AdmittedSecureProfile::admit(&picker), None);
            assert_eq!(
                AdmittedSecureProfile::admit_selected(&original, "owned-26-2"),
                None
            );
        }
    }

    #[test]
    fn selector_rejects_unknown_alias_and_address_input_even_on_the_exact_page() {
        let href = "https://127.0.0.1:8443/local-profile-select.html";
        for profile_id in [
            "",
            "unknown",
            "Owned-26-2",
            "owned-26-2 ",
            "owned-26-2\0",
            "owned-26-2?x=1",
            "owned%2D26%2D2",
            "RadioFixture",
            "wss://127.0.0.1:8443/local-direct-secure-profile",
        ] {
            assert_eq!(AdmittedSecureProfile::admit_selected(href, profile_id), None);
        }
    }

    #[test]
    fn selector_rejects_noncanonical_document_and_does_not_normalize_it() {
        for href in [
            "http://127.0.0.1:8443/local-profile-select.html",
            "wss://127.0.0.1:8443/local-profile-select.html",
            "https://localhost:8443/local-profile-select.html",
            "https://127.1:8443/local-profile-select.html",
            "https://user@127.0.0.1:8443/local-profile-select.html",
            "https://127.0.0.1/local-profile-select.html",
            "https://127.0.0.1:0/local-profile-select.html",
            "https://127.0.0.1:443/local-profile-select.html",
            "https://127.0.0.1:08443/local-profile-select.html",
            "https://127.0.0.1:65536/local-profile-select.html",
            "https://127.0.0.1:８４４３/local-profile-select.html",
            "https://127.0.0.1:+8443/local-profile-select.html",
            "https://127.0.0.1:8443/local-profile-select.html?profile=owned-26-2",
            "https://127.0.0.1:8443/local-profile-select.html#owned-26-2",
            "https://127.0.0.1:8443/local-profile-select.html/",
            "https://127.0.0.1:8443/local-direct-secure-profile",
        ] {
            assert_eq!(
                AdmittedSecureProfile::admit_selected(href, "owned-26-2"),
                None,
                "{href}"
            );
        }
    }

    #[test]
    fn horizontal_chunk_labels_cross_positive_and_negative_seams() {
        for ([x, z], expected) in [
            ([15.999, -0.001], Some([0, -1])),
            ([16.0, -16.0], Some([1, -1])),
            ([-16.001, 32.0], Some([-2, 2])),
            ([f32::NAN, 0.0], None),
            ([f32::INFINITY, 0.0], None),
            ([30_000_010.0, 0.0], None),
        ] {
            assert_eq!(view_column([x, 1.0, z]), expected);
        }
    }

    #[test]
    fn rejects_transport_alias_credentials_and_non_exact_paths() {
        let invalid = [
            "https://127.0.0.1/local-secure-profile.html",
            "http://127.0.0.1:8443/local-secure-profile.html",
            "wss://127.0.0.1:8443/local-secure-profile.html",
            "https://localhost:8443/local-secure-profile.html",
            "https://127.1:8443/local-secure-profile.html",
            "https://user@127.0.0.1:8443/local-secure-profile.html",
            "https://127.0.0.1:0/local-secure-profile.html",
            "https://127.0.0.1:443/local-secure-profile.html",
            "https://127.0.0.1:08443/local-secure-profile.html",
            "https://127.0.0.1:65536/local-secure-profile.html",
            "https://127.0.0.1:８４４３/local-secure-profile.html",
            "https://127.0.0.1:+8443/local-secure-profile.html",
            "https://127.0.0.1:8443/local-secure-profile.html?other=1",
            "https://127.0.0.1:8443/local-secure-profile.html#other",
            "https://127.0.0.1:8443/local-secure-profile.html/",
            "https://127.0.0.1:8443/local-direct-secure-profile",
        ];
        for href in invalid {
            assert_eq!(AdmittedSecureProfile::admit(href), None, "{href}");
        }
    }
}
