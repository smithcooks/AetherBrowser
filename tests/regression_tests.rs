use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use adblock::lists::ParseOptions;
use aether_browser::shields::ShieldsEngine;
use aether_browser::store::{PrivacyStats, new_id, write_json_atomic};
use aether_browser::util::{OmniboxIntent, SearchEngine, resolve_omnibox_input};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "aether_reg_{label}_{}_{nanos}_{}",
            std::process::id(),
            new_id()
        ));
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
fn regression_concurrent_write_json_atomic_must_not_collide() {
    let temp = TempDir::new("concurrent_json");
    let shared_path = Arc::new(temp.path.join("stats.json"));
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();

    for t in 0..8u64 {
        let p = Arc::clone(&shared_path);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            for i in 0..40u64 {
                let stats = PrivacyStats {
                    total_blocked: t * 100 + i,
                    total_bytes_saved: 1024,
                    trackers_blocked: i,
                    https_upgrades: t,
                };
                write_json_atomic(&p, &stats)
                    .unwrap_or_else(|e| panic!("concurrent write_json_atomic failed (t={t}, i={i}): {e}"));
            }
        }));
    }

    for h in handles {
        h.join().expect("writer thread panicked");
    }

    let raw = fs::read_to_string(&*shared_path).expect("read final stats.json");
    let parsed: PrivacyStats = serde_json::from_str(&raw).expect("final stats.json must be valid JSON");
    assert_eq!(parsed.total_bytes_saved, 1024);
}

#[test]
fn regression_concurrent_save_dat_cache_must_not_collide() {
    let temp = TempDir::new("concurrent_dat");
    let dir = Arc::new(temp.path.clone());
    let engine = Arc::new(ShieldsEngine::compile_from_lists(
        &[(ShieldsEngine::bootstrap_rules(), ParseOptions::default())],
        &[],
        ShieldsEngine::bootstrap_resources(),
    ));
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();

    for t in 0..4 {
        let d = Arc::clone(&dir);
        let e = Arc::clone(&engine);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            for i in 0..20 {
                ShieldsEngine::save_dat_cache(&e, &d, "shared_key").unwrap_or_else(|err| {
                    panic!("concurrent save_dat_cache failed (t={t}, i={i}): {err}")
                });
            }
        }));
    }

    for h in handles {
        h.join().expect("dat writer thread panicked");
    }

    let dat_bytes = fs::read(dir.join("shields").join("shared_key.dat")).expect("read dat cache");
    let mut deserialized = adblock::Engine::default();
    deserialized
        .deserialize(&dat_bytes)
        .expect("final .dat cache must deserialize cleanly");
}

#[test]
fn regression_omnibox_must_not_emit_control_chars_in_navigate_url() {
    for raw in [
        "https://example.com/path\r\nHost: evil.com",
        "https://example.com/path\x00evil",
        "http://example.com/line\nbreak",
        "example.com/\x07bell",
    ] {
        match resolve_omnibox_input(raw, SearchEngine::DuckDuckGo, None) {
            OmniboxIntent::Navigate(url) => {
                assert!(
                    !url.chars().any(char::is_control),
                    "Navigate URL must not contain control chars for {raw:?}, got {url:?}"
                );
            }
            OmniboxIntent::Search { url, .. } => {
                assert!(
                    !url.chars().any(char::is_control),
                    "Search URL must not contain control chars for {raw:?}, got {url:?}"
                );
            }
            OmniboxIntent::Internal(_) => {}
        }
    }
}
