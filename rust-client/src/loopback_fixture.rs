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

#[cfg(test)]
mod tests {
    use super::*;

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
