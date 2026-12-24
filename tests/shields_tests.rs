use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use adblock::lists::ParseOptions;
use aether_browser::shields::{
    RequestVerdict, ShieldsEngine, ShieldsMode, SiteShieldsPolicy, default_filter_lists,
};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "aether_shields_it_{label}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn network_blocking_redirect_exceptions_and_standard_vs_aggressive() {
    let custom = vec![
        "||example.com/first-party-tracker.js$script".to_string(),
        "@@||allowed.doubleclick.net^".to_string(),
    ];
    let shields = ShieldsEngine::new_bootstrap(&custom);
    let standard = SiteShieldsPolicy::default();
    let aggressive = SiteShieldsPolicy {
        mode: ShieldsMode::Aggressive,
        ..SiteShieldsPolicy::default()
    };

    // Known third-party trackers are blocked in Standard mode.
    for tracker_url in [
        "https://www.google-analytics.com/analytics.js",
        "https://www.googletagmanager.com/gtm.js",
        "https://connect.facebook.net/en_US/fbevents.js",
    ] {
        assert!(
            matches!(
                shields.check_request(tracker_url, "https://example.com/", "script", &standard),
                RequestVerdict::Block {
                    estimated_bytes: 28_000,
                    ..
                }
            ),
            "expected block for {tracker_url}"
        );
    }

    // Benign third-party resource is allowed.
    assert_eq!(
        shields.check_request(
            "https://cdn.example.org/app.js",
            "https://example.com/",
            "script",
            &standard,
        ),
        RequestVerdict::Allow
    );

    // Surrogate $redirect rule returns Redirect with decoded content and MIME type.
    match shields.check_request(
        "https://securepubads.g.doubleclick.net/instream/ad_status.js",
        "https://example.com/",
        "script",
        &standard,
    ) {
        RequestVerdict::Redirect {
            content,
            mime_type,
            estimated_bytes,
        } => {
            assert_eq!(mime_type, "application/javascript");
            assert_eq!(estimated_bytes, 28_000);
            assert!(!content.is_empty());
        }
        other => panic!("expected Redirect verdict, got {other:?}"),
    }

    // First-party non-important rule is allowed in Standard, blocked in Aggressive.
    assert_eq!(
        shields.check_request(
            "https://example.com/first-party-tracker.js",
            "https://example.com/index.html",
            "script",
            &standard,
        ),
        RequestVerdict::Allow
    );
    assert!(matches!(
        shields.check_request(
            "https://example.com/first-party-tracker.js",
            "https://example.com/index.html",
            "script",
            &aggressive,
        ),
        RequestVerdict::Block { .. }
    ));

    // @@ exception rules allow matching requests even in Aggressive mode.
    assert_eq!(
        shields.check_request(
            "https://allowed.doubleclick.net/pixel.js",
            "https://example.com/",
            "script",
            &aggressive,
        ),
        RequestVerdict::Allow
    );
}

#[test]
fn disabled_mode_and_block_scripts_policies() {
    let shields = ShieldsEngine::new_bootstrap(&[]);
    let disabled = SiteShieldsPolicy {
        mode: ShieldsMode::Disabled,
        block_scripts: true,
        ..SiteShieldsPolicy::default()
    };

    assert_eq!(
        shields.check_request(
            "https://www.google-analytics.com/analytics.js",
            "https://example.com/",
            "script",
            &disabled,
        ),
        RequestVerdict::Allow
    );

    // Non-HTTP(S)/WS(S) URLs bypass network filtering.
    assert_eq!(
        shields.check_request(
            "aether://settings",
            "aether://newtab",
            "document",
            &SiteShieldsPolicy::default(),
        ),
        RequestVerdict::Allow
    );

    // block_scripts in Standard blocks third-party scripts but allows same-site scripts.
    let block_scripts_std = SiteShieldsPolicy {
        mode: ShieldsMode::Standard,
        block_scripts: true,
        ..SiteShieldsPolicy::default()
    };
    assert_eq!(
        shields.check_request(
            "https://static.example.com/bundle.js",
            "https://www.example.com/home",
            "script",
            &block_scripts_std,
        ),
        RequestVerdict::Allow
    );
    assert!(matches!(
        shields.check_request(
            "https://cdn.other-site.org/widget.js",
            "https://www.example.com/home",
            "script",
            &block_scripts_std,
        ),
        RequestVerdict::Block { .. }
    ));

    // block_scripts in Aggressive blocks first-party scripts too.
    let block_scripts_agg = SiteShieldsPolicy {
        mode: ShieldsMode::Aggressive,
        block_scripts: true,
        ..SiteShieldsPolicy::default()
    };
    assert!(matches!(
        shields.check_request(
            "https://www.example.com/bundle.js",
            "https://www.example.com/home",
            "script",
            &block_scripts_agg,
        ),
        RequestVerdict::Block { .. }
    ));
}

#[test]
fn cosmetic_payload_generic_selectors_and_script_generation() {
    let shields = ShieldsEngine::new_bootstrap(&[]);
    let policy = SiteShieldsPolicy::default();

    let payload = shields.cosmetic_payload("https://example.com/article", &policy);
    assert!(payload.css_selectors.iter().any(|s| s == ".sponsored-box"));
    assert!(
        payload
            .css_selectors
            .iter()
            .any(|s| s == "div[data-ad-slot]")
    );
    assert!(payload.css_selectors.iter().any(|s| s == "ins.adsbygoogle"));
    assert!(!payload.generichide);

    let generic = shields.hidden_class_id_selectors(
        &["ad-banner".to_string(), "article-body".to_string()],
        &["ad-slot".to_string(), "main-content".to_string()],
        &HashSet::new(),
    );
    assert!(generic.iter().any(|s| s == ".ad-banner"));
    assert!(generic.iter().any(|s| s == "#ad-slot"));
    assert!(!generic.iter().any(|s| s == ".article-body"));

    let script = shields.cosmetic_script("https://example.com/article", &policy);
    assert!(script.contains("aether-cosmetic"));
    assert!(script.contains("display: none !important"));
    assert!(script.contains("cosmetic_scan"));
    assert!(script.contains("hardwareConcurrency"));

    // Disabled policy emits empty payload and empty script.
    let disabled = SiteShieldsPolicy {
        mode: ShieldsMode::Disabled,
        ..SiteShieldsPolicy::default()
    };
    let disabled_payload = shields.cosmetic_payload("https://example.com/article", &disabled);
    assert!(disabled_payload.css_selectors.is_empty());
    assert!(disabled_payload.injected_script.is_empty());
    assert!(
        shields
            .cosmetic_script("https://example.com/article", &disabled)
            .is_empty()
    );
}

#[test]
fn deterministic_cache_key_dat_round_trip_and_swap_engine() {
    let lists = default_filter_lists();
    assert_eq!(lists.len(), 7);

    let mut reordered = lists.clone();
    reordered.reverse();
    let custom = vec!["||custom-ad.example.test^".to_string()];

    let k1 = ShieldsEngine::compute_cache_key(&lists, &custom);
    let k2 = ShieldsEngine::compute_cache_key(&reordered, &custom);
    assert_eq!(k1, k2);
    assert_eq!(k1.len(), 32);

    let k_diff = ShieldsEngine::compute_cache_key(&lists, &["||other-ad.example.test^".to_string()]);
    assert_ne!(k1, k_diff);

    let temp = TempDir::new("dat_cache");
    let compiled = ShieldsEngine::compile_from_lists(
        &[(ShieldsEngine::bootstrap_rules(), ParseOptions::default())],
        &custom,
        ShieldsEngine::bootstrap_resources(),
    );
    ShieldsEngine::save_dat_cache(&compiled, &temp.path, &k1).expect("save dat cache");
    assert!(
        temp.path
            .join("shields")
            .join(format!("{k1}.dat"))
            .exists()
    );

    let loaded = ShieldsEngine::load_or_init(&temp.path, &lists, &custom);
    let policy = SiteShieldsPolicy::default();
    assert!(matches!(
        loaded.check_request(
            "https://custom-ad.example.test/ad.js",
            "https://example.com/",
            "script",
            &policy,
        ),
        RequestVerdict::Block { .. }
    ));
    // Re-attached bootstrap resources enable Redirect verdicts after .dat load.
    assert!(matches!(
        loaded.check_request(
            "https://securepubads.g.doubleclick.net/instream/ad_status.js",
            "https://example.com/",
            "script",
            &policy,
        ),
        RequestVerdict::Redirect { .. }
    ));

    // swap_engine updates active engine atomically.
    let updated = ShieldsEngine::compile_from_lists(
        &[(ShieldsEngine::bootstrap_rules(), ParseOptions::default())],
        &["||swapped-tracker.test^".to_string()],
        ShieldsEngine::bootstrap_resources(),
    );
    loaded.swap_engine(Arc::new(updated));
    assert!(matches!(
        loaded.check_request(
            "https://swapped-tracker.test/track.js",
            "https://example.com/",
            "script",
            &policy,
        ),
        RequestVerdict::Block { .. }
    ));
}

#[test]
fn https_first_upgrades_and_per_session_fallback() {
    let shields = ShieldsEngine::new_bootstrap(&[]);
    let policy = SiteShieldsPolicy::default();

    assert_eq!(
        shields.maybe_upgrade_https("http://example.com/news?a=1", &policy),
        Some("https://example.com/news?a=1".to_string())
    );
    assert_eq!(
        shields.maybe_upgrade_https("https://example.com/news", &policy),
        None
    );

    // Localhost, loopback, and private RFC1918 addresses must not be upgraded.
    for local_url in [
        "http://localhost:3000/app",
        "http://sub.localhost/test",
        "http://127.0.0.1:8080/health",
        "http://[::1]:8000/",
        "http://10.0.0.5/router",
        "http://172.16.0.1/internal",
        "http://192.168.1.100/",
    ] {
        assert_eq!(
            shields.maybe_upgrade_https(local_url, &policy),
            None,
            "should not upgrade {local_url}"
        );
    }

    // Fallback suppresses subsequent upgrades for that host in the session.
    shields.mark_https_fallback("http://legacy-http.example.org:80/page");
    assert_eq!(
        shields.maybe_upgrade_https("http://legacy-http.example.org/other", &policy),
        None
    );
    // Unrelated hosts still upgrade.
    assert_eq!(
        shields.maybe_upgrade_https("http://other-site.example.org/", &policy),
        Some("https://other-site.example.org/".to_string())
    );

    let disabled_https_first = SiteShieldsPolicy {
        https_first: false,
        ..SiteShieldsPolicy::default()
    };
    assert_eq!(
        shields.maybe_upgrade_https("http://other-site.example.org/", &disabled_https_first),
        None
    );
}

#[test]
fn threat_shield_and_webrtc_annoyance_cosmetic_protection() {
    let shields = ShieldsEngine::new_bootstrap(&[]);
    let policy = SiteShieldsPolicy::default();

    let malware = shields
        .check_threat_url("https://malware.testing.google.test/test.exe", &policy)
        .expect("should catch known malware test host");
    assert_eq!(malware.host, "malware.testing.google.test");

    let cred_spoof = shields
        .check_threat_url("https://google.com@evil-login.example/signin", &policy)
        .expect("should catch deceptive @ credential URL");
    assert_eq!(
        cred_spoof.kind,
        aether_browser::shields::ThreatKind::DeceptiveCredentialUrl
    );

    let homograph = shields
        .check_threat_url("https://xn--paypal-test.example/", &policy)
        .expect("should catch suspicious punycode brand lookalike");
    assert_eq!(
        homograph.kind,
        aether_browser::shields::ThreatKind::PhishingDomain
    );

    assert!(
        shields
            .check_threat_url("https://github.com/rust-lang/rust", &policy)
            .is_none()
    );

    shields.bypass_threat_host("malware.testing.google.test");
    assert!(
        shields
            .check_threat_url("https://malware.testing.google.test/test.exe", &policy)
            .is_none()
    );

    let script = shields.cosmetic_script("https://example.com/", &policy);
    assert!(script.contains("iceTransportPolicy"));
    assert!(script.contains("aether-annoyance-cosmetic"));
}
