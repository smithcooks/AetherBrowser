use std::collections::{HashMap, HashSet};
use std::fs;
use std::num::NonZeroIsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use tokio::sync::mpsc::UnboundedSender;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWCP_ROUND, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, PROCESS_VM_READ, TerminateProcess, WaitForSingleObject,
};
use windows_core::Interface;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect, Theme, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use aether_browser::downloader::{DownloadEngineEvent, DownloadProxy, SegmentedDownloadManager};
use aether_browser::layout::PaneRect;
use aether_browser::shields::{ShieldsEngine, SiteShieldsPolicy};
use aether_browser::store::{BrowserStore, DnsProvider, ProxyMode, Settings};
use aether_browser::util::parse_internal_route;

use crate::hooks::{
    self, DownloadRegistry, DownloadRuntimeConfig, FindController, TabHookContext, WebViewEvent,
    diag_error, diag_log, extract_environment_pids,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Win32WindowRef {
    hwnd: NonZeroIsize,
}

impl Win32WindowRef {
    pub fn new(hwnd: NonZeroIsize) -> Self {
        Self { hwnd }
    }

    pub fn from_raw(raw: u64) -> Option<Self> {
        NonZeroIsize::new(raw as isize).map(|hwnd| Self { hwnd })
    }

    pub fn raw_hwnd(&self) -> NonZeroIsize {
        self.hwnd
    }

    pub fn as_hwnd(&self) -> HWND {
        HWND(self.hwnd.get() as *mut core::ffi::c_void)
    }
}

impl HasWindowHandle for Win32WindowRef {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = Win32WindowHandle::new(self.hwnd);
        // SAFETY: The caller guarantees this Win32 HWND remains valid while borrowed.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneSlot {
    pub tab_id: String,
    pub rect: PaneRect,
    pub is_web_content: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryStats {
    pub total_mb: u32,
    pub host_mb: u32,
    pub webview_mb: u32,
    pub process_count: usize,
    pub live_webviews: usize,
}

#[derive(Debug, Clone)]
pub struct TabWebMetadata {
    pub workspace_id: String,
    pub profile_name: String,
    pub is_private: bool,
    pub is_shred: bool,
    pub url: String,
    pub policy: SiteShieldsPolicy,
}

pub struct ManagedWebView {
    pub workspace_id: String,
    pub webview: WebView,
    pub ctx: TabHookContext,
    pub find: FindController,
    pub visible: bool,
    pub suspended: bool,
    pub last_active_ms: u64,
    pub last_bounds: Option<PaneRect>,
}

pub fn apply_win11_glass_window(hwnd_raw: u64, dark: bool, transient_acrylic: bool) {
    let Some(win_ref) = Win32WindowRef::from_raw(hwnd_raw) else {
        return;
    };
    let hwnd = win_ref.as_hwnd();
    let dark_flag: i32 = i32::from(dark);
    let corner = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark_flag).cast(),
            size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            size_of_val(&corner) as u32,
        );
        if transient_acrylic {
            let backdrop = DWMSBT_TRANSIENTWINDOW;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&raw const backdrop).cast(),
                size_of_val(&backdrop) as u32,
            );
        }
    }
}

pub fn prune_stale_ephemeral_profiles(profiles_dir: &Path) {
    let Ok(entries) = fs::read_dir(profiles_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && (name.starts_with("_ephemeral_") || name.starts_with("_shred_"))
        {
            if let Err(err) = fs::remove_dir_all(&path) {
                diag_log(&format!(
                    "deferred ephemeral profile cleanup {}: {err}",
                    path.display()
                ));
            } else {
                diag_log(&format!("pruned stale ephemeral profile {}", path.display()));
            }
        }
    }
}

fn terminate_isolated_pids(pids: &[u32]) {
    let host_pid = unsafe { GetCurrentProcessId() };
    for &pid in pids {
        if pid == 0 || pid == host_pid {
            continue;
        }
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) }
        {
            let _ = unsafe { TerminateProcess(handle, 0) };
            let _ = unsafe { WaitForSingleObject(handle, 1500) };
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

fn first_locked_entry(path: &Path) -> Option<(PathBuf, std::io::Error)> {
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(err) => return Some((path.to_path_buf(), err)),
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(found) = first_locked_entry(&p) {
                return Some(found);
            }
        } else if let Err(err) = fs::OpenOptions::new().write(true).open(&p) {
            return Some((p, err));
        }
    }
    None
}

fn cleanup_shred_dir_blocking(
    path: &Path,
    isolated_pids: &[u32],
    grace_attempts: usize,
    grace_ms: u64,
) -> bool {
    if !path.exists() {
        return true;
    }
    for attempt in 0..grace_attempts {
        if !path.exists() || fs::remove_dir_all(path).is_ok() {
            return true;
        }
        if attempt + 1 < grace_attempts {
            thread::sleep(Duration::from_millis(grace_ms));
        }
    }
    if !isolated_pids.is_empty() {
        terminate_isolated_pids(isolated_pids);
        for attempt in 0..20 {
            if !path.exists() || fs::remove_dir_all(path).is_ok() {
                return true;
            }
            if attempt < 19 {
                thread::sleep(Duration::from_millis(40));
            }
        }
    }
    if let Err(err) = fs::remove_dir_all(path)
        && path.exists()
    {
        let detail = first_locked_entry(path)
            .map(|(p, e)| format!("{} ({e})", p.display()))
            .unwrap_or_else(|| "none".to_string());
        diag_log(&format!(
            "shred cleanup err={err} pids={isolated_pids:?} locked={detail}"
        ));
    }
    !path.exists()
}

fn spawn_shred_dir_cleanup(path: PathBuf, isolated_pids: Vec<u32>) {
    if !path.exists() {
        return;
    }
    if fs::remove_dir_all(&path).is_ok() {
        diag_log(&format!("shredded profile immediately {}", path.display()));
        return;
    }
    thread::Builder::new()
        .name("aether-shred".to_string())
        .spawn(move || {
            if cleanup_shred_dir_blocking(&path, &isolated_pids, 4, 75) {
                diag_log(&format!("shredded profile {}", path.display()));
            } else {
                diag_log(&format!("deferred shred cleanup {}", path.display()));
            }
        })
        .ok();
}

pub struct WebViewManager {
    data_dir: PathBuf,
    shields: Arc<ShieldsEngine>,
    event_tx: UnboundedSender<WebViewEvent>,
    downloads: DownloadRegistry,
    segmented_downloads: SegmentedDownloadManager,
    downloads_dir: Arc<RwLock<Option<PathBuf>>>,
    download_cfg: Arc<RwLock<DownloadRuntimeConfig>>,
    contexts: HashMap<String, WebContext>,
    ephemeral_dirs: HashMap<String, String>,
    tab_meta: HashMap<String, TabWebMetadata>,
    tabs: HashMap<String, ManagedWebView>,
    peek_webview: Option<ManagedWebView>,
    theme_dark: bool,
    low_memory_mode: bool,
    block_prefetch: bool,
    dns_provider: DnsProvider,
    custom_doh_url: Option<String>,
    proxy_mode: ProxyMode,
    proxy_host: String,
    proxy_port: u16,
    net_epoch: u64,
}

impl WebViewManager {
    pub fn new(
        data_dir: PathBuf,
        shields: Arc<ShieldsEngine>,
        event_tx: UnboundedSender<WebViewEvent>,
        downloads_dir: Option<PathBuf>,
        theme_dark: bool,
    ) -> Self {
        let profiles_dir = data_dir.join("profiles");
        prune_stale_ephemeral_profiles(&profiles_dir);

        let dl_tx = event_tx.clone();
        let segmented_downloads = SegmentedDownloadManager::new(move |ev| match ev {
            DownloadEngineEvent::Probed {
                id,
                filename,
                save_path,
                total_bytes,
                supports_range,
                dangerous_warning,
                ..
            } => {
                let _ = dl_tx.send(WebViewEvent::DownloadProbed {
                    id,
                    filename,
                    save_path,
                    total_bytes,
                    supports_range,
                    dangerous_warning,
                });
            }
            DownloadEngineEvent::Progress(t) => {
                let _ = dl_tx.send(WebViewEvent::DownloadProgress {
                    id: t.id,
                    received_bytes: t.received_bytes,
                    total_bytes: t.total_bytes,
                    speed_bps: t.speed_bps,
                    eta_secs: t.eta_secs,
                    streams_active: t.streams_active,
                    supports_range: t.supports_range,
                    segments: t.segments,
                });
            }
            DownloadEngineEvent::StateChanged {
                id,
                status,
                received_bytes,
                total_bytes,
                error_message,
            } => {
                let _ = dl_tx.send(WebViewEvent::DownloadStateChanged {
                    id,
                    status,
                    received_bytes: Some(received_bytes),
                    total_bytes,
                    error_message,
                });
            }
        });

        Self {
            data_dir,
            shields,
            event_tx,
            downloads: DownloadRegistry::new(),
            segmented_downloads,
            downloads_dir: Arc::new(RwLock::new(downloads_dir)),
            download_cfg: Arc::new(RwLock::new(DownloadRuntimeConfig::default())),
            contexts: HashMap::new(),
            ephemeral_dirs: HashMap::new(),
            tab_meta: HashMap::new(),
            tabs: HashMap::new(),
            peek_webview: None,
            theme_dark,
            low_memory_mode: true,
            block_prefetch: true,
            dns_provider: DnsProvider::Cloudflare,
            custom_doh_url: None,
            proxy_mode: ProxyMode::Direct,
            proxy_host: "127.0.0.1".to_string(),
            proxy_port: 9050,
            net_epoch: 0,
        }
    }

    pub fn apply_runtime_settings(&mut self, settings: &Settings) -> bool {
        let proxy = match settings.proxy_mode {
            ProxyMode::Direct => DownloadProxy::Direct,
            ProxyMode::Http => DownloadProxy::Http {
                host: settings.proxy_host.clone(),
                port: settings.proxy_port,
            },
            ProxyMode::Socks5 => DownloadProxy::Socks5 {
                host: settings.proxy_host.clone(),
                port: settings.proxy_port,
            },
            ProxyMode::TorLocal => DownloadProxy::Socks5 {
                host: "127.0.0.1".to_string(),
                port: 9050,
            },
        };
        {
            let mut guard = self
                .download_cfg
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = DownloadRuntimeConfig {
                streams: settings.download_streams.clamp(1, 16),
                segmented_enabled: settings.segmented_downloads_enabled,
                warn_dangerous: settings.warn_dangerous_downloads,
                proxy,
            };
        }

        let prev_args = self.build_additional_browser_args();
        self.low_memory_mode = settings.low_memory_mode;
        self.block_prefetch = settings.block_prefetch;
        self.dns_provider = settings.dns_provider;
        self.custom_doh_url = settings.custom_doh_url.clone();
        self.proxy_mode = settings.proxy_mode;
        self.proxy_host = settings.proxy_host.clone();
        self.proxy_port = settings.proxy_port;
        let next_args = self.build_additional_browser_args();

        prev_args != next_args
    }

    pub fn apply_network_and_reload_contexts(&mut self) {
        self.net_epoch = self.net_epoch.saturating_add(1);
        self.close_peek();
        let all_tabs: Vec<(String, ManagedWebView)> = self.tabs.drain().collect();
        let mut pending_shred = Vec::new();
        for (id, mut mv) in all_tabs {
            let tab_pids = extract_environment_pids(&mv.webview.environment());
            mv.find.cleanup();
            let _ = mv.webview.set_visible(false);
            let _ = unsafe { mv.webview.controller().Close() };
            drop(mv);
            let tab_key = format!("tab:{id}");
            if let Some(dir_name) = self.ephemeral_dirs.remove(&tab_key) {
                self.contexts.remove(&dir_name);
                pending_shred.push((self.data_dir.join("profiles").join(dir_name), tab_pids));
            }
        }
        let active_pids = self.collect_active_env_pids();
        for (path, mut pids) in pending_shred {
            pids.retain(|pid| !active_pids.contains(pid));
            spawn_shred_dir_cleanup(path, pids);
        }
        self.contexts.clear();
    }

    fn build_additional_browser_args(&self) -> String {
        let mut args =
            String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
        if self.low_memory_mode {
            args.push_str(
                " --process-per-site --renderer-process-limit=4 --disable-background-networking --disable-breakpad --disable-component-update --disable-domain-reliability --no-pings",
            );
        }
        if self.block_prefetch {
            args.push_str(" --dns-prefetch-disable");
        }
        if let Some(tpl) = self
            .dns_provider
            .doh_template(self.custom_doh_url.as_deref())
        {
            args.push_str(" --dns-over-https-mode=secure --dns-over-https-templates=");
            args.push_str(&tpl);
        }
        match self.proxy_mode {
            ProxyMode::Direct => {}
            ProxyMode::Http => {
                let host = self.proxy_host.trim();
                if !host.is_empty() && self.proxy_port > 0 {
                    args.push_str(&format!(" --proxy-server=http://{}:{}", host, self.proxy_port));
                }
            }
            ProxyMode::Socks5 => {
                let host = self.proxy_host.trim();
                if !host.is_empty() && self.proxy_port > 0 {
                    args.push_str(&format!(
                        " --proxy-server=socks5://{}:{}",
                        host, self.proxy_port
                    ));
                }
            }
            ProxyMode::TorLocal => {
                args.push_str(" --proxy-server=socks5://127.0.0.1:9050");
            }
        }
        args
    }

    pub fn set_theme_dark(&mut self, dark: bool) {
        self.theme_dark = dark;
        let theme = if dark { Theme::Dark } else { Theme::Light };
        let bg = backdrop_rgba(dark);
        for mv in self.tabs.values() {
            let _ = mv.webview.set_theme(theme);
            let _ = mv.webview.set_background_color(bg);
        }
        if let Some(peek) = &self.peek_webview {
            let _ = peek.webview.set_theme(theme);
            let _ = peek.webview.set_background_color(bg);
        }
    }

    pub fn set_downloads_dir(&self, dir: Option<PathBuf>) {
        let mut guard = self
            .downloads_dir
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = dir;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_tab(
        &mut self,
        tab_id: &str,
        workspace_id: &str,
        profile_name: &str,
        is_private: bool,
        is_shred: bool,
        url: &str,
        policy: SiteShieldsPolicy,
    ) {
        self.tab_meta.insert(
            tab_id.to_string(),
            TabWebMetadata {
                workspace_id: workspace_id.to_string(),
                profile_name: profile_name.to_string(),
                is_private,
                is_shred,
                url: url.to_string(),
                policy: policy.clone(),
            },
        );
        if let Some(mv) = self.tabs.get(tab_id) {
            let mut guard = mv
                .ctx
                .policy
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = policy;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ensure_tab_webview(
        &mut self,
        window: &Win32WindowRef,
        tab_id: &str,
        workspace_id: &str,
        profile_name: &str,
        is_private: bool,
        is_shred: bool,
        url: &str,
        rect: PaneRect,
        policy: SiteShieldsPolicy,
    ) -> Result<(), String> {
        self.register_tab(
            tab_id,
            workspace_id,
            profile_name,
            is_private,
            is_shred,
            url,
            policy.clone(),
        );
        if self.tabs.contains_key(tab_id) {
            return Ok(());
        }

        let mv = self.build_managed_webview(
            window,
            tab_id,
            workspace_id,
            profile_name,
            is_private,
            is_shred,
            url,
            rect,
            policy,
            false,
        )?;
        self.tabs.insert(tab_id.to_string(), mv);
        Ok(())
    }

    pub fn navigate(&mut self, tab_id: &str, url: &str) {
        if let Some(meta) = self.tab_meta.get_mut(tab_id) {
            meta.url = url.to_string();
        }
        if let Some(mv) = self.get_managed_mut(tab_id) {
            if mv.suspended {
                let _ = hooks::resume(&mv.webview);
                mv.suspended = false;
            }
            mv.last_active_ms = now_millis();
            {
                let mut cur = mv
                    .ctx
                    .current_url
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                *cur = url.to_string();
            }
            if parse_internal_route(url).is_none()
                && let Err(err) = mv.webview.load_url(url)
            {
                diag_error(&format!("navigate failed tab={tab_id} url={url}: {err}"));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn navigate_in_window(
        &mut self,
        window: &Win32WindowRef,
        tab_id: &str,
        workspace_id: &str,
        profile_name: &str,
        is_private: bool,
        is_shred: bool,
        url: &str,
        rect: PaneRect,
        policy: SiteShieldsPolicy,
    ) -> Result<(), String> {
        if parse_internal_route(url).is_some() {
            self.register_tab(
                tab_id,
                workspace_id,
                profile_name,
                is_private,
                is_shred,
                url,
                policy,
            );
            if let Some(mv) = self.tabs.get_mut(tab_id) {
                let _ = mv.webview.set_visible(false);
                mv.visible = false;
            }
            return Ok(());
        }

        if self.get_managed(tab_id).is_some() {
            if self.tabs.contains_key(tab_id) {
                self.register_tab(
                    tab_id,
                    workspace_id,
                    profile_name,
                    is_private,
                    is_shred,
                    url,
                    policy,
                );
            } else {
                self.update_tab_policy(tab_id, policy);
            }
            self.navigate(tab_id, url);
            return Ok(());
        }

        self.ensure_tab_webview(
            window,
            tab_id,
            workspace_id,
            profile_name,
            is_private,
            is_shred,
            url,
            rect,
            policy,
        )
    }

    pub fn go_back(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            let _ = mv.webview.go_back();
        }
    }

    pub fn go_forward(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            let _ = mv.webview.go_forward();
        }
    }

    pub fn reload(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            let _ = mv.webview.reload();
        }
    }

    pub fn stop(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            let _ = unsafe { mv.webview.webview().Stop() };
        }
    }

    pub fn can_go_back(&self, tab_id: &str) -> bool {
        self.get_managed(tab_id)
            .and_then(|mv| mv.webview.can_go_back().ok())
            .unwrap_or(false)
    }

    pub fn can_go_forward(&self, tab_id: &str) -> bool {
        self.get_managed(tab_id)
            .and_then(|mv| mv.webview.can_go_forward().ok())
            .unwrap_or(false)
    }

    fn collect_active_env_pids(&self) -> HashSet<u32> {
        let mut pids = HashSet::new();
        pids.insert(unsafe { GetCurrentProcessId() });
        for mv in self.tabs.values() {
            pids.extend(extract_environment_pids(&mv.webview.environment()));
        }
        if let Some(peek) = &self.peek_webview {
            pids.extend(extract_environment_pids(&peek.webview.environment()));
        }
        pids
    }

    pub fn close_tab(&mut self, tab_id: &str) {
        let meta = self.tab_meta.remove(tab_id);
        let was_shred = meta.as_ref().is_some_and(|m| m.is_shred || m.is_private);
        if was_shred {
            self.segmented_downloads.shred_tab_downloads(tab_id, true);
        }
        let mut tab_pids = Vec::new();
        if let Some(mut mv) = self.tabs.remove(tab_id) {
            tab_pids = extract_environment_pids(&mv.webview.environment());
            if (mv.ctx.is_shred || was_shred)
                && !self.ephemeral_dirs.contains_key(&format!("tab:{tab_id}"))
            {
                let _ = mv.webview.clear_all_browsing_data();
            }
            mv.find.cleanup();
            let _ = mv.webview.set_visible(false);
            let _ = unsafe { mv.webview.controller().Close() };
            drop(mv);
        }
        let tab_key = format!("tab:{tab_id}");
        if let Some(dir_name) = self.ephemeral_dirs.remove(&tab_key) {
            self.contexts.remove(&dir_name);
            let active_pids = self.collect_active_env_pids();
            tab_pids.retain(|pid| !active_pids.contains(pid));
            spawn_shred_dir_cleanup(self.data_dir.join("profiles").join(dir_name), tab_pids);
        }
    }

    pub fn close_workspace(&mut self, workspace_id: &str) {
        let tab_ids: Vec<String> = self
            .tabs
            .iter()
            .filter(|(_, mv)| mv.workspace_id == workspace_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut ws_pids = Vec::new();
        for id in &tab_ids {
            if let Some(mv) = self.tabs.get(id) {
                ws_pids.extend(extract_environment_pids(&mv.webview.environment()));
            }
        }
        for id in tab_ids {
            self.close_tab(&id);
        }
        self.tab_meta
            .retain(|_, meta| meta.workspace_id != workspace_id);

        for key in [format!("ws:{workspace_id}"), workspace_id.to_string()] {
            if let Some(eph_dir_name) = self.ephemeral_dirs.remove(&key) {
                self.contexts.remove(&eph_dir_name);
                let active_pids = self.collect_active_env_pids();
                let mut isolated = ws_pids.clone();
                isolated.retain(|pid| !active_pids.contains(pid));
                spawn_shred_dir_cleanup(self.data_dir.join("profiles").join(eph_dir_name), isolated);
            }
        }
    }

    /// Destroys a background tab's WebView2 instance (0 MB renderer RAM) while preserving tab metadata.
    pub fn discard_tab_webview(&mut self, tab_id: &str) -> bool {
        let Some(mut mv) = self.tabs.remove(tab_id) else {
            return false;
        };
        mv.find.cleanup();
        let _ = mv.webview.set_visible(false);
        let _ = unsafe { mv.webview.controller().Close() };
        drop(mv);
        diag_log(&format!("discarded webview for 0-RAM tab={tab_id}"));
        true
    }

    pub fn open_devtools(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            mv.webview.open_devtools();
        }
    }

    pub fn set_muted(&self, tab_id: &str, muted: bool) {
        if let Some(mv) = self.get_managed(tab_id)
            && let Ok(wv8) = mv.webview.webview().cast::<ICoreWebView2_8>()
        {
            let _ = unsafe { wv8.SetIsMuted(muted) };
        }
    }

    pub fn set_zoom(&self, tab_id: &str, zoom: f64) {
        if let Some(mv) = self.get_managed(tab_id) {
            let clamped = if zoom.is_finite() {
                zoom.clamp(0.25, 5.0)
            } else {
                1.0
            };
            let _ = mv.webview.zoom(clamped);
        }
    }

    pub fn update_tab_policy(&mut self, tab_id: &str, policy: SiteShieldsPolicy) {
        if let Some(meta) = self.tab_meta.get_mut(tab_id) {
            meta.policy = policy.clone();
        }
        if let Some(mv) = self.get_managed(tab_id) {
            let mut guard = mv
                .ctx
                .policy
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = policy;
        }
    }

    pub fn inject_dynamic_cosmetics(
        &self,
        tab_id: &str,
        url: &str,
        classes: &[String],
        ids: &[String],
    ) {
        let Some(mv) = self.get_managed(tab_id) else {
            return;
        };
        let policy = mv
            .ctx
            .policy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        hooks::inject_dynamic_cosmetics(
            &mv.webview.webview(),
            &self.shields,
            url,
            &policy,
            classes,
            ids,
        );
    }

    pub fn start_find(&mut self, tab_id: &str, query: &str, case_sensitive: bool) {
        let event_tx = self.event_tx.clone();
        let Some(mv) = self.get_managed_mut(tab_id) else {
            return;
        };
        let wv = mv.webview.webview();
        let env = mv.webview.environment();
        mv.find
            .start_find(&wv, &env, tab_id, query, case_sensitive, &event_tx);
    }

    pub fn find_next(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            mv.find.find_next(&mv.webview.webview());
        }
    }

    pub fn find_previous(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            mv.find.find_previous(&mv.webview.webview());
        }
    }

    pub fn stop_find(&mut self, tab_id: &str) {
        let event_tx = self.event_tx.clone();
        if let Some(mv) = self.get_managed_mut(tab_id) {
            let wv = mv.webview.webview();
            mv.find.stop_find(&wv, tab_id, &event_tx);
        }
    }

    pub fn extract_reader_content(&self, tab_id: &str) {
        if let Some(mv) = self.get_managed(tab_id) {
            hooks::extract_reader_content(&mv.webview.webview());
        }
    }

    pub fn focus_tab(&mut self, tab_id: &str) {
        if let Some(mv) = self.get_managed_mut(tab_id) {
            mv.last_active_ms = now_millis();
            let _ = mv.webview.focus();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_link_peek(
        &mut self,
        peek_window_handle: &Win32WindowRef,
        workspace_id: &str,
        profile_name: &str,
        is_private: bool,
        url: &str,
        rect: PaneRect,
        policy: SiteShieldsPolicy,
    ) -> Result<(), String> {
        self.close_peek();

        let peek_id = format!("__peek_{}", aether_browser::store::new_id());
        let mut mv = self.build_managed_webview(
            peek_window_handle,
            &peek_id,
            workspace_id,
            profile_name,
            is_private,
            is_private,
            url,
            rect,
            policy,
            true,
        )?;
        let _ = mv.webview.set_bounds(pane_to_wry_rect(rect));
        let _ = mv.webview.set_visible(true);
        mv.visible = true;
        mv.last_bounds = Some(rect);
        self.peek_webview = Some(mv);
        Ok(())
    }

    pub fn resize_peek(&mut self, rect: PaneRect) {
        if let Some(peek) = &mut self.peek_webview
            && peek.last_bounds != Some(rect)
            && rect.width > 0
            && rect.height > 0
        {
            let _ = peek.webview.set_bounds(pane_to_wry_rect(rect));
            peek.last_bounds = Some(rect);
        }
    }

    pub fn close_peek(&mut self) {
        if let Some(mut peek) = self.peek_webview.take() {
            peek.find.cleanup();
            let _ = peek.webview.set_visible(false);
            let _ = unsafe { peek.webview.controller().Close() };
            drop(peek);
        }
    }

    pub fn sync_layout(&mut self, main_window_handle: &Win32WindowRef, slots: &[PaneSlot]) {
        let mut visible_web_tabs: HashSet<&str> = HashSet::with_capacity(slots.len());
        for slot in slots {
            if slot.is_web_content && slot.rect.width > 0 && slot.rect.height > 0 {
                visible_web_tabs.insert(slot.tab_id.as_str());
            }
        }

        for (id, mv) in &mut self.tabs {
            if !visible_web_tabs.contains(id.as_str()) && mv.visible {
                let _ = mv.webview.set_visible(false);
                mv.visible = false;
            }
        }

        let now = now_millis();
        for slot in slots {
            if !slot.is_web_content || slot.rect.width <= 0 || slot.rect.height <= 0 {
                continue;
            }

            if !self.tabs.contains_key(&slot.tab_id) {
                let meta = self.tab_meta.get(&slot.tab_id).cloned().unwrap_or_else(|| {
                    TabWebMetadata {
                        workspace_id: "default".to_string(),
                        profile_name: "default".to_string(),
                        is_private: false,
                        is_shred: false,
                        url: String::new(),
                        policy: SiteShieldsPolicy::default(),
                    }
                });
                if parse_internal_route(&meta.url).is_some() {
                    continue;
                }
                if let Err(err) = self.ensure_tab_webview(
                    main_window_handle,
                    &slot.tab_id,
                    &meta.workspace_id,
                    &meta.profile_name,
                    meta.is_private,
                    meta.is_shred,
                    &meta.url,
                    slot.rect,
                    meta.policy,
                ) {
                    diag_error(&format!(
                        "sync_layout failed creating webview tab={}: {err}",
                        slot.tab_id
                    ));
                    continue;
                }
            }

            if let Some(mv) = self.tabs.get_mut(&slot.tab_id) {
                if mv.suspended {
                    let _ = hooks::resume(&mv.webview);
                    mv.suspended = false;
                }
                if mv.last_bounds != Some(slot.rect) {
                    if let Err(err) = mv.webview.set_bounds(pane_to_wry_rect(slot.rect)) {
                        diag_log(&format!("set_bounds failed tab={}: {err}", slot.tab_id));
                    } else {
                        mv.last_bounds = Some(slot.rect);
                    }
                }
                if !mv.visible {
                    let _ = mv.webview.set_visible(true);
                    mv.visible = true;
                }
                mv.last_active_ms = now;
            }
        }
    }

    pub fn hibernate_idle_tabs(
        &mut self,
        now_ms: u64,
        timeout_ms: u64,
        visible_tab_ids: &[String],
    ) -> Vec<String> {
        if timeout_ms == 0 {
            return Vec::new();
        }
        let visible_set: HashSet<&str> = visible_tab_ids.iter().map(String::as_str).collect();
        let mut suspended_ids = Vec::new();

        for (tab_id, mv) in &mut self.tabs {
            if mv.suspended || visible_set.contains(tab_id.as_str()) {
                continue;
            }
            if now_ms.saturating_sub(mv.last_active_ms) >= timeout_ms {
                let id_for_log = tab_id.clone();
                hooks::try_suspend(&mv.webview, move |ok| {
                    diag_log(&format!("hibernated tab={id_for_log} ok={ok}"));
                });
                mv.suspended = true;
                suspended_ids.push(tab_id.clone());
            }
        }

        suspended_ids
    }

    pub fn enforce_memory_limits(
        &mut self,
        max_active: usize,
        visible_tab_ids: &[String],
        pinned_tab_ids: &[String],
    ) -> Vec<String> {
        let cap = max_active.max(1);
        if self.tabs.len() <= cap {
            return Vec::new();
        }
        let visible_set: HashSet<&str> = visible_tab_ids.iter().map(String::as_str).collect();
        let pinned_set: HashSet<&str> = pinned_tab_ids.iter().map(String::as_str).collect();

        let mut candidates: Vec<(String, u64)> = self
            .tabs
            .iter()
            .filter(|(id, mv)| {
                !visible_set.contains(id.as_str())
                    && !pinned_set.contains(id.as_str())
                    && !mv.ctx.is_shred
            })
            .map(|(id, mv)| (id.clone(), mv.last_active_ms))
            .collect();
        candidates.sort_by_key(|(_, ts)| *ts);

        let excess = self.tabs.len().saturating_sub(cap);
        let mut discarded = Vec::new();
        for (id, _) in candidates.into_iter().take(excess) {
            if self.discard_tab_webview(&id) {
                discarded.push(id);
            }
        }
        discarded
    }

    pub fn reclaim_memory_now(&mut self, visible_tab_ids: &[String]) -> Vec<String> {
        let visible_set: HashSet<&str> = visible_tab_ids.iter().map(String::as_str).collect();
        for (id, mv) in &self.tabs {
            let _ = mv.webview.set_memory_usage_level(wry::MemoryUsageLevel::Low);
            if !visible_set.contains(id.as_str()) && mv.ctx.is_shred {
                hooks::try_suspend(&mv.webview, |_| {});
            }
        }

        let candidates: Vec<String> = self
            .tabs
            .iter()
            .filter(|(id, mv)| !visible_set.contains(id.as_str()) && !mv.ctx.is_shred)
            .map(|(id, _)| id.clone())
            .collect();

        let mut discarded = Vec::new();
        for id in candidates {
            if self.discard_tab_webview(&id) {
                discarded.push(id);
            }
        }
        discarded
    }

    pub fn sample_memory_stats(&self) -> MemoryStats {
        let host_pid = unsafe { GetCurrentProcessId() };
        let mut wv_pids = HashSet::new();
        for mv in self.tabs.values() {
            for pid in extract_environment_pids(&mv.webview.environment()) {
                if pid != host_pid {
                    wv_pids.insert(pid);
                }
            }
        }
        if let Some(peek) = &self.peek_webview {
            for pid in extract_environment_pids(&peek.webview.environment()) {
                if pid != host_pid {
                    wv_pids.insert(pid);
                }
            }
        }

        let host_bytes = query_process_private_bytes(host_pid);
        let mut wv_bytes = 0u64;
        for &pid in &wv_pids {
            wv_bytes = wv_bytes.saturating_add(query_process_private_bytes(pid));
        }
        let host_mb = (host_bytes / (1024 * 1024)) as u32;
        let webview_mb = (wv_bytes / (1024 * 1024)) as u32;
        MemoryStats {
            total_mb: host_mb.saturating_add(webview_mb),
            host_mb,
            webview_mb,
            process_count: 1 + wv_pids.len(),
            live_webviews: self.tabs.len(),
        }
    }

    pub fn pause_download(&self, id: &str) -> bool {
        self.segmented_downloads.pause(id) || self.downloads.pause(id)
    }

    pub fn resume_download(&self, id: &str) -> bool {
        self.segmented_downloads.resume(id) || self.downloads.resume(id)
    }

    pub fn cancel_download(&self, id: &str) -> bool {
        self.segmented_downloads.cancel(id) || self.downloads.cancel(id)
    }

    pub fn open_download_file(&self, path: &Path) -> bool {
        DownloadRegistry::open_file(path)
    }

    pub fn reveal_download_in_folder(&self, path: &Path) -> bool {
        DownloadRegistry::reveal_in_folder(path)
    }

    pub fn shutdown(&mut self) {
        self.close_peek();
        self.segmented_downloads.cancel_all();

        let mut eph_pids_by_key: HashMap<String, Vec<u32>> = HashMap::new();
        let all_tabs: Vec<(String, ManagedWebView)> = self.tabs.drain().collect();
        for (id, mut mv) in all_tabs {
            let tab_pids = extract_environment_pids(&mv.webview.environment());
            let tab_key = format!("tab:{id}");
            if self.ephemeral_dirs.contains_key(&tab_key) {
                eph_pids_by_key.entry(tab_key).or_default().extend(tab_pids);
            } else {
                let ws_key = format!("ws:{}", mv.workspace_id);
                if self.ephemeral_dirs.contains_key(&ws_key) {
                    eph_pids_by_key.entry(ws_key).or_default().extend(tab_pids);
                }
            }
            mv.find.cleanup();
            let _ = mv.webview.set_visible(false);
            let _ = unsafe { mv.webview.controller().Close() };
            drop(mv);
        }

        self.tab_meta.clear();
        self.downloads.clear();
        self.contexts.clear();

        let pending_pairs: Vec<(PathBuf, Vec<u32>)> = self
            .ephemeral_dirs
            .drain()
            .map(|(key, dir_name)| {
                let path = self.data_dir.join("profiles").join(dir_name);
                let pids = eph_pids_by_key.remove(&key).unwrap_or_default();
                (path, pids)
            })
            .filter(|(p, _)| p.exists())
            .collect();

        for (path, pids) in pending_pairs {
            if !cleanup_shred_dir_blocking(&path, &pids, 4, 50) {
                diag_log(&format!("deferred shred cleanup on exit {}", path.display()));
            } else {
                diag_log(&format!("shredded profile on exit {}", path.display()));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_managed_webview(
        &mut self,
        window: &Win32WindowRef,
        tab_id: &str,
        workspace_id: &str,
        profile_name: &str,
        is_private: bool,
        is_shred: bool,
        initial_url: &str,
        rect: PaneRect,
        policy: SiteShieldsPolicy,
        visible: bool,
    ) -> Result<ManagedWebView, String> {
        let context_key =
            self.context_key_for_tab(tab_id, workspace_id, profile_name, is_private, is_shred);
        if !self.contexts.contains_key(&context_key) {
            let dir = self.data_dir.join("profiles").join(&context_key);
            let _ = fs::create_dir_all(&dir);
            self.contexts
                .insert(context_key.clone(), WebContext::new(Some(dir)));
        }

        let wv_profile = if is_shred || is_private {
            format!("shred_{}", aether_browser::store::new_id())
        } else {
            BrowserStore::sanitize_profile_name(profile_name)
        };

        let ipc_tab_id = tab_id.to_string();
        let ipc_ws_id = workspace_id.to_string();
        let ipc_tx = self.event_tx.clone();
        let theme = if self.theme_dark {
            Theme::Dark
        } else {
            Theme::Light
        };
        let bg = backdrop_rgba(self.theme_dark);
        let browser_args = self.build_additional_browser_args();

        let web_context = self
            .contexts
            .get_mut(&context_key)
            .ok_or_else(|| "missing WebContext".to_string())?;

        let webview = WebViewBuilder::new_with_web_context(web_context)
            .with_id(tab_id)
            .with_visible(visible)
            .with_bounds(pane_to_wry_rect(rect))
            .with_theme(theme)
            .with_background_color(bg)
            .with_profile_name(&wv_profile)
            .with_incognito(is_shred || is_private)
            .with_browser_accelerator_keys(false)
            .with_additional_browser_args(browser_args)
            .with_clipboard(true)
            .with_devtools(true)
            .with_initialization_script(hooks::link_peek_init_script())
            .with_ipc_handler(move |req| {
                hooks::handle_ipc_message(&ipc_tab_id, &ipc_ws_id, req.body(), &ipc_tx);
            })
            .build_as_child(window)
            .map_err(|e| format!("WebView2 build_as_child failed: {e}"))?;

        if self.low_memory_mode && !visible {
            let _ = webview.set_memory_usage_level(wry::MemoryUsageLevel::Low);
        }

        let ctx = TabHookContext::new(
            tab_id.to_string(),
            workspace_id.to_string(),
            is_shred || is_private,
            initial_url.to_string(),
            policy,
            Arc::clone(&self.shields),
            Arc::clone(&self.downloads_dir),
            Arc::clone(&self.download_cfg),
            Some(self.segmented_downloads.clone()),
        );

        let core_wv = webview.webview();
        let controller = webview.controller();
        let env = webview.environment();
        if let Err(err) =
            hooks::attach_hooks(&core_wv, &controller, &env, &ctx, &self.downloads, &self.event_tx)
        {
            diag_error(&format!("attach_hooks failed tab={tab_id}: {err}"));
        }

        if !initial_url.trim().is_empty()
            && parse_internal_route(initial_url).is_none()
            && let Err(err) = webview.load_url(initial_url)
        {
            diag_error(&format!(
                "initial load_url failed tab={tab_id} url={initial_url}: {err}"
            ));
        }

        Ok(ManagedWebView {
            workspace_id: workspace_id.to_string(),
            webview,
            ctx,
            find: FindController::default(),
            visible,
            suspended: false,
            last_active_ms: now_millis(),
            last_bounds: Some(rect),
        })
    }

    fn get_managed(&self, tab_id: &str) -> Option<&ManagedWebView> {
        if let Some(mv) = self.tabs.get(tab_id) {
            return Some(mv);
        }
        self.peek_webview
            .as_ref()
            .filter(|peek| peek.ctx.tab_id == tab_id)
    }

    fn get_managed_mut(&mut self, tab_id: &str) -> Option<&mut ManagedWebView> {
        if let Some(mv) = self.tabs.get_mut(tab_id) {
            return Some(mv);
        }
        self.peek_webview
            .as_mut()
            .filter(|peek| peek.ctx.tab_id == tab_id)
    }

    fn context_key_for_tab(
        &mut self,
        tab_id: &str,
        workspace_id: &str,
        profile_name: &str,
        is_private: bool,
        is_shred: bool,
    ) -> String {
        if is_shred {
            let key = format!("tab:{tab_id}");
            return self
                .ephemeral_dirs
                .entry(key)
                .or_insert_with(|| format!("_shred_{}", aether_browser::store::new_id()))
                .clone();
        }
        if is_private {
            let key = format!("ws:{workspace_id}");
            return self
                .ephemeral_dirs
                .entry(key)
                .or_insert_with(|| format!("_ephemeral_{}", aether_browser::store::new_id()))
                .clone();
        }
        let raw = if profile_name.trim().is_empty() {
            workspace_id
        } else {
            profile_name
        };
        let sanitized = BrowserStore::sanitize_profile_name(raw);
        if self.net_epoch == 0 {
            sanitized
        } else {
            format!("{sanitized}_n{}", self.net_epoch)
        }
    }
}

fn query_process_private_bytes(pid: u32) -> u64 {
    let Ok(handle) =
        (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid) })
            .or_else(|_| unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return 0;
    };
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessMemoryInfo(
            handle,
            (&raw mut pmc).cast(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok {
        let bytes = if pmc.PrivateUsage > 0 {
            pmc.PrivateUsage
        } else {
            pmc.WorkingSetSize
        };
        bytes as u64
    } else {
        0
    }
}

impl Drop for WebViewManager {
    fn drop(&mut self) {
        if !self.tabs.is_empty() || self.peek_webview.is_some() {
            self.shutdown();
        }
    }
}

fn pane_to_wry_rect(rect: PaneRect) -> Rect {
    Rect {
        position: PhysicalPosition::new(rect.x, rect.y).into(),
        size: PhysicalSize::new(rect.width.max(1), rect.height.max(1)).into(),
    }
}

fn backdrop_rgba(dark: bool) -> (u8, u8, u8, u8) {
    if dark {
        (22, 22, 24, 255)
    } else {
        (245, 245, 247, 255)
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
