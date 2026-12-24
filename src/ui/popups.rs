use aether_browser::shields::{ShieldsMode, SiteShieldsPolicy};
use aether_browser::store::{
    Bookmark, DownloadRecord, DownloadStatus, HistoryEntry, PrivacyStats, TabState, Workspace,
};
use aether_browser::util::{
    OmniboxIntent, SearchEngine, extract_etld_plus_one, internal_route_url, parse_internal_route,
    resolve_omnibox_input,
};
use iced::widget::{
    Id, button, column, container, progress_bar, row, rule, scrollable, space, text, text_input,
    toggler,
};
use iced::window::settings::PlatformSpecific;
use iced::window::settings::platform::CornerPreference;
use iced::{Alignment, Background, Color, Element, Font, Length, Point, Size, font, window};
use lucide_icons::iced::{
    icon_arrow_right, icon_book_open, icon_bookmark, icon_columns_2, icon_compass,
    icon_cpu, icon_download, icon_external_link, icon_eye_off, icon_folder, icon_globe,
    icon_history, icon_layers, icon_layout_grid, icon_lock, icon_moon, icon_pause, icon_play,
    icon_plus, icon_search, icon_settings, icon_shield, icon_shield_check, icon_shield_off,
    icon_sliders_horizontal, icon_trash_2, icon_x,
};

use super::theme::{self, AetherPalette};

pub const COMMAND_PALETTE_INPUT_ID: &str = "aether-command-palette-input";
pub const LINK_PEEK_HEADER_HEIGHT: f32 = 48.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupKind {
    OmniboxAutocomplete,
    CommandPalette,
    ShieldsPopover,
    DownloadsPopover,
    LinkPeek { url: String },
}

impl PopupKind {
    pub fn preferred_size(&self) -> Size {
        match self {
            Self::OmniboxAutocomplete => Size::new(620.0, 340.0),
            Self::CommandPalette => Size::new(600.0, 420.0),
            Self::ShieldsPopover => Size::new(340.0, 390.0),
            Self::DownloadsPopover => Size::new(400.0, 380.0),
            Self::LinkPeek { .. } => Size::new(820.0, 580.0),
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::OmniboxAutocomplete => "Omnibox Suggestions",
            Self::CommandPalette => "Command Palette",
            Self::ShieldsPopover => "Aether Shields",
            Self::DownloadsPopover => "Downloads",
            Self::LinkPeek { .. } => "Link Peek",
        }
    }

    pub fn auto_closes_on_unfocus(&self) -> bool {
        !matches!(self, Self::OmniboxAutocomplete)
    }
}

pub fn popup_window_settings(kind: &PopupKind, pos: (f32, f32)) -> window::Settings {
    let size = kind.preferred_size();
    let is_peek = matches!(kind, PopupKind::LinkPeek { .. });
    let is_non_activating = matches!(kind, PopupKind::OmniboxAutocomplete);

    window::Settings {
        size,
        position: window::Position::Specific(Point::new(pos.0, pos.1)),
        min_size: is_peek.then_some(Size::new(480.0, 320.0)),
        visible: !is_non_activating,
        transparent: !is_peek,
        resizable: is_peek,
        decorations: false,
        level: window::Level::AlwaysOnTop,
        exit_on_close_request: false,
        platform_specific: PlatformSpecific {
            skip_taskbar: true,
            undecorated_shadow: false,
            corner_preference: CornerPreference::Round,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmniboxSuggestionAction {
    SwitchToTab {
        workspace_id: String,
        tab_id: String,
    },
    Navigate(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmniboxSuggestion {
    pub title: String,
    pub subtitle: String,
    pub badge: &'static str,
    pub action: OmniboxSuggestionAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinAction {
    ToggleVerticalTabs,
    ToggleCompactSidebar,
    ToggleBookmarksBar,
    ToggleTheme,
    SplitTwoPanes,
    SplitFourPanes,
    SinglePane,
    ToggleReaderMode,
    HibernateInactiveTabs,
    NewWorkspace,
    NewInPrivateWorkspace,
    OpenSettings,
    OpenHistory,
    OpenBookmarks,
    OpenDownloads,
    ClearBrowsingData,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandPaletteAction {
    Builtin(BuiltinAction),
    SwitchTab {
        workspace_id: String,
        tab_id: String,
    },
    SwitchWorkspace(String),
    OpenUrl(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPaletteItem {
    pub title: String,
    pub subtitle: String,
    pub category: &'static str,
    pub shortcut: Option<&'static str>,
    pub action: CommandPaletteAction,
}

#[derive(Debug, Clone)]
pub enum PopupEvent {
    ClosePopup,
    SelectOmniboxSuggestion(usize),
    CommandPaletteQueryChanged(String),
    CommandPaletteSubmit,
    ExecuteCommandPaletteItem(usize),
    SetSiteShieldsMode(ShieldsMode),
    SetSiteHttpsFirst(bool),
    SetSiteBlockScripts(bool),
    ResetSiteShields,
    PauseDownload(String),
    ResumeDownload(String),
    CancelDownload(String),
    OpenDownload(String),
    RevealDownload(String),
    OpenDownloadsPage,
    PromoteLinkPeek(String),
}

pub struct PopupViewState<'a> {
    pub dark: bool,
    pub kind: &'a PopupKind,
    pub omnibox_suggestions: &'a [OmniboxSuggestion],
    pub omnibox_selected: usize,
    pub palette_query: &'a str,
    pub palette_items: &'a [CommandPaletteItem],
    pub palette_selected: usize,
    pub active_url: &'a str,
    pub site_policy: SiteShieldsPolicy,
    pub has_site_override: bool,
    pub tab_blocked_count: u64,
    pub stats: &'a PrivacyStats,
    pub downloads: &'a [DownloadRecord],
}

pub fn compute_omnibox_suggestions(
    query: &str,
    tabs: &[TabState],
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
    search_engine: SearchEngine,
    custom_template: Option<&str>,
) -> Vec<OmniboxSuggestion> {
    let trimmed = query.trim();
    let q_lower = trimmed.to_ascii_lowercase();
    let mut out = Vec::with_capacity(8);

    if !q_lower.is_empty() {
        let intent = resolve_omnibox_input(trimmed, search_engine, custom_template);
        let primary = match intent {
            OmniboxIntent::Internal(route) => OmniboxSuggestion {
                title: format!("Open {}", internal_route_url(route)),
                subtitle: "Aether internal page".to_string(),
                badge: "Internal",
                action: OmniboxSuggestionAction::Navigate(internal_route_url(route).to_string()),
            },
            OmniboxIntent::Navigate(url) => OmniboxSuggestion {
                title: url.clone(),
                subtitle: "Navigate directly".to_string(),
                badge: "Go to",
                action: OmniboxSuggestionAction::Navigate(url),
            },
            OmniboxIntent::Search { query, url } => OmniboxSuggestion {
                title: format!("Search {} for \"{}\"", search_engine.label(), query),
                subtitle: url.clone(),
                badge: "Search",
                action: OmniboxSuggestionAction::Navigate(url),
            },
        };
        out.push(primary);
    }

    for tab in tabs {
        if out.len() >= 8 {
            break;
        }
        let matches = q_lower.is_empty()
            || tab.title.to_ascii_lowercase().contains(&q_lower)
            || tab.url.to_ascii_lowercase().contains(&q_lower);
        if matches && parse_internal_route(&tab.url).is_none() {
            out.push(OmniboxSuggestion {
                title: if tab.title.trim().is_empty() {
                    tab.url.clone()
                } else {
                    tab.title.clone()
                },
                subtitle: tab.url.clone(),
                badge: "Switch to Tab",
                action: OmniboxSuggestionAction::SwitchToTab {
                    workspace_id: tab.workspace_id.clone(),
                    tab_id: tab.id.clone(),
                },
            });
        }
    }

    for bm in bookmarks {
        if out.len() >= 8 {
            break;
        }
        let matches = q_lower.is_empty()
            || bm.title.to_ascii_lowercase().contains(&q_lower)
            || bm.url.to_ascii_lowercase().contains(&q_lower);
        if matches && !out.iter().any(|s| s.subtitle == bm.url) {
            out.push(OmniboxSuggestion {
                title: bm.title.clone(),
                subtitle: bm.url.clone(),
                badge: "Bookmark",
                action: OmniboxSuggestionAction::Navigate(bm.url.clone()),
            });
        }
    }

    for entry in history {
        if out.len() >= 8 {
            break;
        }
        let matches = q_lower.is_empty()
            || entry.title.to_ascii_lowercase().contains(&q_lower)
            || entry.url.to_ascii_lowercase().contains(&q_lower);
        if matches && !out.iter().any(|s| s.subtitle == entry.url) {
            out.push(OmniboxSuggestion {
                title: entry.title.clone(),
                subtitle: entry.url.clone(),
                badge: "History",
                action: OmniboxSuggestionAction::Navigate(entry.url.clone()),
            });
        }
    }

    out
}

pub fn compute_command_palette_items(
    query: &str,
    tabs: &[TabState],
    workspaces: &[Workspace],
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
) -> Vec<CommandPaletteItem> {
    let builtins: &[(&str, &str, Option<&str>, BuiltinAction)] = &[
        (
            "Toggle Vertical Tabs",
            "Switch between horizontal tab strip and vertical sidebar",
            None,
            BuiltinAction::ToggleVerticalTabs,
        ),
        (
            "Toggle Compact Sidebar",
            "Collapse or auto-hide vertical tab sidebar",
            None,
            BuiltinAction::ToggleCompactSidebar,
        ),
        (
            "Toggle Bookmarks Bar",
            "Show or hide the bookmarks bar below the toolbar",
            None,
            BuiltinAction::ToggleBookmarksBar,
        ),
        (
            "Toggle Dark / Light Theme",
            "Switch AetherBrowser color theme",
            None,
            BuiltinAction::ToggleTheme,
        ),
        (
            "Split View (2 Panes)",
            "Show two active tabs side-by-side",
            Some("Ctrl+\\"),
            BuiltinAction::SplitTwoPanes,
        ),
        (
            "Split View (4 Panes)",
            "Arrange four tabs in a 2x2 grid",
            None,
            BuiltinAction::SplitFourPanes,
        ),
        (
            "Single Pane View",
            "Exit multi-pane split view for the active tab",
            None,
            BuiltinAction::SinglePane,
        ),
        (
            "Toggle Reader Mode",
            "Extract clean distraction-free article typography",
            None,
            BuiltinAction::ToggleReaderMode,
        ),
        (
            "Hibernate Inactive Tabs",
            "Suspend idle background WebViews to reduce memory usage",
            None,
            BuiltinAction::HibernateInactiveTabs,
        ),
        (
            "New Workspace",
            "Create a new isolated browser workspace profile",
            None,
            BuiltinAction::NewWorkspace,
        ),
        (
            "New InPrivate Workspace",
            "Launch an isolated ephemeral InPrivate workspace",
            None,
            BuiltinAction::NewInPrivateWorkspace,
        ),
        (
            "Open Settings",
            "aether://settings",
            None,
            BuiltinAction::OpenSettings,
        ),
        (
            "Open History",
            "aether://history",
            None,
            BuiltinAction::OpenHistory,
        ),
        (
            "Open Bookmarks",
            "aether://bookmarks",
            None,
            BuiltinAction::OpenBookmarks,
        ),
        (
            "Open Downloads",
            "aether://downloads",
            None,
            BuiltinAction::OpenDownloads,
        ),
        (
            "Clear Browsing Data",
            "Erase saved browsing history",
            None,
            BuiltinAction::ClearBrowsingData,
        ),
    ];

    let q = query.trim().to_ascii_lowercase();
    let mut scored: Vec<(i32, CommandPaletteItem)> = Vec::new();

    for &(title, subtitle, shortcut, action) in builtins {
        if let Some(score) = fuzzy_score(&q, title, subtitle) {
            scored.push((
                score + 20,
                CommandPaletteItem {
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    category: "Action",
                    shortcut,
                    action: CommandPaletteAction::Builtin(action),
                },
            ));
        }
    }

    for ws in workspaces {
        let subtitle = if ws.is_private {
            format!("InPrivate Workspace • {} tabs", ws.tab_ids.len())
        } else {
            format!("Workspace • {} tabs", ws.tab_ids.len())
        };
        if let Some(score) = fuzzy_score(&q, &ws.name, &subtitle) {
            scored.push((
                score + 12,
                CommandPaletteItem {
                    title: format!("Switch Workspace: {}", ws.name),
                    subtitle,
                    category: "Workspace",
                    shortcut: None,
                    action: CommandPaletteAction::SwitchWorkspace(ws.id.clone()),
                },
            ));
        }
    }

    for tab in tabs {
        let title = if tab.title.trim().is_empty() {
            tab.url.as_str()
        } else {
            tab.title.as_str()
        };
        if let Some(score) = fuzzy_score(&q, title, &tab.url) {
            scored.push((
                score + 15,
                CommandPaletteItem {
                    title: title.to_string(),
                    subtitle: tab.url.clone(),
                    category: "Tab",
                    shortcut: None,
                    action: CommandPaletteAction::SwitchTab {
                        workspace_id: tab.workspace_id.clone(),
                        tab_id: tab.id.clone(),
                    },
                },
            ));
        }
    }

    for bm in bookmarks.iter().take(40) {
        if let Some(score) = fuzzy_score(&q, &bm.title, &bm.url) {
            scored.push((
                score + 8,
                CommandPaletteItem {
                    title: bm.title.clone(),
                    subtitle: bm.url.clone(),
                    category: "Bookmark",
                    shortcut: None,
                    action: CommandPaletteAction::OpenUrl(bm.url.clone()),
                },
            ));
        }
    }

    if !q.is_empty() {
        for entry in history.iter().take(60) {
            if let Some(score) = fuzzy_score(&q, &entry.title, &entry.url) {
                scored.push((
                    score,
                    CommandPaletteItem {
                        title: entry.title.clone(),
                        subtitle: entry.url.clone(),
                        category: "History",
                        shortcut: None,
                        action: CommandPaletteAction::OpenUrl(entry.url.clone()),
                    },
                ));
            }
        }
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.truncate(16);
    scored.into_iter().map(|(_, item)| item).collect()
}

pub fn view_popup<'a>(state: &PopupViewState<'a>) -> Element<'a, PopupEvent> {
    let p = theme::palette(state.dark);
    match state.kind {
        PopupKind::OmniboxAutocomplete => view_omnibox_autocomplete(state, p),
        PopupKind::CommandPalette => view_command_palette(state, p),
        PopupKind::ShieldsPopover => view_shields_popover(state, p),
        PopupKind::DownloadsPopover => view_downloads_popover(state, p),
        PopupKind::LinkPeek { url } => view_link_peek(url, p),
    }
}

fn view_omnibox_autocomplete<'a>(
    state: &PopupViewState<'a>,
    p: AetherPalette,
) -> Element<'a, PopupEvent> {
    let mut list = column![].spacing(4);

    if state.omnibox_suggestions.is_empty() {
        list = list.push(
            container(
                text("Type a URL, search query, or tab title...")
                    .size(13)
                    .color(p.text_muted),
            )
            .padding(14),
        );
    } else {
        for (idx, item) in state.omnibox_suggestions.iter().enumerate() {
            let selected = idx == state.omnibox_selected;
            let icon = match item.badge {
                "Switch to Tab" => icon_layers().size(14).color(if selected { p.on_accent } else { p.accent_text }),
                "Bookmark" => icon_bookmark().size(14).color(if selected { p.on_accent } else { p.cta }),
                "History" => icon_history().size(14).color(if selected { p.on_accent } else { p.text_muted }),
                "Internal" => icon_compass().size(14).color(if selected { p.on_accent } else { p.accent_text }),
                "Go to" => icon_arrow_right().size(14).color(if selected { p.on_accent } else { p.shields_active }),
                _ => icon_search().size(14).color(if selected { p.on_accent } else { p.accent_text }),
            };
            let title_color = if selected { p.on_accent } else { p.text };
            let sub_color = if selected {
                p.on_accent.scale_alpha(0.84)
            } else {
                p.text_muted
            };

            let badge_box = container(
                text(item.badge)
                    .size(10)
                    .color(if selected { p.on_accent } else { p.text_muted }),
            )
            .padding([3, 8])
            .style(move |t| {
                if selected {
                    iced::widget::container::Style {
                        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.18))),
                        border: iced::Border {
                            color: Color::from_rgba(1.0, 1.0, 1.0, 0.28),
                            width: 1.0,
                            radius: 999.0.into(),
                        },
                        ..Default::default()
                    }
                } else {
                    theme::muted_card(t)
                }
            });

            let row_content = row![
                icon,
                column![
                    text(truncate_str(&item.title, 58))
                        .size(13)
                        .font(semibold_font())
                        .color(title_color),
                    text(truncate_str(&item.subtitle, 70))
                        .size(11)
                        .color(sub_color),
                ]
                .spacing(2)
                .width(Length::Fill),
                badge_box,
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            list = list.push(
                button(row_content)
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(move |t, s| theme::spotlight_row(t, selected, s))
                    .on_press(PopupEvent::SelectOmniboxSuggestion(idx)),
            );
        }
    }

    container(
        scrollable(list.padding(6))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::aether_scrollable),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::popup_window)
    .into()
}

fn view_command_palette<'a>(
    state: &PopupViewState<'a>,
    p: AetherPalette,
) -> Element<'a, PopupEvent> {
    let search_bar = row![
        icon_search().size(16).color(p.accent_text),
        text_input(
            "Spotlight Search — commands, tabs, workspaces, bookmarks...",
            state.palette_query,
        )
        .id(Id::new(COMMAND_PALETTE_INPUT_ID))
        .on_input(PopupEvent::CommandPaletteQueryChanged)
        .on_submit(PopupEvent::CommandPaletteSubmit)
        .size(14)
        .padding([8, 10])
        .width(Length::Fill)
        .style(theme::search_input),
        button(icon_x().size(14))
            .padding([6, 8])
            .style(theme::ghost_icon_button)
            .on_press(PopupEvent::ClosePopup),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut list = column![].spacing(4);
    if state.palette_items.is_empty() {
        list = list.push(
            container(
                text("No matching commands, tabs, or bookmarks.")
                    .size(13)
                    .color(p.text_muted),
            )
            .padding(18),
        );
    } else {
        for (idx, item) in state.palette_items.iter().enumerate() {
            let selected = idx == state.palette_selected;
            let icon = if selected {
                command_icon(item, p).color(p.on_accent)
            } else {
                command_icon(item, p)
            };
            let title_color = if selected { p.on_accent } else { p.text };
            let sub_color = if selected {
                p.on_accent.scale_alpha(0.84)
            } else {
                p.text_muted
            };

            let cat_pill = container(
                text(item.category)
                    .size(10)
                    .color(if selected { p.on_accent } else { p.text_muted }),
            )
            .padding([3, 8])
            .style(move |t| {
                if selected {
                    iced::widget::container::Style {
                        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.18))),
                        border: iced::Border {
                            color: Color::from_rgba(1.0, 1.0, 1.0, 0.28),
                            width: 1.0,
                            radius: 999.0.into(),
                        },
                        ..Default::default()
                    }
                } else {
                    theme::muted_card(t)
                }
            });

            let mut item_row = row![
                icon,
                column![
                    text(truncate_str(&item.title, 48))
                        .size(13)
                        .font(semibold_font())
                        .color(title_color),
                    text(truncate_str(&item.subtitle, 56))
                        .size(11)
                        .color(sub_color),
                ]
                .spacing(2)
                .width(Length::Fill),
                cat_pill,
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            if let Some(sc) = item.shortcut {
                item_row = item_row.push(
                    container(
                        text(sc)
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(if selected { p.on_accent } else { p.text_muted }),
                    )
                    .padding([3, 7])
                    .style(move |t| {
                        if selected {
                            iced::widget::container::Style {
                                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.18))),
                                border: iced::Border {
                                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.28),
                                    width: 1.0,
                                    radius: 6.0.into(),
                                },
                                ..Default::default()
                            }
                        } else {
                            theme::muted_card(t)
                        }
                    }),
                );
            }

            list = list.push(
                button(item_row)
                    .padding([8, 10])
                    .width(Length::Fill)
                    .style(move |t, s| theme::spotlight_row(t, selected, s))
                    .on_press(PopupEvent::ExecuteCommandPaletteItem(idx)),
            );
        }
    }

    let footer = row![
        text("Up/Down to navigate")
            .size(11)
            .color(p.text_muted),
        text("Enter to run").size(11).color(p.text_muted),
        space::horizontal(),
        text("Esc to close").size(11).color(p.text_muted),
    ]
    .spacing(14)
    .align_y(Alignment::Center);

    container(
        column![
            search_bar,
            rule::horizontal(1).style(theme::subtle_rule),
            scrollable(list)
                .height(Length::Fill)
                .style(theme::aether_scrollable),
            rule::horizontal(1).style(theme::subtle_rule),
            footer,
        ]
        .spacing(10)
        .padding(12)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::popup_window)
    .into()
}

fn view_shields_popover<'a>(
    state: &PopupViewState<'a>,
    p: AetherPalette,
) -> Element<'a, PopupEvent> {
    let is_internal = parse_internal_route(state.active_url).is_some();
    let site_label = if is_internal {
        "Global Default (Internal Page)".to_string()
    } else {
        extract_etld_plus_one(state.active_url)
            .unwrap_or_else(|| "Current Site".to_string())
    };

    let header_icon = match state.site_policy.mode {
        ShieldsMode::Disabled => icon_shield_off().size(20).color(p.destructive),
        ShieldsMode::Aggressive => icon_shield_check().size(20).color(p.accent_text),
        ShieldsMode::Standard => icon_shield_check().size(20).color(p.shields_active),
    };

    let header = row![
        header_icon,
        column![
            text("Aether Shields")
                .size(15)
                .font(bold_font())
                .color(p.text),
            text(site_label).size(12).color(p.text_muted),
        ]
        .spacing(2)
        .width(Length::Fill),
        button(icon_x().size(14))
            .padding([4, 6])
            .style(theme::ghost_icon_button)
            .on_press(PopupEvent::ClosePopup),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let modes = [
        (ShieldsMode::Standard, "Standard"),
        (ShieldsMode::Aggressive, "Aggressive"),
        (ShieldsMode::Disabled, "Disabled"),
    ];
    let mut mode_row = row![].spacing(4).width(Length::Fill);
    for (mode, label) in modes {
        let selected = state.site_policy.mode == mode;
        mode_row = mode_row.push(
            button(
                container(text(label).size(12).font(semibold_font()))
                    .width(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Center),
            )
            .padding([6, 8])
            .width(Length::Fill)
            .style(move |t, s| theme::segmented_button(t, selected, s))
            .on_press(PopupEvent::SetSiteShieldsMode(mode)),
        );
    }
    let mode_segmented = container(mode_row)
        .padding(3)
        .width(Length::Fill)
        .style(theme::segmented_track);

    let https_toggle = row![
        icon_lock().size(15).color(p.shields_active),
        column![
            text("HTTPS-First").size(13).font(semibold_font()).color(p.text),
            text("Upgrade HTTP requests automatically")
                .size(11)
                .color(p.text_muted),
        ]
        .spacing(1)
        .width(Length::Fill),
        toggler(state.site_policy.https_first)
            .on_toggle(PopupEvent::SetSiteHttpsFirst)
            .size(18)
            .style(theme::aether_toggler),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let scripts_toggle = row![
        icon_shield().size(15).color(p.cta),
        column![
            text("Block Scripts").size(13).font(semibold_font()).color(p.text),
            text("Block external scripts on this site")
                .size(11)
                .color(p.text_muted),
        ]
        .spacing(1)
        .width(Length::Fill),
        toggler(state.site_policy.block_scripts)
            .on_toggle(PopupEvent::SetSiteBlockScripts)
            .size(18)
            .style(theme::aether_toggler),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let stats_box = container(
        column![
            stat_line("Blocked on this tab", state.tab_blocked_count.to_string(), p),
            stat_line(
                "Total ads & trackers blocked",
                state.stats.total_blocked.to_string(),
                p,
            ),
            stat_line(
                "Estimated bandwidth saved",
                format_bytes(state.stats.total_bytes_saved),
                p,
            ),
            stat_line(
                "HTTPS upgrades",
                state.stats.https_upgrades.to_string(),
                p,
            ),
        ]
        .spacing(6),
    )
    .padding(12)
    .width(Length::Fill)
    .style(theme::muted_card);

    let mut body = column![
        header,
        rule::horizontal(1).style(theme::subtle_rule),
        column![
            text("Protection Level")
                .size(12)
                .font(semibold_font())
                .color(p.text_muted),
            mode_segmented,
        ]
        .spacing(6),
        https_toggle,
        scripts_toggle,
        stats_box,
    ]
    .spacing(12)
    .padding(14)
    .width(Length::Fill)
    .height(Length::Fill);

    if state.has_site_override && !is_internal {
        body = body.push(
            button(
                container(text("Reset Site Overrides").size(12))
                    .width(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Center),
            )
            .padding([6, 10])
            .width(Length::Fill)
            .style(theme::surface_button)
            .on_press(PopupEvent::ResetSiteShields),
        );
    }

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::popup_window)
        .into()
}

fn view_downloads_popover<'a>(
    state: &PopupViewState<'a>,
    p: AetherPalette,
) -> Element<'a, PopupEvent> {
    let header = row![
        icon_download().size(18).color(p.accent_text),
        text("Downloads")
            .size(15)
            .font(bold_font())
            .color(p.text)
            .width(Length::Fill),
        button(text("All Downloads").size(12))
            .padding([5, 10])
            .style(theme::surface_button)
            .on_press(PopupEvent::OpenDownloadsPage),
        button(icon_x().size(14))
            .padding([4, 6])
            .style(theme::ghost_icon_button)
            .on_press(PopupEvent::ClosePopup),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let list_el: Element<'a, PopupEvent> = if state.downloads.is_empty() {
        container(
            column![
                icon_download().size(24).color(p.text_muted),
                text("No recent downloads")
                    .size(13)
                    .font(semibold_font())
                    .color(p.text),
                text("Files you download will appear here.")
                    .size(12)
                    .color(p.text_muted),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(28)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .style(theme::muted_card)
        .into()
    } else {
        let mut items = column![].spacing(8);
        for dl in state.downloads.iter().take(8) {
            let (status_label, status_color) = match dl.status {
                DownloadStatus::InProgress => ("Downloading", p.accent_text),
                DownloadStatus::Paused => ("Paused", p.cta),
                DownloadStatus::Completed => ("Completed", p.shields_active),
                DownloadStatus::Failed => ("Failed", p.destructive),
                DownloadStatus::Cancelled => ("Cancelled", p.text_muted),
            };

            let progress_label = match dl.total_bytes {
                Some(total) if total > 0 => {
                    format!("{} / {}", format_bytes(dl.received_bytes), format_bytes(total))
                }
                _ => format_bytes(dl.received_bytes),
            };

            let speed_eta = if dl.status == DownloadStatus::InProgress {
                let speed = if dl.speed_bps > 0 {
                    format!("{}/s", format_bytes(dl.speed_bps))
                } else {
                    "Probing...".to_string()
                };
                let eta = dl
                    .eta_secs
                    .map(|s| format!(" • {}s left", s))
                    .unwrap_or_default();
                let streams = if dl.supports_range && dl.streams_active > 1 {
                    format!(" • {} streams", dl.streams_active)
                } else {
                    " • 1 stream".to_string()
                };
                format!("{speed}{eta}{streams}")
            } else if dl.supports_range && dl.status == DownloadStatus::Completed {
                format!("{status_label} • Multi-Stream • {progress_label}")
            } else {
                format!("{status_label} • {progress_label}")
            };

            let mut actions = row![].spacing(6).align_y(Alignment::Center);
            let id = dl.id.clone();
            match dl.status {
                DownloadStatus::InProgress => {
                    actions = actions
                        .push(
                            button(icon_pause().size(12))
                                .padding([4, 7])
                                .style(theme::surface_button)
                                .on_press(PopupEvent::PauseDownload(id.clone())),
                        )
                        .push(
                            button(icon_x().size(12))
                                .padding([4, 7])
                                .style(theme::destructive_button)
                                .on_press(PopupEvent::CancelDownload(id)),
                        );
                }
                DownloadStatus::Paused => {
                    actions = actions
                        .push(
                            button(icon_play().size(12))
                                .padding([4, 7])
                                .style(theme::accent_button)
                                .on_press(PopupEvent::ResumeDownload(id.clone())),
                        )
                        .push(
                            button(icon_x().size(12))
                                .padding([4, 7])
                                .style(theme::destructive_button)
                                .on_press(PopupEvent::CancelDownload(id)),
                        );
                }
                DownloadStatus::Completed => {
                    actions = actions
                        .push(
                            button(icon_external_link().size(12))
                                .padding([4, 7])
                                .style(theme::accent_button)
                                .on_press(PopupEvent::OpenDownload(id.clone())),
                        )
                        .push(
                            button(icon_folder().size(12))
                                .padding([4, 7])
                                .style(theme::surface_button)
                                .on_press(PopupEvent::RevealDownload(id)),
                        );
                }
                DownloadStatus::Failed | DownloadStatus::Cancelled => {}
            }

            let mut card = column![
                row![
                    column![
                        text(truncate_str(&dl.filename, 30))
                            .size(13)
                            .font(semibold_font())
                            .color(p.text),
                        text(speed_eta)
                            .size(11)
                            .color(status_color),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    actions,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(6);

            if let Some(warn) = dl.dangerous_warning.as_deref() {
                card = card.push(
                    text(warn).size(10).color(p.cta),
                );
            }

            if !dl.segments.is_empty()
                && matches!(dl.status, DownloadStatus::InProgress | DownloadStatus::Paused)
            {
                let mut seg_row = row![].spacing(2).width(Length::Fill);
                for &pct in &dl.segments {
                    let color = if pct >= 99 {
                        p.shields_active
                    } else if pct > 0 {
                        p.accent_hover
                    } else {
                        p.muted
                    };
                    seg_row = seg_row.push(
                        container(space().width(Length::Fill).height(Length::Fixed(4.0)))
                            .width(Length::Fill)
                            .style(move |_| container::Style {
                                background: Some(Background::Color(color)),
                                border: iced::Border {
                                    radius: 2.0.into(),
                                    ..iced::Border::default()
                                },
                                ..container::Style::default()
                            }),
                    );
                }
                card = card.push(seg_row);
            } else if matches!(dl.status, DownloadStatus::InProgress | DownloadStatus::Paused)
                && let Some(total) = dl.total_bytes
                && total > 0
            {
                let pct = ((dl.received_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32;
                card = card.push(
                    progress_bar(0.0..=100.0, pct)
                        .girth(5)
                        .style(theme::aether_progress_bar),
                );
            }

            items = items.push(
                container(card)
                    .padding(10)
                    .width(Length::Fill)
                    .style(theme::muted_card),
            );
        }

        scrollable(items)
            .height(Length::Fill)
            .style(theme::aether_scrollable)
            .into()
    };

    container(
        column![header, rule::horizontal(1).style(theme::subtle_rule), list_el]
            .spacing(10)
            .padding(14)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::popup_window)
    .into()
}

fn view_link_peek<'a>(url: &'a str, p: AetherPalette) -> Element<'a, PopupEvent> {
    let url_clone = url.to_string();
    let header = container(
        row![
            icon_globe().size(15).color(p.accent_text),
            text(truncate_str(url, 62))
                .size(12)
                .color(p.text)
                .width(Length::Fill),
            button(
                row![
                    icon_external_link().size(13),
                    text("Open in Tab").size(12).font(semibold_font()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(theme::accent_button)
            .on_press(PopupEvent::PromoteLinkPeek(url_clone)),
            button(
                row![icon_x().size(13), text("Done").size(12)]
                    .spacing(5)
                    .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(theme::surface_button)
            .on_press(PopupEvent::ClosePopup),
        ]
        .spacing(8)
        .padding([0, 12])
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(LINK_PEEK_HEADER_HEIGHT))
    .style(theme::elevated_toolbar);

    let backdrop = container(space().width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.canvas)),
            ..container::Style::default()
        });

    container(column![header, backdrop].width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::popup_window)
        .into()
}

fn command_icon<'a>(item: &CommandPaletteItem, p: AetherPalette) -> iced::widget::Text<'a> {
    match &item.action {
        CommandPaletteAction::Builtin(b) => match b {
            BuiltinAction::ToggleVerticalTabs | BuiltinAction::ToggleCompactSidebar => {
                icon_sliders_horizontal().size(15).color(p.accent_text)
            }
            BuiltinAction::ToggleBookmarksBar | BuiltinAction::OpenBookmarks => {
                icon_bookmark().size(15).color(p.cta)
            }
            BuiltinAction::ToggleTheme => icon_moon().size(15).color(p.accent_text),
            BuiltinAction::SplitTwoPanes | BuiltinAction::SinglePane => {
                icon_columns_2().size(15).color(p.accent_text)
            }
            BuiltinAction::SplitFourPanes => icon_layout_grid().size(15).color(p.accent_text),
            BuiltinAction::ToggleReaderMode => icon_book_open().size(15).color(p.accent_text),
            BuiltinAction::HibernateInactiveTabs => icon_cpu().size(15).color(p.accent_text),
            BuiltinAction::NewWorkspace => icon_plus().size(15).color(p.accent_text),
            BuiltinAction::NewInPrivateWorkspace => icon_eye_off().size(15).color(p.cta),
            BuiltinAction::OpenSettings => icon_settings().size(15).color(p.text_muted),
            BuiltinAction::OpenHistory => icon_history().size(15).color(p.text_muted),
            BuiltinAction::OpenDownloads => icon_download().size(15).color(p.accent_text),
            BuiltinAction::ClearBrowsingData => icon_trash_2().size(15).color(p.destructive),
        },
        CommandPaletteAction::SwitchTab { .. } => icon_layers().size(15).color(p.accent_text),
        CommandPaletteAction::SwitchWorkspace(_) => icon_compass().size(15).color(p.accent_text),
        CommandPaletteAction::OpenUrl(url) => {
            if parse_internal_route(url).is_some() {
                icon_compass().size(15).color(p.accent_text)
            } else if item.category == "Bookmark" {
                icon_bookmark().size(15).color(p.cta)
            } else {
                icon_globe().size(15).color(p.text_muted)
            }
        }
    }
}

fn stat_line<'a>(label: &'a str, value: String, p: AetherPalette) -> Element<'a, PopupEvent> {
    row![
        text(label).size(12).color(p.text_muted),
        space::horizontal(),
        text(value).size(12).font(semibold_font()).color(p.text),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn fuzzy_score(query_lower: &str, title: &str, subtitle: &str) -> Option<i32> {
    if query_lower.is_empty() {
        return Some(10);
    }
    let t = title.to_ascii_lowercase();
    let s = subtitle.to_ascii_lowercase();

    if t == query_lower {
        return Some(100);
    }
    if t.starts_with(query_lower) {
        return Some(80);
    }
    if t.contains(query_lower) {
        return Some(60);
    }
    if s.contains(query_lower) {
        return Some(40);
    }

    // Subsequence match on title
    let mut qi = query_lower.chars();
    let mut current = qi.next()?;
    for tc in t.chars() {
        if tc == current {
            if let Some(next) = qi.next() {
                current = next;
            } else {
                return Some(25);
            }
        }
    }
    None
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in s.chars().enumerate() {
        if count >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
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
