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
    let raw_port = href
        .strip_prefix("http://127.0.0.1:")?
        .strip_suffix("/local-play.html")?;
    let port = raw_port.parse::<u16>().ok()?;
    if port == 0 || port.to_string() != raw_port {
        return None;
    }
    Some(format!("ws://127.0.0.1:{port}/local-direct-play"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
