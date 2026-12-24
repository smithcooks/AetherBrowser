use std::fmt::Write as _;
use std::net::{Ipv4Addr, Ipv6Addr};

use addr::parser::{DnsName, DomainName};
use addr::psl::List;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Startpage,
    BraveSearch,
    Google,
    Kagi,
    Custom,
}

impl SearchEngine {
    pub fn label(&self) -> &'static str {
        match self {
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Startpage => "Startpage",
            Self::BraveSearch => "Brave Search",
            Self::Google => "Google",
            Self::Kagi => "Kagi",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InternalRoute {
    NewTab,
    Settings,
    History,
    Bookmarks,
    Downloads,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmniboxIntent {
    Internal(InternalRoute),
    Navigate(String),
    Search { query: String, url: String },
}

pub const TRACKING_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "gbraid",
    "wbraid",
    "dclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "igsh",
    "yclid",
    "_hsenc",
    "_hsmi",
    "mkt_tok",
    "vero_id",
    "oly_enc_id",
    "oly_anon_id",
    "wickedid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "s_kwcid",
    "zanpid",
];

pub fn parse_internal_route(url: &str) -> Option<InternalRoute> {
    let trimmed = url.trim();
    if trimmed.chars().any(char::is_control) {
        return None;
    }
    let prefix = trimmed.get(..9)?;
    if !prefix.eq_ignore_ascii_case("aether://") {
        return None;
    }
    let rest = &trimmed[9..];
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let route = path.trim_end_matches('/');
    if route.eq_ignore_ascii_case("newtab") {
        Some(InternalRoute::NewTab)
    } else if route.eq_ignore_ascii_case("settings") {
        Some(InternalRoute::Settings)
    } else if route.eq_ignore_ascii_case("history") {
        Some(InternalRoute::History)
    } else if route.eq_ignore_ascii_case("bookmarks") {
        Some(InternalRoute::Bookmarks)
    } else if route.eq_ignore_ascii_case("downloads") {
        Some(InternalRoute::Downloads)
    } else {
        None
    }
}

pub fn internal_route_url(route: InternalRoute) -> &'static str {
    match route {
        InternalRoute::NewTab => "aether://newtab",
        InternalRoute::Settings => "aether://settings",
        InternalRoute::History => "aether://history",
        InternalRoute::Bookmarks => "aether://bookmarks",
        InternalRoute::Downloads => "aether://downloads",
    }
}

pub fn format_search_url(
    engine: SearchEngine,
    custom_template: Option<&str>,
    query: &str,
) -> String {
    let encoded = percent_encode(query);
    match engine {
        SearchEngine::DuckDuckGo => format!("https://duckduckgo.com/?q={encoded}"),
        SearchEngine::Startpage => format!("https://www.startpage.com/sp/search?query={encoded}"),
        SearchEngine::BraveSearch => format!("https://search.brave.com/search?q={encoded}"),
        SearchEngine::Google => format!("https://www.google.com/search?q={encoded}"),
        SearchEngine::Kagi => format!("https://kagi.com/search?q={encoded}"),
        SearchEngine::Custom => {
            if let Some(template) = custom_template.map(str::trim).filter(|t| !t.is_empty()) {
                if template.contains("{query}") {
                    return template.replace("{query}", &encoded);
                }
                if template.contains("%s") {
                    return template.replace("%s", &encoded);
                }
            }
            format!("https://duckduckgo.com/?q={encoded}")
        }
    }
}

pub fn resolve_omnibox_input(
    input: &str,
    engine: SearchEngine,
    custom_template: Option<&str>,
) -> OmniboxIntent {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return OmniboxIntent::Internal(InternalRoute::NewTab);
    }

    if is_blocked_script_scheme(trimmed) {
        return OmniboxIntent::Search {
            query: trimmed.to_string(),
            url: format_search_url(engine, custom_template, trimmed),
        };
    }

    if trimmed.chars().any(char::is_control) {
        let sanitized: String = trimmed.chars().filter(|c| !c.is_control()).collect();
        let clean_query = sanitized.trim();
        if clean_query.is_empty() {
            return OmniboxIntent::Internal(InternalRoute::NewTab);
        }
        return OmniboxIntent::Search {
            query: clean_query.to_string(),
            url: format_search_url(engine, custom_template, clean_query),
        };
    }

    if trimmed
        .get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("aether://"))
    {
        return OmniboxIntent::Internal(
            parse_internal_route(trimmed).unwrap_or(InternalRoute::NewTab),
        );
    }

    if let Some(normalized) = normalize_explicit_scheme(trimmed) {
        return OmniboxIntent::Navigate(normalized);
    }

    if !trimmed.chars().any(char::is_whitespace) {
        if is_local_or_ip_target(trimmed) {
            return OmniboxIntent::Navigate(format!("http://{trimmed}"));
        }
        if is_domain_like(trimmed) {
            return OmniboxIntent::Navigate(format!("https://{trimmed}"));
        }
    }

    OmniboxIntent::Search {
        query: trimmed.to_string(),
        url: format_search_url(engine, custom_template, trimmed),
    }
}

pub fn strip_tracking_params(raw_url: &str) -> (String, usize) {
    let is_http = raw_url
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || raw_url
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    if !is_http {
        return (raw_url.to_string(), 0);
    }

    let (before_fragment, fragment) = match raw_url.find('#') {
        Some(idx) => (&raw_url[..idx], Some(&raw_url[idx..])),
        None => (raw_url, None),
    };

    let Some(q_idx) = before_fragment.find('?') else {
        return (raw_url.to_string(), 0);
    };

    let base = &before_fragment[..q_idx];
    let query = &before_fragment[q_idx + 1..];
    if query.is_empty() {
        return (raw_url.to_string(), 0);
    }

    let mut kept = Vec::new();
    let mut removed = 0usize;

    for pair in query.split('&') {
        let key = pair.split('=').next().unwrap_or("");
        if is_tracking_param(key) {
            removed += 1;
        } else if !pair.is_empty() {
            kept.push(pair);
        }
    }

    if removed == 0 {
        return (raw_url.to_string(), 0);
    }

    let mut out = String::with_capacity(raw_url.len());
    out.push_str(base);
    if !kept.is_empty() {
        out.push('?');
        for (idx, pair) in kept.iter().enumerate() {
            if idx > 0 {
                out.push('&');
            }
            out.push_str(pair);
        }
    }
    if let Some(frag) = fragment {
        out.push_str(frag);
    }

    (out, removed)
}

pub fn extract_host(raw_url: &str) -> Option<String> {
    let s = raw_url.trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return None;
    }

    let (has_scheme, after_scheme) = match s.find("://") {
        Some(pos) => {
            if !is_valid_scheme(&s[..pos]) {
                return None;
            }
            (true, &s[pos + 3..])
        }
        None => {
            if is_valid_ipv6_literal(s) {
                return Some(s.to_ascii_lowercase());
            }
            (false, s)
        }
    };

    let authority = after_scheme.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }

    let host_port = if has_scheme {
        authority.rsplit('@').next()?
    } else {
        if authority.contains('@') {
            return None;
        }
        authority
    };

    if host_port.is_empty() {
        return None;
    }

    if let Some(rest) = host_port.strip_prefix('[') {
        let (inner, after_bracket) = rest.split_once(']')?;
        if inner.is_empty() || !is_valid_ipv6_literal(inner) {
            return None;
        }
        if !after_bracket.is_empty() {
            let port_str = after_bracket.strip_prefix(':')?;
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return None;
            }
        }
        return Some(inner.to_ascii_lowercase());
    }

    let host = if let Some((h, port_str)) = host_port.split_once(':') {
        if h.is_empty() || port_str.is_empty() || port_str.parse::<u16>().is_err() {
            return None;
        }
        h
    } else {
        host_port
    };

    let cleaned = host.trim_end_matches('.');
    if cleaned.is_empty() || cleaned.chars().any(char::is_whitespace) {
        return None;
    }

    Some(cleaned.to_ascii_lowercase())
}

pub fn extract_etld_plus_one(host_or_url: &str) -> Option<String> {
    let host = extract_host(host_or_url)?;
    if host.parse::<Ipv4Addr>().is_ok() || is_valid_ipv6_literal(&host) || host == "localhost" {
        return Some(host);
    }

    if let Ok(domain) = List.parse_domain_name(&host) {
        return Some(domain.root().unwrap_or(&host).to_string());
    }

    if let Ok(dns_name) = List.parse_dns_name(&host) {
        return Some(dns_name.root().unwrap_or(&host).to_string());
    }

    None
}

pub fn is_same_site(url_a: &str, url_b: &str) -> bool {
    match (extract_etld_plus_one(url_a), extract_etld_plus_one(url_b)) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
        _ => false,
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

fn is_tracking_param(key: &str) -> bool {
    let trimmed = key.trim();
    if trimmed
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("utm_"))
    {
        return true;
    }
    TRACKING_PARAMS
        .iter()
        .any(|param| trimmed.eq_ignore_ascii_case(param))
}

fn is_blocked_script_scheme(trimmed: &str) -> bool {
    let compact: String = trimmed
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .take(12)
        .collect();
    let lower = compact.to_ascii_lowercase();
    lower.starts_with("javascript:") || lower.starts_with("vbscript:")
}

fn normalize_explicit_scheme(trimmed: &str) -> Option<String> {
    const PREFIXES: &[(&str, &str)] = &[
        ("https://", "https://"),
        ("http://", "http://"),
        ("file://", "file://"),
        ("about:", "about:"),
        ("data:", "data:"),
    ];

    for &(match_prefix, canonical) in PREFIXES {
        let len = match_prefix.len();
        if trimmed
            .get(..len)
            .is_some_and(|p| p.eq_ignore_ascii_case(match_prefix))
        {
            let rest = &trimmed[len..];
            if !rest.is_empty() {
                return Some(format!("{canonical}{rest}"));
            }
            return None;
        }
    }
    None
}

fn split_authority(input: &str) -> &str {
    input.split(['/', '?', '#']).next().unwrap_or("")
}

fn is_valid_ipv6_literal(inner: &str) -> bool {
    if let Some((addr_part, zone_part)) = inner.split_once('%') {
        if addr_part.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        let zone = zone_part.strip_prefix("25").unwrap_or(zone_part);
        !zone.is_empty()
            && zone
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
    } else {
        inner.parse::<Ipv6Addr>().is_ok()
    }
}

fn is_local_or_ip_target(trimmed: &str) -> bool {
    let authority = split_authority(trimmed);
    if authority.is_empty() {
        return false;
    }

    if let Some(rest) = authority.strip_prefix('[') {
        let Some((inner, after_bracket)) = rest.split_once(']') else {
            return false;
        };
        if !is_valid_ipv6_literal(inner) {
            return false;
        }
        return after_bracket.is_empty()
            || after_bracket
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_ok());
    }

    let host = match authority.split_once(':') {
        Some((h, port_str)) => {
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return false;
            }
            h
        }
        None => authority,
    };

    host.eq_ignore_ascii_case("localhost") || host.parse::<Ipv4Addr>().is_ok()
}

fn is_domain_like(trimmed: &str) -> bool {
    let authority = split_authority(trimmed);
    if authority.is_empty() || authority.contains('@') {
        return false;
    }

    let host = match authority.split_once(':') {
        Some((h, port_str)) => {
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return false;
            }
            h
        }
        None => authority,
    };

    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }

    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }

    for &label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label.chars().all(|c| c.is_alphanumeric() || c == '-') {
            return false;
        }
    }

    let Some(&tld) = labels.last() else {
        return false;
    };
    let ascii_alpha_tld = tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic());
    let punycode_tld = tld.len() > 4
        && tld
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("xn--"))
        && tld[4..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');

    ascii_alpha_tld || punycode_tld
}

fn is_valid_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_routes_round_trip() {
        let cases = [
            ("aether://newtab", Some(InternalRoute::NewTab)),
            ("AETHER://Settings/", Some(InternalRoute::Settings)),
            ("aether://history?q=rust#top", Some(InternalRoute::History)),
            ("aether://Bookmarks", Some(InternalRoute::Bookmarks)),
            ("aether://downloads/", Some(InternalRoute::Downloads)),
            ("aether://unknown", None),
            ("https://newtab", None),
        ];
        for (input, expected) in cases {
            assert_eq!(parse_internal_route(input), expected, "input={input}");
        }

        assert_eq!(internal_route_url(InternalRoute::NewTab), "aether://newtab");
        assert_eq!(
            internal_route_url(InternalRoute::Settings),
            "aether://settings"
        );
        assert_eq!(
            internal_route_url(InternalRoute::History),
            "aether://history"
        );
        assert_eq!(
            internal_route_url(InternalRoute::Bookmarks),
            "aether://bookmarks"
        );
        assert_eq!(
            internal_route_url(InternalRoute::Downloads),
            "aether://downloads"
        );
    }

    #[test]
    fn search_engine_templates_and_encoding() {
        assert_eq!(
            format_search_url(SearchEngine::DuckDuckGo, None, "rust browser"),
            "https://duckduckgo.com/?q=rust%20browser"
        );
        assert_eq!(
            format_search_url(SearchEngine::Startpage, None, "a&b"),
            "https://www.startpage.com/sp/search?query=a%26b"
        );
        assert_eq!(
            format_search_url(SearchEngine::BraveSearch, None, "a+b"),
            "https://search.brave.com/search?q=a%2Bb"
        );
        assert_eq!(
            format_search_url(SearchEngine::Google, None, "hello_world-1.0~"),
            "https://www.google.com/search?q=hello_world-1.0~"
        );
        assert_eq!(
            format_search_url(SearchEngine::Kagi, None, "café"),
            "https://kagi.com/search?q=caf%C3%A9"
        );
        assert_eq!(
            format_search_url(
                SearchEngine::Custom,
                Some("https://my.search/?q={query}&lang=en"),
                "test query"
            ),
            "https://my.search/?q=test%20query&lang=en"
        );
        assert_eq!(
            format_search_url(
                SearchEngine::Custom,
                Some("https://my.search/?s=%s"),
                "hello"
            ),
            "https://my.search/?s=hello"
        );
        assert_eq!(
            format_search_url(SearchEngine::Custom, Some("https://invalid"), "fallback"),
            "https://duckduckgo.com/?q=fallback"
        );
        assert_eq!(SearchEngine::BraveSearch.label(), "Brave Search");
    }

    #[test]
    fn omnibox_intent_resolution_and_script_safety() {
        assert_eq!(
            resolve_omnibox_input("   ", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Internal(InternalRoute::NewTab)
        );
        assert_eq!(
            resolve_omnibox_input("aether://settings", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Internal(InternalRoute::Settings)
        );
        assert_eq!(
            resolve_omnibox_input("aether://nonexistent", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Internal(InternalRoute::NewTab)
        );
        assert_eq!(
            resolve_omnibox_input("HTTPS://Example.COM/Path", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("https://Example.COM/Path".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("about:blank", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("about:blank".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("localhost:3000/api", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("http://localhost:3000/api".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("127.0.0.1:8080/health", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("http://127.0.0.1:8080/health".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("[::1]:8000/v1", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("http://[::1]:8000/v1".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("[fe80::1%eth0]:8443/path", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("http://[fe80::1%eth0]:8443/path".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("[fe80::1%25eth0]:8443/path", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("http://[fe80::1%25eth0]:8443/path".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("docs.github.com/en", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("https://docs.github.com/en".to_string())
        );
        assert_eq!(
            resolve_omnibox_input("example.xn--p1ai", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Navigate("https://example.xn--p1ai".to_string())
        );

        for ctrl in [
            "https://example.com/path\r\nHost: evil.com",
            "https://example.com/path\x00evil",
            "http://example.com/line\nbreak",
            "example.com/\x07bell",
        ] {
            match resolve_omnibox_input(ctrl, SearchEngine::DuckDuckGo, None) {
                OmniboxIntent::Search { query, url } => {
                    assert!(!query.chars().any(char::is_control));
                    assert!(!url.chars().any(char::is_control));
                }
                other => panic!("expected sanitized Search for {ctrl:?}, got {other:?}"),
            }
        }

        assert!(matches!(
            resolve_omnibox_input("javascript:alert(1)", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Search { .. }
        ));
        assert!(matches!(
            resolve_omnibox_input("JaVaScRiPt:alert(1)", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Search { .. }
        ));
        assert!(matches!(
            resolve_omnibox_input("vbscript:msgbox(1)", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Search { .. }
        ));
        assert!(matches!(
            resolve_omnibox_input("e.g.", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Search { .. }
        ));
        assert!(matches!(
            resolve_omnibox_input("rust async await", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Search { .. }
        ));
        assert!(matches!(
            resolve_omnibox_input("1.5", SearchEngine::DuckDuckGo, None),
            OmniboxIntent::Search { .. }
        ));
    }

    #[test]
    fn tracking_param_stripping_preserves_order_and_fragments() {
        let (cleaned, count) = strip_tracking_params(
            "https://example.com/article?id=42&utm_source=news&UTM_MEDIUM=email&fbclid=xyz&gclid=1&mc_eid=2&igshid=3&yclid=4&page=2#comments",
        );
        assert_eq!(cleaned, "https://example.com/article?id=42&page=2#comments");
        assert_eq!(count, 7);

        let (all_stripped, count2) =
            strip_tracking_params("https://example.com/p?utm_campaign=launch&fbclid=abc#top");
        assert_eq!(all_stripped, "https://example.com/p#top");
        assert_eq!(count2, 2);

        let (no_query_mark, count3) = strip_tracking_params("https://example.com/p?gclid=999");
        assert_eq!(no_query_mark, "https://example.com/p");
        assert_eq!(count3, 1);

        let (untouched, count4) = strip_tracking_params("aether://history?utm_source=internal");
        assert_eq!(untouched, "aether://history?utm_source=internal");
        assert_eq!(count4, 0);

        let (data_url, count5) = strip_tracking_params("data:text/plain,hello?utm_source=1");
        assert_eq!(data_url, "data:text/plain,hello?utm_source=1");
        assert_eq!(count5, 0);

        let (frag_only, count6) = strip_tracking_params("https://example.com/p#section?utm_source=1");
        assert_eq!(frag_only, "https://example.com/p#section?utm_source=1");
        assert_eq!(count6, 0);
    }

    #[test]
    fn host_etld_plus_one_and_same_site() {
        assert_eq!(
            extract_host("https://user:pass@Docs.GitHub.COM:443/en/get-started?x=1#top"),
            Some("docs.github.com".to_string())
        );
        assert_eq!(
            extract_host("http://[::1]:8000/api"),
            Some("::1".to_string())
        );
        assert_eq!(
            extract_host("http://[fe80::1%eth0]:8443/path"),
            Some("fe80::1%eth0".to_string())
        );
        assert_eq!(
            extract_host("http://[fe80::1%25eth0]:8443/path"),
            Some("fe80::1%25eth0".to_string())
        );
        assert_eq!(extract_host("http://[fe80::1%25]:8443/path"), None);
        assert_eq!(extract_host("https://example.com/a\r\nb"), None);
        assert_eq!(
            extract_host("http://127.0.0.1:8080/health"),
            Some("127.0.0.1".to_string())
        );
        assert_eq!(extract_host("about:blank"), None);
        assert_eq!(extract_host("blob:https://example.com/uuid"), None);

        assert_eq!(
            extract_etld_plus_one("https://sub.news.bbc.co.uk/world"),
            Some("bbc.co.uk".to_string())
        );
        assert_eq!(
            extract_etld_plus_one("docs.github.com"),
            Some("github.com".to_string())
        );
        assert_eq!(
            extract_etld_plus_one("http://localhost:3000"),
            Some("localhost".to_string())
        );
        assert_eq!(
            extract_etld_plus_one("192.168.1.10:8080"),
            Some("192.168.1.10".to_string())
        );
        assert_eq!(
            extract_etld_plus_one("http://[::1]:8000"),
            Some("::1".to_string())
        );
        assert_eq!(
            extract_etld_plus_one("http://[fe80::1%eth0]:8443/path"),
            Some("fe80::1%eth0".to_string())
        );
        assert_eq!(
            extract_etld_plus_one("http://[fe80::1%25eth0]:8443/path"),
            Some("fe80::1%25eth0".to_string())
        );

        assert!(is_same_site(
            "https://news.bbc.co.uk/uk",
            "https://sport.bbc.co.uk/football"
        ));
        assert!(!is_same_site(
            "https://docs.github.com",
            "https://example.com"
        ));
        assert!(!is_same_site("about:blank", "about:blank"));
    }
}
