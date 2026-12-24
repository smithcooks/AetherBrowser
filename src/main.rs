#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hooks;
mod ui;
mod webview;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aether_browser::layout::{
    ChromeMetrics, ChromeVisibility, PaneRect, compute_popup_position, compute_split_panes,
    compute_viewport_rect,
};
use aether_browser::shields::{FilterListSpec, ShieldsEngine, ThreatVerdict};
use aether_browser::store::{
    BrowserStore, DownloadStatus, SiteOverride, TabState, Workspace, new_id, resolve_data_dir,
};
use aether_browser::util::{
    InternalRoute, OmniboxIntent, extract_etld_plus_one, internal_route_url, parse_internal_route,
    resolve_omnibox_input,
};
use iced::futures::Stream;
use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::operation;
use iced::window::settings::PlatformSpecific;
use iced::window::settings::platform::CornerPreference;
use iced::{Element, Point, Size, Subscription, Task, Theme, event, stream, time, window};
use lucide_icons::LUCIDE_FONT_BYTES;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, SPI_GETWORKAREA,
    SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowLongPtrW, ShowWindow,
    SystemParametersInfoW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::hooks::{BrowserShortcut, DownloadRegistry, WebViewEvent, diag_error, diag_log};
use crate::ui::chrome::{
    ChromeEvent, ChromeViewState, FIND_INPUT_ID, OMNIBOX_INPUT_ID, view_main_window,
};
use crate::ui::pages::{PageEvent, PageViewState};
use crate::ui::popups::{
    BuiltinAction, COMMAND_PALETTE_INPUT_ID, CommandPaletteAction, CommandPaletteItem,
    LINK_PEEK_HEADER_HEIGHT, OmniboxSuggestion, OmniboxSuggestionAction, PopupEvent, PopupKind,
    PopupViewState, compute_command_palette_items, compute_omnibox_suggestions,
    popup_window_settings, view_popup,
};
use crate::ui::theme;
use crate::webview::{
    MemoryStats, PaneSlot, WebViewManager, Win32WindowRef, apply_win11_glass_window,
};

struct BootResources {
    data_dir: PathBuf,
    store: BrowserStore,
    shields: Arc<ShieldsEngine>,
    event_tx: UnboundedSender<WebViewEvent>,
}

static BOOT_RESOURCES: OnceLock<Mutex<Option<BootResources>>> = OnceLock::new();
static WEBVIEW_EVENT_RX: OnceLock<Mutex<Option<UnboundedReceiver<WebViewEvent>>>> = OnceLock::new();

#[derive(Clone)]
struct RefreshedEngine(Arc<adblock::Engine>);

impl std::fmt::Debug for RefreshedEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RefreshedEngine").finish()
    }
}

#[derive(Debug, Clone)]
enum Message {
    MainWindowHandleReady(window::Id, u64),
    PopupWindowHandleReady(window::Id, u64),
    MainWindowMaximized(bool),
    WindowEvent(window::Id, window::Event),
    CloseRequested(window::Id),
    Chrome(ChromeEvent),
    Popup(PopupEvent),
    WebView(WebViewEvent),
    Shortcut(BrowserShortcut),
    MenuNavigate(i32),
    FilterRefreshFinished(Result<RefreshedEngine, String>),
    PeriodicTick,
}

struct ActivePopup {
    id: window::Id,
    kind: PopupKind,
    hwnd: Option<Win32WindowRef>,
    size: Size,
    scale_factor: f32,
    has_received_focus: bool,
}

struct BrowserApp {
    main_window_id: window::Id,
    main_hwnd: Option<Win32WindowRef>,
    main_pos: Point,
    main_size: Size,
    scale_factor: f32,
    is_maximized: bool,
    fullscreen: bool,
    sidebar_hovered: bool,
    show_find_bar: bool,
    find_query: String,
    find_active_index: i32,
    find_match_count: i32,
    find_case_sensitive: bool,
    omnibox_text: String,
    is_loading: bool,
    newtab_query: String,
    custom_filter_input: String,
    history_query: String,
    bookmarks_query: String,
    new_bookmark_title: String,
    new_bookmark_url: String,
    filter_refresh_in_progress: bool,
    filter_status_message: Option<String>,
    active_popup: Option<ActivePopup>,
    omnibox_suggestions: Vec<OmniboxSuggestion>,
    omnibox_selected: usize,
    palette_query: String,
    palette_items: Vec<CommandPaletteItem>,
    palette_selected: usize,
    store: BrowserStore,
    store_dirty: bool,
    shields: Arc<ShieldsEngine>,
    webview_manager: WebViewManager,
    metrics: ChromeMetrics,
    memory_stats: MemoryStats,
    proxy_port_input: String,
    network_restart_needed: bool,
    active_threats: HashMap<String, (String, ThreatVerdict)>,
    shutting_down: bool,
    boot_started_at: Instant,
    first_chrome_logged: Cell<bool>,
}

impl BrowserApp {
    fn boot() -> (Self, Task<Message>) {
        let boot_started_at = Instant::now();
        let res = BOOT_RESOURCES
            .get()
            .and_then(|m| m.lock().ok().and_then(|mut g| g.take()))
            .unwrap_or_else(|| {
                let data_dir = resolve_data_dir();
                let store = BrowserStore::load(data_dir.clone());
                let shields = Arc::new(ShieldsEngine::load_or_init(
                    &data_dir,
                    &store.settings.filter_lists,
                    &store.settings.custom_filters,
                ));
                let (event_tx, event_rx) = unbounded_channel();
                let _ = WEBVIEW_EVENT_RX.set(Mutex::new(Some(event_rx)));
                BootResources {
                    data_dir,
                    store,
                    shields,
                    event_tx,
                }
            });

        let initial_size = initial_window_size();
        let settings = window::Settings {
            size: initial_size,
            min_size: Some(Size::new(720.0, 480.0)),
            position: window::Position::Centered,
            decorations: false,
            exit_on_close_request: false,
            platform_specific: PlatformSpecific {
                corner_preference: CornerPreference::Round,
                ..Default::default()
            },
            ..Default::default()
        };

        let (main_id, open_task) = window::open(settings);

        let mut webview_manager = WebViewManager::new(
            res.data_dir.clone(),
            Arc::clone(&res.shields),
            res.event_tx,
            res.store.settings.downloads_dir.clone(),
            res.store.settings.theme_dark,
        );
        webview_manager.apply_runtime_settings(&res.store.settings);

        for tab in &res.store.session.tabs {
            if let Some(ws) = res
                .store
                .session
                .workspaces
                .iter()
                .find(|w| w.id == tab.workspace_id)
            {
                let site = extract_etld_plus_one(&tab.url).unwrap_or_default();
                let policy = res.store.policy_for_site(&site);
                webview_manager.register_tab(
                    &tab.id,
                    &ws.id,
                    &ws.profile_name,
                    ws.is_private,
                    tab.is_shred || ws.is_private,
                    &tab.url,
                    policy,
                );
            }
        }

        let initial_omnibox = res
            .store
            .session
            .workspaces
            .iter()
            .find(|w| w.id == res.store.session.active_workspace_id)
            .and_then(|w| w.active_tab_id.as_ref())
            .and_then(|tid| res.store.session.tabs.iter().find(|t| &t.id == tid))
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "aether://newtab".to_string());

        let lists = res.store.settings.filter_lists.clone();
        let custom_rules = res.store.settings.custom_filters.clone();

            let memory_stats = webview_manager.sample_memory_stats();
            let proxy_port_input = res.store.settings.proxy_port.to_string();
            let app = Self {
            main_window_id: main_id,
            main_hwnd: None,
            main_pos: Point::new(80.0, 60.0),
            main_size: initial_size,
            scale_factor: 1.0,
            is_maximized: false,
            fullscreen: false,
            sidebar_hovered: false,
            show_find_bar: false,
            find_query: String::new(),
            find_active_index: 0,
            find_match_count: 0,
            find_case_sensitive: false,
            omnibox_text: initial_omnibox,
            is_loading: false,
            newtab_query: String::new(),
            custom_filter_input: String::new(),
            history_query: String::new(),
            bookmarks_query: String::new(),
            new_bookmark_title: String::new(),
            new_bookmark_url: String::new(),
            filter_refresh_in_progress: true,
            filter_status_message: None,
            active_popup: None,
            omnibox_suggestions: Vec::new(),
            omnibox_selected: 0,
            palette_query: String::new(),
            palette_items: Vec::new(),
            palette_selected: 0,
            store: res.store,
            store_dirty: false,
            shields: res.shields,
            webview_manager,
            metrics: ChromeMetrics::default(),
            memory_stats,
            proxy_port_input,
            network_restart_needed: false,
            active_threats: HashMap::new(),
            shutting_down: false,
            boot_started_at,
            first_chrome_logged: Cell::new(false),
        };

        let handle_task = open_task.then(|id| {
            window::raw_id::<Message>(id).map(move |raw| Message::MainWindowHandleReady(id, raw))
        });
        let refresh_task = spawn_filter_refresh_task(res.data_dir, lists, custom_rules);

        (app, Task::batch([handle_task, refresh_task]))
    }

    fn title(&self, id: window::Id) -> String {
        if id == self.main_window_id {
            if let Some(tab) = self.active_tab()
                && !tab.title.trim().is_empty()
            {
                return format!("{} - AetherBrowser", tab.title);
            }
            return "AetherBrowser".to_string();
        }
        if let Some(popup) = &self.active_popup
            && popup.id == id
        {
            return popup.kind.title().to_string();
        }
        "AetherBrowser".to_string()
    }

    fn theme(&self, _id: window::Id) -> Theme {
        theme::iced_theme(self.store.settings.theme_dark)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            window::events().map(|(id, ev)| Message::WindowEvent(id, ev)),
            window::close_requests().map(Message::CloseRequested),
            event::listen_with(filter_runtime_keyboard),
            Subscription::run(webview_event_stream).map(Message::WebView),
            time::every(Duration::from_secs(3)).map(|_| Message::PeriodicTick),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::MainWindowHandleReady(id, raw) => {
                if id == self.main_window_id {
                    apply_win11_glass_window(raw, self.store.settings.theme_dark, false);
                    self.main_hwnd = std::num::NonZeroIsize::new(raw as isize).map(Win32WindowRef::new);
                    self.refresh_win32_dpi();
                    self.sync_webviews();
                    if let Some(hwnd) = self.main_hwnd {
                        diag_log(&format!("MainWindowHandleReady hwnd={}", hwnd.raw_hwnd()));
                    }
                }
                Task::none()
            }
            Message::PopupWindowHandleReady(id, raw) => {
                let Some(popup) = &mut self.active_popup else {
                    return window::close(id);
                };
                if popup.id != id {
                    return window::close(id);
                }
                let use_acrylic = !matches!(popup.kind, PopupKind::LinkPeek { .. });
                apply_win11_glass_window(raw, self.store.settings.theme_dark, use_acrylic);
                popup.hwnd = Win32WindowRef::from_raw(raw);
                if let Some(hwnd_ref) = popup.hwnd {
                    match &popup.kind {
                        PopupKind::OmniboxAutocomplete => {
                            make_window_non_activating(hwnd_ref.as_hwnd());
                            return Task::batch([
                                window::gain_focus(self.main_window_id),
                                operation::focus(OMNIBOX_INPUT_ID),
                            ]);
                        }
                        PopupKind::LinkPeek { url } => {
                            let url = url.clone();
                            let scale = query_hwnd_scale(hwnd_ref.as_hwnd(), self.scale_factor);
                            popup.scale_factor = scale;
                            let rect = peek_webview_rect(popup.size, scale);
                            let ws = self.active_workspace().cloned().unwrap_or_default();
                            let site = extract_etld_plus_one(&url).unwrap_or_default();
                            let policy = self.store.policy_for_site(&site);
                            if let Err(err) = self.webview_manager.open_link_peek(
                                &hwnd_ref,
                                &ws.id,
                                &ws.profile_name,
                                ws.is_private,
                                &url,
                                rect,
                                policy,
                            ) {
                                diag_error(&format!("open_link_peek failed: {err}"));
                            }
                        }
                        _ => {}
                    }
                }
                Task::none()
            }
            Message::MainWindowMaximized(maximized) => {
                self.is_maximized = maximized;
                Task::none()
            }
            Message::WindowEvent(id, ev) => self.handle_window_event(id, ev),
            Message::CloseRequested(id) => {
                if id == self.main_window_id {
                    self.shutdown_and_exit()
                } else {
                    self.close_active_popup()
                }
            }
            Message::Chrome(ev) => self.handle_chrome_event(ev),
            Message::Popup(ev) => self.handle_popup_event(ev),
            Message::WebView(ev) => self.handle_webview_event(ev),
            Message::Shortcut(sc) => self.handle_shortcut(sc),
            Message::MenuNavigate(delta) => {
                self.handle_menu_navigate(delta);
                Task::none()
            }
            Message::FilterRefreshFinished(result) => {
                self.filter_refresh_in_progress = false;
                match result {
                    Ok(RefreshedEngine(engine)) => {
                        self.shields.swap_engine(engine);
                        self.filter_status_message = Some("Filter lists updated".to_string());
                        diag_log("Shields filter lists refreshed and swapped");
                    }
                    Err(err) => {
                        self.filter_status_message = Some(format!("Using cached/bootstrap lists ({err})"));
                        diag_log(&format!("Shields filter list refresh fallback: {err}"));
                    }
                }
                Task::none()
            }
            Message::PeriodicTick => {
                self.webview_manager
                    .set_downloads_dir(self.store.settings.downloads_dir.clone());
                if self.store_dirty {
                    if let Err(err) = self.store.save_all() {
                        diag_error(&format!("periodic save_all failed: {err}"));
                    } else {
                        self.store_dirty = false;
                    }
                }
                let visible_ids: Vec<String> = self
                    .visible_pane_tabs()
                    .into_iter()
                    .map(|t| t.id.clone())
                    .collect();
                let pinned_ids: Vec<String> = self
                    .store
                    .session
                    .tabs
                    .iter()
                    .filter(|t| t.pinned)
                    .map(|t| t.id.clone())
                    .collect();

                let evicted = self.webview_manager.enforce_memory_limits(
                    self.store.settings.max_active_webviews as usize,
                    &visible_ids,
                    &pinned_ids,
                );
                if !evicted.is_empty() {
                    for tab in &mut self.store.session.tabs {
                        if evicted.contains(&tab.id) {
                            tab.discarded = true;
                        }
                    }
                }

                let timeout_secs = self.store.settings.hibernation_timeout_secs;
                if timeout_secs > 0 {
                    let now = now_millis();
                    let timeout_ms = timeout_secs.saturating_mul(1000);
                    let suspended = self.webview_manager.hibernate_idle_tabs(
                        now,
                        timeout_ms,
                        &visible_ids,
                    );
                    if !suspended.is_empty() {
                        for tab in &mut self.store.session.tabs {
                            if suspended.contains(&tab.id) {
                                tab.suspended = true;
                            }
                        }
                        self.store_dirty = true;
                    }
                    if self.store.settings.discard_inactive_tabs {
                        let discard_after = timeout_ms.saturating_mul(2);
                        let to_discard: Vec<String> = self
                            .store
                            .session
                            .tabs
                            .iter()
                            .filter(|t| {
                                t.suspended
                                    && !t.discarded
                                    && !t.pinned
                                    && !t.is_shred
                                    && !visible_ids.contains(&t.id)
                                    && now.saturating_sub(t.last_active_ms) >= discard_after
                            })
                            .map(|t| t.id.clone())
                            .collect();
                        for id in to_discard {
                            if self.webview_manager.discard_tab_webview(&id)
                                && let Some(tab) =
                                    self.store.session.tabs.iter_mut().find(|t| t.id == id)
                            {
                                tab.discarded = true;
                            }
                        }
                    }
                }

                self.memory_stats = self.webview_manager.sample_memory_stats();
                Task::none()
            }
        }
    }

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if let Some(popup) = &self.active_popup
            && popup.id == id
        {
            let active_url = self.active_tab().map_or("", |t| t.url.as_str());
            let site = extract_etld_plus_one(active_url).unwrap_or_default();
            let policy = self.store.policy_for_site(&site);
            let has_override = !site.is_empty()
                && self
                    .store
                    .overrides
                    .iter()
                    .any(|o| o.site.eq_ignore_ascii_case(&site));
            let tab_blocked = self.active_tab().map_or(0, |t| t.blocked_count);

            let state = PopupViewState {
                dark: self.store.settings.theme_dark,
                kind: &popup.kind,
                omnibox_suggestions: &self.omnibox_suggestions,
                omnibox_selected: self.omnibox_selected,
                palette_query: &self.palette_query,
                palette_items: &self.palette_items,
                palette_selected: self.palette_selected,
                active_url,
                site_policy: policy,
                has_site_override: has_override,
                tab_blocked_count: tab_blocked,
                stats: &self.store.stats,
                downloads: &self.store.downloads,
            };
            return view_popup(&state).map(Message::Popup);
        }

        let ws_tabs = self.workspace_tabs(&self.store.session.active_workspace_id);
        let active_tab = self.active_tab();
        let pane_tabs = self.visible_pane_tabs();
        let active_tab_id = active_tab.map(|t| t.id.as_str()).unwrap_or("");
        let active_url = active_tab.map_or("", |t| t.url.as_str());
        let site = extract_etld_plus_one(active_url).unwrap_or_default();
        let site_policy = self.store.policy_for_site(&site);

        let active_downloads_count = self
            .store
            .downloads
            .iter()
            .filter(|d| matches!(d.status, DownloadStatus::InProgress | DownloadStatus::Paused))
            .count();

        let active_threat = active_tab
            .as_ref()
            .and_then(|t| self.active_threats.get(&t.id));
        let shred_tab_active = active_tab.is_some_and(|t| t.is_shred);

        let vis = self.chrome_visibility();
        let state = ChromeViewState {
            dark: self.store.settings.theme_dark,
            is_maximized: self.is_maximized,
            fullscreen: self.fullscreen,
            metrics: self.metrics,
            visibility: vis,
            workspaces: &self.store.session.workspaces,
            active_workspace_id: &self.store.session.active_workspace_id,
            workspace_tabs: ws_tabs,
            active_tab,
            pane_tabs,
            can_go_back: self.webview_manager.can_go_back(active_tab_id),
            can_go_forward: self.webview_manager.can_go_forward(active_tab_id),
            is_loading: self.is_loading,
            is_bookmarked: self.store.is_bookmarked(active_url),
            omnibox_text: &self.omnibox_text,
            site_shields_mode: site_policy.mode,
            active_downloads_count,
            memory_mb: self.memory_stats.total_mb,
            bookmarks: &self.store.bookmarks,
            find_query: &self.find_query,
            find_active_index: self.find_active_index,
            find_match_count: self.find_match_count,
            find_case_sensitive: self.find_case_sensitive,
            page_state: PageViewState {
                dark: self.store.settings.theme_dark,
                newtab_query: &self.newtab_query,
                active_workspace_id: &self.store.session.active_workspace_id,
                workspaces: &self.store.session.workspaces,
                settings: Cow::Borrowed(&self.store.settings),
                stats: Cow::Borrowed(&self.store.stats),
                custom_filter_input: &self.custom_filter_input,
                filter_refresh_in_progress: self.filter_refresh_in_progress,
                filter_status_message: self.filter_status_message.as_deref(),
                history: &self.store.history,
                history_query: &self.history_query,
                bookmarks: &self.store.bookmarks,
                bookmarks_query: &self.bookmarks_query,
                new_bookmark_title: &self.new_bookmark_title,
                new_bookmark_url: &self.new_bookmark_url,
                downloads: &self.store.downloads,
                memory_mb: self.memory_stats.total_mb,
                memory_processes: self.memory_stats.process_count,
                live_webviews: self.memory_stats.live_webviews,
                custom_doh_input: self.store.settings.custom_doh_url.as_deref().unwrap_or(""),
                proxy_host_input: &self.store.settings.proxy_host,
                proxy_port_input: &self.proxy_port_input,
                network_restart_needed: self.network_restart_needed,
                shred_tab_active,
                active_threat,
            },
        };

        if !self.first_chrome_logged.get() {
            self.first_chrome_logged.set(true);
            let elapsed_ms = self.boot_started_at.elapsed().as_secs_f64() * 1000.0;
            diag_log(&format!(
                "FirstChromeView rendered elapsed_ms={elapsed_ms:.2}"
            ));
        }

        view_main_window(&state).map(Message::Chrome)
    }

    fn handle_window_event(&mut self, id: window::Id, ev: window::Event) -> Task<Message> {
        if id == self.main_window_id {
            match ev {
                window::Event::Opened { position, size } => {
                    if let Some(pos) = position {
                        self.main_pos = pos;
                    }
                    self.main_size = size;
                    self.refresh_win32_dpi();
                    self.sync_webviews();
                }
                window::Event::Moved(pos) => {
                    self.main_pos = pos;
                    let should_close = self
                        .active_popup
                        .as_ref()
                        .is_some_and(|p| !matches!(p.kind, PopupKind::LinkPeek { .. }));
                    if should_close {
                        return self.close_active_popup();
                    }
                }
                window::Event::Resized(size) => {
                    self.main_size = size;
                    self.refresh_win32_dpi();
                    self.sync_webviews();
                    let close_task = if self
                        .active_popup
                        .as_ref()
                        .is_some_and(|p| !matches!(p.kind, PopupKind::LinkPeek { .. }))
                    {
                        self.close_active_popup()
                    } else {
                        Task::none()
                    };
                    let max_task = window::is_maximized(self.main_window_id)
                        .map(Message::MainWindowMaximized);
                    return Task::batch([close_task, max_task]);
                }
                window::Event::Rescaled(sf) => {
                    self.scale_factor = sf.max(0.5);
                    self.sync_webviews();
                }
                _ => {}
            }
            return Task::none();
        }

        if let Some(popup) = &mut self.active_popup
            && popup.id == id
        {
            match ev {
                window::Event::Focused => {
                    popup.has_received_focus = true;
                }
                window::Event::Resized(size) => {
                    popup.size = size;
                    if matches!(popup.kind, PopupKind::LinkPeek { .. }) {
                        if let Some(hwnd_ref) = popup.hwnd {
                            popup.scale_factor =
                                query_hwnd_scale(hwnd_ref.as_hwnd(), self.scale_factor);
                        }
                        let rect = peek_webview_rect(popup.size, popup.scale_factor);
                        self.webview_manager.resize_peek(rect);
                    }
                }
                window::Event::Rescaled(sf) => {
                    popup.scale_factor = sf.max(0.5);
                    if matches!(popup.kind, PopupKind::LinkPeek { .. }) {
                        let rect = peek_webview_rect(popup.size, popup.scale_factor);
                        self.webview_manager.resize_peek(rect);
                    }
                }
                window::Event::Unfocused => {
                    if matches!(popup.kind, PopupKind::LinkPeek { .. }) && popup.has_received_focus
                    {
                        if let Some(hwnd_ref) = popup.hwnd {
                            let fg = unsafe { GetForegroundWindow() };
                            if fg != hwnd_ref.as_hwnd() {
                                return self.close_active_popup();
                            }
                        }
                    } else if popup.kind.auto_closes_on_unfocus() && popup.has_received_focus {
                        return self.close_active_popup();
                    }
                }
                _ => {}
            }
        }

        Task::none()
    }

    fn handle_chrome_event(&mut self, ev: ChromeEvent) -> Task<Message> {
        match ev {
            ChromeEvent::StartWindowDrag => window::drag(self.main_window_id),
            ChromeEvent::MinimizeWindow => {
                let close_pop = self.close_active_popup();
                Task::batch([close_pop, window::minimize(self.main_window_id, true)])
            }
            ChromeEvent::ToggleMaximizeWindow => {
                self.is_maximized = !self.is_maximized;
                let close_pop = self.close_active_popup();
                Task::batch([close_pop, window::toggle_maximize(self.main_window_id)])
            }
            ChromeEvent::CloseWindow => self.shutdown_and_exit(),
            ChromeEvent::SelectWorkspace(ws_id) => {
                self.select_workspace(&ws_id);
                self.close_active_popup()
            }
            ChromeEvent::CreateWorkspace { is_private } => {
                self.create_workspace(is_private);
                self.close_active_popup()
            }
            ChromeEvent::CloseWorkspace(ws_id) => {
                self.close_workspace(&ws_id);
                self.close_active_popup()
            }
            ChromeEvent::SelectTab(tab_id) => {
                self.select_tab(&tab_id);
                self.close_active_popup()
            }
            ChromeEvent::CloseTab(tab_id) => {
                self.close_tab(&tab_id);
                Task::none()
            }
            ChromeEvent::NewTab => {
                self.open_new_tab("aether://newtab", true);
                Task::batch([
                    self.close_active_popup(),
                    operation::focus(OMNIBOX_INPUT_ID),
                ])
            }
            ChromeEvent::NewShredTab => {
                self.open_shred_tab("aether://newtab", true);
                Task::batch([
                    self.close_active_popup(),
                    operation::focus(OMNIBOX_INPUT_ID),
                ])
            }
            ChromeEvent::TogglePinTab(tab_id) => {
                if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.pinned = !tab.pinned;
                    self.store_dirty = true;
                }
                Task::none()
            }
            ChromeEvent::ToggleMuteTab(tab_id) => {
                if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.muted = !tab.muted;
                    self.webview_manager.set_muted(&tab_id, tab.muted);
                    self.store_dirty = true;
                }
                Task::none()
            }
            ChromeEvent::GoBack => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.go_back(&id);
                }
                Task::none()
            }
            ChromeEvent::GoForward => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.go_forward(&id);
                }
                Task::none()
            }
            ChromeEvent::ReloadOrStop => {
                if let Some(id) = self.active_tab_id() {
                    if self.is_loading {
                        self.webview_manager.stop(&id);
                        self.is_loading = false;
                    } else {
                        self.webview_manager.reload(&id);
                    }
                }
                Task::none()
            }
            ChromeEvent::OmniboxChanged(val) => {
                self.omnibox_text = val;
                self.omnibox_selected = 0;
                self.omnibox_suggestions = compute_omnibox_suggestions(
                    &self.omnibox_text,
                    &self.store.session.tabs,
                    &self.store.bookmarks,
                    &self.store.history,
                    self.store.settings.search_engine,
                    self.store.settings.custom_search_template.as_deref(),
                );
                if self.omnibox_text.trim().is_empty() || self.omnibox_suggestions.is_empty() {
                    if matches!(
                        self.active_popup.as_ref().map(|p| &p.kind),
                        Some(PopupKind::OmniboxAutocomplete)
                    ) {
                        return self.close_active_popup();
                    }
                    return Task::none();
                }
                if !matches!(
                    self.active_popup.as_ref().map(|p| &p.kind),
                    Some(PopupKind::OmniboxAutocomplete)
                ) {
                    return self.open_popup(PopupKind::OmniboxAutocomplete);
                }
                Task::none()
            }
            ChromeEvent::OmniboxSubmitted => {
                let is_auto = matches!(
                    self.active_popup.as_ref().map(|p| &p.kind),
                    Some(PopupKind::OmniboxAutocomplete)
                );
                if is_auto
                    && self.omnibox_selected > 0
                    && let Some(item) = self.omnibox_suggestions.get(self.omnibox_selected).cloned()
                {
                    let close = self.close_active_popup();
                    self.execute_omnibox_action(item.action);
                    return close;
                }
                let input = self.omnibox_text.clone();
                let close = self.close_active_popup();
                self.navigate_omnibox_input(&input);
                close
            }
            ChromeEvent::ResetZoom => {
                if let Some(id) = self.active_tab_id() {
                    if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == id) {
                        tab.zoom = 1.0;
                    }
                    self.webview_manager.set_zoom(&id, 1.0);
                    self.store_dirty = true;
                }
                Task::none()
            }
            ChromeEvent::ToggleBookmarkCurrent => {
                if let Some(tab) = self.active_tab().cloned() {
                    if self.store.is_bookmarked(&tab.url) {
                        self.store.remove_bookmark(&tab.url);
                    } else {
                        self.store.add_bookmark(&tab.title, &tab.url, None, now_millis());
                    }
                    let _ = self.store.save_bookmarks();
                }
                Task::none()
            }
            ChromeEvent::ToggleReaderMode => {
                self.toggle_reader_mode();
                Task::none()
            }
            ChromeEvent::CycleSplitView => {
                let current_panes = self.visible_pane_tabs().len();
                let next_count = match current_panes {
                    0 | 1 => 2,
                    2 => 3,
                    3 => 4,
                    _ => 1,
                };
                self.set_split_pane_count(next_count);
                Task::none()
            }
            ChromeEvent::ToggleShieldsPopover => {
                if matches!(
                    self.active_popup.as_ref().map(|p| &p.kind),
                    Some(PopupKind::ShieldsPopover)
                ) {
                    self.close_active_popup()
                } else {
                    self.open_popup(PopupKind::ShieldsPopover)
                }
            }
            ChromeEvent::ToggleDownloadsPopover => {
                if matches!(
                    self.active_popup.as_ref().map(|p| &p.kind),
                    Some(PopupKind::DownloadsPopover)
                ) {
                    self.close_active_popup()
                } else {
                    self.open_popup(PopupKind::DownloadsPopover)
                }
            }
            ChromeEvent::OpenCommandPalette => self.open_command_palette(),
            ChromeEvent::ToggleVerticalTabs => {
                self.store.settings.vertical_tabs = !self.store.settings.vertical_tabs;
                self.sidebar_hovered = false;
                self.store_dirty = true;
                self.sync_webviews();
                Task::none()
            }
            ChromeEvent::ToggleSidebarCollapsed => {
                self.store.settings.sidebar_collapsed = !self.store.settings.sidebar_collapsed;
                self.store_dirty = true;
                self.sync_webviews();
                Task::none()
            }
            ChromeEvent::SidebarHovered(hovered) => {
                if self.sidebar_hovered != hovered {
                    self.sidebar_hovered = hovered;
                    self.sync_webviews();
                }
                Task::none()
            }
            ChromeEvent::OpenSettings => {
                self.navigate_active_tab(internal_route_url(InternalRoute::Settings));
                self.close_active_popup()
            }
            ChromeEvent::OpenBookmarkUrl(url) => {
                self.navigate_active_tab(&url);
                self.close_active_popup()
            }
            ChromeEvent::OpenBookmarksPage => {
                self.navigate_active_tab(internal_route_url(InternalRoute::Bookmarks));
                self.close_active_popup()
            }
            ChromeEvent::FindQueryChanged(q) => {
                self.find_query = q;
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager
                        .start_find(&id, &self.find_query, self.find_case_sensitive);
                }
                Task::none()
            }
            ChromeEvent::FindCaseSensitiveToggled => {
                self.find_case_sensitive = !self.find_case_sensitive;
                if let Some(id) = self.active_tab_id()
                    && !self.find_query.is_empty()
                {
                    self.webview_manager
                        .start_find(&id, &self.find_query, self.find_case_sensitive);
                }
                Task::none()
            }
            ChromeEvent::FindNext => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.find_next(&id);
                }
                Task::none()
            }
            ChromeEvent::FindPrevious => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.find_previous(&id);
                }
                Task::none()
            }
            ChromeEvent::CloseFindBar => {
                self.close_find_bar();
                Task::none()
            }
            ChromeEvent::Page(page_ev) => self.handle_page_event(page_ev),
        }
    }

    fn handle_page_event(&mut self, ev: PageEvent) -> Task<Message> {
        match ev {
            PageEvent::NewTabSearchChanged(q) => {
                self.newtab_query = q;
            }
            PageEvent::SubmitNewTabSearch => {
                let q = std::mem::take(&mut self.newtab_query);
                self.navigate_omnibox_input(&q);
            }
            PageEvent::OpenUrl(url) => {
                self.navigate_active_tab(&url);
            }
            PageEvent::SelectWorkspace(ws_id) => {
                self.select_workspace(&ws_id);
            }
            PageEvent::SetThemeDark(dark) => {
                self.store.settings.theme_dark = dark;
                self.webview_manager.set_theme_dark(dark);
                if let Some(hwnd) = self.main_hwnd {
                    apply_win11_glass_window(hwnd.raw_hwnd().get() as u64, dark, false);
                }
                let _ = self.store.save_settings();
            }
            PageEvent::SetVerticalTabs(v) => {
                self.store.settings.vertical_tabs = v;
                self.sidebar_hovered = false;
                let _ = self.store.save_settings();
                self.sync_webviews();
            }
            PageEvent::SetCompactAutoHide(v) => {
                self.store.settings.compact_auto_hide = v;
                self.sidebar_hovered = false;
                let _ = self.store.save_settings();
                self.sync_webviews();
            }
            PageEvent::SetShowBookmarksBar(v) => {
                self.store.settings.show_bookmarks_bar = v;
                let _ = self.store.save_settings();
                self.sync_webviews();
            }
            PageEvent::SetSearchEngine(engine) => {
                self.store.settings.search_engine = engine;
                let _ = self.store.save_settings();
            }
            PageEvent::SetCustomSearchTemplate(tmpl) => {
                let clean = tmpl.trim().to_string();
                self.store.settings.custom_search_template =
                    if clean.is_empty() { None } else { Some(clean) };
                self.store_dirty = true;
            }
            PageEvent::SetDefaultShieldsMode(mode) => {
                self.store.settings.default_shields_mode = mode;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetHttpsFirst(v) => {
                self.store.settings.https_first = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetStripTracking(v) => {
                self.store.settings.strip_tracking_params = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetAntiFingerprint(v) => {
                self.store.settings.anti_fingerprint = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetBlockScriptsDefault(v) => {
                self.store.settings.block_scripts_default = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetBlockAnnoyances(v) => {
                self.store.settings.block_annoyances = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetMalwarePhishingShield(v) => {
                self.store.settings.malware_phishing_shield = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetWebRtcProtection(v) => {
                self.store.settings.webrtc_protection = v;
                let _ = self.store.save_settings();
                self.sync_all_tab_policies();
            }
            PageEvent::SetHibernationTimeout(secs) => {
                self.store.settings.hibernation_timeout_secs = secs;
                let _ = self.store.save_settings();
            }
            PageEvent::SetMaxActiveWebviews(cap) => {
                self.store.settings.max_active_webviews = cap.clamp(2, 24);
                let _ = self.store.save_settings();
            }
            PageEvent::SetDiscardInactiveTabs(v) => {
                self.store.settings.discard_inactive_tabs = v;
                let _ = self.store.save_settings();
            }
            PageEvent::SetLowMemoryMode(v) => {
                self.store.settings.low_memory_mode = v;
                if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                    self.network_restart_needed = true;
                }
                let _ = self.store.save_settings();
            }
            PageEvent::SetBlockPrefetch(v) => {
                self.store.settings.block_prefetch = v;
                if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                    self.network_restart_needed = true;
                }
                let _ = self.store.save_settings();
            }
            PageEvent::ReclaimMemoryNow => {
                let visible_ids: Vec<String> = self
                    .visible_pane_tabs()
                    .into_iter()
                    .map(|t| t.id.clone())
                    .collect();
                let discarded = self.webview_manager.reclaim_memory_now(&visible_ids);
                for tab in &mut self.store.session.tabs {
                    if discarded.contains(&tab.id) {
                        tab.discarded = true;
                    }
                }
                self.memory_stats = self.webview_manager.sample_memory_stats();
            }
            PageEvent::SetDownloadStreams(cnt) => {
                self.store.settings.download_streams = cnt.clamp(1, 16);
                self.webview_manager.apply_runtime_settings(&self.store.settings);
                let _ = self.store.save_settings();
            }
            PageEvent::SetSegmentedDownloads(v) => {
                self.store.settings.segmented_downloads_enabled = v;
                self.webview_manager.apply_runtime_settings(&self.store.settings);
                let _ = self.store.save_settings();
            }
            PageEvent::SetWarnDangerousDownloads(v) => {
                self.store.settings.warn_dangerous_downloads = v;
                self.webview_manager.apply_runtime_settings(&self.store.settings);
                let _ = self.store.save_settings();
            }
            PageEvent::SetDnsProvider(prov) => {
                self.store.settings.dns_provider = prov;
                if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                    self.network_restart_needed = true;
                }
                let _ = self.store.save_settings();
            }
            PageEvent::SetCustomDohUrl(val) => {
                let clean = val.trim().to_string();
                self.store.settings.custom_doh_url =
                    if clean.is_empty() { None } else { Some(clean) };
                if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                    self.network_restart_needed = true;
                }
                self.store_dirty = true;
            }
            PageEvent::SetProxyMode(mode) => {
                self.store.settings.proxy_mode = mode;
                if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                    self.network_restart_needed = true;
                }
                let _ = self.store.save_settings();
            }
            PageEvent::SetProxyHost(host) => {
                self.store.settings.proxy_host = host.trim().to_string();
                if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                    self.network_restart_needed = true;
                }
                self.store_dirty = true;
            }
            PageEvent::SetProxyPort(port_str) => {
                self.proxy_port_input = port_str.clone();
                if let Ok(port) = port_str.trim().parse::<u16>()
                    && port > 0
                {
                    self.store.settings.proxy_port = port;
                    if self.webview_manager.apply_runtime_settings(&self.store.settings) {
                        self.network_restart_needed = true;
                    }
                    self.store_dirty = true;
                }
            }
            PageEvent::ApplyNetworkSettings => {
                let _ = self.store.save_settings();
                self.webview_manager.apply_runtime_settings(&self.store.settings);
                self.webview_manager.apply_network_and_reload_contexts();
                self.network_restart_needed = false;
                self.sync_webviews();
            }
            PageEvent::NewShredTab => {
                self.open_shred_tab("aether://newtab", true);
                return operation::focus(OMNIBOX_INPUT_ID);
            }
            PageEvent::ThreatGoBack => {
                if let Some(tab_id) = self.active_tab_id() {
                    self.active_threats.remove(&tab_id);
                }
                self.navigate_active_tab(internal_route_url(InternalRoute::NewTab));
            }
            PageEvent::ThreatProceed(url) => {
                if let Some(tab_id) = self.active_tab_id() {
                    self.active_threats.remove(&tab_id);
                }
                self.shields.bypass_threat_host(&url);
                self.navigate_active_tab(&url);
            }
            PageEvent::ToggleFilterList(id, enabled) => {
                if let Some(spec) = self
                    .store
                    .settings
                    .filter_lists
                    .iter_mut()
                    .find(|l| l.id == id)
                {
                    spec.enabled = enabled;
                    let _ = self.store.save_settings();
                }
            }
            PageEvent::RefreshFilterLists => {
                if !self.filter_refresh_in_progress {
                    self.filter_refresh_in_progress = true;
                    self.filter_status_message = Some("Downloading & compiling lists...".to_string());
                    return spawn_filter_refresh_task(
                        self.store.data_dir.clone(),
                        self.store.settings.filter_lists.clone(),
                        self.store.settings.custom_filters.clone(),
                    );
                }
            }
            PageEvent::CustomFilterInputChanged(val) => {
                self.custom_filter_input = val;
            }
            PageEvent::AddCustomFilter => {
                let rule = self.custom_filter_input.trim().to_string();
                if !rule.is_empty() {
                    self.store.settings.custom_filters.push(rule);
                    self.custom_filter_input.clear();
                    let _ = self.store.save_settings();
                    self.filter_refresh_in_progress = true;
                    return spawn_filter_refresh_task(
                        self.store.data_dir.clone(),
                        self.store.settings.filter_lists.clone(),
                        self.store.settings.custom_filters.clone(),
                    );
                }
            }
            PageEvent::RemoveCustomFilter(idx) => {
                if idx < self.store.settings.custom_filters.len() {
                    self.store.settings.custom_filters.remove(idx);
                    let _ = self.store.save_settings();
                    self.filter_refresh_in_progress = true;
                    return spawn_filter_refresh_task(
                        self.store.data_dir.clone(),
                        self.store.settings.filter_lists.clone(),
                        self.store.settings.custom_filters.clone(),
                    );
                }
            }
            PageEvent::HistoryQueryChanged(q) => {
                self.history_query = q;
            }
            PageEvent::DeleteHistoryEntry(id) => {
                self.store.delete_history_entry(&id);
                let _ = self.store.save_history();
            }
            PageEvent::ClearHistory => {
                self.store.clear_history();
                let _ = self.store.save_history();
            }
            PageEvent::BookmarksQueryChanged(q) => {
                self.bookmarks_query = q;
            }
            PageEvent::NewBookmarkTitleChanged(t) => {
                self.new_bookmark_title = t;
            }
            PageEvent::NewBookmarkUrlChanged(u) => {
                self.new_bookmark_url = u;
            }
            PageEvent::AddBookmark => {
                let url = self.new_bookmark_url.trim().to_string();
                if !url.is_empty() {
                    let title = self.new_bookmark_title.trim().to_string();
                    self.store.add_bookmark(&title, &url, None, now_millis());
                    self.new_bookmark_title.clear();
                    self.new_bookmark_url.clear();
                    let _ = self.store.save_bookmarks();
                }
            }
            PageEvent::DeleteBookmark(id) => {
                self.store.remove_bookmark(&id);
                let _ = self.store.save_bookmarks();
            }
            PageEvent::PauseDownload(id) => {
                self.webview_manager.pause_download(&id);
            }
            PageEvent::ResumeDownload(id) => {
                self.webview_manager.resume_download(&id);
            }
            PageEvent::CancelDownload(id) => {
                self.webview_manager.cancel_download(&id);
            }
            PageEvent::OpenDownload(id) => {
                if let Some(dl) = self.store.downloads.iter().find(|d| d.id == id) {
                    self.webview_manager
                        .open_download_file(std::path::Path::new(&dl.save_path));
                }
            }
            PageEvent::RevealDownload(id) => {
                if let Some(dl) = self.store.downloads.iter().find(|d| d.id == id) {
                    self.webview_manager
                        .reveal_download_in_folder(std::path::Path::new(&dl.save_path));
                }
            }
            PageEvent::ExitReaderMode => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.reader_mode = None;
                }
                self.sync_webviews();
            }
        }
        Task::none()
    }

    fn handle_popup_event(&mut self, ev: PopupEvent) -> Task<Message> {
        match ev {
            PopupEvent::ClosePopup => self.close_active_popup(),
            PopupEvent::SelectOmniboxSuggestion(idx) => {
                if let Some(item) = self.omnibox_suggestions.get(idx).cloned() {
                    let close = self.close_active_popup();
                    self.execute_omnibox_action(item.action);
                    return close;
                }
                self.close_active_popup()
            }
            PopupEvent::CommandPaletteQueryChanged(q) => {
                self.palette_query = q;
                self.palette_selected = 0;
                self.palette_items = compute_command_palette_items(
                    &self.palette_query,
                    &self.store.session.tabs,
                    &self.store.session.workspaces,
                    &self.store.bookmarks,
                    &self.store.history,
                );
                Task::none()
            }
            PopupEvent::CommandPaletteSubmit => {
                let idx = self.palette_selected;
                if let Some(item) = self.palette_items.get(idx).cloned() {
                    return self.execute_command_palette_item(item);
                }
                self.close_active_popup()
            }
            PopupEvent::ExecuteCommandPaletteItem(idx) => {
                if let Some(item) = self.palette_items.get(idx).cloned() {
                    return self.execute_command_palette_item(item);
                }
                self.close_active_popup()
            }
            PopupEvent::SetSiteShieldsMode(mode) => {
                self.update_active_site_override(|ov, _| ov.mode = mode, |s| s.default_shields_mode = mode);
                Task::none()
            }
            PopupEvent::SetSiteHttpsFirst(v) => {
                self.update_active_site_override(|ov, _| ov.https_first = v, |s| s.https_first = v);
                Task::none()
            }
            PopupEvent::SetSiteBlockScripts(v) => {
                self.update_active_site_override(
                    |ov, _| ov.block_scripts = v,
                    |s| s.block_scripts_default = v,
                );
                Task::none()
            }
            PopupEvent::ResetSiteShields => {
                if let Some(tab) = self.active_tab()
                    && let Some(site) = extract_etld_plus_one(&tab.url)
                {
                    self.store.remove_site_override(&site);
                    let _ = self.store.save_overrides();
                    self.sync_all_tab_policies();
                    if let Some(id) = self.active_tab_id() {
                        self.webview_manager.reload(&id);
                    }
                }
                Task::none()
            }
            PopupEvent::PauseDownload(id) => {
                self.webview_manager.pause_download(&id);
                Task::none()
            }
            PopupEvent::ResumeDownload(id) => {
                self.webview_manager.resume_download(&id);
                Task::none()
            }
            PopupEvent::CancelDownload(id) => {
                self.webview_manager.cancel_download(&id);
                Task::none()
            }
            PopupEvent::OpenDownload(id) => {
                if let Some(dl) = self.store.downloads.iter().find(|d| d.id == id) {
                    self.webview_manager
                        .open_download_file(std::path::Path::new(&dl.save_path));
                }
                self.close_active_popup()
            }
            PopupEvent::RevealDownload(id) => {
                if let Some(dl) = self.store.downloads.iter().find(|d| d.id == id) {
                    self.webview_manager
                        .reveal_download_in_folder(std::path::Path::new(&dl.save_path));
                }
                self.close_active_popup()
            }
            PopupEvent::OpenDownloadsPage => {
                self.navigate_active_tab(internal_route_url(InternalRoute::Downloads));
                self.close_active_popup()
            }
            PopupEvent::PromoteLinkPeek(url) => {
                let close = self.close_active_popup();
                self.open_new_tab(&url, true);
                close
            }
        }
    }

    fn handle_webview_event(&mut self, ev: WebViewEvent) -> Task<Message> {
        match ev {
            WebViewEvent::NavigationStarted {
                tab_id,
                url,
                is_user_initiated,
            } => {
                let is_active = self.active_tab_id().as_deref() == Some(tab_id.as_str());
                self.active_threats.remove(&tab_id);
                if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.url = url.clone();
                    tab.reader_mode = None;
                    tab.suspended = false;
                    tab.discarded = false;
                    tab.last_active_ms = now_millis();
                }
                let site = extract_etld_plus_one(&url).unwrap_or_default();
                let policy = self.store.policy_for_site(&site);
                self.webview_manager.update_tab_policy(&tab_id, policy);
                if is_active {
                    self.omnibox_text = url.clone();
                    self.is_loading = true;
                }
                diag_log(&format!(
                    "nav started tab={tab_id} user={is_user_initiated} url={url}"
                ));
                self.store_dirty = true;
            }
            WebViewEvent::NavigationRedirectRequested {
                tab_id,
                target_url,
                was_https_upgrade,
                from_url,
            } => {
                diag_log(&format!(
                    "nav redirect tab={tab_id} upgrade={was_https_upgrade} {from_url} -> {target_url}"
                ));
                self.webview_manager.navigate(&tab_id, &target_url);
            }
            WebViewEvent::NavigationCompleted {
                tab_id,
                url,
                title,
                success,
                web_error_status,
            } => {
                let is_active = self.active_tab_id().as_deref() == Some(tab_id.as_str());
                let mut is_private = false;
                let mut resolved_title = title.clone();
                if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.url = url.clone();
                    tab.discarded = false;
                    if !title.trim().is_empty() {
                        tab.title = title;
                    }
                    resolved_title = tab.title.clone();
                    is_private = tab.is_shred
                        || self
                            .store
                            .session
                            .workspaces
                            .iter()
                            .find(|w| w.id == tab.workspace_id)
                            .is_some_and(|w| w.is_private);
                }
                let site = extract_etld_plus_one(&url).unwrap_or_default();
                let policy = self.store.policy_for_site(&site);
                self.webview_manager.update_tab_policy(&tab_id, policy);
                if is_active {
                    self.omnibox_text = url.clone();
                    self.is_loading = false;
                }
                if success {
                    self.store.record_visit_with_privacy(
                        &url,
                        &resolved_title,
                        now_millis(),
                        is_private,
                    );
                } else {
                    diag_log(&format!(
                        "nav completed with error tab={tab_id} status={web_error_status} url={url}"
                    ));
                }
                self.memory_stats = self.webview_manager.sample_memory_stats();
                self.store_dirty = true;
            }
            WebViewEvent::TitleChanged { tab_id, title } => {
                if !title.trim().is_empty()
                    && let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id)
                {
                    tab.title = title;
                    self.store_dirty = true;
                }
            }
            WebViewEvent::PaneFocused { tab_id } => {
                if let Some(tab) = self.store.session.tabs.iter().find(|t| t.id == tab_id).cloned()
                {
                    if let Some(ws) = self
                        .store
                        .session
                        .workspaces
                        .iter_mut()
                        .find(|w| w.id == tab.workspace_id)
                    {
                        ws.active_tab_id = Some(tab_id.clone());
                    }
                    if self.store.session.active_workspace_id == tab.workspace_id {
                        self.omnibox_text = tab.url;
                    }
                    self.store_dirty = true;
                }
                if self
                    .active_popup
                    .as_ref()
                    .is_some_and(|p| !matches!(p.kind, PopupKind::LinkPeek { .. }))
                {
                    return self.close_active_popup();
                }
            }
            WebViewEvent::BlockedRequest {
                tab_id,
                url,
                is_tracker,
                bytes_saved,
            } => {
                if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.blocked_count = tab.blocked_count.saturating_add(1);
                }
                diag_log(&format!(
                    "shields blocked tab={tab_id} tracker={is_tracker} bytes={bytes_saved} url={url}"
                ));
                self.store.record_blocked(bytes_saved, is_tracker);
                self.store_dirty = true;
            }
            WebViewEvent::HttpsUpgraded {
                tab_id,
                from_url,
                to_url,
            } => {
                diag_log(&format!("https upgraded tab={tab_id} {from_url} -> {to_url}"));
                self.store.record_https_upgrade();
                self.store_dirty = true;
            }
            WebViewEvent::OpenNewTabRequested {
                workspace_id,
                url,
                peek,
                shred,
            } => {
                if peek {
                    return self.open_popup(PopupKind::LinkPeek { url });
                }
                if !workspace_id.is_empty()
                    && self
                        .store
                        .session
                        .workspaces
                        .iter()
                        .any(|w| w.id == workspace_id)
                {
                    self.store.session.active_workspace_id = workspace_id;
                }
                if shred {
                    self.open_shred_tab(&url, true);
                } else {
                    self.open_new_tab(&url, true);
                }
            }
            WebViewEvent::WindowCloseRequested { tab_id } => {
                self.close_tab(&tab_id);
            }
            WebViewEvent::CosmeticScanRequested {
                tab_id,
                url,
                classes,
                ids,
            } => {
                self.webview_manager
                    .inject_dynamic_cosmetics(&tab_id, &url, &classes, &ids);
            }
            WebViewEvent::DownloadStarted { download } => {
                let is_shred = download.is_shred;
                self.store.upsert_download(download);
                if !is_shred {
                    let _ = self.store.save_downloads();
                }
            }
            WebViewEvent::DownloadProbed {
                id,
                filename,
                save_path,
                total_bytes,
                supports_range,
                dangerous_warning,
            } => {
                if let Some(dl) = self.store.downloads.iter_mut().find(|d| d.id == id) {
                    dl.filename = filename;
                    dl.save_path = save_path;
                    dl.total_bytes = total_bytes;
                    dl.supports_range = supports_range;
                    dl.dangerous_warning = dangerous_warning;
                    if !dl.is_shred {
                        let _ = self.store.save_downloads();
                    }
                }
            }
            WebViewEvent::DownloadProgress {
                id,
                received_bytes,
                total_bytes,
                speed_bps,
                eta_secs,
                streams_active,
                supports_range,
                segments,
            } => {
                if let Some(dl) = self.store.downloads.iter_mut().find(|d| d.id == id) {
                    dl.received_bytes = received_bytes;
                    if total_bytes.is_some() {
                        dl.total_bytes = total_bytes;
                    }
                    dl.speed_bps = speed_bps;
                    dl.eta_secs = eta_secs;
                    dl.streams_active = streams_active;
                    dl.supports_range = supports_range;
                    if !segments.is_empty() {
                        dl.segments = segments;
                    }
                }
            }
            WebViewEvent::DownloadStateChanged {
                id,
                status,
                received_bytes,
                total_bytes,
                error_message,
            } => {
                let mut should_save = false;
                if let Some(dl) = self.store.downloads.iter_mut().find(|d| d.id == id) {
                    dl.status = status;
                    if let Some(rb) = received_bytes {
                        dl.received_bytes = rb;
                    }
                    if total_bytes.is_some() {
                        dl.total_bytes = total_bytes;
                    }
                    if status != DownloadStatus::InProgress {
                        dl.speed_bps = 0;
                        dl.eta_secs = Some(0);
                    }
                    if status == DownloadStatus::Completed && !dl.segments.is_empty() {
                        dl.segments.fill(100);
                    }
                    dl.error_message = error_message;
                    should_save = !dl.is_shred;
                }
                if should_save {
                    let _ = self.store.save_downloads();
                }
            }
            WebViewEvent::ThreatBlocked {
                tab_id,
                url,
                verdict,
            } => {
                self.active_threats.insert(tab_id, (url, verdict));
                self.sync_webviews();
            }
            WebViewEvent::FindMatchesUpdated {
                tab_id,
                active_index,
                match_count,
            } => {
                if self.active_tab_id().as_deref() == Some(tab_id.as_str()) {
                    self.find_active_index = active_index;
                    self.find_match_count = match_count;
                }
            }
            WebViewEvent::ShortcutPressed { shortcut } => {
                return self.handle_shortcut(shortcut);
            }
            WebViewEvent::ReaderExtracted { tab_id, article } => {
                if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.reader_mode = Some(article);
                }
                self.sync_webviews();
            }
        }
        Task::none()
    }

    fn handle_shortcut(&mut self, shortcut: BrowserShortcut) -> Task<Message> {
        match shortcut {
            BrowserShortcut::NewTab => {
                self.open_new_tab("aether://newtab", true);
                Task::batch([
                    self.close_active_popup(),
                    operation::focus(OMNIBOX_INPUT_ID),
                ])
            }
            BrowserShortcut::NewShredTab => {
                self.open_shred_tab("aether://newtab", true);
                Task::batch([
                    self.close_active_popup(),
                    operation::focus(OMNIBOX_INPUT_ID),
                ])
            }
            BrowserShortcut::CloseTab => {
                if let Some(id) = self.active_tab_id() {
                    self.close_tab(&id);
                }
                Task::none()
            }
            BrowserShortcut::ReopenClosedTab => {
                self.reopen_closed_tab();
                Task::none()
            }
            BrowserShortcut::FocusOmnibox => {
                let close = self.close_active_popup();
                Task::batch([
                    close,
                    window::gain_focus(self.main_window_id),
                    operation::focus(OMNIBOX_INPUT_ID),
                    operation::select_all(OMNIBOX_INPUT_ID),
                ])
            }
            BrowserShortcut::CommandPalette => {
                if matches!(
                    self.active_popup.as_ref().map(|p| &p.kind),
                    Some(PopupKind::CommandPalette)
                ) {
                    self.close_active_popup()
                } else {
                    self.open_command_palette()
                }
            }
            BrowserShortcut::FindInPage => {
                self.show_find_bar = true;
                self.sync_webviews();
                Task::batch([
                    window::gain_focus(self.main_window_id),
                    operation::focus(FIND_INPUT_ID),
                    operation::select_all(FIND_INPUT_ID),
                ])
            }
            BrowserShortcut::Reload => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.reload(&id);
                }
                Task::none()
            }
            BrowserShortcut::ToggleShields => {
                if matches!(
                    self.active_popup.as_ref().map(|p| &p.kind),
                    Some(PopupKind::ShieldsPopover)
                ) {
                    self.close_active_popup()
                } else {
                    self.open_popup(PopupKind::ShieldsPopover)
                }
            }
            BrowserShortcut::SplitPane => {
                let current_panes = self.visible_pane_tabs().len();
                let next_count = if current_panes <= 1 { 2 } else { 1 };
                self.set_split_pane_count(next_count);
                Task::none()
            }
            BrowserShortcut::Back => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.go_back(&id);
                }
                Task::none()
            }
            BrowserShortcut::Forward => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.go_forward(&id);
                }
                Task::none()
            }
            BrowserShortcut::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                let mode = if self.fullscreen {
                    window::Mode::Fullscreen
                } else {
                    window::Mode::Windowed
                };
                self.sync_webviews();
                Task::batch([
                    self.close_active_popup(),
                    window::set_mode(self.main_window_id, mode),
                ])
            }
            BrowserShortcut::DevTools => {
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.open_devtools(&id);
                }
                Task::none()
            }
            BrowserShortcut::Escape => {
                if self.active_popup.is_some() {
                    return self.close_active_popup();
                }
                if self.show_find_bar {
                    self.close_find_bar();
                    return Task::none();
                }
                if self.active_tab().is_some_and(|t| t.reader_mode.is_some()) {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.reader_mode = None;
                    }
                    self.sync_webviews();
                    return Task::none();
                }
                if self.fullscreen {
                    self.fullscreen = false;
                    self.sync_webviews();
                    return window::set_mode(self.main_window_id, window::Mode::Windowed);
                }
                if let Some(id) = self.active_tab_id() {
                    self.webview_manager.stop(&id);
                    self.is_loading = false;
                }
                Task::none()
            }
            BrowserShortcut::Quit => self.shutdown_and_exit(),
        }
    }

    fn handle_menu_navigate(&mut self, delta: i32) {
        let Some(popup) = &self.active_popup else {
            return;
        };
        match popup.kind {
            PopupKind::OmniboxAutocomplete => {
                let len = self.omnibox_suggestions.len();
                if len > 0 {
                    let cur = self.omnibox_selected.min(len - 1) as isize;
                    let next = (cur + delta as isize).rem_euclid(len as isize) as usize;
                    self.omnibox_selected = next;
                }
            }
            PopupKind::CommandPalette => {
                let len = self.palette_items.len();
                if len > 0 {
                    let cur = self.palette_selected.min(len - 1) as isize;
                    let next = (cur + delta as isize).rem_euclid(len as isize) as usize;
                    self.palette_selected = next;
                }
            }
            _ => {}
        }
    }

    fn open_command_palette(&mut self) -> Task<Message> {
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_items = compute_command_palette_items(
            "",
            &self.store.session.tabs,
            &self.store.session.workspaces,
            &self.store.bookmarks,
            &self.store.history,
        );
        let open_task = self.open_popup(PopupKind::CommandPalette);
        Task::batch([open_task, operation::focus(COMMAND_PALETTE_INPUT_ID)])
    }

    fn execute_command_palette_item(&mut self, item: CommandPaletteItem) -> Task<Message> {
        let close = self.close_active_popup();
        match item.action {
            CommandPaletteAction::Builtin(action) => match action {
                BuiltinAction::ToggleVerticalTabs => {
                    self.store.settings.vertical_tabs = !self.store.settings.vertical_tabs;
                    self.sidebar_hovered = false;
                    let _ = self.store.save_settings();
                    self.sync_webviews();
                }
                BuiltinAction::ToggleCompactSidebar => {
                    self.store.settings.vertical_tabs = true;
                    self.store.settings.compact_auto_hide = !self.store.settings.compact_auto_hide;
                    self.sidebar_hovered = false;
                    let _ = self.store.save_settings();
                    self.sync_webviews();
                }
                BuiltinAction::ToggleBookmarksBar => {
                    self.store.settings.show_bookmarks_bar = !self.store.settings.show_bookmarks_bar;
                    let _ = self.store.save_settings();
                    self.sync_webviews();
                }
                BuiltinAction::ToggleTheme => {
                    self.store.settings.theme_dark = !self.store.settings.theme_dark;
                    self.webview_manager.set_theme_dark(self.store.settings.theme_dark);
                    let _ = self.store.save_settings();
                }
                BuiltinAction::SplitTwoPanes => self.set_split_pane_count(2),
                BuiltinAction::SplitFourPanes => self.set_split_pane_count(4),
                BuiltinAction::SinglePane => self.set_split_pane_count(1),
                BuiltinAction::ToggleReaderMode => self.toggle_reader_mode(),
                BuiltinAction::HibernateInactiveTabs => {
                    let visible_ids: Vec<String> = self
                        .visible_pane_tabs()
                        .into_iter()
                        .map(|t| t.id.clone())
                        .collect();
                    let suspended = self.webview_manager.hibernate_idle_tabs(
                        u64::MAX,
                        1,
                        &visible_ids,
                    );
                    for tab in &mut self.store.session.tabs {
                        if suspended.contains(&tab.id) {
                            tab.suspended = true;
                        }
                    }
                    self.store_dirty = true;
                }
                BuiltinAction::NewWorkspace => self.create_workspace(false),
                BuiltinAction::NewInPrivateWorkspace => self.create_workspace(true),
                BuiltinAction::OpenSettings => {
                    self.navigate_active_tab(internal_route_url(InternalRoute::Settings));
                }
                BuiltinAction::OpenHistory => {
                    self.navigate_active_tab(internal_route_url(InternalRoute::History));
                }
                BuiltinAction::OpenBookmarks => {
                    self.navigate_active_tab(internal_route_url(InternalRoute::Bookmarks));
                }
                BuiltinAction::OpenDownloads => {
                    self.navigate_active_tab(internal_route_url(InternalRoute::Downloads));
                }
                BuiltinAction::ClearBrowsingData => {
                    self.store.clear_history();
                    let _ = self.store.save_history();
                }
            },
            CommandPaletteAction::SwitchTab {
                workspace_id,
                tab_id,
            } => {
                self.select_workspace(&workspace_id);
                self.select_tab(&tab_id);
            }
            CommandPaletteAction::SwitchWorkspace(ws_id) => {
                self.select_workspace(&ws_id);
            }
            CommandPaletteAction::OpenUrl(url) => {
                self.navigate_active_tab(&url);
            }
        }
        close
    }

    fn execute_omnibox_action(&mut self, action: OmniboxSuggestionAction) {
        match action {
            OmniboxSuggestionAction::SwitchToTab {
                workspace_id,
                tab_id,
            } => {
                self.select_workspace(&workspace_id);
                self.select_tab(&tab_id);
            }
            OmniboxSuggestionAction::Navigate(url) => {
                self.navigate_active_tab(&url);
            }
        }
    }

    fn open_popup(&mut self, kind: PopupKind) -> Task<Message> {
        let mut tasks = Vec::new();
        if let Some(old) = self.active_popup.take() {
            if matches!(old.kind, PopupKind::LinkPeek { .. }) {
                self.webview_manager.close_peek();
            }
            tasks.push(window::close(old.id));
        }

        let size = kind.preferred_size();
        let vis = self.chrome_visibility();
        let top_bar_y = self.metrics.titlebar_height
            + if !vis.vertical_tabs {
                self.metrics.horizontal_tabbar_height
            } else {
                0.0
            }
            + self.metrics.toolbar_height;

        let (anchor_x, anchor_y) = match &kind {
            PopupKind::OmniboxAutocomplete => (120.0, top_bar_y + 2.0),
            PopupKind::CommandPalette => (
                ((self.main_size.width - size.width) * 0.5).max(16.0),
                top_bar_y + 18.0,
            ),
            PopupKind::ShieldsPopover => (
                (self.main_size.width - size.width - 140.0).max(16.0),
                top_bar_y + 4.0,
            ),
            PopupKind::DownloadsPopover => (
                (self.main_size.width - size.width - 90.0).max(16.0),
                top_bar_y + 4.0,
            ),
            PopupKind::LinkPeek { .. } => (
                ((self.main_size.width - size.width) * 0.5).max(24.0),
                ((self.main_size.height - size.height) * 0.5).max(top_bar_y),
            ),
        };

        let phys_pos = self.main_window_physical_pos();
        let pos = compute_popup_position(
            anchor_x,
            anchor_y,
            size.width,
            size.height,
            phys_pos,
            (self.main_size.width, self.main_size.height),
            self.scale_factor,
        );

        let settings = popup_window_settings(&kind, pos);
        let (popup_id, open_task) = window::open(settings);
        self.active_popup = Some(ActivePopup {
            id: popup_id,
            kind,
            hwnd: None,
            size,
            scale_factor: self.scale_factor,
            has_received_focus: false,
        });

        let ready_task = open_task.then(|pid| {
            window::raw_id::<Message>(pid).map(move |raw| Message::PopupWindowHandleReady(pid, raw))
        });
        tasks.push(ready_task);
        Task::batch(tasks)
    }

    fn close_active_popup(&mut self) -> Task<Message> {
        let Some(popup) = self.active_popup.take() else {
            return Task::none();
        };
        if matches!(popup.kind, PopupKind::LinkPeek { .. }) {
            self.webview_manager.close_peek();
        }
        window::close(popup.id)
    }

    fn navigate_omnibox_input(&mut self, input: &str) {
        let intent = resolve_omnibox_input(
            input,
            self.store.settings.search_engine,
            self.store.settings.custom_search_template.as_deref(),
        );
        let target = match intent {
            OmniboxIntent::Internal(route) => internal_route_url(route).to_string(),
            OmniboxIntent::Navigate(url) | OmniboxIntent::Search { url, .. } => url,
        };
        self.navigate_active_tab(&target);
    }

    fn navigate_active_tab(&mut self, url: &str) {
        let Some(tab_id) = self.active_tab_id() else {
            self.open_new_tab(url, true);
            return;
        };
        let Some(ws) = self.active_workspace().cloned() else {
            return;
        };

        let is_internal = parse_internal_route(url).is_some();
        let default_title = internal_route_title(url).unwrap_or(url).to_string();

        if let Some(tab) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.url = url.to_string();
            tab.title = default_title;
            tab.reader_mode = None;
            tab.suspended = false;
            tab.discarded = false;
            tab.last_active_ms = now_millis();
        }
        self.active_threats.remove(&tab_id);
        self.omnibox_text = url.to_string();
        self.is_loading = !is_internal;
        self.store_dirty = true;

        if let Some(main_hwnd) = self.main_hwnd {
            let rect = self
                .pane_rect_for_tab(&tab_id)
                .unwrap_or(PaneRect {
                    pane_index: 0,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                });
            let site = extract_etld_plus_one(url).unwrap_or_default();
            let policy = self.store.policy_for_site(&site);
            let is_shred = ws.is_private
                || self
                    .store
                    .session
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .is_some_and(|t| t.is_shred);
            if let Err(err) = self.webview_manager.navigate_in_window(
                &main_hwnd,
                &tab_id,
                &ws.id,
                &ws.profile_name,
                ws.is_private,
                is_shred,
                url,
                rect,
                policy,
            ) {
                diag_error(&format!("navigate_in_window failed: {err}"));
            }
        }
        self.sync_webviews();
    }

    fn open_shred_tab(&mut self, url: &str, activate: bool) -> String {
        self.open_tab_internal(url, activate, true)
    }

    fn open_new_tab(&mut self, url: &str, activate: bool) -> String {
        self.open_tab_internal(url, activate, false)
    }

    fn open_tab_internal(&mut self, url: &str, activate: bool, force_shred: bool) -> String {
        let ws = self.active_workspace().cloned().unwrap_or_default();
        let tab_id = new_id();
        let is_shred = force_shred || ws.is_private;
        let title = if is_shred && parse_internal_route(url) == Some(InternalRoute::NewTab) {
            "Shred Tab".to_string()
        } else {
            internal_route_title(url).unwrap_or(url).to_string()
        };
        let tab = TabState {
            id: tab_id.clone(),
            workspace_id: ws.id.clone(),
            url: url.to_string(),
            title,
            is_shred,
            last_active_ms: now_millis(),
            ..TabState::default()
        };

        self.store.session.tabs.push(tab);
        if let Some(w) = self
            .store
            .session
            .workspaces
            .iter_mut()
            .find(|w| w.id == ws.id)
        {
            w.tab_ids.push(tab_id.clone());
            if activate || w.active_tab_id.is_none() {
                w.active_tab_id = Some(tab_id.clone());
            }
        }

        let site = extract_etld_plus_one(url).unwrap_or_default();
        let policy = self.store.policy_for_site(&site);
        self.webview_manager.register_tab(
            &tab_id,
            &ws.id,
            &ws.profile_name,
            ws.is_private,
            is_shred,
            url,
            policy,
        );

        if activate {
            self.omnibox_text = url.to_string();
            self.is_loading = parse_internal_route(url).is_none();
        }
        self.store_dirty = true;
        self.sync_webviews();
        tab_id
    }

    fn close_tab(&mut self, tab_id: &str) {
        let Some(pos) = self.store.session.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let removed = self.store.session.tabs.remove(pos);
        self.active_threats.remove(tab_id);
        let ws_id = removed.workspace_id.clone();

        let is_private = self
            .store
            .session
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .is_some_and(|w| w.is_private);
        let was_shred = removed.is_shred || is_private;

        if !was_shred && parse_internal_route(&removed.url) != Some(InternalRoute::NewTab) {
            self.store.session.closed_tabs.push(removed);
            if self.store.session.closed_tabs.len() > 25 {
                let excess = self.store.session.closed_tabs.len() - 25;
                self.store.session.closed_tabs.drain(0..excess);
            }
        }

        if was_shred && !self.store.session.tabs.iter().any(|t| t.is_shred) {
            self.store.downloads.retain(|d| !d.is_shred);
        }

        self.webview_manager.close_tab(tab_id);

        let mut need_fallback_tab = false;
        if let Some(ws) = self
            .store
            .session
            .workspaces
            .iter_mut()
            .find(|w| w.id == ws_id)
        {
            let old_idx = ws.tab_ids.iter().position(|id| id == tab_id);
            ws.tab_ids.retain(|id| id != tab_id);
            if ws.active_tab_id.as_deref() == Some(tab_id) {
                let next_id = if ws.tab_ids.is_empty() {
                    None
                } else {
                    let idx = old_idx.unwrap_or(0).min(ws.tab_ids.len() - 1);
                    Some(ws.tab_ids[idx].clone())
                };
                ws.active_tab_id = next_id;
            }
            if ws.tab_ids.is_empty() {
                need_fallback_tab = true;
            }
        }

        if need_fallback_tab {
            let new_tab_id = new_id();
            self.store.session.tabs.push(TabState {
                id: new_tab_id.clone(),
                workspace_id: ws_id.clone(),
                last_active_ms: now_millis(),
                ..TabState::default()
            });
            if let Some(ws) = self
                .store
                .session
                .workspaces
                .iter_mut()
                .find(|w| w.id == ws_id)
            {
                ws.tab_ids.push(new_tab_id.clone());
                ws.active_tab_id = Some(new_tab_id);
            }
        }

        if let Some(active) = self.active_tab() {
            self.omnibox_text = active.url.clone();
        }
        self.store_dirty = true;
        self.sync_webviews();
    }

    fn reopen_closed_tab(&mut self) {
        let Some(mut restored) = self.store.session.closed_tabs.pop() else {
            return;
        };
        let ws_id = if self
            .store
            .session
            .workspaces
            .iter()
            .any(|w| w.id == restored.workspace_id)
        {
            restored.workspace_id.clone()
        } else {
            self.store.session.active_workspace_id.clone()
        };
        restored.workspace_id = ws_id.clone();
        restored.split_group = None;
        restored.suspended = false;
        restored.last_active_ms = now_millis();

        let tab_id = restored.id.clone();
        let url = restored.url.clone();
        self.store.session.tabs.push(restored);
        if let Some(ws) = self
            .store
            .session
            .workspaces
            .iter_mut()
            .find(|w| w.id == ws_id)
        {
            ws.tab_ids.push(tab_id.clone());
            ws.active_tab_id = Some(tab_id.clone());
            self.store.session.active_workspace_id = ws_id.clone();
        }

        if let Some(ws) = self
            .store
            .session
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .cloned()
        {
            let site = extract_etld_plus_one(&url).unwrap_or_default();
            let policy = self.store.policy_for_site(&site);
            self.webview_manager.register_tab(
                &tab_id,
                &ws.id,
                &ws.profile_name,
                ws.is_private,
                ws.is_private,
                &url,
                policy,
            );
        }

        self.omnibox_text = url;
        self.store_dirty = true;
        self.sync_webviews();
    }

    fn select_tab(&mut self, tab_id: &str) {
        let old_tab_id = self.active_tab_id();
        let Some(tab) = self.store.session.tabs.iter().find(|t| t.id == tab_id).cloned() else {
            return;
        };
        if let Some(old_id) = old_tab_id.as_deref()
            && old_id != tab_id
        {
            self.webview_manager.stop_find(old_id);
        }
        self.store.session.active_workspace_id = tab.workspace_id.clone();
        if let Some(ws) = self
            .store
            .session
            .workspaces
            .iter_mut()
            .find(|w| w.id == tab.workspace_id)
        {
            ws.active_tab_id = Some(tab_id.to_string());
        }
        if let Some(t) = self.store.session.tabs.iter_mut().find(|t| t.id == tab_id) {
            t.suspended = false;
            t.last_active_ms = now_millis();
        }
        self.omnibox_text = tab.url;
        self.is_loading = false;
        self.find_active_index = 0;
        self.find_match_count = 0;
        self.store_dirty = true;
        self.sync_webviews();
        if parse_internal_route(&self.omnibox_text).is_none() {
            self.webview_manager.focus_tab(tab_id);
        }
        if self.show_find_bar && !self.find_query.is_empty() {
            self.webview_manager
                .start_find(tab_id, &self.find_query, self.find_case_sensitive);
        }
    }

    fn select_workspace(&mut self, ws_id: &str) {
        if !self.store.session.workspaces.iter().any(|w| w.id == ws_id) {
            return;
        }
        self.store.session.active_workspace_id = ws_id.to_string();
        let active_tab_id = self
            .store
            .session
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .and_then(|w| w.active_tab_id.clone().or_else(|| w.tab_ids.first().cloned()));

        if let Some(tid) = active_tab_id {
            if let Some(ws) = self
                .store
                .session
                .workspaces
                .iter_mut()
                .find(|w| w.id == ws_id)
            {
                ws.active_tab_id = Some(tid.clone());
            }
            if let Some(tab) = self.store.session.tabs.iter().find(|t| t.id == tid) {
                self.omnibox_text = tab.url.clone();
            }
        } else {
            self.open_new_tab("aether://newtab", true);
            return;
        }
        self.store_dirty = true;
        self.sync_webviews();
    }

    fn create_workspace(&mut self, is_private: bool) {
        let count = self.store.session.workspaces.len() + 1;
        let ws_id = new_id();
        let name = if is_private {
            format!("InPrivate {count}")
        } else if count == 2 {
            "Work".to_string()
        } else {
            format!("Space {count}")
        };
        let profile_name = if is_private {
            format!("inprivate_{ws_id}")
        } else {
            BrowserStore::sanitize_profile_name(&format!("ws_{name}_{ws_id}"))
        };
        let tab_id = new_id();

        let ws = Workspace {
            id: ws_id.clone(),
            name,
            icon_name: if is_private {
                "shield".to_string()
            } else if count == 2 {
                "briefcase".to_string()
            } else {
                "layers".to_string()
            },
            profile_name: profile_name.clone(),
            is_private,
            accent_color: if is_private {
                "#EA580C".to_string()
            } else {
                "#0D9488".to_string()
            },
            tab_ids: vec![tab_id.clone()],
            active_tab_id: Some(tab_id.clone()),
        };

        self.store.session.workspaces.push(ws);
        self.store.session.tabs.push(TabState {
            id: tab_id.clone(),
            workspace_id: ws_id.clone(),
            is_shred: is_private,
            last_active_ms: now_millis(),
            ..TabState::default()
        });
        self.store.session.active_workspace_id = ws_id.clone();

        let policy = self.store.policy_for_site("");
        self.webview_manager.register_tab(
            &tab_id,
            &ws_id,
            &profile_name,
            is_private,
            is_private,
            "aether://newtab",
            policy,
        );
        self.omnibox_text = "aether://newtab".to_string();
        self.store_dirty = true;
        self.sync_webviews();
    }

    fn close_workspace(&mut self, ws_id: &str) {
        if ws_id == "default" || self.store.session.workspaces.len() <= 1 {
            return;
        }
        self.webview_manager.close_workspace(ws_id);
        self.store.session.tabs.retain(|t| t.workspace_id != ws_id);
        self.store.session.workspaces.retain(|w| w.id != ws_id);
        if self.store.session.active_workspace_id == ws_id
            && let Some(first) = self.store.session.workspaces.first()
        {
            self.store.session.active_workspace_id = first.id.clone();
        }
        if let Some(tab) = self.active_tab() {
            self.omnibox_text = tab.url.clone();
        }
        self.store_dirty = true;
        self.sync_webviews();
    }

    fn set_split_pane_count(&mut self, target_count: usize) {
        let clamped = target_count.clamp(1, 4);
        let Some(active_id) = self.active_tab_id() else {
            return;
        };
        let ws_id = self.store.session.active_workspace_id.clone();

        let old_group = self
            .store
            .session
            .tabs
            .iter()
            .find(|t| t.id == active_id)
            .and_then(|t| t.split_group.clone());

        if clamped == 1 {
            if let Some(gid) = old_group {
                for tab in &mut self.store.session.tabs {
                    if tab.workspace_id == ws_id && tab.split_group.as_deref() == Some(&gid) {
                        tab.split_group = None;
                    }
                }
            }
            self.store_dirty = true;
            self.sync_webviews();
            return;
        }

        let gid = old_group.unwrap_or_else(new_id);
        let mut group_tab_ids: Vec<String> = Vec::new();
        if let Some(ws) = self.store.session.workspaces.iter().find(|w| w.id == ws_id) {
            for tid in &ws.tab_ids {
                let in_same_group = self
                    .store
                    .session
                    .tabs
                    .iter()
                    .find(|t| &t.id == tid)
                    .is_some_and(|t| t.split_group.as_deref() == Some(&gid));
                if tid == &active_id || in_same_group {
                    group_tab_ids.push(tid.clone());
                }
            }
            for tid in &ws.tab_ids {
                if group_tab_ids.len() >= clamped {
                    break;
                }
                if !group_tab_ids.contains(tid)
                    && self
                        .store
                        .session
                        .tabs
                        .iter()
                        .find(|t| &t.id == tid)
                        .is_some_and(|t| t.split_group.is_none())
                {
                    group_tab_ids.push(tid.clone());
                }
            }
        }

        while group_tab_ids.len() < clamped {
            let new_tid = self.open_new_tab("aether://newtab", false);
            group_tab_ids.push(new_tid);
        }

        if group_tab_ids.len() > clamped {
            group_tab_ids.truncate(clamped);
        }

        for tab in &mut self.store.session.tabs {
            if tab.workspace_id == ws_id {
                if group_tab_ids.contains(&tab.id) {
                    tab.split_group = Some(gid.clone());
                } else if tab.split_group.as_deref() == Some(&gid) {
                    tab.split_group = None;
                }
            }
        }

        self.store_dirty = true;
        self.sync_webviews();
    }

    fn toggle_reader_mode(&mut self) {
        let Some(tab) = self.active_tab().cloned() else {
            return;
        };
        if parse_internal_route(&tab.url).is_some() {
            return;
        }
        if tab.reader_mode.is_some() {
            if let Some(t) = self.active_tab_mut() {
                t.reader_mode = None;
            }
            self.sync_webviews();
        } else {
            self.webview_manager.extract_reader_content(&tab.id);
        }
    }

    fn close_find_bar(&mut self) {
        self.show_find_bar = false;
        self.find_active_index = 0;
        self.find_match_count = 0;
        if let Some(id) = self.active_tab_id() {
            self.webview_manager.stop_find(&id);
        }
        self.sync_webviews();
    }

    fn update_active_site_override(
        &mut self,
        mutate_override: impl FnOnce(&mut SiteOverride, &BrowserStore),
        mutate_global: impl FnOnce(&mut aether_browser::store::Settings),
    ) {
        let active_url = self.active_tab().map(|t| t.url.clone()).unwrap_or_default();
        if parse_internal_route(&active_url).is_none()
            && let Some(site) = extract_etld_plus_one(&active_url)
        {
            let current = self.store.policy_for_site(&site);
            let mut ov = self
                .store
                .overrides
                .iter()
                .find(|o| o.site.eq_ignore_ascii_case(&site))
                .cloned()
                .unwrap_or(SiteOverride {
                    site,
                    mode: current.mode,
                    block_scripts: current.block_scripts,
                    https_first: current.https_first,
                });
            mutate_override(&mut ov, &self.store);
            self.store.set_site_override(ov);
            let _ = self.store.save_overrides();
            self.sync_all_tab_policies();
            if let Some(id) = self.active_tab_id() {
                self.webview_manager.reload(&id);
            }
            return;
        }

        mutate_global(&mut self.store.settings);
        let _ = self.store.save_settings();
        self.sync_all_tab_policies();
    }

    fn sync_all_tab_policies(&mut self) {
        let updates: Vec<(String, aether_browser::shields::SiteShieldsPolicy)> = self
            .store
            .session
            .tabs
            .iter()
            .map(|t| {
                let site = extract_etld_plus_one(&t.url).unwrap_or_default();
                (t.id.clone(), self.store.policy_for_site(&site))
            })
            .collect();
        for (tab_id, policy) in updates {
            self.webview_manager.update_tab_policy(&tab_id, policy);
        }
    }

    fn chrome_visibility(&self) -> ChromeVisibility {
        ChromeVisibility {
            vertical_tabs: self.store.settings.vertical_tabs,
            sidebar_collapsed: self.store.settings.sidebar_collapsed,
            compact_auto_hide: self.store.settings.compact_auto_hide,
            sidebar_hovered: self.sidebar_hovered,
            show_bookmarks_bar: self.store.settings.show_bookmarks_bar,
            show_find_bar: self.show_find_bar,
            fullscreen: self.fullscreen,
        }
    }

    fn visible_pane_tabs(&self) -> Vec<&TabState> {
        let ws_id = &self.store.session.active_workspace_id;
        let ws_tabs = self.workspace_tabs(ws_id);
        let Some(active) = self.active_tab() else {
            return Vec::new();
        };
        if let Some(gid) = active.split_group.as_deref() {
            let mut panes: Vec<&TabState> = ws_tabs
                .into_iter()
                .filter(|t| t.split_group.as_deref() == Some(gid))
                .take(4)
                .collect();
            if !panes.iter().any(|t| t.id == active.id) {
                panes.insert(0, active);
                panes.truncate(4);
            }
            panes
        } else {
            vec![active]
        }
    }

    fn pane_rect_for_tab(&self, tab_id: &str) -> Option<PaneRect> {
        let panes = self.visible_pane_tabs();
        let idx = panes.iter().position(|t| t.id == tab_id)?;
        let vp = compute_viewport_rect(
            self.main_size.width,
            self.main_size.height,
            self.scale_factor,
            self.metrics,
            self.chrome_visibility(),
        );
        let rects = compute_split_panes(vp, panes.len(), self.scale_factor, self.metrics.split_gap);
        rects.into_iter().nth(idx)
    }

    fn sync_webviews(&mut self) {
        let Some(main_hwnd) = self.main_hwnd else {
            return;
        };
        let pane_tabs = self.visible_pane_tabs();
        let vp = compute_viewport_rect(
            self.main_size.width,
            self.main_size.height,
            self.scale_factor,
            self.metrics,
            self.chrome_visibility(),
        );
        let rects = compute_split_panes(
            vp,
            pane_tabs.len(),
            self.scale_factor,
            self.metrics.split_gap,
        );

        let slots: Vec<PaneSlot> = pane_tabs
            .iter()
            .zip(rects.iter())
            .map(|(tab, &rect)| PaneSlot {
                tab_id: tab.id.clone(),
                rect,
                is_web_content: parse_internal_route(&tab.url).is_none()
                    && tab.reader_mode.is_none()
                    && !self.active_threats.contains_key(&tab.id),
            })
            .collect();

        self.webview_manager.sync_layout(&main_hwnd, &slots);
        let active_web_ids: Vec<String> = slots
            .iter()
            .filter(|s| s.is_web_content)
            .map(|s| s.tab_id.clone())
            .collect();
        for tab in &mut self.store.session.tabs {
            if active_web_ids.contains(&tab.id) {
                tab.discarded = false;
            }
        }
    }

    fn workspace_tabs(&self, ws_id: &str) -> Vec<&TabState> {
        let Some(ws) = self.store.session.workspaces.iter().find(|w| w.id == ws_id) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(ws.tab_ids.len());
        for tid in &ws.tab_ids {
            if let Some(tab) = self.store.session.tabs.iter().find(|t| &t.id == tid) {
                out.push(tab);
            }
        }
        out
    }

    fn active_workspace(&self) -> Option<&Workspace> {
        self.store
            .session
            .workspaces
            .iter()
            .find(|w| w.id == self.store.session.active_workspace_id)
    }

    fn active_tab_id(&self) -> Option<String> {
        self.active_workspace()
            .and_then(|w| w.active_tab_id.clone().or_else(|| w.tab_ids.first().cloned()))
    }

    fn active_tab(&self) -> Option<&TabState> {
        let tid = self.active_tab_id()?;
        self.store.session.tabs.iter().find(|t| t.id == tid)
    }

    fn active_tab_mut(&mut self) -> Option<&mut TabState> {
        let tid = self.active_tab_id()?;
        self.store.session.tabs.iter_mut().find(|t| t.id == tid)
    }

    fn refresh_win32_dpi(&mut self) {
        if let Some(hwnd_ref) = self.main_hwnd {
            self.scale_factor = query_hwnd_scale(hwnd_ref.as_hwnd(), self.scale_factor);
        }
    }

    fn main_window_physical_pos(&self) -> (i32, i32) {
        if let Some(hwnd_ref) = self.main_hwnd {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd_ref.as_hwnd(), &mut rect) }.is_ok() {
                return (rect.left, rect.top);
            }
        }
        (
            (self.main_pos.x * self.scale_factor).round() as i32,
            (self.main_pos.y * self.scale_factor).round() as i32,
        )
    }

    fn shutdown_and_exit(&mut self) -> Task<Message> {
        if self.shutting_down {
            return iced::exit();
        }
        self.shutting_down = true;
        diag_log("AetherBrowser shutting down cleanly");
        self.webview_manager.shutdown();
        if let Err(err) = self.store.save_all() {
            diag_error(&format!("shutdown save_all failed: {err}"));
        }

        let mut tasks = Vec::new();
        if let Some(popup) = self.active_popup.take() {
            tasks.push(window::close(popup.id));
        }
        tasks.push(window::close(self.main_window_id));
        tasks.push(iced::exit());
        Task::batch(tasks)
    }
}

fn spawn_filter_refresh_task(
    data_dir: PathBuf,
    lists: Vec<FilterListSpec>,
    custom_rules: Vec<String>,
) -> Task<Message> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("aether-shields-refresh".to_string())
        .spawn(move || {
            let res = ShieldsEngine::refresh_lists_blocking(&data_dir, &lists, &custom_rules);
            let _ = tx.send(res);
        });
    Task::perform(
        async move {
            match rx.await {
                Ok(Ok(engine)) => Ok(RefreshedEngine(engine)),
                Ok(Err(e)) => Err(e),
                Err(_) => Err("filter refresh worker cancelled".to_string()),
            }
        },
        Message::FilterRefreshFinished,
    )
}

fn webview_event_stream() -> impl Stream<Item = WebViewEvent> {
    stream::channel(256, async move |mut output| {
        let rx = WEBVIEW_EVENT_RX
            .get()
            .and_then(|m| m.lock().ok().and_then(|mut g| g.take()));
        let Some(mut rx) = rx else {
            std::future::pending::<()>().await;
            return;
        };
        use iced::futures::SinkExt;
        while let Some(ev) = rx.recv().await {
            if output.send(ev).await.is_err() {
                break;
            }
        }
    })
}

fn filter_runtime_keyboard(
    ev: event::Event,
    _status: event::Status,
    _win: window::Id,
) -> Option<Message> {
    let event::Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        physical_key,
        modifiers,
        repeat,
        ..
    }) = ev
    else {
        return None;
    };

    if matches!(key, Key::Named(key::Named::ArrowUp)) && modifiers.is_empty() {
        return Some(Message::MenuNavigate(-1));
    }
    if matches!(key, Key::Named(key::Named::ArrowDown)) && modifiers.is_empty() {
        return Some(Message::MenuNavigate(1));
    }

    let shortcut = map_iced_shortcut(&key, physical_key, modifiers)?;
    if repeat
        && matches!(
            shortcut,
            BrowserShortcut::NewTab
                | BrowserShortcut::CloseTab
                | BrowserShortcut::ReopenClosedTab
                | BrowserShortcut::CommandPalette
                | BrowserShortcut::ToggleShields
                | BrowserShortcut::SplitPane
                | BrowserShortcut::Fullscreen
                | BrowserShortcut::DevTools
                | BrowserShortcut::Quit
        )
    {
        return None;
    }
    Some(Message::Shortcut(shortcut))
}

fn map_iced_shortcut(
    key: &Key,
    physical_key: key::Physical,
    modifiers: Modifiers,
) -> Option<BrowserShortcut> {
    let ctrl = modifiers.control();
    let shift = modifiers.shift();
    let alt = modifiers.alt();

    if ctrl && !shift && !alt {
        if let Some(ch) = key.to_latin(physical_key) {
            return match ch.to_ascii_lowercase() {
                't' => Some(BrowserShortcut::NewTab),
                'w' => Some(BrowserShortcut::CloseTab),
                'l' => Some(BrowserShortcut::FocusOmnibox),
                'k' => Some(BrowserShortcut::CommandPalette),
                'f' => Some(BrowserShortcut::FindInPage),
                'r' => Some(BrowserShortcut::Reload),
                'q' => Some(BrowserShortcut::Quit),
                '\\' => Some(BrowserShortcut::SplitPane),
                _ => None,
            };
        }
        if matches!(
            physical_key,
            key::Physical::Code(key::Code::Backslash)
        ) {
            return Some(BrowserShortcut::SplitPane);
        }
        return None;
    }

    if ctrl && shift && !alt {
        if let Some(ch) = key.to_latin(physical_key) {
            return match ch.to_ascii_lowercase() {
                'n' => Some(BrowserShortcut::NewShredTab),
                't' => Some(BrowserShortcut::ReopenClosedTab),
                's' => Some(BrowserShortcut::ToggleShields),
                _ => None,
            };
        }
        return None;
    }

    if !ctrl && !shift && !alt {
        return match key {
            Key::Named(key::Named::F2) => Some(BrowserShortcut::CommandPalette),
            Key::Named(key::Named::F5) => Some(BrowserShortcut::Reload),
            Key::Named(key::Named::F11) => Some(BrowserShortcut::Fullscreen),
            Key::Named(key::Named::F12) => Some(BrowserShortcut::DevTools),
            Key::Named(key::Named::Escape) => Some(BrowserShortcut::Escape),
            _ => None,
        };
    }

    if !ctrl && !shift && alt {
        return match key {
            Key::Named(key::Named::ArrowLeft) => Some(BrowserShortcut::Back),
            Key::Named(key::Named::ArrowRight) => Some(BrowserShortcut::Forward),
            _ => None,
        };
    }

    None
}

fn make_window_non_activating(hwnd: HWND) {
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_style = ex_style | (WS_EX_NOACTIVATE.0 as isize) | (WS_EX_TOOLWINDOW.0 as isize);
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_style);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

fn initial_window_size() -> Size {
    let mut rect = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut rect).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() {
        let dpi = unsafe { GetDpiForSystem() };
        let scale = if dpi >= 48 {
            (dpi as f32 / 96.0).max(0.5)
        } else {
            1.0
        };
        let work_w = ((rect.right - rect.left) as f32 / scale).max(720.0);
        let work_h = ((rect.bottom - rect.top) as f32 / scale).max(480.0);
        Size::new(
            (work_w - 40.0).clamp(720.0, 1360.0),
            (work_h - 40.0).clamp(480.0, 860.0),
        )
    } else {
        Size::new(1240.0, 720.0)
    }
}

fn query_hwnd_scale(hwnd: HWND, fallback: f32) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi >= 48 {
        (dpi as f32 / 96.0).max(0.5)
    } else {
        fallback.max(0.5)
    }
}

fn peek_webview_rect(win_size: Size, scale_factor: f32) -> PaneRect {
    let s = scale_factor.max(0.5);
    let y = (LINK_PEEK_HEADER_HEIGHT * s).round() as i32;
    let w = (win_size.width * s).round() as i32;
    let h = ((win_size.height - LINK_PEEK_HEADER_HEIGHT).max(1.0) * s).round() as i32;
    PaneRect {
        pane_index: 0,
        x: 0,
        y,
        width: w.max(1),
        height: h.max(1),
    }
}

fn internal_route_title(url: &str) -> Option<&'static str> {
    parse_internal_route(url).map(|r| match r {
        InternalRoute::NewTab => "New Tab",
        InternalRoute::Settings => "Settings",
        InternalRoute::History => "History",
        InternalRoute::Bookmarks => "Bookmarks",
        InternalRoute::Downloads => "Downloads",
    })
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn main() -> iced::Result {
    let data_dir = resolve_data_dir();
    let debug = std::env::var("AETHER_DEBUG")
        .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    hooks::init_diagnostics(&data_dir, debug);
    webview::prune_stale_ephemeral_profiles(&data_dir.join("profiles"));

    let store = BrowserStore::load(data_dir.clone());
    let shields = Arc::new(ShieldsEngine::load_or_init(
        &data_dir,
        &store.settings.filter_lists,
        &store.settings.custom_filters,
    ));
    let (event_tx, event_rx) = unbounded_channel::<WebViewEvent>();

    let _ = DownloadRegistry::default_downloads_dir();
    let _ = WEBVIEW_EVENT_RX.set(Mutex::new(Some(event_rx)));
    let _ = BOOT_RESOURCES.set(Mutex::new(Some(BootResources {
        data_dir,
        store,
        shields,
        event_tx,
    })));

    iced::daemon(BrowserApp::boot, BrowserApp::update, BrowserApp::view)
        .title(BrowserApp::title)
        .subscription(BrowserApp::subscription)
        .theme(BrowserApp::theme)
        .font(LUCIDE_FONT_BYTES)
        .run()
}
