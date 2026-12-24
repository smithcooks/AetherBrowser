use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::shields::{FilterListSpec, ShieldsMode, SiteShieldsPolicy, default_filter_lists};
use crate::util::{SearchEngine, extract_etld_plus_one};

const MAX_HISTORY_ENTRIES: usize = 5000;
const MAX_PROFILE_NAME_LEN: usize = 64;

pub fn resolve_data_dir() -> PathBuf {
    resolve_data_dir_from(
        env::var_os("AETHER_DATA_DIR").as_deref(),
        env::var_os("LOCALAPPDATA").as_deref(),
    )
}

fn resolve_data_dir_from(
    aether_data_dir: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
) -> PathBuf {
    if let Some(dir) = aether_data_dir
        && !dir.to_string_lossy().trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    if let Some(local) = local_app_data
        && !local.to_string_lossy().trim().is_empty()
    {
        return PathBuf::from(local).join("AetherBrowser");
    }
    PathBuf::from(".aether-browser")
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "target path must include a file name",
        )
    })?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(format!(".{}.{seq}.tmp", std::process::id()));
    let tmp_path = path.with_file_name(tmp_name);

    let json = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let result = (|| -> io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(&json)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        for attempt in 0..8 {
            match fs::rename(&tmp_path, path) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempt < 7 => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    result
}

pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            eprintln!("AetherBrowser store: failed to read {}: {e}", path.display());
            return T::default();
        }
    };

    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    match serde_json::from_slice(slice) {
        Ok(value) => value,
        Err(e) => {
            eprintln!(
                "AetherBrowser store: corrupt JSON in {}, falling back to defaults: {e}",
                path.display()
            );
            T::default()
        }
    }
}

pub fn new_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        static FALLBACK_SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = FALLBACK_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = u64::from(std::process::id());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        bytes[..8].copy_from_slice(&(nanos ^ pid.rotate_left(17)).to_le_bytes());
        bytes[8..].copy_from_slice(&seq.to_le_bytes());
    }

    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

pub fn sanitize_profile_name(raw: &str) -> String {
    let mapped: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ') {
                c
            } else if c.is_whitespace() {
                ' '
            } else {
                '_'
            }
        })
        .collect();

    let trimmed = mapped.trim_matches(|c| c == '.' || c == ' ');
    let truncated: String = trimmed.chars().take(MAX_PROFILE_NAME_LEN).collect();
    let final_name = truncated.trim_matches(|c| c == '.' || c == ' ');

    if final_name.is_empty() {
        "default".to_string()
    } else {
        final_name.to_string()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct QuickLink {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ReaderArticle {
    pub title: String,
    pub byline: Option<String>,
    pub paragraphs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DnsProvider {
    #[default]
    Cloudflare,
    Quad9,
    Mullvad,
    AdGuard,
    System,
    Custom,
}

impl DnsProvider {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare (1.1.1.1)",
            Self::Quad9 => "Quad9 Malware Shield",
            Self::Mullvad => "Mullvad DNS",
            Self::AdGuard => "AdGuard DNS",
            Self::System => "System Default",
            Self::Custom => "Custom DoH",
        }
    }

    pub fn doh_template(&self, custom_url: Option<&str>) -> Option<String> {
        match self {
            Self::System => None,
            Self::Cloudflare => Some("https://cloudflare-dns.com/dns-query".to_string()),
            Self::Quad9 => Some("https://dns.quad9.net/dns-query".to_string()),
            Self::Mullvad => Some("https://dns.mullvad.net/dns-query".to_string()),
            Self::AdGuard => Some("https://dns.adguard-dns.com/dns-query".to_string()),
            Self::Custom => custom_url
                .map(str::trim)
                .filter(|s| s.starts_with("https://"))
                .map(ToString::to_string),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProxyMode {
    #[default]
    Direct,
    Http,
    Socks5,
    TorLocal,
}

impl ProxyMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Direct => "Direct",
            Self::Http => "HTTP Proxy",
            Self::Socks5 => "SOCKS5 / VPN Tunnel",
            Self::TorLocal => "Tor Local (9050)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub theme_dark: bool,
    pub vertical_tabs: bool,
    pub sidebar_collapsed: bool,
    pub compact_auto_hide: bool,
    pub show_bookmarks_bar: bool,
    pub search_engine: SearchEngine,
    pub custom_search_template: Option<String>,
    pub default_shields_mode: ShieldsMode,
    pub https_first: bool,
    pub strip_tracking_params: bool,
    pub anti_fingerprint: bool,
    pub block_scripts_default: bool,
    pub block_annoyances: bool,
    pub malware_phishing_shield: bool,
    pub webrtc_protection: bool,
    pub hibernation_timeout_secs: u64,
    pub max_active_webviews: u8,
    pub discard_inactive_tabs: bool,
    pub low_memory_mode: bool,
    pub block_prefetch: bool,
    pub download_streams: u8,
    pub segmented_downloads_enabled: bool,
    pub warn_dangerous_downloads: bool,
    pub dns_provider: DnsProvider,
    pub custom_doh_url: Option<String>,
    pub proxy_mode: ProxyMode,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub downloads_dir: Option<PathBuf>,
    pub quick_links: Vec<QuickLink>,
    pub filter_lists: Vec<FilterListSpec>,
    pub custom_filters: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme_dark: true,
            vertical_tabs: false,
            sidebar_collapsed: false,
            compact_auto_hide: false,
            show_bookmarks_bar: true,
            search_engine: SearchEngine::DuckDuckGo,
            custom_search_template: None,
            default_shields_mode: ShieldsMode::Standard,
            https_first: true,
            strip_tracking_params: true,
            anti_fingerprint: true,
            block_scripts_default: false,
            block_annoyances: true,
            malware_phishing_shield: true,
            webrtc_protection: true,
            hibernation_timeout_secs: 600,
            max_active_webviews: 6,
            discard_inactive_tabs: true,
            low_memory_mode: true,
            block_prefetch: true,
            download_streams: 8,
            segmented_downloads_enabled: true,
            warn_dangerous_downloads: true,
            dns_provider: DnsProvider::Cloudflare,
            custom_doh_url: None,
            proxy_mode: ProxyMode::Direct,
            proxy_host: "127.0.0.1".to_string(),
            proxy_port: 9050,
            downloads_dir: None,
            quick_links: vec![
                QuickLink {
                    title: "DuckDuckGo".to_string(),
                    url: "https://duckduckgo.com".to_string(),
                },
                QuickLink {
                    title: "GitHub".to_string(),
                    url: "https://github.com".to_string(),
                },
                QuickLink {
                    title: "Wikipedia".to_string(),
                    url: "https://www.wikipedia.org".to_string(),
                },
                QuickLink {
                    title: "Rust Docs".to_string(),
                    url: "https://doc.rust-lang.org".to_string(),
                },
            ],
            filter_lists: default_filter_lists(),
            custom_filters: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub icon_name: String,
    pub profile_name: String,
    pub is_private: bool,
    pub accent_color: String,
    pub tab_ids: Vec<String>,
    pub active_tab_id: Option<String>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            id: "default".to_string(),
            name: "Personal".to_string(),
            icon_name: "compass".to_string(),
            profile_name: "default".to_string(),
            is_private: false,
            accent_color: "#0D9488".to_string(),
            tab_ids: Vec::new(),
            active_tab_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TabState {
    pub id: String,
    pub workspace_id: String,
    pub split_group: Option<String>,
    pub url: String,
    pub title: String,
    pub favicon_url: Option<String>,
    pub pinned: bool,
    pub muted: bool,
    pub zoom: f64,
    pub last_active_ms: u64,
    pub suspended: bool,
    pub blocked_count: u64,
    pub is_shred: bool,
    #[serde(skip)]
    pub discarded: bool,
    #[serde(skip)]
    pub reader_mode: Option<ReaderArticle>,
}

impl Default for TabState {
    fn default() -> Self {
        Self {
            id: String::new(),
            workspace_id: "default".to_string(),
            split_group: None,
            url: "aether://newtab".to_string(),
            title: "New Tab".to_string(),
            favicon_url: None,
            pinned: false,
            muted: false,
            zoom: 1.0,
            last_active_ms: 0,
            suspended: false,
            blocked_count: 0,
            is_shred: false,
            discarded: false,
            reader_mode: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HistoryEntry {
    pub id: String,
    pub url: String,
    pub title: String,
    pub visited_at_ms: u64,
    pub visit_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Bookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub folder: Option<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DownloadStatus {
    #[default]
    InProgress,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DownloadRecord {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub save_path: String,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub status: DownloadStatus,
    pub started_at_ms: u64,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub streams_active: u8,
    pub supports_range: bool,
    pub segments: Vec<u8>,
    pub error_message: Option<String>,
    pub dangerous_warning: Option<String>,
    #[serde(skip)]
    pub is_shred: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SiteOverride {
    pub site: String,
    pub mode: ShieldsMode,
    pub block_scripts: bool,
    pub https_first: bool,
}

impl Default for SiteOverride {
    fn default() -> Self {
        Self {
            site: String::new(),
            mode: ShieldsMode::Standard,
            block_scripts: false,
            https_first: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PrivacyStats {
    pub total_blocked: u64,
    pub total_bytes_saved: u64,
    pub trackers_blocked: u64,
    pub https_upgrades: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SessionSnapshot {
    pub active_workspace_id: String,
    pub workspaces: Vec<Workspace>,
    pub tabs: Vec<TabState>,
    pub closed_tabs: Vec<TabState>,
}

#[derive(Debug, Clone)]
pub struct BrowserStore {
    pub data_dir: PathBuf,
    pub settings: Settings,
    pub session: SessionSnapshot,
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    pub downloads: Vec<DownloadRecord>,
    pub overrides: Vec<SiteOverride>,
    pub stats: PrivacyStats,
}

impl BrowserStore {
    pub fn load(data_dir: PathBuf) -> Self {
        let settings: Settings = read_json_or_default(&data_dir.join("settings.json"));
        let mut session: SessionSnapshot = read_json_or_default(&data_dir.join("session.json"));
        let bookmarks: Vec<Bookmark> = read_json_or_default(&data_dir.join("bookmarks.json"));
        let history: Vec<HistoryEntry> = read_json_or_default(&data_dir.join("history.json"));
        let downloads: Vec<DownloadRecord> = read_json_or_default(&data_dir.join("downloads.json"));
        let overrides: Vec<SiteOverride> = read_json_or_default(&data_dir.join("overrides.json"));
        let stats: PrivacyStats = read_json_or_default(&data_dir.join("stats.json"));

        for ws in &mut session.workspaces {
            if !ws.is_private {
                let raw = if ws.profile_name.trim().is_empty() {
                    ws.id.as_str()
                } else {
                    ws.profile_name.as_str()
                };
                ws.profile_name = Self::sanitize_profile_name(raw);
            }
        }

        if session.workspaces.is_empty() {
            session.workspaces.push(Workspace::default());
        }

        if !session
            .workspaces
            .iter()
            .any(|w| w.id == session.active_workspace_id)
        {
            session.active_workspace_id = session.workspaces[0].id.clone();
        }

        if session.tabs.is_empty() {
            let tab_id = new_id();
            let active_ws_id = session.active_workspace_id.clone();
            session.tabs.push(TabState {
                id: tab_id.clone(),
                workspace_id: active_ws_id.clone(),
                ..TabState::default()
            });
            if let Some(ws) = session
                .workspaces
                .iter_mut()
                .find(|w| w.id == active_ws_id)
            {
                ws.tab_ids.push(tab_id.clone());
                ws.active_tab_id = Some(tab_id);
            }
        } else {
            for ws in &mut session.workspaces {
                let has_valid_active = ws
                    .active_tab_id
                    .as_ref()
                    .is_some_and(|id| ws.tab_ids.contains(id));
                if !has_valid_active {
                    ws.active_tab_id = ws.tab_ids.first().cloned();
                }
            }
        }

        Self {
            data_dir,
            settings,
            session,
            bookmarks,
            history,
            downloads,
            overrides,
            stats,
        }
    }

    pub fn save_all(&self) -> io::Result<()> {
        self.save_settings()?;
        self.save_session()?;
        self.save_bookmarks()?;
        self.save_history()?;
        self.save_downloads()?;
        self.save_overrides()?;
        self.save_stats()?;
        Ok(())
    }

    pub fn save_settings(&self) -> io::Result<()> {
        write_json_atomic(&self.data_dir.join("settings.json"), &self.settings)
    }

    pub fn save_session(&self) -> io::Result<()> {
        let mut scrubbed = self.session.clone();
        let private_ws_ids: std::collections::HashSet<String> = scrubbed
            .workspaces
            .iter()
            .filter(|w| w.is_private)
            .map(|w| w.id.clone())
            .collect();
        scrubbed.workspaces.retain(|w| !w.is_private);
        let shred_tab_ids: std::collections::HashSet<String> = scrubbed
            .tabs
            .iter()
            .filter(|t| t.is_shred || private_ws_ids.contains(&t.workspace_id))
            .map(|t| t.id.clone())
            .collect();
        scrubbed
            .tabs
            .retain(|t| !t.is_shred && !private_ws_ids.contains(&t.workspace_id));
        scrubbed
            .closed_tabs
            .retain(|t| !t.is_shred && !private_ws_ids.contains(&t.workspace_id));
        for ws in &mut scrubbed.workspaces {
            ws.tab_ids.retain(|id| !shred_tab_ids.contains(id));
            if ws
                .active_tab_id
                .as_ref()
                .is_some_and(|id| shred_tab_ids.contains(id))
            {
                ws.active_tab_id = ws.tab_ids.first().cloned();
            }
        }
        if scrubbed.workspaces.is_empty() {
            scrubbed.workspaces.push(Workspace::default());
        }
        if private_ws_ids.contains(&scrubbed.active_workspace_id)
            || !scrubbed
                .workspaces
                .iter()
                .any(|w| w.id == scrubbed.active_workspace_id)
        {
            scrubbed.active_workspace_id = scrubbed.workspaces[0].id.clone();
        }
        if scrubbed.tabs.is_empty() {
            let ws_id = scrubbed.active_workspace_id.clone();
            let tid = new_id();
            scrubbed.tabs.push(TabState {
                id: tid.clone(),
                workspace_id: ws_id.clone(),
                ..TabState::default()
            });
            if let Some(ws) = scrubbed.workspaces.iter_mut().find(|w| w.id == ws_id) {
                ws.tab_ids.push(tid.clone());
                ws.active_tab_id = Some(tid);
            }
        }
        write_json_atomic(&self.data_dir.join("session.json"), &scrubbed)
    }

    pub fn save_bookmarks(&self) -> io::Result<()> {
        write_json_atomic(&self.data_dir.join("bookmarks.json"), &self.bookmarks)
    }

    pub fn save_history(&self) -> io::Result<()> {
        write_json_atomic(&self.data_dir.join("history.json"), &self.history)
    }

    pub fn save_downloads(&self) -> io::Result<()> {
        let persistent: Vec<DownloadRecord> = self
            .downloads
            .iter()
            .filter(|d| !d.is_shred)
            .cloned()
            .collect();
        write_json_atomic(&self.data_dir.join("downloads.json"), &persistent)
    }

    pub fn save_overrides(&self) -> io::Result<()> {
        write_json_atomic(&self.data_dir.join("overrides.json"), &self.overrides)
    }

    pub fn save_stats(&self) -> io::Result<()> {
        write_json_atomic(&self.data_dir.join("stats.json"), &self.stats)
    }

    pub fn record_visit(&mut self, url: &str, title: &str, now_ms: u64) {
        let is_private = self
            .session
            .workspaces
            .iter()
            .find(|w| w.id == self.session.active_workspace_id)
            .is_some_and(|w| w.is_private);
        self.record_visit_with_privacy(url, title, now_ms, is_private);
    }

    pub fn record_visit_with_privacy(
        &mut self,
        url: &str,
        title: &str,
        now_ms: u64,
        is_private: bool,
    ) {
        if is_private {
            return;
        }
        let clean_url = url.trim();
        if clean_url.is_empty()
            || clean_url
                .get(..9)
                .is_some_and(|p| p.eq_ignore_ascii_case("aether://"))
        {
            return;
        }

        let clean_title = title.trim();
        if let Some(existing) = self.history.iter_mut().find(|h| h.url == clean_url) {
            if !clean_title.is_empty() {
                existing.title = clean_title.to_string();
            }
            existing.visited_at_ms = now_ms;
            existing.visit_count = existing.visit_count.saturating_add(1);
        } else {
            self.history.push(HistoryEntry {
                id: new_id(),
                url: clean_url.to_string(),
                title: if clean_title.is_empty() {
                    clean_url.to_string()
                } else {
                    clean_title.to_string()
                },
                visited_at_ms: now_ms,
                visit_count: 1,
            });
        }

        self.history
            .sort_by_key(|a| std::cmp::Reverse(a.visited_at_ms));
        if self.history.len() > MAX_HISTORY_ENTRIES {
            self.history.truncate(MAX_HISTORY_ENTRIES);
        }
    }

    pub fn search_history(&self, query: &str, limit: usize) -> Vec<&HistoryEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let q = query.trim().to_ascii_lowercase();
        let mut matches: Vec<&HistoryEntry> = self
            .history
            .iter()
            .filter(|entry| {
                if q.is_empty() {
                    return true;
                }
                entry.title.to_ascii_lowercase().contains(&q)
                    || entry.url.to_ascii_lowercase().contains(&q)
            })
            .collect();

        matches.sort_by(|a, b| {
            b.visited_at_ms
                .cmp(&a.visited_at_ms)
                .then_with(|| b.visit_count.cmp(&a.visit_count))
        });
        matches.truncate(limit);
        matches
    }

    pub fn delete_history_entry(&mut self, id: &str) -> bool {
        let before = self.history.len();
        self.history.retain(|entry| entry.id != id);
        self.history.len() != before
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    pub fn add_bookmark(
        &mut self,
        title: &str,
        url: &str,
        folder: Option<String>,
        now_ms: u64,
    ) -> Bookmark {
        let clean_url = url.trim();
        let resolved_title = if title.trim().is_empty() {
            clean_url.to_string()
        } else {
            title.trim().to_string()
        };

        if let Some(existing) = self.bookmarks.iter_mut().find(|b| b.url == clean_url) {
            existing.title = resolved_title;
            existing.folder = folder;
            return existing.clone();
        }

        let bookmark = Bookmark {
            id: new_id(),
            title: resolved_title,
            url: clean_url.to_string(),
            folder,
            created_at_ms: now_ms,
        };
        self.bookmarks.push(bookmark.clone());
        bookmark
    }

    pub fn remove_bookmark(&mut self, id_or_url: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks
            .retain(|b| b.id != id_or_url && b.url != id_or_url);
        self.bookmarks.len() != before
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        let clean = url.trim();
        self.bookmarks.iter().any(|b| b.url == clean)
    }

    pub fn search_bookmarks(&self, query: &str, limit: usize) -> Vec<&Bookmark> {
        if limit == 0 {
            return Vec::new();
        }
        let q = query.trim().to_ascii_lowercase();
        let mut matches: Vec<&Bookmark> = self
            .bookmarks
            .iter()
            .filter(|b| {
                if q.is_empty() {
                    return true;
                }
                b.title.to_ascii_lowercase().contains(&q)
                    || b.url.to_ascii_lowercase().contains(&q)
                    || b.folder
                        .as_deref()
                        .is_some_and(|f| f.to_ascii_lowercase().contains(&q))
            })
            .collect();

        matches.sort_by_key(|b| std::cmp::Reverse(b.created_at_ms));
        matches.truncate(limit);
        matches
    }

    pub fn policy_for_site(&self, site: &str) -> SiteShieldsPolicy {
        let normalized = normalize_site_key(site);
        if !normalized.is_empty()
            && let Some(ov) = self
                .overrides
                .iter()
                .find(|o| normalize_site_key(&o.site) == normalized)
        {
            return SiteShieldsPolicy {
                mode: ov.mode,
                block_scripts: ov.block_scripts,
                https_first: ov.https_first,
                strip_tracking: self.settings.strip_tracking_params,
                anti_fingerprint: self.settings.anti_fingerprint,
                block_annoyances: self.settings.block_annoyances,
                malware_phishing_shield: self.settings.malware_phishing_shield,
                webrtc_protection: self.settings.webrtc_protection,
            };
        }

        SiteShieldsPolicy {
            mode: self.settings.default_shields_mode,
            block_scripts: self.settings.block_scripts_default,
            https_first: self.settings.https_first,
            strip_tracking: self.settings.strip_tracking_params,
            anti_fingerprint: self.settings.anti_fingerprint,
            block_annoyances: self.settings.block_annoyances,
            malware_phishing_shield: self.settings.malware_phishing_shield,
            webrtc_protection: self.settings.webrtc_protection,
        }
    }

    pub fn set_site_override(&mut self, mut override_entry: SiteOverride) {
        let normalized = normalize_site_key(&override_entry.site);
        if normalized.is_empty() {
            return;
        }
        override_entry.site = normalized.clone();

        if let Some(existing) = self
            .overrides
            .iter_mut()
            .find(|o| normalize_site_key(&o.site) == normalized)
        {
            *existing = override_entry;
        } else {
            self.overrides.push(override_entry);
        }
    }

    pub fn remove_site_override(&mut self, site: &str) {
        let normalized = normalize_site_key(site);
        if normalized.is_empty() {
            return;
        }
        self.overrides
            .retain(|o| normalize_site_key(&o.site) != normalized);
    }

    pub fn record_blocked(&mut self, bytes: u64, is_tracker: bool) {
        self.stats.total_blocked = self.stats.total_blocked.saturating_add(1);
        self.stats.total_bytes_saved = self.stats.total_bytes_saved.saturating_add(bytes);
        if is_tracker {
            self.stats.trackers_blocked = self.stats.trackers_blocked.saturating_add(1);
        }
    }

    pub fn record_https_upgrade(&mut self) {
        self.stats.https_upgrades = self.stats.https_upgrades.saturating_add(1);
    }

    pub fn upsert_download(&mut self, record: DownloadRecord) {
        if let Some(existing) = self.downloads.iter_mut().find(|d| d.id == record.id) {
            *existing = record;
        } else {
            self.downloads.insert(0, record);
        }
    }

    pub fn sanitize_profile_name(raw: &str) -> String {
        sanitize_profile_name(raw)
    }
}

fn normalize_site_key(site: &str) -> String {
    let trimmed = site.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    extract_etld_plus_one(trimmed).unwrap_or_else(|| trimmed.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::sync::Mutex;

    use super::*;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = env::temp_dir().join(format!(
                "aether_store_{label}_{}_{}",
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
    fn data_dir_resolution_precedence() {
        assert_eq!(
            resolve_data_dir_from(Some(OsStr::new("C:\\custom\\aether")), Some(OsStr::new("C:\\Users\\x\\AppData\\Local"))),
            PathBuf::from("C:\\custom\\aether")
        );
        assert_eq!(
            resolve_data_dir_from(Some(OsStr::new("   ")), Some(OsStr::new("C:\\Users\\x\\AppData\\Local"))),
            PathBuf::from("C:\\Users\\x\\AppData\\Local").join("AetherBrowser")
        );
        assert_eq!(
            resolve_data_dir_from(None, None),
            PathBuf::from(".aether-browser")
        );

        let _guard = ENV_LOCK.lock().expect("env lock");
        let prev_aether = env::var_os("AETHER_DATA_DIR");
        let prev_local = env::var_os("LOCALAPPDATA");
        unsafe {
            env::set_var("AETHER_DATA_DIR", "C:\\temp\\aether_override_test");
        }
        let resolved = resolve_data_dir();
        unsafe {
            match prev_aether {
                Some(v) => env::set_var("AETHER_DATA_DIR", v),
                None => env::remove_var("AETHER_DATA_DIR"),
            }
            match prev_local {
                Some(v) => env::set_var("LOCALAPPDATA", v),
                None => env::remove_var("LOCALAPPDATA"),
            }
        }
        assert_eq!(resolved, PathBuf::from("C:\\temp\\aether_override_test"));
    }

    #[test]
    fn atomic_json_round_trip_and_corrupt_recovery() {
        let temp = TempDir::new("atomic");
        let settings_path = temp.path.join("nested").join("settings.json");

        let mut settings = Settings {
            theme_dark: false,
            vertical_tabs: true,
            search_engine: SearchEngine::BraveSearch,
            custom_filters: vec!["||ads.example.com^".to_string()],
            ..Settings::default()
        };
        write_json_atomic(&settings_path, &settings).expect("write settings");

        let loaded: Settings = read_json_or_default(&settings_path);
        assert_eq!(loaded, settings);

        // Overwrite atomically and verify no leftover .tmp files
        settings.theme_dark = true;
        write_json_atomic(&settings_path, &settings).expect("overwrite settings");
        let has_leftover_tmp = fs::read_dir(settings_path.parent().expect("parent"))
            .expect("read_dir")
            .filter_map(Result::ok)
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"));
        assert!(!has_leftover_tmp);
        assert_eq!(read_json_or_default::<Settings>(&settings_path), settings);

        // Corrupt JSON recovers to default without panicking
        fs::write(&settings_path, "{ this is not valid json !!!").expect("write corrupt");
        let recovered: Settings = read_json_or_default(&settings_path);
        assert_eq!(recovered, Settings::default());

        // Missing file returns default
        let missing: PrivacyStats = read_json_or_default(&temp.path.join("missing.json"));
        assert_eq!(missing, PrivacyStats::default());
    }

    #[test]
    fn full_store_entities_round_trip_and_defaults() {
        let temp = TempDir::new("roundtrip");
        let mut store = BrowserStore::load(temp.path.clone());

        assert_eq!(store.session.active_workspace_id, "default");
        assert_eq!(store.session.workspaces.len(), 1);
        assert_eq!(store.session.tabs.len(), 1);
        assert_eq!(store.session.tabs[0].url, "aether://newtab");

        store.session.workspaces.push(Workspace {
            id: "work".to_string(),
            name: "Work".to_string(),
            icon_name: "briefcase".to_string(),
            profile_name: "  Work / Profile.. ".to_string(),
            is_private: false,
            accent_color: "#2563EB".to_string(),
            tab_ids: vec!["tab-work-1".to_string()],
            active_tab_id: Some("tab-work-1".to_string()),
        });
        store.session.tabs.push(TabState {
            id: "tab-work-1".to_string(),
            workspace_id: "work".to_string(),
            split_group: Some("split-1".to_string()),
            url: "https://doc.rust-lang.org".to_string(),
            title: "Rust Docs".to_string(),
            favicon_url: Some("https://doc.rust-lang.org/favicon.ico".to_string()),
            pinned: true,
            muted: true,
            zoom: 1.25,
            last_active_ms: 42_000,
            suspended: false,
            blocked_count: 7,
            reader_mode: Some(ReaderArticle {
                title: "Transient".to_string(),
                byline: None,
                paragraphs: vec!["Skipped during serialization".to_string()],
            }),
            ..TabState::default()
        });

        store.record_visit("https://github.com", "GitHub", 10_000);
        store.add_bookmark(
            "Rust",
            "https://www.rust-lang.org",
            Some("Dev".to_string()),
            11_000,
        );
        store.upsert_download(DownloadRecord {
            id: "dl-1".to_string(),
            url: "https://example.com/file.zip".to_string(),
            filename: "file.zip".to_string(),
            save_path: "C:\\Downloads\\file.zip".to_string(),
            received_bytes: 512,
            total_bytes: Some(1024),
            status: DownloadStatus::InProgress,
            started_at_ms: 12_000,
            ..DownloadRecord::default()
        });
        store.set_site_override(SiteOverride {
            site: "https://sub.example.com/page".to_string(),
            mode: ShieldsMode::Aggressive,
            block_scripts: true,
            https_first: false,
        });
        store.record_blocked(28_000, true);
        store.record_https_upgrade();
        store.save_all().expect("save_all");

        let reloaded = BrowserStore::load(temp.path.clone());
        assert_eq!(reloaded.settings, store.settings);
        assert_eq!(reloaded.bookmarks, store.bookmarks);
        assert_eq!(reloaded.history, store.history);
        assert_eq!(reloaded.downloads, store.downloads);
        assert_eq!(reloaded.overrides, store.overrides);
        assert_eq!(reloaded.stats, store.stats);
        assert_eq!(reloaded.session.workspaces[1].profile_name, "Work _ Profile");
        assert_eq!(reloaded.session.tabs[1].reader_mode, None);
    }

    #[test]
    fn history_ignores_internal_and_private_dedups_and_caps_5000() {
        let temp = TempDir::new("history");
        let mut store = BrowserStore::load(temp.path.clone());

        store.record_visit("aether://settings", "Settings", 100);
        store.record_visit("AETHER://NewTab", "New Tab", 101);
        assert!(store.history.is_empty());

        // InPrivate workspace ignores visits
        store.session.workspaces.push(Workspace {
            id: "priv".to_string(),
            name: "InPrivate".to_string(),
            icon_name: "shield".to_string(),
            profile_name: "_ephemeral_priv".to_string(),
            is_private: true,
            accent_color: "#7C3AED".to_string(),
            tab_ids: Vec::new(),
            active_tab_id: None,
        });
        store.session.active_workspace_id = "priv".to_string();
        store.record_visit("https://secret.example.com", "Secret", 200);
        assert!(store.history.is_empty());

        // Switch back to default workspace
        store.session.active_workspace_id = "default".to_string();
        store.record_visit("https://example.com", "Example 1", 300);
        store.record_visit("https://example.com", "Example Updated", 400);
        assert_eq!(store.history.len(), 1);
        assert_eq!(store.history[0].visit_count, 2);
        assert_eq!(store.history[0].title, "Example Updated");
        assert_eq!(store.history[0].visited_at_ms, 400);

        store.record_visit("https://rust-lang.org", "Rust Programming", 500);
        let hits = store.search_history("RUST", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://rust-lang.org");

        let rust_id = hits[0].id.clone();
        assert!(store.delete_history_entry(&rust_id));
        assert!(!store.delete_history_entry(&rust_id));
        assert_eq!(store.history.len(), 1);

        // Cap at 5000, keeping newest entries
        for i in 0..5050u64 {
            store.record_visit(
                &format!("https://site{i}.example.com"),
                &format!("Site {i}"),
                1000 + i,
            );
        }
        assert_eq!(store.history.len(), 5000);
        assert_eq!(store.history[0].visited_at_ms, 1000 + 5049);

        store.clear_history();
        assert!(store.history.is_empty());
    }

    #[test]
    fn bookmarks_crud_and_search() {
        let temp = TempDir::new("bookmarks");
        let mut store = BrowserStore::load(temp.path.clone());

        let b1 = store.add_bookmark("Rust Docs", "https://doc.rust-lang.org", Some("Code".into()), 10);
        let _b2 = store.add_bookmark("GitHub", "https://github.com", Some("Repos".into()), 20);
        assert!(store.is_bookmarked("https://doc.rust-lang.org"));
        assert!(!store.is_bookmarked("https://unknown.example"));

        // Duplicate URL updates existing instead of adding another
        let b1_updated = store.add_bookmark("Rust Official Docs", "https://doc.rust-lang.org", Some("Rust".into()), 30);
        assert_eq!(b1_updated.id, b1.id);
        assert_eq!(store.bookmarks.len(), 2);

        let search_res = store.search_bookmarks("rust", 10);
        assert_eq!(search_res.len(), 1);
        assert_eq!(search_res[0].title, "Rust Official Docs");

        assert!(store.remove_bookmark(&b1.id));
        assert!(!store.is_bookmarked("https://doc.rust-lang.org"));
        assert!(store.remove_bookmark("https://github.com"));
        assert!(store.bookmarks.is_empty());
    }

    #[test]
    fn policy_for_site_override_resolution() {
        let temp = TempDir::new("policy");
        let mut store = BrowserStore::load(temp.path.clone());

        let default_policy = store.policy_for_site("https://news.example.com/a");
        assert_eq!(default_policy.mode, ShieldsMode::Standard);
        assert!(!default_policy.block_scripts);
        assert!(default_policy.https_first);
        assert!(default_policy.strip_tracking);
        assert!(default_policy.anti_fingerprint);

        store.set_site_override(SiteOverride {
            site: "https://sub.news.bbc.co.uk/world".to_string(),
            mode: ShieldsMode::Disabled,
            block_scripts: true,
            https_first: false,
        });

        let overridden = store.policy_for_site("https://sport.bbc.co.uk/football");
        assert_eq!(overridden.mode, ShieldsMode::Disabled);
        assert!(overridden.block_scripts);
        assert!(!overridden.https_first);

        store.remove_site_override("bbc.co.uk");
        let after_remove = store.policy_for_site("https://sport.bbc.co.uk");
        assert_eq!(after_remove.mode, ShieldsMode::Standard);
        assert!(!after_remove.block_scripts);
        assert!(after_remove.https_first);
    }

    #[test]
    fn profile_name_sanitization_and_new_id() {
        assert_eq!(BrowserStore::sanitize_profile_name(""), "default");
        assert_eq!(BrowserStore::sanitize_profile_name("  ...  "), "default");
        assert_eq!(
            BrowserStore::sanitize_profile_name("..Work / Dev:2026.. "),
            "Work _ Dev_2026"
        );

        let long = format!("{}....", "a".repeat(63));
        let sanitized_long = BrowserStore::sanitize_profile_name(&long);
        assert!(sanitized_long.len() <= 64);
        assert!(!sanitized_long.ends_with('.'));
        assert!(!sanitized_long.ends_with(' '));
        assert_eq!(sanitized_long, "a".repeat(63));

        let id1 = new_id();
        let id2 = new_id();
        assert_eq!(id1.len(), 36);
        assert_ne!(id1, id2);
    }

    #[test]
    fn concurrent_write_json_atomic_does_not_collide() {
        let temp = TempDir::new("concurrent_write");
        let target = temp.path.join("stats.json");

        std::thread::scope(|s| {
            for t in 0..6u64 {
                let path = &target;
                s.spawn(move || {
                    for iter in 0..20u64 {
                        let stats = PrivacyStats {
                            total_blocked: t * 100 + iter,
                            total_bytes_saved: 1024 * iter,
                            trackers_blocked: iter,
                            https_upgrades: t,
                        };
                        write_json_atomic(path, &stats).expect("concurrent atomic write");
                    }
                });
            }
        });

        let final_stats: PrivacyStats = read_json_or_default(&target);
        assert!(final_stats.total_blocked < 600);
        let has_leftover_tmp = fs::read_dir(&temp.path)
            .expect("read_dir")
            .filter_map(Result::ok)
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"));
        assert!(!has_leftover_tmp);
    }
}
