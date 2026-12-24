use std::borrow::Cow;

use aether_browser::shields::{ShieldsMode, ThreatVerdict};
use aether_browser::store::{
    Bookmark, DnsProvider, DownloadRecord, DownloadStatus, HistoryEntry, PrivacyStats, ProxyMode,
    ReaderArticle, Settings, Workspace,
};
use aether_browser::util::{InternalRoute, SearchEngine, extract_host, internal_route_url};
use iced::widget::{
    button, column, container, progress_bar, row, rule, scrollable, space, text, text_input,
    toggler,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, font};
use lucide_icons::iced::{
    icon_alert_triangle, icon_arrow_left, icon_book, icon_book_open, icon_bookmark, icon_briefcase,
    icon_check, icon_code, icon_compass, icon_cpu, icon_download, icon_eraser, icon_external_link,
    icon_file_down, icon_filter, icon_flame, icon_folder, icon_globe, icon_hard_drive,
    icon_eye_off, icon_history, icon_home, icon_layers, icon_lock, icon_moon, icon_pause, icon_play, icon_plus,
    icon_refresh_cw, icon_search, icon_server, icon_settings, icon_shield, icon_shield_alert,
    icon_shield_check, icon_shield_off, icon_sliders_horizontal, icon_star, icon_sun,
    icon_terminal, icon_trash_2, icon_user, icon_x, icon_zap,
};

use super::theme::{self, AetherPalette};

const MAX_HISTORY_VISIBLE: usize = 200;
const MAX_BOOKMARKS_VISIBLE: usize = 200;

#[derive(Debug, Clone)]
pub enum PageEvent {
    NewTabSearchChanged(String),
    SubmitNewTabSearch,
    OpenUrl(String),
    SelectWorkspace(String),
    SetThemeDark(bool),
    SetVerticalTabs(bool),
    SetCompactAutoHide(bool),
    SetShowBookmarksBar(bool),
    SetSearchEngine(SearchEngine),
    SetCustomSearchTemplate(String),
    SetDefaultShieldsMode(ShieldsMode),
    SetHttpsFirst(bool),
    SetStripTracking(bool),
    SetAntiFingerprint(bool),
    SetBlockScriptsDefault(bool),
    SetBlockAnnoyances(bool),
    SetMalwarePhishingShield(bool),
    SetWebRtcProtection(bool),
    SetHibernationTimeout(u64),
    SetMaxActiveWebviews(u8),
    SetDiscardInactiveTabs(bool),
    SetLowMemoryMode(bool),
    SetBlockPrefetch(bool),
    ReclaimMemoryNow,
    SetDownloadStreams(u8),
    SetSegmentedDownloads(bool),
    SetWarnDangerousDownloads(bool),
    SetDnsProvider(DnsProvider),
    SetCustomDohUrl(String),
    SetProxyMode(ProxyMode),
    SetProxyHost(String),
    SetProxyPort(String),
    ApplyNetworkSettings,
    NewShredTab,
    ThreatGoBack,
    ThreatProceed(String),
    ToggleFilterList(String, bool),
    RefreshFilterLists,
    CustomFilterInputChanged(String),
    AddCustomFilter,
    RemoveCustomFilter(usize),
    HistoryQueryChanged(String),
    DeleteHistoryEntry(String),
    ClearHistory,
    BookmarksQueryChanged(String),
    NewBookmarkTitleChanged(String),
    NewBookmarkUrlChanged(String),
    AddBookmark,
    DeleteBookmark(String),
    PauseDownload(String),
    ResumeDownload(String),
    CancelDownload(String),
    OpenDownload(String),
    RevealDownload(String),
    ExitReaderMode,
}

#[derive(Debug, Clone, Default)]
pub struct PageViewState<'a> {
    pub dark: bool,
    pub newtab_query: &'a str,
    pub active_workspace_id: &'a str,
    pub workspaces: &'a [Workspace],
    pub settings: Cow<'a, Settings>,
    pub stats: Cow<'a, PrivacyStats>,
    pub custom_filter_input: &'a str,
    pub filter_refresh_in_progress: bool,
    pub filter_status_message: Option<&'a str>,
    pub history: &'a [HistoryEntry],
    pub history_query: &'a str,
    pub bookmarks: &'a [Bookmark],
    pub bookmarks_query: &'a str,
    pub new_bookmark_title: &'a str,
    pub new_bookmark_url: &'a str,
    pub downloads: &'a [DownloadRecord],
    pub memory_mb: u32,
    pub memory_processes: usize,
    pub live_webviews: usize,
    pub custom_doh_input: &'a str,
    pub proxy_host_input: &'a str,
    pub proxy_port_input: &'a str,
    pub network_restart_needed: bool,
    pub shred_tab_active: bool,
    pub active_threat: Option<&'a (String, ThreatVerdict)>,
}

pub fn view_internal_page<'a>(
    route: InternalRoute,
    state: &PageViewState<'a>,
) -> Element<'a, PageEvent> {
    let p = theme::palette(state.dark);
    let inner: Element<'a, PageEvent> = match route {
        InternalRoute::NewTab => view_new_tab(state, p),
        InternalRoute::Settings => view_settings(state, p),
        InternalRoute::History => view_history(state, p),
        InternalRoute::Bookmarks => view_bookmarks(state, p),
        InternalRoute::Downloads => view_downloads(state, p),
    };

    let body = container(inner)
        .width(Length::Fill)
        .padding([28, 32])
        .align_x(iced::alignment::Horizontal::Center);

    container(
        scrollable(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::aether_scrollable),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::canvas_container)
    .into()
}

pub fn view_reader_mode<'a>(
    article: &'a ReaderArticle,
    source_url: &'a str,
    dark: bool,
) -> Element<'a, PageEvent> {
    let p = theme::palette(dark);
    let source_host = extract_host(source_url).unwrap_or_else(|| source_url.to_string());

    let top_bar = container(
        row![
            button(
                row![
                    icon_arrow_left().size(15),
                    text("Exit Reader Mode").size(13).font(semibold_font()),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .style(theme::surface_button)
            .on_press(PageEvent::ExitReaderMode),
            space::horizontal(),
            row![
                icon_book_open().size(14).color(p.accent_text),
                text(source_host).size(13).color(p.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([12, 16])
    .style(theme::surface_card);

    let title_text = if article.title.trim().is_empty() {
        "Untitled Article"
    } else {
        article.title.as_str()
    };

    let mut article_col = column![
        text(title_text)
            .size(30)
            .line_height(1.25)
            .font(bold_font())
            .color(p.text),
    ]
    .spacing(12);

    if let Some(byline) = article.byline.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        article_col = article_col.push(text(byline).size(14).color(p.text_muted));
    }

    article_col = article_col.push(rule::horizontal(1).style(theme::subtle_rule));

    if article.paragraphs.is_empty() {
        article_col = article_col.push(
            container(
                column![
                    text("No article body paragraphs could be extracted from this page.")
                        .size(15)
                        .color(p.text),
                    text("Exit Reader Mode to view the original layout.")
                        .size(13)
                        .color(p.text_muted),
                ]
                .spacing(6),
            )
            .padding(20)
            .width(Length::Fill)
            .style(theme::muted_card),
        );
    } else {
        for para in &article.paragraphs {
            article_col = article_col.push(
                text(para.as_str())
                    .size(17)
                    .line_height(1.65)
                    .color(p.text),
            );
        }
    }

    let article_surface = container(article_col)
        .padding([32, 36])
        .width(Length::Fill)
        .style(theme::surface_card);

    let content = column![top_bar, article_surface]
        .spacing(20)
        .max_width(720)
        .width(Length::Fill);

    container(
        scrollable(
            container(content)
                .width(Length::Fill)
                .padding([28, 32])
                .align_x(iced::alignment::Horizontal::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::aether_scrollable),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::canvas_container)
    .into()
}

fn view_new_tab<'a>(state: &PageViewState<'a>, p: AetherPalette) -> Element<'a, PageEvent> {
    let settings = state.settings.as_ref();
    let stats = state.stats.as_ref();

    let mut ws_row = row![].spacing(8).align_y(Alignment::Center);
    for ws in state.workspaces {
        let is_active = ws.id == state.active_workspace_id;
        let ws_accent = theme::parse_hex_color(&ws.accent_color).unwrap_or(p.accent_text);
        let ws_icon = workspace_icon(&ws.icon_name, ws.is_private)
            .size(14)
            .color(if is_active {
                p.on_accent
            } else {
                ws_accent
            });
        let label_text = if ws.is_private {
            format!("{} (Shred)", ws.name)
        } else {
            ws.name.clone()
        };
        let ws_id = ws.id.clone();

        ws_row = ws_row.push(
            button(
                row![ws_icon, text(label_text).size(13)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(move |t, s| theme::subtle_pill_button(t, is_active, s))
            .on_press(PageEvent::SelectWorkspace(ws_id)),
        );
    }

    ws_row = ws_row.push(
        button(
            row![
                icon_flame().size(13).color(p.shred),
                text("New Shred Tab").size(12).font(semibold_font()).color(p.shred),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([6, 11])
        .style(move |t, s| theme::subtle_pill_button(t, false, s))
        .on_press(PageEvent::NewShredTab),
    );

    let internal_nav = row![
        nav_shortcut_button(
            icon_bookmark().size(14),
            "Bookmarks",
            InternalRoute::Bookmarks,
            p
        ),
        nav_shortcut_button(icon_history().size(14), "History", InternalRoute::History, p),
        nav_shortcut_button(
            icon_download().size(14),
            "Downloads",
            InternalRoute::Downloads,
            p
        ),
        nav_shortcut_button(
            icon_settings().size(14),
            "Settings",
            InternalRoute::Settings,
            p
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let top_strip = row![
        ws_row.wrap().vertical_spacing(8),
        space::horizontal(),
        internal_nav,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let active_ws_private = state.shred_tab_active
        || state
            .workspaces
            .iter()
            .find(|w| w.id == state.active_workspace_id)
            .is_some_and(|w| w.is_private);

    let brand_icon = if active_ws_private {
        icon_flame().size(28).color(p.shred)
    } else {
        icon_shield_check().size(28).color(p.accent_text)
    };

    let hero_title = if active_ws_private {
        "Zero-Trace Shred Tab"
    } else {
        "AetherBrowser"
    };
    let hero_subtitle = if active_ws_private {
        "Everything is isolated in memory and temp storage and wiped immediately when this tab closes."
    } else {
        "Liquid Glass workspace shell, Brave-grade Shields, encrypted DNS, and Plexo multi-stream downloads."
    };

    let header_block = column![
        row![
            brand_icon,
            text(hero_title).size(28).font(bold_font()).color(p.text),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        text(hero_subtitle).size(14).color(p.text_muted),
    ]
    .spacing(6);

    let search_placeholder = format!(
        "Search with {} or enter website name",
        settings.search_engine.label()
    );
    let search_box = container(
        row![
            icon_search().size(17).color(p.text_muted),
            text_input(&search_placeholder, state.newtab_query)
                .on_input(PageEvent::NewTabSearchChanged)
                .on_submit(PageEvent::SubmitNewTabSearch)
                .size(15)
                .padding([10, 10])
                .style(theme::omnibox_input),
            button(
                row![text("Search").size(13).font(semibold_font())]
                    .align_y(Alignment::Center),
            )
            .padding([9, 18])
            .style(move |t, s| {
                let mut st = theme::accent_button(t, s);
                st.border.radius = 999.0.into();
                st
            })
            .on_press(PageEvent::SubmitNewTabSearch),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([6, 12])
    .width(Length::Fill)
    .style(theme::omnibox_capsule);

    let net_pill = if settings.proxy_mode != ProxyMode::Direct {
        format!("{} • {}", settings.dns_provider.label(), settings.proxy_mode.label())
    } else {
        format!("DoH: {}", settings.dns_provider.label())
    };
    let ram_label = if state.memory_mb > 0 {
        format!("{} MB", state.memory_mb)
    } else {
        "Idle".to_string()
    };

    let privacy_report = container(
        column![
            row![
                icon_shield_check().size(16).color(p.shields_active),
                text("Live Telemetry & Protection")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
                space::horizontal(),
                text(net_pill).size(12).color(p.text_muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            rule::horizontal(1).style(theme::subtle_rule),
            row![
                stat_metric(
                    icon_shield_check().size(18).color(p.shields_active),
                    "Ads & Trackers Blocked",
                    format_count(stats.total_blocked),
                    format!("{} trackers prevented", format_count(stats.trackers_blocked)),
                    p,
                ),
                rule::vertical(1).style(theme::subtle_rule),
                stat_metric(
                    icon_hard_drive().size(18).color(p.accent_text),
                    "Bandwidth Saved",
                    format_bytes(stats.total_bytes_saved),
                    format!("{} HTTPS upgrades", format_count(stats.https_upgrades)),
                    p,
                ),
                rule::vertical(1).style(theme::subtle_rule),
                stat_metric(
                    icon_cpu().size(18).color(p.accent_text),
                    "Browser Memory",
                    ram_label,
                    format!("{} live WebViews", state.live_webviews),
                    p,
                ),
            ]
            .spacing(16)
            .height(Length::Shrink)
            .width(Length::Fill),
        ]
        .spacing(14),
    )
    .padding(18)
    .width(Length::Fill)
    .style(theme::surface_card);

    let mut links_wrap = row![].spacing(12);
    for link in &settings.quick_links {
        let host = extract_host(&link.url).unwrap_or_else(|| link.url.clone());
        let url = link.url.clone();
        let title = if link.title.trim().is_empty() {
            host.clone()
        } else {
            link.title.clone()
        };

        let icon_badge = container(icon_globe().size(16).color(p.accent_text))
            .width(Length::Fixed(34.0))
            .height(Length::Fixed(34.0))
            .center_x(Length::Fixed(34.0))
            .center_y(Length::Fixed(34.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(p.accent_subtle)),
                border: Border {
                    color: Color { a: 0.22, ..p.accent_text },
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            });

        let tile = button(
            row![
                icon_badge,
                column![
                    text(title).size(13).font(semibold_font()).color(p.text),
                    text(host).size(11).color(p.text_muted),
                ]
                .spacing(2),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fixed(172.0)),
        )
        .padding([10, 12])
        .style(theme::surface_button)
        .on_press(PageEvent::OpenUrl(url));

        links_wrap = links_wrap.push(tile);
    }

    let quick_links_section: Element<'a, PageEvent> = if settings.quick_links.is_empty() {
        container(
            text("No favorites configured yet. Bookmark sites from the address bar to keep them handy.")
                .size(13)
                .color(p.text_muted),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::muted_card)
        .into()
    } else {
        column![
            text("Favorites")
                .size(15)
                .font(semibold_font())
                .color(p.text),
            links_wrap.wrap().vertical_spacing(12),
        ]
        .spacing(10)
        .width(Length::Fill)
        .into()
    };

    column![
        top_strip,
        space().height(16),
        header_block,
        search_box,
        quick_links_section,
        privacy_report,
    ]
    .spacing(20)
    .max_width(880)
    .width(Length::Fill)
    .into()
}

fn view_settings<'a>(state: &PageViewState<'a>, p: AetherPalette) -> Element<'a, PageEvent> {
    let settings = state.settings.as_ref();

    let header = page_header(
        icon_settings().size(22).color(p.accent_text),
        "Settings",
        "Configure appearance, search, Shields privacy defaults, hibernation, and filter lists.",
        p,
    );

    let appearance_card = section_card(
        "Appearance & Chrome Layout",
        column![
            setting_toggle_row(
                if settings.theme_dark {
                    icon_moon().size(16).color(p.accent_text)
                } else {
                    icon_sun().size(16).color(p.cta)
                },
                "Dark Appearance",
                "Use Aether's macOS Graphite palette across chrome and internal views.",
                settings.theme_dark,
                PageEvent::SetThemeDark,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_sliders_horizontal().size(16).color(p.text_muted),
                "Vertical Tab Sidebar",
                "Switch from the horizontal tab strip to a collapsible vertical sidebar.",
                settings.vertical_tabs,
                PageEvent::SetVerticalTabs,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_eye_off().size(16).color(p.text_muted),
                "Compact Auto-Hide Sidebar",
                "Collapse vertical sidebar to a slim rail until hovered.",
                settings.compact_auto_hide,
                PageEvent::SetCompactAutoHide,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_bookmark().size(16).color(p.text_muted),
                "Show Bookmarks Bar",
                "Display saved bookmarks directly below the navigation toolbar.",
                settings.show_bookmarks_bar,
                PageEvent::SetShowBookmarksBar,
                p,
            ),
        ]
        .spacing(12)
        .into(),
        p,
    );

    let engines = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Startpage,
        SearchEngine::BraveSearch,
        SearchEngine::Google,
        SearchEngine::Kagi,
        SearchEngine::Custom,
    ];
    let mut engine_pills = row![].spacing(4);
    for engine in engines {
        let selected = settings.search_engine == engine;
        engine_pills = engine_pills.push(
            button(text(engine.label()).size(12).font(semibold_font()))
                .padding([6, 12])
                .style(move |t, s| theme::segmented_button(t, selected, s))
                .on_press(PageEvent::SetSearchEngine(engine)),
        );
    }
    let engine_segmented = container(engine_pills.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let mut search_col = column![
        text("Default Search Engine")
            .size(14)
            .font(semibold_font())
            .color(p.text),
        engine_segmented,
    ]
    .spacing(10);

    if settings.search_engine == SearchEngine::Custom {
        let template_val = settings.custom_search_template.as_deref().unwrap_or("");
        search_col = search_col.push(
            column![
                text("Custom Search URL Template (use {query} or %s)")
                    .size(13)
                    .color(p.text_muted),
                text_input("https://search.example.com/?q={query}", template_val)
                    .on_input(PageEvent::SetCustomSearchTemplate)
                    .padding([8, 12])
                    .size(14)
                    .style(theme::search_input),
            ]
            .spacing(6),
        );
    }
    let search_card = section_card("Search", search_col.into(), p);

    let modes = [
        (ShieldsMode::Standard, "Standard", "Blocks 3rd-party ads & trackers"),
        (ShieldsMode::Aggressive, "Aggressive", "Blocks 1st & 3rd-party trackers"),
        (ShieldsMode::Disabled, "Disabled", "No content filtering by default"),
    ];
    let mut mode_row = row![].spacing(4);
    for (mode, title, desc) in modes {
        let selected = settings.default_shields_mode == mode;
        mode_row = mode_row.push(
            button(
                column![
                    text(title).size(13).font(semibold_font()),
                    text(desc).size(11),
                ]
                .spacing(2),
            )
            .padding([8, 14])
            .style(move |t, s| theme::segmented_button(t, selected, s))
            .on_press(PageEvent::SetDefaultShieldsMode(mode)),
        );
    }
    let mode_segmented = container(mode_row.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let shields_card = section_card(
        "Privacy & Shields Defaults",
        column![
            column![
                text("Default Shields Mode")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
                mode_segmented,
            ]
            .spacing(8),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_lock().size(16).color(p.shields_active),
                "HTTPS-First Upgrades",
                "Automatically upgrade HTTP requests to HTTPS with one-shot fallback on TLS failure.",
                settings.https_first,
                PageEvent::SetHttpsFirst,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_shield().size(16).color(p.accent_text),
                "Strip Tracking Parameters",
                "Remove utm_*, fbclid, gclid, and other tracking parameters from URLs.",
                settings.strip_tracking_params,
                PageEvent::SetStripTracking,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_shield_alert().size(16).color(p.accent_text),
                "Anti-Fingerprinting Protection",
                "Harden canvas readback and clamp hardware telemetry signals.",
                settings.anti_fingerprint,
                PageEvent::SetAntiFingerprint,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_shield_off().size(16).color(p.cta),
                "Block Scripts by Default",
                "Block external scripts unless allowed via per-site Shields override.",
                settings.block_scripts_default,
                PageEvent::SetBlockScriptsDefault,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_eraser().size(16).color(p.accent_text),
                "Hide Cookie Consent & Annoyance Overlays",
                "Auto-hide cookie banners, newsletter walls, and intrusive popups.",
                settings.block_annoyances,
                PageEvent::SetBlockAnnoyances,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_alert_triangle().size(16).color(p.destructive),
                "Malware, Phishing & Homograph Threat Shield",
                "Intercept deceptive credential traps, punycode lookalikes, and malicious hosts.",
                settings.malware_phishing_shield,
                PageEvent::SetMalwarePhishingShield,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_lock().size(16).color(p.shields_active),
                "WebRTC Local-IP Leak Protection",
                "Force relay-only ICE candidates so local IP addresses stay private.",
                settings.webrtc_protection,
                PageEvent::SetWebRtcProtection,
                p,
            ),
        ]
        .spacing(12)
        .into(),
        p,
    );

    let hibernation_presets: &[(u64, &str)] = &[
        (0, "Disabled"),
        (120, "2 min"),
        (300, "5 min"),
        (600, "10 min"),
        (1800, "30 min"),
    ];
    let mut hib_row = row![].spacing(4);
    for &(secs, label) in hibernation_presets {
        let selected = settings.hibernation_timeout_secs == secs;
        hib_row = hib_row.push(
            button(text(label).size(12).font(semibold_font()))
                .padding([6, 12])
                .style(move |t, s| theme::segmented_button(t, selected, s))
                .on_press(PageEvent::SetHibernationTimeout(secs)),
        );
    }
    let hib_segmented = container(hib_row.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let cap_presets: &[u8] = &[2, 4, 6, 8, 12];
    let mut cap_row = row![].spacing(4);
    for &cap in cap_presets {
        let selected = settings.max_active_webviews == cap;
        cap_row = cap_row.push(
            button(text(format!("{cap} tabs")).size(12).font(semibold_font()))
                .padding([6, 11])
                .style(move |t, s| theme::segmented_button(t, selected, s))
                .on_press(PageEvent::SetMaxActiveWebviews(cap)),
        );
    }
    let cap_segmented = container(cap_row.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let ram_summary = if state.memory_mb > 0 {
        format!(
            "Using {} MB across {} processes ({} live WebViews)",
            state.memory_mb, state.memory_processes, state.live_webviews
        )
    } else {
        format!("{} live WebViews active", state.live_webviews)
    };

    let hibernation_card = section_card(
        "Low-RAM Engine & Memory Control",
        column![
            row![
                icon_cpu().size(16).color(p.accent_text),
                column![
                    text(ram_summary)
                        .size(14)
                        .font(semibold_font())
                        .color(p.text),
                    text("Automatically suspend and unload inactive tabs down to 0 MB renderer RAM.")
                        .size(12)
                        .color(p.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(
                    row![icon_zap().size(13), text("Reclaim Memory Now").size(12).font(semibold_font())]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([7, 13])
                .style(theme::accent_button)
                .on_press(PageEvent::ReclaimMemoryNow),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_cpu().size(16).color(p.shields_active),
                "Low-Memory Chromium Mode",
                "Consolidate site processes, cap renderer count, and disable telemetry/background tasks.",
                settings.low_memory_mode,
                PageEvent::SetLowMemoryMode,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_moon().size(16).color(p.accent_text),
                "Unload Inactive Tabs Completely (0 MB)",
                "Destroy background tab WebViews cleanly on idle and reload seamlessly on focus.",
                settings.discard_inactive_tabs,
                PageEvent::SetDiscardInactiveTabs,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_shield().size(16).color(p.text_muted),
                "Disable Speculative Prefetch & Preload",
                "Stop pre-resolving unclicked links to cut RAM spikes and unwanted network calls.",
                settings.block_prefetch,
                PageEvent::SetBlockPrefetch,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            column![
                text("Max Simultaneous Live WebViews (LRU Eviction Cap)")
                    .size(13)
                    .font(semibold_font())
                    .color(p.text),
                cap_segmented,
            ]
            .spacing(6),
            column![
                text("Hibernate Background Tabs After:")
                    .size(13)
                    .font(semibold_font())
                    .color(p.text),
                hib_segmented,
            ]
            .spacing(6),
        ]
        .spacing(12)
        .into(),
        p,
    );

    let stream_presets: &[u8] = &[2, 4, 8, 12, 16];
    let mut stream_row = row![].spacing(4);
    for &cnt in stream_presets {
        let selected = settings.download_streams == cnt;
        stream_row = stream_row.push(
            button(text(format!("{cnt} streams")).size(12).font(semibold_font()))
                .padding([6, 11])
                .style(move |t, s| theme::segmented_button(t, selected, s))
                .on_press(PageEvent::SetDownloadStreams(cnt)),
        );
    }
    let streams_segmented = container(stream_row.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let downloads_card = section_card(
        "Plexo Multi-Stream Download Engine",
        column![
            setting_toggle_row(
                icon_download().size(16).color(p.accent_text),
                "Multi-Stream HTTP Range Acceleration",
                "Split downloads into concurrent byte-range streams with idle-worker tail racing.",
                settings.segmented_downloads_enabled,
                PageEvent::SetSegmentedDownloads,
                p,
            ),
            rule::horizontal(1).style(theme::subtle_rule),
            column![
                text("Parallel Streams per Download")
                    .size(13)
                    .font(semibold_font())
                    .color(p.text),
                streams_segmented,
            ]
            .spacing(6),
            rule::horizontal(1).style(theme::subtle_rule),
            setting_toggle_row(
                icon_alert_triangle().size(16).color(p.cta),
                "Warn on Executable & Script Downloads",
                "Flag .exe, .msi, .ps1, .bat, and script payloads before opening.",
                settings.warn_dangerous_downloads,
                PageEvent::SetWarnDangerousDownloads,
                p,
            ),
        ]
        .spacing(12)
        .into(),
        p,
    );

    let dns_providers = [
        DnsProvider::Cloudflare,
        DnsProvider::Quad9,
        DnsProvider::Mullvad,
        DnsProvider::AdGuard,
        DnsProvider::System,
        DnsProvider::Custom,
    ];
    let mut dns_row = row![].spacing(4);
    for prov in dns_providers {
        let selected = settings.dns_provider == prov;
        dns_row = dns_row.push(
            button(text(prov.label()).size(12).font(semibold_font()))
                .padding([6, 11])
                .style(move |t, s| theme::segmented_button(t, selected, s))
                .on_press(PageEvent::SetDnsProvider(prov)),
        );
    }
    let dns_segmented = container(dns_row.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let proxy_modes = [
        ProxyMode::Direct,
        ProxyMode::Http,
        ProxyMode::Socks5,
        ProxyMode::TorLocal,
    ];
    let mut proxy_row = row![].spacing(4);
    for pm in proxy_modes {
        let selected = settings.proxy_mode == pm;
        proxy_row = proxy_row.push(
            button(text(pm.label()).size(12).font(semibold_font()))
                .padding([6, 11])
                .style(move |t, s| theme::segmented_button(t, selected, s))
                .on_press(PageEvent::SetProxyMode(pm)),
        );
    }
    let proxy_segmented = container(proxy_row.wrap().vertical_spacing(4))
        .padding(4)
        .style(theme::segmented_track);

    let mut net_col = column![
        column![
            row![
                icon_lock().size(15).color(p.shields_active),
                text("Encrypted DNS (DNS-over-HTTPS)")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            dns_segmented,
        ]
        .spacing(6),
    ]
    .spacing(12);

    if settings.dns_provider == DnsProvider::Custom {
        net_col = net_col.push(
            text_input("https://dns.example.org/dns-query", state.custom_doh_input)
                .on_input(PageEvent::SetCustomDohUrl)
                .padding([8, 12])
                .size(13)
                .style(theme::search_input),
        );
    }

    net_col = net_col.push(rule::horizontal(1).style(theme::subtle_rule));
    net_col = net_col.push(
        column![
            row![
                icon_server().size(15).color(p.accent_text),
                text("VPN / Proxy / Tor Tunnel Routing")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text("Route WebView2 pages and multi-stream downloads through HTTP, SOCKS5/WireGuard, or local Tor.")
                .size(12)
                .color(p.text_muted),
            proxy_segmented,
        ]
        .spacing(6),
    );

    if matches!(settings.proxy_mode, ProxyMode::Http | ProxyMode::Socks5) {
        net_col = net_col.push(
            row![
                text_input("Proxy host (e.g. 127.0.0.1)", state.proxy_host_input)
                    .on_input(PageEvent::SetProxyHost)
                    .padding([8, 12])
                    .size(13)
                    .width(Length::FillPortion(3))
                    .style(theme::search_input),
                text_input("Port", state.proxy_port_input)
                    .on_input(PageEvent::SetProxyPort)
                    .padding([8, 12])
                    .size(13)
                    .width(Length::FillPortion(1))
                    .style(theme::search_input),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    let net_restart = state.network_restart_needed;
    let apply_btn_label = if net_restart {
        "Apply & Reload Network Context (Changes Pending)"
    } else {
        "Apply & Reload Network Context"
    };
    net_col = net_col.push(
        button(
            row![
                icon_refresh_cw().size(14),
                text(apply_btn_label).size(12).font(semibold_font()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .style(move |t, s| {
            if net_restart {
                theme::cta_button(t, s)
            } else {
                theme::surface_button(t, s)
            }
        })
        .on_press(PageEvent::ApplyNetworkSettings),
    );

    let network_card = section_card(
        "Encrypted DNS & VPN / Proxy Tunnel",
        net_col.into(),
        p,
    );

    let mut lists_col = column![].spacing(10);
    for spec in &settings.filter_lists {
        let id = spec.id.clone();
        let name = spec.name.clone();
        let url = spec.url.clone();
        let enabled = spec.enabled;
        lists_col = lists_col.push(
            row![
                column![
                    text(name).size(14).font(semibold_font()).color(p.text),
                    text(url)
                        .size(12)
                        .color(p.text_muted)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(2)
                .width(Length::Fill),
                toggler(enabled)
                    .on_toggle(move |val| PageEvent::ToggleFilterList(id.clone(), val))
                    .size(20)
                    .style(theme::aether_toggler),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }

    let refresh_btn: Element<'a, PageEvent> = if state.filter_refresh_in_progress {
        button(
            row![
                icon_refresh_cw().size(14),
                text("Refreshing Filter Lists...").size(13),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .style(theme::surface_button)
        .into()
    } else {
        button(
            row![
                icon_refresh_cw().size(14),
                text("Refresh Filter Lists").size(13).font(semibold_font()),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .style(theme::accent_button)
        .on_press(PageEvent::RefreshFilterLists)
        .into()
    };

    let mut refresh_row = row![refresh_btn].spacing(12).align_y(Alignment::Center);
    if let Some(status_msg) = state.filter_status_message {
        refresh_row = refresh_row.push(text(status_msg).size(13).color(p.text_muted));
    }

    let add_filter_row = row![
        text_input(
            "Add custom Adblock Plus rule (e.g. ||ads.example.com^ or ##.banner)",
            state.custom_filter_input,
        )
        .on_input(PageEvent::CustomFilterInputChanged)
        .on_submit(PageEvent::AddCustomFilter)
        .padding([8, 12])
        .size(13)
        .style(theme::search_input),
        button(
            row![icon_plus().size(14), text("Add Rule").size(13)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .style(theme::cta_button)
        .on_press(PageEvent::AddCustomFilter),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let mut custom_rules_col = column![].spacing(6);
    if settings.custom_filters.is_empty() {
        custom_rules_col = custom_rules_col.push(
            text("No custom filter rules added yet.")
                .size(13)
                .color(p.text_muted),
        );
    } else {
        for (idx, rule_line) in settings.custom_filters.iter().enumerate() {
            let rule_text = rule_line.clone();
            custom_rules_col = custom_rules_col.push(
                container(
                    row![
                        text(rule_text)
                            .size(13)
                            .font(Font::MONOSPACE)
                            .color(p.text)
                            .width(Length::Fill),
                        button(icon_x().size(14))
                            .padding([4, 8])
                            .style(theme::ghost_icon_button)
                            .on_press(PageEvent::RemoveCustomFilter(idx)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(theme::muted_card),
            );
        }
    }

    let filters_card = section_card(
        "Filter Lists & Custom Rules",
        column![
            lists_col,
            refresh_row,
            rule::horizontal(1).style(theme::subtle_rule),
            row![
                icon_filter().size(15).color(p.accent_text),
                text("Custom Filter Rules")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            add_filter_row,
            custom_rules_col,
        ]
        .spacing(12)
        .into(),
        p,
    );

    column![
        header,
        appearance_card,
        hibernation_card,
        downloads_card,
        network_card,
        search_card,
        shields_card,
        filters_card,
    ]
    .spacing(18)
    .max_width(920)
    .width(Length::Fill)
    .into()
}

fn view_history<'a>(state: &PageViewState<'a>, p: AetherPalette) -> Element<'a, PageEvent> {
    let header = page_header(
        icon_history().size(22).color(p.accent_text),
        "History",
        "Search or remove previously visited pages. InPrivate workspaces never record history.",
        p,
    );

    let toolbar = row![
        text_input("Filter history by title or URL...", state.history_query)
            .on_input(PageEvent::HistoryQueryChanged)
            .padding([9, 12])
            .size(14)
            .style(theme::search_input),
        button(
            row![icon_trash_2().size(14), text("Clear History").size(13)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([9, 14])
        .style(theme::destructive_button)
        .on_press(PageEvent::ClearHistory),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let q = state.history_query.trim().to_ascii_lowercase();
    let mut matches: Vec<&'a HistoryEntry> = state
        .history
        .iter()
        .filter(|entry| {
            q.is_empty()
                || entry.title.to_ascii_lowercase().contains(&q)
                || entry.url.to_ascii_lowercase().contains(&q)
        })
        .collect();
    matches.sort_by_key(|entry| std::cmp::Reverse(entry.visited_at_ms));
    matches.truncate(MAX_HISTORY_VISIBLE);

    let list_body: Element<'a, PageEvent> = if matches.is_empty() {
        empty_state_card(
            icon_history().size(28).color(p.text_muted),
            if state.history.is_empty() {
                "No browsing history yet"
            } else {
                "No matching history entries"
            },
            if state.history.is_empty() {
                "Pages you visit in regular workspaces appear here."
            } else {
                "Try a shorter keyword or domain name."
            },
            p,
        )
    } else {
        let mut items_col = column![].spacing(8);
        for entry in matches {
            let entry_id = entry.id.clone();
            let open_url = entry.url.clone();
            let visits_label = if entry.visit_count == 1 {
                "1 visit".to_string()
            } else {
                format!("{} visits", entry.visit_count)
            };

            items_col = items_col.push(
                container(
                    row![
                        button(
                            column![
                                text(entry.title.as_str())
                                    .size(14)
                                    .font(semibold_font())
                                    .color(p.text)
                                    .wrapping(text::Wrapping::WordOrGlyph),
                                text(entry.url.as_str())
                                    .size(12)
                                    .color(p.text_muted)
                                    .wrapping(text::Wrapping::WordOrGlyph),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                        )
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(theme::ghost_icon_button)
                        .on_press(PageEvent::OpenUrl(open_url)),
                        container(text(visits_label).size(11).color(p.text_muted))
                            .padding([4, 8])
                            .style(theme::muted_card),
                        button(icon_trash_2().size(14))
                            .padding([8, 10])
                            .style(theme::ghost_icon_button)
                            .on_press(PageEvent::DeleteHistoryEntry(entry_id)),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(theme::surface_card),
            );
        }
        items_col.into()
    };

    column![header, toolbar, list_body]
        .spacing(16)
        .max_width(920)
        .width(Length::Fill)
        .into()
}

fn view_bookmarks<'a>(state: &PageViewState<'a>, p: AetherPalette) -> Element<'a, PageEvent> {
    let header = page_header(
        icon_bookmark().size(22).color(p.accent_text),
        "Bookmarks",
        "Manage saved pages and quickly open your favorite destinations.",
        p,
    );

    let add_form = container(
        column![
            text("Add Bookmark")
                .size(14)
                .font(semibold_font())
                .color(p.text),
            row![
                text_input("Title (optional)", state.new_bookmark_title)
                    .on_input(PageEvent::NewBookmarkTitleChanged)
                    .padding([8, 12])
                    .size(13)
                    .width(Length::FillPortion(2))
                    .style(theme::search_input),
                text_input("https://example.com", state.new_bookmark_url)
                    .on_input(PageEvent::NewBookmarkUrlChanged)
                    .on_submit(PageEvent::AddBookmark)
                    .padding([8, 12])
                    .size(13)
                    .width(Length::FillPortion(3))
                    .style(theme::search_input),
                button(
                    row![icon_plus().size(14), text("Save").size(13)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([8, 16])
                .style(theme::accent_button)
                .on_press(PageEvent::AddBookmark),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(10),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::surface_card);

    let search_bar = text_input("Search bookmarks by title, URL, or folder...", state.bookmarks_query)
        .on_input(PageEvent::BookmarksQueryChanged)
        .padding([9, 12])
        .size(14)
        .style(theme::search_input);

    let q = state.bookmarks_query.trim().to_ascii_lowercase();
    let mut matches: Vec<&'a Bookmark> = state
        .bookmarks
        .iter()
        .filter(|b| {
            q.is_empty()
                || b.title.to_ascii_lowercase().contains(&q)
                || b.url.to_ascii_lowercase().contains(&q)
                || b.folder
                    .as_deref()
                    .is_some_and(|f| f.to_ascii_lowercase().contains(&q))
        })
        .collect();
    matches.sort_by_key(|b| std::cmp::Reverse(b.created_at_ms));
    matches.truncate(MAX_BOOKMARKS_VISIBLE);

    let list_body: Element<'a, PageEvent> = if matches.is_empty() {
        empty_state_card(
            icon_bookmark().size(28).color(p.text_muted),
            if state.bookmarks.is_empty() {
                "No bookmarks saved yet"
            } else {
                "No matching bookmarks"
            },
            if state.bookmarks.is_empty() {
                "Use the form above or click the bookmark icon in the toolbar to save a page."
            } else {
                "Adjust your search query to see saved bookmarks."
            },
            p,
        )
    } else {
        let mut items_col = column![].spacing(8);
        for bm in matches {
            let bm_id = bm.id.clone();
            let open_url = bm.url.clone();
            let mut info_row = row![
                button(
                    column![
                        text(bm.title.as_str())
                            .size(14)
                            .font(semibold_font())
                            .color(p.text)
                            .wrapping(text::Wrapping::WordOrGlyph),
                        text(bm.url.as_str())
                            .size(12)
                            .color(p.text_muted)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(theme::ghost_icon_button)
                .on_press(PageEvent::OpenUrl(open_url)),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            if let Some(folder) = bm.folder.as_deref().filter(|f| !f.trim().is_empty()) {
                info_row = info_row.push(
                    container(text(folder).size(11).color(p.accent_text))
                        .padding([4, 8])
                        .style(move |t| theme::badge_pill(t, p.accent_text)),
                );
            }

            info_row = info_row.push(
                button(icon_trash_2().size(14))
                    .padding([8, 10])
                    .style(theme::ghost_icon_button)
                    .on_press(PageEvent::DeleteBookmark(bm_id)),
            );

            items_col = items_col.push(
                container(info_row)
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(theme::surface_card),
            );
        }
        items_col.into()
    };

    column![header, add_form, search_bar, list_body]
        .spacing(16)
        .max_width(920)
        .width(Length::Fill)
        .into()
}

fn view_downloads<'a>(state: &PageViewState<'a>, p: AetherPalette) -> Element<'a, PageEvent> {
    let active_count = state
        .downloads
        .iter()
        .filter(|d| matches!(d.status, DownloadStatus::InProgress | DownloadStatus::Paused))
        .count();
    let subtitle = if state.downloads.is_empty() {
        "Downloaded files and transfer progress appear here.".to_string()
    } else {
        format!(
            "{} total • {} active",
            state.downloads.len(),
            active_count
        )
    };

    let header = page_header(
        icon_download().size(22).color(p.accent_text),
        "Downloads",
        subtitle,
        p,
    );

    let list_body: Element<'a, PageEvent> = if state.downloads.is_empty() {
        empty_state_card(
            icon_file_down().size(28).color(p.text_muted),
            "No downloads yet",
            "Files downloaded from websites will show live progress and quick actions here.",
            p,
        )
    } else {
        let mut items_col = column![].spacing(10);
        for dl in state.downloads {
            let (status_label, status_color) = match dl.status {
                DownloadStatus::InProgress => ("Downloading", p.accent_text),
                DownloadStatus::Paused => ("Paused", p.cta),
                DownloadStatus::Completed => ("Completed", p.shields_active),
                DownloadStatus::Failed => ("Failed", p.destructive),
                DownloadStatus::Cancelled => ("Cancelled", p.text_muted),
            };

            let progress_text = match dl.total_bytes {
                Some(total) if total > 0 => {
                    format!("{} / {}", format_bytes(dl.received_bytes), format_bytes(total))
                }
                _ => format_bytes(dl.received_bytes),
            };
            let stream_tag = if dl.supports_range {
                format!("{} streams • HTTP Range", dl.streams_active.max(1))
            } else {
                "Single stream".to_string()
            };
            let telemetry_text = if dl.status == DownloadStatus::InProgress {
                let speed = if dl.speed_bps > 0 {
                    format!("{}/s", format_bytes(dl.speed_bps))
                } else {
                    "Probing...".to_string()
                };
                let eta = dl
                    .eta_secs
                    .map(|s| format!(" • ETA {}s", s))
                    .unwrap_or_default();
                format!("{progress_text} • {speed}{eta} • {stream_tag}")
            } else {
                format!("{progress_text} • {stream_tag}")
            };

            let mut actions = row![].spacing(8).align_y(Alignment::Center);
            let dl_id = dl.id.clone();
            match dl.status {
                DownloadStatus::InProgress => {
                    actions = actions
                        .push(
                            button(
                                row![icon_pause().size(13), text("Pause").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::surface_button)
                            .on_press(PageEvent::PauseDownload(dl_id.clone())),
                        )
                        .push(
                            button(
                                row![icon_x().size(13), text("Cancel").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::destructive_button)
                            .on_press(PageEvent::CancelDownload(dl_id)),
                        );
                }
                DownloadStatus::Paused => {
                    actions = actions
                        .push(
                            button(
                                row![icon_play().size(13), text("Resume").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::accent_button)
                            .on_press(PageEvent::ResumeDownload(dl_id.clone())),
                        )
                        .push(
                            button(
                                row![icon_x().size(13), text("Cancel").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::destructive_button)
                            .on_press(PageEvent::CancelDownload(dl_id)),
                        );
                }
                DownloadStatus::Completed => {
                    actions = actions
                        .push(
                            button(
                                row![icon_external_link().size(13), text("Open").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::accent_button)
                            .on_press(PageEvent::OpenDownload(dl_id.clone())),
                        )
                        .push(
                            button(
                                row![icon_folder().size(13), text("Show in Folder").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::surface_button)
                            .on_press(PageEvent::RevealDownload(dl_id)),
                        );
                }
                DownloadStatus::Failed | DownloadStatus::Cancelled => {
                    if !dl.save_path.trim().is_empty() {
                        actions = actions.push(
                            button(
                                row![icon_folder().size(13), text("Folder").size(12)]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                            )
                            .padding([6, 10])
                            .style(theme::surface_button)
                            .on_press(PageEvent::RevealDownload(dl_id)),
                        );
                    }
                }
            }

            let mut card_col = column![
                row![
                    column![
                        text(dl.filename.as_str())
                            .size(14)
                            .font(semibold_font())
                            .color(p.text)
                            .wrapping(text::Wrapping::WordOrGlyph),
                        text(dl.url.as_str())
                            .size(12)
                            .color(p.text_muted)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    container(text(status_label).size(11).color(status_color))
                        .padding([4, 10])
                        .style(move |t| theme::badge_pill(t, status_color)),
                    actions,
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                row![
                    text(telemetry_text).size(12).color(p.text_muted),
                    space::horizontal(),
                    text(dl.save_path.as_str())
                        .size(12)
                        .color(p.text_muted)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            ]
            .spacing(8);

            if let Some(warn) = dl.dangerous_warning.as_deref() {
                card_col = card_col.push(
                    container(
                        row![
                            icon_alert_triangle().size(13).color(p.cta),
                            text(warn).size(12).color(p.cta),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 10])
                    .style(move |t| theme::badge_pill(t, p.cta)),
                );
            }
            if let Some(err) = dl.error_message.as_deref() {
                card_col = card_col.push(text(err).size(12).color(p.destructive));
            }

            if !dl.segments.is_empty()
                && matches!(
                    dl.status,
                    DownloadStatus::InProgress | DownloadStatus::Paused
                )
            {
                let mut seg_row = row![].spacing(3).width(Length::Fill);
                for &pct in &dl.segments {
                    let color = if pct >= 99 {
                        p.shields_active
                    } else if pct > 0 {
                        p.accent_hover
                    } else {
                        p.muted
                    };
                    seg_row = seg_row.push(
                        container(space().width(Length::Fill).height(Length::Fixed(6.0)))
                            .width(Length::Fill)
                            .style(move |_| container::Style {
                                background: Some(Background::Color(color)),
                                border: Border {
                                    radius: 3.0.into(),
                                    ..Border::default()
                                },
                                ..container::Style::default()
                            }),
                    );
                }
                card_col = card_col.push(seg_row);
            } else if matches!(
                dl.status,
                DownloadStatus::InProgress | DownloadStatus::Paused
            ) && let Some(total) = dl.total_bytes
                && total > 0
            {
                let pct = ((dl.received_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32;
                card_col = card_col.push(
                    progress_bar(0.0..=100.0, pct)
                        .girth(6)
                        .style(theme::aether_progress_bar),
                );
            }

            items_col = items_col.push(
                container(card_col)
                    .padding(16)
                    .width(Length::Fill)
                    .style(theme::surface_card),
            );
        }
        items_col.into()
    };

    column![header, list_body]
        .spacing(16)
        .max_width(920)
        .width(Length::Fill)
        .into()
}

pub fn view_threat_warning<'a>(
    blocked_url: &'a str,
    verdict: &'a ThreatVerdict,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    let target_url = blocked_url.to_string();
    let card = container(
        column![
            row![
                icon_shield_alert().size(28).color(p.destructive),
                column![
                    text("Dangerous Site Blocked")
                        .size(22)
                        .font(bold_font())
                        .color(p.text),
                    text(verdict.kind.label())
                        .size(13)
                        .font(semibold_font())
                        .color(p.destructive),
                ]
                .spacing(2),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            rule::horizontal(1).style(theme::subtle_rule),
            text(verdict.reason.as_str()).size(14).color(p.text),
            container(
                text(blocked_url)
                    .size(12)
                    .color(p.text_muted)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(theme::muted_card),
            row![
                button(
                    row![
                        icon_arrow_left().size(14),
                        text("Back to Safety").size(13).font(semibold_font()),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([9, 16])
                .style(theme::accent_button)
                .on_press(PageEvent::ThreatGoBack),
                space::horizontal(),
                button(text("Proceed Anyway (Unsafe)").size(12))
                    .padding([8, 14])
                    .style(theme::destructive_button)
                    .on_press(PageEvent::ThreatProceed(target_url)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(16),
    )
    .padding(28)
    .max_width(580)
    .width(Length::Fill)
    .style(theme::surface_card);

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(32)
        .style(theme::canvas_container)
        .into()
}

fn page_header<'a>(
    icon: iced::widget::Text<'a>,
    title: &'a str,
    subtitle: impl Into<String>,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    column![
        row![
            icon,
            text(title).size(24).font(bold_font()).color(p.text),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        text(subtitle.into()).size(14).color(p.text_muted),
    ]
    .spacing(4)
    .into()
}

fn section_card<'a>(
    title: &'a str,
    body: Element<'a, PageEvent>,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    container(
        column![
            text(title).size(16).font(semibold_font()).color(p.text),
            body,
        ]
        .spacing(14),
    )
    .padding(20)
    .width(Length::Fill)
    .style(theme::surface_card)
    .into()
}

fn setting_toggle_row<'a>(
    icon: iced::widget::Text<'a>,
    title: &'a str,
    description: &'a str,
    value: bool,
    on_toggle: impl Fn(bool) -> PageEvent + 'a,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    row![
        icon,
        column![
            text(title).size(14).font(semibold_font()).color(p.text),
            text(description).size(12).color(p.text_muted),
        ]
        .spacing(2)
        .width(Length::Fill),
        toggler(value)
            .on_toggle(on_toggle)
            .size(20)
            .style(theme::aether_toggler),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

fn stat_metric<'a>(
    icon: iced::widget::Text<'a>,
    label: &'a str,
    value: String,
    detail: String,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    column![
        row![icon, text(label).size(12).color(p.text_muted)]
            .spacing(7)
            .align_y(Alignment::Center),
        text(value).size(24).font(bold_font()).color(p.text),
        text(detail).size(11).color(p.text_muted),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

fn empty_state_card<'a>(
    icon: iced::widget::Text<'a>,
    title: &'a str,
    subtitle: &'a str,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    container(
        column![
            icon,
            text(title).size(16).font(semibold_font()).color(p.text),
            text(subtitle).size(13).color(p.text_muted),
        ]
        .spacing(8)
        .align_x(Alignment::Center),
    )
    .padding(36)
    .width(Length::Fill)
    .center_x(Length::Fill)
    .style(theme::surface_card)
    .into()
}

fn nav_shortcut_button<'a>(
    icon: iced::widget::Text<'a>,
    label: &'a str,
    route: InternalRoute,
    p: AetherPalette,
) -> Element<'a, PageEvent> {
    button(
        row![icon.color(p.text_muted), text(label).size(13).color(p.text)]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .padding([6, 11])
    .style(theme::surface_button)
    .on_press(PageEvent::OpenUrl(internal_route_url(route).to_string()))
    .into()
}

fn workspace_icon<'a>(icon_name: &str, is_private: bool) -> iced::widget::Text<'a> {
    if is_private {
        return icon_flame();
    }
    match icon_name.trim().to_ascii_lowercase().as_str() {
        "briefcase" | "work" => icon_briefcase(),
        "shield" | "privacy" => icon_shield(),
        "code" | "dev" => icon_code(),
        "terminal" => icon_terminal(),
        "book" | "research" => icon_book(),
        "star" => icon_star(),
        "layers" => icon_layers(),
        "home" => icon_home(),
        "user" | "personal" => icon_user(),
        "zap" => icon_zap(),
        "alert" => icon_alert_triangle(),
        "check" => icon_check(),
        _ => icon_compass(),
    }
}

fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

const fn bold_font() -> Font {
    Font {
        weight: font::Weight::Bold,
        ..Font::DEFAULT
    }
}

const fn semibold_font() -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    }
}
