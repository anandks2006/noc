//! Built-in native tracker/ad request blocking.
//!
//! Rules are applied inside the Rust networking paths (documents, scripts,
//! modules, stylesheets, async `fetch`, workers, WebSockets) before any socket
//! is opened. The built-in list is intentionally small, stable, and offline;
//! users may append host/domain or URL-substring rules via
//! `NOC_BLOCKLIST_FILE` (one per line, `#` comments allowed). Set
//! `NOC_ADBLOCK=0` to disable blocking explicitly.

use std::sync::OnceLock;

const BLOCKED_HOST_SUFFIXES: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "google-analytics.com",
    "googletagmanager.com",
    "googleadservices.com",
    "googletagservices.com",
    "2mdn.net",
    "adsafeprotected.com",
    "moatads.com",
    "adnxs.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "scorecardresearch.com",
    "quantserve.com",
    "comscore.com",
    "hotjar.com",
    "fullstory.com",
    "clarity.ms",
    "mixpanel.com",
    "segment.io",
    "segment.com",
    "amplitude.com",
    "bat.bing.com",
    "ads-twitter.com",
    "static.ads-twitter.com",
    "analytics.twitter.com",
    "ads.linkedin.com",
    "ads.pinterest.com",
    "amazon-adsystem.com",
    "connect.facebook.net",
    "adservice.google.com",
    "pagead2.googlesyndication.com",
];

const BLOCKED_URL_SUBSTRINGS: &[&str] = &[
    "facebook.com/tr",
    "tiktok.com/i18n/pixel",
    "linkedin.com/px",
    "doubleclick.net/pagead",
    "googleadservices.com/pagead",
    "googlesyndication.com/pagead",
];

fn extra_rules() -> &'static Vec<String> {
    static EXTRA: OnceLock<Vec<String>> = OnceLock::new();
    EXTRA.get_or_init(|| {
        let Ok(path) = std::env::var("NOC_BLOCKLIST_FILE") else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.to_ascii_lowercase())
            .take(10_000)
            .collect()
    })
}

/// Return the matching rule/domain when `url` should be blocked.
pub fn blocked_reason(url: &str) -> Option<String> {
    if std::env::var("NOC_ADBLOCK").is_ok_and(|value| value == "0") {
        return None;
    }
    let lower = url.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if let Some(rule) = BLOCKED_URL_SUBSTRINGS
        .iter()
        .find(|needle| lower.contains(**needle))
    {
        return Some((*rule).to_string());
    }
    let host = url::Url::parse(&lower)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .unwrap_or_else(|| lower.split('/').next().unwrap_or("").to_string());
    let host = host.trim_end_matches('.').to_string();
    for suffix in BLOCKED_HOST_SUFFIXES {
        if host == *suffix || host.ends_with(&format!(".{suffix}")) {
            return Some((*suffix).to_string());
        }
    }
    for rule in extra_rules() {
        if rule.contains('/') || rule.contains('*') {
            let needle = rule.trim_matches('*');
            if !needle.is_empty() && lower.contains(needle) {
                return Some(rule.clone());
            }
        } else if host == *rule || host.ends_with(&format!(".{rule}")) {
            return Some(rule.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_known_trackers_and_allows_normal_urls() {
        assert!(blocked_reason("https://www.googletagmanager.com/gtag/js?id=G-1").is_some());
        assert!(blocked_reason("https://stats.g.doubleclick.net/collect").is_some());
        assert!(blocked_reason("https://www.facebook.com/tr?id=1&ev=PageView").is_some());
        assert!(blocked_reason("https://example.com/app.js").is_none());
        assert!(blocked_reason("https://www.facebook.com/").is_none());
    }
}
