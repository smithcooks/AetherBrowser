use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use aether_browser::shields::ShieldsMode;
use aether_browser::store::{
    Bookmark, BrowserStore, DownloadRecord, DownloadStatus, HistoryEntry, PrivacyStats,
    ReaderArticle, SessionSnapshot, Settings, SiteOverride, TabState, Workspace, new_id,
    read_json_or_default, resolve_data_dir, sanitize_profile_name, write_json_atomic,
};
use aether_browser::util::SearchEngine;

static ENV_MUTEX: Mutex<()> = Mutex::new(());

struct EnvVarGuard {
    key: &'static str,
    prev: Option<OsString>,
}

impl EnvVarGuard {
    fn set(key: &'static str, val: &std::path::Path) -> Self {
        let prev = env::var_os(key);
        unsafe {
            env::set_var(key, val);
        }
        Self { key, prev }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.prev {
                Some(v) => env::set_var(self.key, v),
                None => env::remove_var(self.key),
            }
        }
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = env::temp_dir().join(format!(
            "aether_store_it_{label}_{}_{nanos}_{}",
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
fn resolve_data_dir_respects_aether_data_dir_override() {
    let temp = TempDir::new("env_override");
    let _lock = ENV_MUTEX.lock().expect("env mutex");
    let _guard = EnvVarGuard::set("AETHER_DATA_DIR", &temp.path);

    assert_eq!(resolve_data_dir(), temp.path);
}

#[test]
fn atomic_json_round_trip_and_corrupt_recovery() {
    let temp = TempDir::new("atomic_json");
    let settings_path = temp.path.join("sub").join("settings.json");

    let custom_settings = Settings {
        theme_dark: false,
        vertical_tabs: true,
        compact_auto_hide: true,
        search_engine: SearchEngine::Kagi,
        custom_filters: vec!["||ads.test^".to_string()],
        ..Settings::default()
    };

    write_json_atomic(&settings_path, &custom_settings).expect("write atomic json");
    let loaded: Settings = read_json_or_default(&settings_path);
    assert_eq!(loaded, custom_settings);

    // No leftover .tmp file after rename
    let leftover_tmp = settings_path.with_file_name(format!("settings.json.{}.tmp", std::process::id()));
    assert!(!leftover_tmp.exists());

    // Corrupt JSON recovers safely to Default without panicking
    fs::write(&settings_path, "{ corrupt json ::: [").expect("write corrupt json");
    let recovered: Settings = read_json_or_default(&settings_path);
    assert_eq!(recovered, Settings::default());

    // Missing JSON recovers safely to Default
    let missing_stats: PrivacyStats = read_json_or_default(&temp.path.join("missing.json"));
    assert_eq!(missing_stats, PrivacyStats::default());
}

#[test]
fn full_store_persistence_round_trip_and_reader_skip() {
    let temp = TempDir::new("full_roundtrip");
    let _lock = ENV_MUTEX.lock().expect("env mutex");
    let _guard = EnvVarGuard::set("AETHER_DATA_DIR", &temp.path);

    let data_dir = resolve_data_dir();
    let mut store = BrowserStore::load(data_dir.clone());

    assert_eq!(store.session.active_workspace_id, "default");
    assert_eq!(store.session.workspaces.len(), 1);
    assert_eq!(store.session.tabs.len(), 1);
    assert_eq!(store.session.tabs[0].url, "aether://newtab");

    store.settings.vertical_tabs = true;
    store.settings.search_engine = SearchEngine::BraveSearch;
    store.settings.custom_search_template = Some("https://search.example/?q={query}".to_string());

    let work_ws = Workspace {
        id: "work".to_string(),
        name: "Work".to_string(),
        icon_name: "briefcase".to_string(),
        profile_name: " ..Work / Team:2026.. ".to_string(),
        is_private: false,
        accent_color: "#2563EB".to_string(),
        tab_ids: vec!["tab-work".to_string()],
        active_tab_id: Some("tab-work".to_string()),
    };
    let priv_ws = Workspace {
        id: "private".to_string(),
        name: "InPrivate".to_string(),
        icon_name: "shield".to_string(),
        profile_name: "_ephemeral_priv".to_string(),
        is_private: true,
        accent_color: "#7C3AED".to_string(),
        tab_ids: Vec::new(),
        active_tab_id: None,
    };
    store.session.workspaces.push(work_ws);
    store.session.workspaces.push(priv_ws);

    store.session.tabs.push(TabState {
        id: "tab-work".to_string(),
        workspace_id: "work".to_string(),
        split_group: Some("group-a".to_string()),
        url: "https://doc.rust-lang.org/book/".to_string(),
        title: "The Rust Book".to_string(),
        favicon_url: Some("https://doc.rust-lang.org/favicon.ico".to_string()),
        pinned: true,
        muted: true,
        zoom: 1.5,
        last_active_ms: 90_000,
        suspended: false,
        blocked_count: 14,
        reader_mode: Some(ReaderArticle {
            title: "Chapter 1".to_string(),
            byline: Some("Author".to_string()),
            paragraphs: vec!["Paragraph 1".to_string()],
        }),
        ..TabState::default()
    });

    store.session.closed_tabs.push(TabState {
        id: "tab-closed".to_string(),
        workspace_id: "default".to_string(),
        url: "https://example.org".to_string(),
        title: "Closed Tab".to_string(),
        ..TabState::default()
    });

    store.record_visit("https://github.com/iced-rs/iced", "iced GUI", 10_000);
    store.add_bookmark(
        "Rust Book",
        "https://doc.rust-lang.org/book/",
        Some("Docs".to_string()),
        11_000,
    );
    store.upsert_download(DownloadRecord {
        id: "dl-1".to_string(),
        url: "https://example.com/archive.zip".to_string(),
        filename: "archive.zip".to_string(),
        save_path: "C:\\Downloads\\archive.zip".to_string(),
        received_bytes: 2048,
        total_bytes: Some(4096),
        status: DownloadStatus::Completed,
        started_at_ms: 12_000,
        ..DownloadRecord::default()
    });
    store.set_site_override(SiteOverride {
        site: "https://news.ycombinator.com/item?id=1".to_string(),
        mode: ShieldsMode::Aggressive,
        block_scripts: true,
        https_first: true,
    });
    store.record_blocked(28_000, true);
    store.record_blocked(18_000, false);
    store.record_https_upgrade();

    store.save_all().expect("save_all");

    let reloaded = BrowserStore::load(data_dir);
    assert_eq!(reloaded.settings, store.settings);
    assert_eq!(reloaded.bookmarks, store.bookmarks);
    assert_eq!(reloaded.history, store.history);
    assert_eq!(reloaded.downloads, store.downloads);
    assert_eq!(reloaded.overrides, store.overrides);
    assert_eq!(reloaded.stats.total_blocked, 2);
    assert_eq!(reloaded.stats.trackers_blocked, 1);
    assert_eq!(reloaded.stats.total_bytes_saved, 46_000);
    assert_eq!(reloaded.stats.https_upgrades, 1);
    assert_eq!(reloaded.session.workspaces[1].profile_name, "Work _ Team_2026");
    // Private/Shred workspaces never persist to disk.
    assert_eq!(reloaded.session.workspaces.len(), 2);
    assert_eq!(reloaded.session.closed_tabs.len(), 1);
    // Transient reader_mode is skipped during serialization.
    assert_eq!(reloaded.session.tabs[1].reader_mode, None);
}

#[test]
fn shred_tabs_and_downloads_never_persist_on_disk() {
    let temp = TempDir::new("shred_zero_persist");
    let mut store = BrowserStore::load(temp.path.clone());
    store.session.tabs.push(TabState {
        id: "shred-tab-99".to_string(),
        workspace_id: "default".to_string(),
        url: "https://secret-shred.example/vault".to_string(),
        title: "Shred Secret".to_string(),
        is_shred: true,
        ..TabState::default()
    });
    store.upsert_download(DownloadRecord {
        id: "dl-shred-99".to_string(),
        url: "https://secret-shred.example/payload.zip".to_string(),
        filename: "payload.zip".to_string(),
        save_path: "C:\\Downloads\\payload.zip".to_string(),
        is_shred: true,
        ..DownloadRecord::default()
    });
    store.save_all().expect("save_all");

    let reloaded = BrowserStore::load(temp.path.clone());
    assert!(reloaded.session.tabs.iter().all(|t| !t.is_shred && t.id != "shred-tab-99"));
    assert!(reloaded.downloads.iter().all(|d| d.id != "dl-shred-99"));
}

#[test]
fn history_filtering_search_delete_and_clear() {
    let temp = TempDir::new("history");
    let mut store = BrowserStore::load(temp.path.clone());

    // Internal aether:// URLs are ignored.
    store.record_visit("aether://newtab", "New Tab", 100);
    store.record_visit("AETHER://settings", "Settings", 101);
    assert!(store.history.is_empty());

    // InPrivate workspace visits are ignored.
    store.session.workspaces.push(Workspace {
        id: "inprivate".to_string(),
        name: "InPrivate".to_string(),
        icon_name: "shield".to_string(),
        profile_name: "_ephemeral_1".to_string(),
        is_private: true,
        accent_color: "#7C3AED".to_string(),
        tab_ids: Vec::new(),
        active_tab_id: None,
    });
    store.session.active_workspace_id = "inprivate".to_string();
    store.record_visit("https://private.example.com", "Private", 200);
    assert!(store.history.is_empty());

    // Switch back to regular workspace.
    store.session.active_workspace_id = "default".to_string();
    store.record_visit("https://example.com", "Example", 300);
    store.record_visit("https://example.com", "Example v2", 350);
    store.record_visit("https://rust-lang.org", "Rust Language", 400);
    assert_eq!(store.history.len(), 2);

    let hits = store.search_history("RUST", 10);
    assert_eq!(hits.len(), 1);
    let rust_id = hits[0].id.clone();

    let ex_hits = store.search_history("example", 10);
    assert_eq!(ex_hits.len(), 1);
    assert_eq!(ex_hits[0].visit_count, 2);
    assert_eq!(ex_hits[0].title, "Example v2");

    assert!(store.delete_history_entry(&rust_id));
    assert!(!store.delete_history_entry(&rust_id));
    assert_eq!(store.history.len(), 1);

    store.clear_history();
    assert!(store.history.is_empty());
}

#[test]
fn bookmarks_add_search_is_bookmarked_and_remove() {
    let temp = TempDir::new("bookmarks");
    let mut store = BrowserStore::load(temp.path.clone());

    let b1: Bookmark = store.add_bookmark(
        "DuckDuckGo",
        "https://duckduckgo.com",
        Some("Search".to_string()),
        10,
    );
    let _b2 = store.add_bookmark(
        "GitHub",
        "https://github.com",
        Some("Code".to_string()),
        20,
    );

    assert!(store.is_bookmarked("https://duckduckgo.com"));
    assert!(!store.is_bookmarked("https://not-bookmarked.example"));

    let found = store.search_bookmarks("code", 10);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].url, "https://github.com");

    assert!(store.remove_bookmark(&b1.id));
    assert!(!store.is_bookmarked("https://duckduckgo.com"));
    assert!(store.remove_bookmark("https://github.com"));
    assert!(store.bookmarks.is_empty());
}

#[test]
fn site_override_policy_and_profile_sanitization() {
    let temp = TempDir::new("overrides");
    let mut store = BrowserStore::load(temp.path.clone());

    assert_eq!(
        store.policy_for_site("https://sub.news.bbc.co.uk/world").mode,
        ShieldsMode::Standard
    );

    store.set_site_override(SiteOverride {
        site: "https://sub.news.bbc.co.uk/world".to_string(),
        mode: ShieldsMode::Disabled,
        block_scripts: true,
        https_first: false,
    });
    let policy = store.policy_for_site("https://sport.bbc.co.uk/live");
    assert_eq!(policy.mode, ShieldsMode::Disabled);
    assert!(policy.block_scripts);
    assert!(!policy.https_first);

    store.remove_site_override("bbc.co.uk");
    let reset = store.policy_for_site("https://sport.bbc.co.uk/live");
    assert_eq!(reset.mode, ShieldsMode::Standard);
    assert!(!reset.block_scripts);
    assert!(reset.https_first);

    assert_eq!(sanitize_profile_name(""), "default");
    assert_eq!(sanitize_profile_name("..  .."), "default");
    assert_eq!(
        BrowserStore::sanitize_profile_name("..Dev/Profile*1.. "),
        "Dev_Profile_1"
    );
    let too_long = "x".repeat(100);
    assert_eq!(BrowserStore::sanitize_profile_name(&too_long).len(), 64);

    // Ensure HistoryEntry & SessionSnapshot structs compile and round-trip cleanly
    let entry = HistoryEntry {
        id: "h1".to_string(),
        url: "https://example.com".to_string(),
        title: "Example".to_string(),
        visited_at_ms: 1,
        visit_count: 1,
    };
    let snap = SessionSnapshot::default();
    assert_eq!(entry.visit_count, 1);
    assert!(snap.workspaces.is_empty());
}
