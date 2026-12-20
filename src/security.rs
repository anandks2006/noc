//! Native URL/network policy shared by every Rust fetch path.
//!
//! The JavaScript `fetch`/`WebSocket` shims already apply
//! `NOC_ALLOWED_ORIGINS` and `NOC_BLOCK_PRIVATE_NETWORK`; this module enforces
//! the same rules in Rust for document navigation, scripts, modules,
//! stylesheets, CSS `@import`, worker loads/fetches, WebSockets, and redirect
//! hops so policy cannot be bypassed by a non-JS request or a redirect.

use url::Url;

pub fn host_is_private(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            std::net::IpAddr::V6(v6) => {
                let segments = v6.segments();
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (segments[0] & 0xfe00) == 0xfc00
                    || (segments[0] & 0xffc0) == 0xfe80
            }
        }
    } else {
        false
    }
}

pub fn allowed_origins() -> Vec<String> {
    std::env::var("NOC_ALLOWED_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

fn origin_for_policy(parsed: &Url) -> Option<String> {
    match parsed.scheme() {
        "http" | "https" => Some(parsed.origin().ascii_serialization()),
        "ws" | "wss" => {
            let host = parsed.host_str()?;
            let scheme = if parsed.scheme() == "ws" {
                "http"
            } else {
                "https"
            };
            match parsed.port() {
                Some(port) => Some(format!("{scheme}://{host}:{port}")),
                None => Some(format!("{scheme}://{host}")),
            }
        }
        _ => None,
    }
}

/// Return a human-readable reason when `url` is denied by the native network
/// policy. Network requests must be HTTP(S)/WS(S); private-network blocking
/// and the origin allowlist apply to every request.
pub fn policy_block_reason(url: &str) -> Option<String> {
    policy_block_reason_with(
        url,
        &allowed_origins(),
        std::env::var_os("NOC_BLOCK_PRIVATE_NETWORK").is_some(),
    )
}

fn policy_block_reason_with(url: &str, allowed: &[String], block_private: bool) -> Option<String> {
    let parsed = match Url::parse(url) {
        Ok(parsed) => parsed,
        Err(_) => return Some("invalid URL".to_string()),
    };
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return Some(format!("unsupported URL scheme: {}", parsed.scheme()));
    }
    if block_private && parsed.host_str().is_some_and(host_is_private) {
        return Some("private network address blocked by NOC_BLOCK_PRIVATE_NETWORK".to_string());
    }
    if allowed.is_empty() || allowed.iter().any(|origin| origin == "*") {
        return None;
    }
    let Some(origin) = origin_for_policy(&parsed) else {
        return Some(format!("origin not allowed by NOC_ALLOWED_ORIGINS: {url}"));
    };
    if allowed.iter().any(|candidate| candidate == &origin) {
        None
    } else {
        Some(format!(
            "origin {origin} not allowed by NOC_ALLOWED_ORIGINS"
        ))
    }
}

/// Combined native request gate: policy first, then tracker/ad blocklist.
pub fn request_blocked_reason(url: &str) -> Option<String> {
    if let Some(reason) = policy_block_reason(url) {
        return Some(format!("blocked by network policy ({reason})"));
    }
    crate::adblock::blocked_reason(url)
        .map(|rule| format!("blocked by NOC tracker filter ({rule})"))
}

/// Top-level navigation policy: HTTP(S), plus `file:` when explicitly allowed
/// (the parent supervisor permits `file:` navigations), with the same
/// private-network and origin allowlist rules as subresources.
pub fn navigation_allowed(url: &str, allow_file: bool) -> bool {
    if url.starts_with("noc-downloads:") {
        return true;
    }
    navigation_allowed_with(
        url,
        allow_file,
        &allowed_origins(),
        std::env::var_os("NOC_BLOCK_PRIVATE_NETWORK").is_some(),
    )
}

fn navigation_allowed_with(
    url: &str,
    allow_file: bool,
    allowed: &[String],
    block_private: bool,
) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if parsed.scheme() == "file" {
        return allow_file && (allowed.is_empty() || allowed.iter().any(|origin| origin == "*"));
    }
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    if block_private && parsed.host_str().is_some_and(host_is_private) {
        return false;
    }
    if allowed.is_empty() || allowed.iter().any(|origin| origin == "*") {
        return true;
    }
    let origin = parsed.origin().ascii_serialization();
    allowed.iter().any(|candidate| candidate == &origin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_certificate_store_loads_trust_anchors() {
        let loaded = rustls_native_certs::load_native_certs();
        assert!(
            !loaded.certs.is_empty(),
            "OS trust store returned no certificates (errors: {:?})",
            loaded.errors
        );
    }

    #[test]
    fn private_hosts_are_classified() {
        assert!(host_is_private("localhost"));
        assert!(host_is_private("127.0.0.1"));
        assert!(host_is_private("10.1.2.3"));
        assert!(host_is_private("192.168.0.4"));
        assert!(host_is_private("169.254.1.1"));
        assert!(host_is_private("::1"));
        assert!(host_is_private("[::1]"));
        assert!(host_is_private("fc00::1"));
        assert!(!host_is_private("example.com"));
        assert!(!host_is_private("8.8.8.8"));
    }

    #[test]
    fn policy_rejects_non_network_schemes_and_checks_origin_shape() {
        assert!(policy_block_reason("javascript:alert(1)").is_some());
        assert!(policy_block_reason("data:text/html,x").is_some());
        assert!(policy_block_reason("file:///C:/secret").is_some());
        assert!(policy_block_reason("not a url").is_some());
        // With no env restrictions, public and local test URLs are allowed.
        assert!(policy_block_reason("https://example.com/app.js").is_none());
        assert!(policy_block_reason("ws://127.0.0.1:9000/socket").is_none());
    }

    #[test]
    fn navigation_policy_handles_file_and_schemes() {
        assert!(navigation_allowed_with(
            "file:///tmp/page.html",
            true,
            &[],
            false
        ));
        assert!(!navigation_allowed_with(
            "file:///tmp/page.html",
            false,
            &[],
            false
        ));
        assert!(navigation_allowed_with(
            "https://example.com/",
            false,
            &[],
            false
        ));
        assert!(!navigation_allowed_with(
            "javascript:alert(1)",
            false,
            &[],
            false
        ));
        assert!(!navigation_allowed_with(
            "data:text/html,hi",
            false,
            &[],
            false
        ));
    }

    #[test]
    fn policy_enforces_private_network_and_origin_allowlist() {
        let none: Vec<String> = Vec::new();
        assert!(policy_block_reason_with("http://127.0.0.1:8080/x", &none, true).is_some());
        assert!(policy_block_reason_with("http://[::1]:8080/x", &none, true).is_some());
        assert!(policy_block_reason_with("http://10.0.0.5/x", &none, true).is_some());
        assert!(policy_block_reason_with("https://example.com/x", &none, true).is_none());

        let allow = vec!["https://allowed.example".to_string()];
        assert!(
            policy_block_reason_with("https://allowed.example/app.js", &allow, false).is_none()
        );
        assert!(policy_block_reason_with("https://evil.example/app.js", &allow, false).is_some());
        // WS origin policy maps ws/wss onto http/https.
        assert!(policy_block_reason_with("wss://allowed.example/socket", &allow, false).is_none());
        assert!(policy_block_reason_with("wss://evil.example/socket", &allow, false).is_some());
        let wildcard = vec!["*".to_string()];
        assert!(policy_block_reason_with("https://anything.example/x", &wildcard, false).is_none());
        assert!(!navigation_allowed_with(
            "https://evil.example/",
            false,
            &allow,
            false
        ));
        assert!(navigation_allowed_with(
            "https://allowed.example/",
            false,
            &allow,
            false
        ));
        assert!(!navigation_allowed_with(
            "file:///tmp/x.html",
            true,
            &allow,
            false
        ));
    }
}
