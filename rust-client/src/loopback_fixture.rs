//! Exact loopback origin for browser test probes; never accepts arbitrary relays.
#[cfg(target_arch = "wasm32")]
pub const HOST: &str = "127.0.0.1";
const WS_PREFIX: &str = "ws://127.0.0.1:";

pub fn port(url: &str) -> Option<u16> {
    let target = url.strip_prefix(WS_PREFIX)?;
    let port = target.split('/').next()?;
    if port.is_empty()
        || port.len() > 5
        || !port.bytes().all(|b| b.is_ascii_digit())
        || url.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '#'))
    {
        return None;
    }
    port.parse().ok().filter(|port| *port != 0)
}

/// The combined preview derives a single fixed WS endpoint from the
/// browser's canonical page URL, never from user input or runtime settings.
pub(crate) fn combined_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-play.html", "/local-direct-play")
}

pub(crate) fn craft_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-craft.html", "/local-direct-craft")
}

pub(crate) fn creative_roundtrip_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-creative-roundtrip.html", "/local-direct-creative-roundtrip")
}

pub(crate) fn survival_dirt_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-survival-dirt.html", "/local-direct-survival-dirt")
}

pub(crate) fn sandbox_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-sandbox.html", "/local-direct-sandbox")
}

pub(crate) fn survival_sandbox_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-survival-sandbox.html", "/local-direct-survival-sandbox")
}

pub(crate) fn door_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-door.html", "/local-direct-door")
}

pub(crate) fn half_step_target_matches(href: &str, supplied_ws: &str) -> bool {
    fixed_page_target(href, "/local-half-step.html", "/local-direct-half-step")
        .is_some_and(|fixed| fixed == supplied_ws)
}

// Fixed page and socket paths come only from wrappers, never from browser input.
pub(crate) fn durability_mining_target_matches(href: &str, endpoint: &str) -> bool {
    fixed_page_target(href, "/local-durability-mining.html", "/local-direct-durability-mining")
        .is_some_and(|target| target == endpoint)
}

pub(crate) fn stair_ascent_target_matches(href: &str, endpoint: &str) -> bool {
    fixed_page_target(href, "/local-stair-ascent.html", "/local-direct-stair-ascent")
        .is_some_and(|target| target == endpoint)
}

pub(crate) fn wisp_creative_target_matches(href: &str, endpoint: &str) -> bool {
    fixed_page_target(href, "/local-wisp-creative.html", "/local-wisp-v1/").is_some()
        && port(endpoint).is_some_and(|port| endpoint == format!("ws://127.0.0.1:{port}/local-wisp-v1/"))
}

pub(crate) fn preview_target_from_href(href: &str) -> Option<String> {
    fixed_page_target(href, "/local-preview.html", "/local-direct-preview")
}

pub(crate) fn direct_observer_target_from_href(href: &str, proxy_port: u16) -> Option<String> {
    fixed_direct_operator_target(href, "/local-direct-observe.html", proxy_port)
}

pub(crate) fn direct_creative_target_from_href(href: &str, proxy_port: u16) -> Option<String> {
    fixed_direct_operator_target(href, "/local-direct-creative.html", proxy_port)
}

pub(crate) fn direct_creative_place_target_from_href(href: &str, proxy_port: u16) -> Option<String> {
    fixed_direct_operator_target(href, "/local-direct-creative-place.html", proxy_port)
}

pub(crate) fn direct_survival_hotbar_target_from_href(href: &str, proxy_port: u16) -> Option<String> {
    fixed_direct_operator_target(href, "/local-direct-survival-hotbar.html", proxy_port)
}

pub(crate) fn direct_survival_stone_target_from_href(href: &str, proxy_port: u16) -> Option<String> {
    fixed_direct_operator_target(href, "/local-direct-survival-stone.html", proxy_port)
}

fn fixed_direct_operator_target(href: &str, page: &str, proxy_port: u16) -> Option<String> {
    if proxy_port == 0 {
        return None;
    }
    let page_target = fixed_page_target(href, page, "/")?;
    let endpoint = format!("{WS_PREFIX}{proxy_port}/");
    // The operator hosts the page and dials its separately owned proxy.
    (page_target != endpoint).then_some(endpoint)
}

fn fixed_page_target(href: &str, page: &str, target: &str) -> Option<String> {
    let raw_port = href.strip_prefix("http://127.0.0.1:")?.strip_suffix(page)?;
    let port = raw_port.parse::<u16>().ok()?;
    if port == 0 || port.to_string() != raw_port {
        return None;
    }
    Some(format!("ws://127.0.0.1:{port}{target}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn survival_dirt_accepts_only_its_fixed_same_origin_owned_page() {
        use super::survival_dirt_target_from_href as target;
        assert_eq!(target("http://127.0.0.1:1234/local-survival-dirt.html").as_deref(),
            Some("ws://127.0.0.1:1234/local-direct-survival-dirt"));
        for href in ["http://localhost:1234/local-survival-dirt.html",
            "http://127.0.0.1:1234/local-preview.html", "http://127.0.0.1:1234/local-survival-dirt.html#x",
            "http://127.0.0.1:1234/local-survival-dirt.html?proxy=123", "http://127.0.0.1:0/local-survival-dirt.html"] {
            assert_eq!(target(href), None, "{href}");
        }
    }

    use super::*;

    #[test]
    fn creative_roundtrip_derives_only_its_exact_same_origin_target() {
        assert_eq!(creative_roundtrip_target_from_href("http://127.0.0.1:1234/local-creative-roundtrip.html").as_deref(),
            Some("ws://127.0.0.1:1234/local-direct-creative-roundtrip"));
        for outside in [
            "https://127.0.0.1:1234/local-creative-roundtrip.html",
            "http://localhost:1234/local-creative-roundtrip.html",
            "http://127.0.0.1:01234/local-creative-roundtrip.html",
            "http://127.0.0.1:1234/local-creative-roundtrip.html?port=1235",
            "http://127.0.0.1:1234/local-creative-roundtrip.html#next",
            "http://127.0.0.1:1234/local-preview.html",
            "http://127.0.0.1:1234/local-play.html",
            "http://127.0.0.1:1234/local-direct-creative.html",
        ] {
            assert_eq!(creative_roundtrip_target_from_href(outside), None, "{outside}");
        }
    }


    #[test]
    fn local_preview_is_same_exact_loopback_origin_and_fixed_path() {
        let good = "http://127.0.0.1:43000/local-preview.html";
        assert_eq!(preview_target_from_href(good).as_deref(), Some("ws://127.0.0.1:43000/local-direct-preview"));
        for href in ["http://localhost:43000/local-preview.html", "http://127.0.0.1:43000/local-preview.html?proxy=30267",
            "http://127.0.0.1:43000/local-preview.html#join", "http://127.0.0.1:043000/local-preview.html",
            "http://127.0.0.1:43000/local-play.html", "https://127.0.0.1:43000/local-preview.html",
            "http://127.0.0.1:0/local-preview.html"] {
            assert!(preview_target_from_href(href).is_none());
        }
    }

    #[test]
    fn direct_creative_requires_a_separate_exact_operator_page() {
        let href = "http://127.0.0.1:43000/local-direct-creative.html";
        assert_eq!(direct_creative_target_from_href(href, 30267).as_deref(),
            Some("ws://127.0.0.1:30267/"));
        assert!(direct_creative_target_from_href(href, 43000).is_none());
        assert!(direct_creative_target_from_href(href, 0).is_none());
        assert!(direct_observer_target_from_href(href, 30267).is_none());
        for bad in [
            "http://127.0.0.1:43000/local-direct-observe.html",
            "http://127.0.0.1:43000/local-direct-operator.html",
            "http://127.0.0.1:43000/local-direct-creative.html?else=1",
            "http://127.0.0.1:043000/local-direct-creative.html",
            "http://localhost:43000/local-direct-creative.html",
        ] {
            assert!(direct_creative_target_from_href(bad, 30267).is_none());
        }
    }

    #[test]
    fn direct_placement_admits_only_its_own_operator_page() {
        let href = "http://127.0.0.1:43000/local-direct-creative-place.html";
        assert_eq!(direct_creative_place_target_from_href(href, 30267).as_deref(),
            Some("ws://127.0.0.1:30267/"));
        assert!(direct_creative_target_from_href(href, 30267).is_none());
        assert!(direct_observer_target_from_href(href, 30267).is_none());
        for invalid in [0, 43000] {
            assert!(direct_creative_place_target_from_href(href, invalid).is_none());
        }
        for invalid in [
            "http://127.0.0.1:43000/local-direct-creative.html",
            "http://127.0.0.1:43000/local-preview.html",
            "http://localhost:43000/local-direct-creative-place.html",
            "http://127.0.0.1:43000/local-direct-creative-place.html?",
            "http://127.0.0.1:43000/local-direct-creative-place.html#play",
            "http://127.0.0.1:043000/local-direct-creative-place.html",
        ] {
            assert!(direct_creative_place_target_from_href(invalid, 30267).is_none());
        }
    }

    #[test]
    fn survival_hotbar_stays_on_its_separate_numeric_loopback_page() {
        let good = "http://127.0.0.1:43000/local-direct-survival-hotbar.html";
        assert_eq!(direct_survival_hotbar_target_from_href(good, 30267).as_deref(),
            Some("ws://127.0.0.1:30267/"));
        assert!(direct_creative_place_target_from_href(good, 30267).is_none());
        assert!(direct_observer_target_from_href(good, 30267).is_none());
        assert!(direct_survival_hotbar_target_from_href(good, 43000).is_none());
        assert!(direct_survival_hotbar_target_from_href(good, 0).is_none());
        for bad in [
            "http://127.0.0.1:43000/local-direct-creative-place.html",
            "http://127.0.0.1:43000/local-preview.html",
            "http://localhost:43000/local-direct-survival-hotbar.html",
            "http://127.0.0.1:43000/local-direct-survival-hotbar.html?",
            "http://127.0.0.1:43000/local-direct-survival-hotbar.html#join",
        ] {
            assert!(direct_survival_hotbar_target_from_href(bad, 30267).is_none());
        }
    }

    #[test]
    fn survival_stone_on_its_own_exact_operator_origin() {
        let good = "http://127.0.0.1:43000/local-direct-survival-stone.html";
        assert_eq!(direct_survival_stone_target_from_href(good, 30267).as_deref(),
            Some("ws://127.0.0.1:30267/"));
        assert!(direct_survival_hotbar_target_from_href(good, 30267).is_none());
        assert!(direct_creative_target_from_href(good, 30267).is_none());
        assert!(direct_survival_stone_target_from_href(good, 43000).is_none());
        assert!(direct_survival_stone_target_from_href(good, 0).is_none());
        for bad in [
            "http://127.0.0.1:43000/local-direct-survival-hotbar.html",
            "http://127.0.0.1:43000/local-preview.html",
            "http://localhost:43000/local-direct-survival-stone.html",
            "http://127.0.0.1:43000/local-direct-survival-stone.html?",
            "http://127.0.0.1:43000/local-direct-survival-stone.html#play",
        ] {
            assert!(direct_survival_stone_target_from_href(bad, 30267).is_none());
        }
    }

    #[test]
    fn direct_observer_requires_exact_page_and_distinct_numeric_proxy() {
        let page = "http://127.0.0.1:43000/local-direct-observe.html";
        assert_eq!(direct_observer_target_from_href(page, 30267).as_deref(),
            Some("ws://127.0.0.1:30267/"));
        assert!(direct_observer_target_from_href(page, 43000).is_none());
        assert!(direct_observer_target_from_href(page, 0).is_none());
        for bad in [
            "https://127.0.0.1:43000/local-direct-observe.html",
            "http://localhost:43000/local-direct-observe.html",
            "http://127.0.0.1:043000/local-direct-observe.html",
            "http://127.0.0.1:43000/local-direct-observe.html?foo=bar",
            "http://127.0.0.1:43000/local-direct-operator.html",
        ] {
            assert!(direct_observer_target_from_href(bad, 30267).is_none());
        }
    }

    #[test]
    fn creative_wisp_requires_both_exact_numeric_loopback_endpoints() {
        let page = "http://127.0.0.1:43210/local-wisp-creative.html";
        let endpoint = "ws://127.0.0.1:45678/local-wisp-v1/";
        assert!(wisp_creative_target_matches(page, endpoint));
        for bad in [
            "http://127.0.0.1:43210/",
            "http://127.0.0.1:43210/local-wisp-creative.html?else=1",
            "http://localhost:43210/local-wisp-creative.html",
            "http://127.0.0.1:043210/local-wisp-creative.html",
        ] {
            assert!(!wisp_creative_target_matches(bad, endpoint));
        }
        for bad in [
            "ws://127.0.0.1:45678/",
            "ws://127.0.0.1:045678/local-wisp-v1/",
            "ws://127.0.0.1:45678/local-wisp-v1/?else=1",
            "ws://localhost:45678/local-wisp-v1/",
        ] {
            assert!(!wisp_creative_target_matches(page, bad));
        }
    }

    #[test]
    fn durability_mining_requires_its_exact_same_port_page_and_socket() {
        for port in [1, 41767, 65535] {
            let page = format!("http://127.0.0.1:{port}/local-durability-mining.html");
            let endpoint = format!("ws://127.0.0.1:{port}/local-direct-durability-mining");
            assert!(durability_mining_target_matches(&page, &endpoint));
            assert!(!durability_mining_target_matches(&page, &format!("{endpoint}?extra=1")));
            assert!(!durability_mining_target_matches(&format!("{page}#other"), &endpoint));
            assert!(!durability_mining_target_matches(&page, &endpoint.replace("127.0.0.1", "localhost")));
            assert!(!durability_mining_target_matches(&page, &endpoint.replace("/local-direct-durability-mining", "/local-direct-half-step")));
            assert!(!durability_mining_target_matches(&page.replace("127.0.0.1:", "127.0.0.1:0"), &endpoint));
        }
    }

    #[test]
    fn stair_ascent_is_not_the_slab_step_route_or_a_substitutable_socket() {
        let page = "http://127.0.0.1:41767/local-stair-ascent.html";
        let endpoint = "ws://127.0.0.1:41767/local-direct-stair-ascent";
        assert!(stair_ascent_target_matches(page, endpoint));
        assert!(!half_step_target_matches(page, endpoint));
        assert!(!stair_ascent_target_matches(page, "ws://127.0.0.1:41768/local-direct-stair-ascent"));
        assert!(!stair_ascent_target_matches(page, "ws://127.0.0.1:41767/local-direct-half-step"));
        assert!(!stair_ascent_target_matches("http://localhost:41767/local-stair-ascent.html", endpoint));
        assert!(!stair_ascent_target_matches(&format!("{page}#other"), endpoint));
    }

    #[test]
    fn combined_page_yields_only_the_fixed_same_port_endpoint() {
        assert_eq!(
            combined_target_from_href("http://127.0.0.1:41767/local-play.html").as_deref(),
            Some("ws://127.0.0.1:41767/local-direct-play")
        );
        for href in [
            "http://127.0.0.1/local-play.html",
            "http://127.0.0.1:0/local-play.html",
            "http://127.0.0.1:65536/local-play.html",
            "http://127.0.0.1:041767/local-play.html",
            "http://localhost:41767/local-play.html",
            "https://127.0.0.1:41767/local-play.html",
            "http://127.0.0.1:41767@example.invalid/local-play.html",
            "http://127.0.0.1:41767/other/local-play.html",
            "http://127.0.0.1:41767/local-play.html?host=elsewhere.invalid",
            "http://127.0.0.1:41767/local-play.html#elsewhere",
        ] {
            assert_eq!(combined_target_from_href(href), None, "{href}");
        }
    }

    #[test]
    fn crafting_page_routes_only_to_its_fixed_same_origin_peer() {
        for port in [1, 41767, 65535] {
            let href = format!("http://127.0.0.1:{port}/local-craft.html");
            let expected = format!("ws://127.0.0.1:{port}/local-direct-craft");
            assert_eq!(craft_target_from_href(&href).as_deref(), Some(expected.as_str()));
            assert_eq!(combined_target_from_href(&href), None);
        }
        for href in [
            "http://127.0.0.1/local-craft.html",
            "http://127.0.0.1:+1/local-craft.html",
            "http://127.0.0.1:001/local-craft.html",
            "http://127.0.0.1:0/local-craft.html",
            "http://127.0.0.1:65536/local-craft.html",
            "http://localhost:41767/local-craft.html",
            "https://127.0.0.1:41767/local-craft.html",
            "http://127.0.0.1:41767/local-play.html",
            "http://127.0.0.1:41767/other/local-craft.html",
            "http://127.0.0.1:41767/local-craft.html?name=Radio",
            "http://127.0.0.1:41767/local-craft.html#other",
        ] {
            assert_eq!(craft_target_from_href(href), None, "{href}");
        }
    }

    #[test]
    fn door_page_routes_to_its_own_fixed_same_origin_peer() {
        let exact = "http://127.0.0.1:41767/local-door.html";
        assert_eq!(door_target_from_href(exact).as_deref(), Some("ws://127.0.0.1:41767/local-direct-door"));
        assert_eq!(combined_target_from_href(exact), None);
        assert_eq!(craft_target_from_href(exact), None);
        for href in [
            "http://127.0.0.1/local-door.html",
            "http://127.0.0.1:0/local-door.html",
            "http://127.0.0.1:+1/local-door.html",
            "http://127.0.0.1:01/local-door.html",
            "http://127.0.0.1:65536/local-door.html",
            "http://localhost:41767/local-door.html",
            "https://127.0.0.1:41767/local-door.html",
            "http://127.0.0.1:41767/local-play.html",
            "http://127.0.0.1:41767/local-craft.html",
            "http://127.0.0.1:41767/x/local-door.html",
            "http://127.0.0.1:41767/local-door.html?port=41768",
            "http://127.0.0.1:41767/local-door.html#door",
        ] {
            assert_eq!(door_target_from_href(href), None, "{href}");
        }
    }

    #[test]
    fn half_step_page_accepts_only_its_exact_same_port_socket() {
        for port in [1, 41767, 65535] {
            let href = format!("http://127.0.0.1:{port}/local-half-step.html");
            let socket = format!("ws://127.0.0.1:{port}/local-direct-half-step");
            assert!(half_step_target_matches(&href, &socket));
            assert_eq!(combined_target_from_href(&href), None);
            assert_eq!(craft_target_from_href(&href), None);
            assert_eq!(door_target_from_href(&href), None);
        }
        const PAGE: &str = "http://127.0.0.1:41767/local-half-step.html";
        const SOCKET: &str = "ws://127.0.0.1:41767/local-direct-half-step";
        for href in [
            "http://127.0.0.1/local-half-step.html",
            "http://127.0.0.1:0/local-half-step.html",
            "http://127.0.0.1:+41767/local-half-step.html",
            "http://127.0.0.1:041767/local-half-step.html",
            "http://127.0.0.1:65536/local-half-step.html",
            "http://localhost:41767/local-half-step.html",
            "https://127.0.0.1:41767/local-half-step.html",
            "http://127.0.0.1:41767@elsewhere.invalid/local-half-step.html",
            "http://127.0.0.1:41767/local-play.html",
            "http://127.0.0.1:41767/x/local-half-step.html",
            "http://127.0.0.1:41767/local-half-step.html?",
            "http://127.0.0.1:41767/local-half-step.html#",
        ] {
            assert!(!half_step_target_matches(href, SOCKET), "{href}");
        }
        for socket in [
            "ws://127.0.0.1:41768/local-direct-half-step",
            "ws://127.0.0.1:041767/local-direct-half-step",
            "ws://127.0.0.1:0/local-direct-half-step",
            "ws://127.0.0.1:65536/local-direct-half-step",
            "ws://localhost:41767/local-direct-half-step",
            "wss://127.0.0.1:41767/local-direct-half-step",
            "ws://127.0.0.1:41767@elsewhere.invalid/local-direct-half-step",
            "ws://127.0.0.1:41767/local-direct-door",
            "ws://127.0.0.1:41767/local-direct-half-step/",
            "ws://127.0.0.1:41767/local-direct-half-step?mode=other",
            "ws://127.0.0.1:41767/local-direct-half-step#other",
        ] {
            assert!(!half_step_target_matches(PAGE, socket), "{socket}");
        }
    }

    #[test]
    fn accepts_only_canonical_loopback_authority_with_explicit_port() {
        assert_eq!(port("ws://127.0.0.1:65535/fixture?mode=raw"), Some(65535));
        assert_eq!(port("ws://127.0.0.1:80"), Some(80));
        for url in [
            "ws://localhost:80/fixture",
            "ws://127.0.0.1:0",
            "ws://127.0.0.1:65536",
            "wss://127.0.0.1:80",
            "ws://127.0.0.1.example:80",
            "ws://127.0.0.1:80@example.org",
            "ws://127.0.0.1:80\\@example.org/",
            "ws://127.0.0.1:80/#ignored",
            "ws://127.0.0.1:80/white space",
        ] {
            assert_eq!(port(url), None, "{url}");
        }
    }
}
