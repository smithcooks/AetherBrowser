use aether_browser::util::{
    InternalRoute, OmniboxIntent, SearchEngine, TRACKING_PARAMS, extract_etld_plus_one,
    extract_host, format_search_url, internal_route_url, is_same_site, parse_internal_route,
    resolve_omnibox_input, strip_tracking_params,
};

#[test]
fn internal_routes_parse_and_format_canonically() {
    let cases = [
        ("aether://newtab", Some(InternalRoute::NewTab)),
        ("AETHER://NEWTAB/", Some(InternalRoute::NewTab)),
        ("aether://settings?section=shields", Some(InternalRoute::Settings)),
        ("aether://History#today", Some(InternalRoute::History)),
        ("aether://bookmarks/", Some(InternalRoute::Bookmarks)),
        ("aether://DOWNLOADS/?filter=all", Some(InternalRoute::Downloads)),
        ("  aether://settings  ", Some(InternalRoute::Settings)),
        ("aether://unknown", None),
        ("aether://", None),
        ("https://settings", None),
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
fn search_engine_templates_and_custom_fallback() {
    assert_eq!(
        format_search_url(SearchEngine::DuckDuckGo, None, "rust browser"),
        "https://duckduckgo.com/?q=rust%20browser"
    );
    assert_eq!(
        format_search_url(SearchEngine::Startpage, None, "a&b=c"),
        "https://www.startpage.com/sp/search?query=a%26b%3Dc"
    );
    assert_eq!(
        format_search_url(SearchEngine::BraveSearch, None, "c++"),
        "https://search.brave.com/search?q=c%2B%2B"
    );
    assert_eq!(
        format_search_url(SearchEngine::Google, None, "hello_world-1.0~"),
        "https://www.google.com/search?q=hello_world-1.0~"
    );
    assert_eq!(
        format_search_url(SearchEngine::Kagi, None, "résumé"),
        "https://kagi.com/search?q=r%C3%A9sum%C3%A9"
    );

    assert_eq!(
        format_search_url(
            SearchEngine::Custom,
            Some("https://search.example.org/?q={query}&fmt=html"),
            "iced 0.14"
        ),
        "https://search.example.org/?q=iced%200.14&fmt=html"
    );
    assert_eq!(
        format_search_url(
            SearchEngine::Custom,
            Some("https://search.example.org/?s=%s"),
            "webview2"
        ),
        "https://search.example.org/?s=webview2"
    );

    // Custom without placeholder, empty, or None falls back to DuckDuckGo.
    for invalid_template in [None, Some(""), Some("   "), Some("https://no-placeholder.org/")] {
        assert_eq!(
            format_search_url(SearchEngine::Custom, invalid_template, "fallback"),
            "https://duckduckgo.com/?q=fallback"
        );
    }

    assert_eq!(SearchEngine::DuckDuckGo.label(), "DuckDuckGo");
    assert_eq!(SearchEngine::Startpage.label(), "Startpage");
    assert_eq!(SearchEngine::BraveSearch.label(), "Brave Search");
    assert_eq!(SearchEngine::Google.label(), "Google");
    assert_eq!(SearchEngine::Kagi.label(), "Kagi");
    assert_eq!(SearchEngine::Custom.label(), "Custom");
}

#[test]
fn omnibox_intent_resolves_schemes_local_targets_domains_and_queries() {
    assert_eq!(
        resolve_omnibox_input("", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Internal(InternalRoute::NewTab)
    );
    assert_eq!(
        resolve_omnibox_input("   \t  ", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Internal(InternalRoute::NewTab)
    );
    assert_eq!(
        resolve_omnibox_input("aether://history", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Internal(InternalRoute::History)
    );
    assert_eq!(
        resolve_omnibox_input("aether://unknown-page", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Internal(InternalRoute::NewTab)
    );

    // Explicit scheme normalization
    assert_eq!(
        resolve_omnibox_input("HTTP://Example.COM/Path?a=1", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("http://Example.COM/Path?a=1".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("HTTPS://GitHub.com/iced-rs", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("https://GitHub.com/iced-rs".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("FILE:///C:/Users/test/index.html", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("file:///C:/Users/test/index.html".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("ABOUT:blank", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("about:blank".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("DATA:text/plain,hello", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("data:text/plain,hello".to_string())
    );

    // Localhost, IPv4, IPv6 with ports and paths
    assert_eq!(
        resolve_omnibox_input("localhost", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("http://localhost".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("localhost:3000/dashboard", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("http://localhost:3000/dashboard".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("127.0.0.1:8080/api", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("http://127.0.0.1:8080/api".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("[::1]:8000/health", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("http://[::1]:8000/health".to_string())
    );

    // Domain-like inputs default to https://
    assert_eq!(
        resolve_omnibox_input("docs.github.com/en/get-started", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("https://docs.github.com/en/get-started".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("example.org:8443/v1", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("https://example.org:8443/v1".to_string())
    );
    assert_eq!(
        resolve_omnibox_input("example.xn--p1ai", SearchEngine::DuckDuckGo, None),
        OmniboxIntent::Navigate("https://example.xn--p1ai".to_string())
    );

    // Dangerous script schemes must be treated as Search, never Navigate
    for unsafe_input in [
        "javascript:alert(1)",
        "  JaVaScRiPt:alert(document.cookie)",
        "java\tscript:alert(1)",
        "vbscript:msgbox(1)",
        "VBSCRIPT:CreateObject(\"WScript.Shell\")",
    ] {
        match resolve_omnibox_input(unsafe_input, SearchEngine::Google, None) {
            OmniboxIntent::Search { query, url } => {
                assert_eq!(query, unsafe_input.trim());
                assert!(url.starts_with("https://www.google.com/search?q="));
            }
            other => panic!("expected Search for {unsafe_input:?}, got {other:?}"),
        }
    }

    // Search queries (multi-word, single word, version number, trailing dot)
    for query_input in ["rust async runtime", "aether", "1.5", "e.g."] {
        assert!(
            matches!(
                resolve_omnibox_input(query_input, SearchEngine::BraveSearch, None),
                OmniboxIntent::Search { ref query, ref url }
                if query == query_input && url.starts_with("https://search.brave.com/search?q=")
            ),
            "expected Search for {query_input:?}"
        );
    }
}

#[test]
fn strip_tracking_params_removes_trackers_and_preserves_order_and_fragments() {
    assert!(TRACKING_PARAMS.contains(&"fbclid"));
    assert!(TRACKING_PARAMS.contains(&"gclid"));
    assert!(TRACKING_PARAMS.contains(&"mc_eid"));
    assert!(TRACKING_PARAMS.contains(&"igshid"));
    assert!(TRACKING_PARAMS.contains(&"yclid"));

    let (cleaned, removed) = strip_tracking_params(
        "https://example.com/news?page=2&utm_source=x&UTM_CAMPAIGN=y&fbclid=1&gclid=2&mc_eid=3&igshid=4&yclid=5&sort=asc#section-3",
    );
    assert_eq!(
        cleaned,
        "https://example.com/news?page=2&sort=asc#section-3"
    );
    assert_eq!(removed, 7);

    // Strips trailing '?' when all query parameters are tracking params
    let (no_q, removed_all) =
        strip_tracking_params("https://example.com/item?utm_medium=social&fbclid=abc");
    assert_eq!(no_q, "https://example.com/item");
    assert_eq!(removed_all, 2);

    // Preserves fragment when all query parameters are stripped
    let (kept_frag, removed_frag) =
        strip_tracking_params("https://example.com/item?gclid=xyz#details");
    assert_eq!(kept_frag, "https://example.com/item#details");
    assert_eq!(removed_frag, 1);

    // Non-HTTP(S) URLs remain untouched
    for non_http in [
        "aether://history?utm_source=test",
        "data:text/html,hi?fbclid=1",
        "about:blank?gclid=1",
        "blob:https://example.com/id?utm_term=1",
    ] {
        let (out, count) = strip_tracking_params(non_http);
        assert_eq!(out, non_http);
        assert_eq!(count, 0);
    }

    // Legitimate query params with no trackers return unchanged
    let clean_url = "https://example.com/search?q=rust&lang=en#top";
    let (out, count) = strip_tracking_params(clean_url);
    assert_eq!(out, clean_url);
    assert_eq!(count, 0);
}

#[test]
fn host_etld_plus_one_and_same_site_extraction() {
    assert_eq!(
        extract_host("https://user:pass@Sub.News.BBC.co.uk:443/world?x=1#top"),
        Some("sub.news.bbc.co.uk".to_string())
    );
    assert_eq!(
        extract_host("http://[::1]:8000/v1"),
        Some("::1".to_string())
    );
    assert_eq!(
        extract_host("http://192.168.1.1:8080/"),
        Some("192.168.1.1".to_string())
    );
    assert_eq!(extract_host("about:blank"), None);

    assert_eq!(
        extract_etld_plus_one("https://sub.news.bbc.co.uk/article"),
        Some("bbc.co.uk".to_string())
    );
    assert_eq!(
        extract_etld_plus_one("docs.github.com"),
        Some("github.com".to_string())
    );
    assert_eq!(
        extract_etld_plus_one("http://localhost:3000/"),
        Some("localhost".to_string())
    );
    assert_eq!(
        extract_etld_plus_one("127.0.0.1:8080"),
        Some("127.0.0.1".to_string())
    );
    assert_eq!(
        extract_etld_plus_one("http://[::1]:8000"),
        Some("::1".to_string())
    );

    assert!(is_same_site(
        "https://sub.news.bbc.co.uk/a",
        "https://SPORT.BBC.CO.UK/b"
    ));
    assert!(is_same_site(
        "https://docs.github.com",
        "https://gist.github.com"
    ));
    assert!(!is_same_site(
        "https://docs.github.com",
        "https://example.com"
    ));
    assert!(!is_same_site("about:blank", "https://example.com"));
}
