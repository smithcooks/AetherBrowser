use aether_browser::layout::{ChromeMetrics, ChromeVisibility};
use aether_browser::shields::ShieldsMode;
use aether_browser::store::{Bookmark, TabState, Workspace};
use aether_browser::util::parse_internal_route;
use iced::widget::{
    Id, button, column, container, mouse_area, row, rule, scrollable, space, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, font};
use lucide_icons::iced::{
    icon_alert_triangle, icon_arrow_left, icon_arrow_right, icon_book_open, icon_bookmark,
    icon_briefcase, icon_chevron_down, icon_chevron_up, icon_code, icon_columns_2, icon_command,
    icon_compass, icon_copy, icon_download, icon_globe, icon_home, icon_layers,
    icon_layout_grid, icon_lock, icon_minus, icon_moon, icon_panel_left, icon_panel_left_close,
    icon_panel_left_open, icon_pin, icon_plus, icon_rotate_cw, icon_search, icon_settings,
    icon_shield, icon_shield_check, icon_shield_off, icon_square, icon_star, icon_terminal,
    icon_unlock, icon_user, icon_volume_2, icon_volume_x, icon_x, icon_zap,
};
use lucide_icons::iced::{icon_cpu, icon_flame};

use super::pages::{self, PageEvent, PageViewState};
use super::theme::{self, AetherPalette};

pub const OMNIBOX_INPUT_ID: &str = "aether-omnibox-input";
pub const FIND_INPUT_ID: &str = "aether-find-input";

#[derive(Debug, Clone)]
pub enum ChromeEvent {
    StartWindowDrag,
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
    SelectWorkspace(String),
    CreateWorkspace { is_private: bool },
    CloseWorkspace(String),
    SelectTab(String),
    CloseTab(String),
    NewTab,
    NewShredTab,
    TogglePinTab(String),
    ToggleMuteTab(String),
    GoBack,
    GoForward,
    ReloadOrStop,
    OmniboxChanged(String),
    OmniboxSubmitted,
    ResetZoom,
    ToggleBookmarkCurrent,
    ToggleReaderMode,
    CycleSplitView,
    ToggleShieldsPopover,
    ToggleDownloadsPopover,
    OpenCommandPalette,
    ToggleVerticalTabs,
    ToggleSidebarCollapsed,
    SidebarHovered(bool),
    OpenSettings,
    OpenBookmarkUrl(String),
    OpenBookmarksPage,
    FindQueryChanged(String),
    FindCaseSensitiveToggled,
    FindNext,
    FindPrevious,
    CloseFindBar,
    Page(PageEvent),
}

pub struct ChromeViewState<'a> {
    pub dark: bool,
    pub is_maximized: bool,
    pub fullscreen: bool,
    pub metrics: ChromeMetrics,
    pub visibility: ChromeVisibility,
    pub workspaces: &'a [Workspace],
    pub active_workspace_id: &'a str,
    pub workspace_tabs: Vec<&'a TabState>,
    pub active_tab: Option<&'a TabState>,
    pub pane_tabs: Vec<&'a TabState>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub is_loading: bool,
    pub is_bookmarked: bool,
    pub omnibox_text: &'a str,
    pub site_shields_mode: ShieldsMode,
    pub active_downloads_count: usize,
    pub memory_mb: u32,
    pub bookmarks: &'a [Bookmark],
    pub find_query: &'a str,
    pub find_active_index: i32,
    pub find_match_count: i32,
    pub find_case_sensitive: bool,
    pub page_state: PageViewState<'a>,
}

pub fn view_main_window<'a>(state: &ChromeViewState<'a>) -> Element<'a, ChromeEvent> {
    let p = theme::palette(state.dark);

    if state.fullscreen {
        return view_content_area(state, p);
    }

    let mut root_col = column![view_titlebar(state, p)];

    if !state.visibility.vertical_tabs {
        root_col = root_col.push(view_horizontal_tabstrip(state, p));
    }

    root_col = root_col.push(view_toolbar(state, p));

    if state.visibility.show_bookmarks_bar {
        root_col = root_col.push(view_bookmarks_bar(state, p));
    }

    if state.visibility.show_find_bar {
        root_col = root_col.push(view_find_bar(state, p));
    }

    let body: Element<'a, ChromeEvent> = if state.visibility.vertical_tabs {
        row![view_vertical_sidebar(state, p), view_content_area(state, p)]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        view_content_area(state, p)
    };

    root_col = root_col.push(body);

    container(root_col.width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::canvas_container)
        .into()
}

fn view_titlebar<'a>(state: &ChromeViewState<'a>, p: AetherPalette) -> Element<'a, ChromeEvent> {
    let active_ws = state
        .workspaces
        .iter()
        .find(|w| w.id == state.active_workspace_id);

    let ws_label = active_ws.map_or("Personal", |w| w.name.as_str());
    let ws_private = active_ws.is_some_and(|w| w.is_private);
    let ws_accent = active_ws
        .and_then(|w| theme::parse_hex_color(&w.accent_color))
        .unwrap_or(if ws_private { p.cta } else { p.accent });
    let ws_icon = active_ws
        .map(|w| workspace_icon(&w.icon_name, w.is_private))
        .unwrap_or_else(icon_compass)
        .size(13)
        .color(ws_accent);

    let mut ws_pill_content = row![ws_icon, text(ws_label).size(12).font(semibold_font()).color(p.text)]
        .spacing(6)
        .align_y(Alignment::Center);
    if ws_private {
        ws_pill_content = ws_pill_content.push(
            container(text("Shred").size(10).color(p.shred))
                .padding([1, 6])
                .style(move |t| theme::badge_pill(t, p.shred)),
        );
    }
    if state.active_tab.is_some_and(|t| t.is_shred) && !ws_private {
        ws_pill_content = ws_pill_content.push(
            container(
                row![
                    icon_flame().size(10).color(p.shred),
                    text("Shred Tab").size(10).color(p.shred),
                ]
                .spacing(3)
                .align_y(Alignment::Center),
            )
            .padding([1, 6])
            .style(move |t| theme::badge_pill(t, p.shred)),
        );
    }

    let brand = row![
        icon_shield_check().size(15).color(p.accent_text),
        text("Aether").size(12).font(semibold_font()).color(p.text),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let ws_pill = button(ws_pill_content)
        .padding([4, 10])
        .style(move |t, s| theme::subtle_pill_button(t, false, s))
        .on_press(ChromeEvent::OpenCommandPalette);

    let ram_pill: Element<'a, ChromeEvent> = if state.memory_mb > 0 {
        button(
            row![
                icon_cpu().size(11).color(p.text_muted),
                text(format!("{} MB", state.memory_mb))
                    .size(11)
                    .color(p.text_muted),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([3, 8])
        .style(move |t, s| theme::subtle_pill_button(t, false, s))
        .on_press(ChromeEvent::OpenSettings)
        .into()
    } else {
        space().into()
    };

    let drag_region = mouse_area(
        container(space().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(ChromeEvent::StartWindowDrag)
    .on_double_click(ChromeEvent::ToggleMaximizeWindow);

    let max_icon = if state.is_maximized {
        icon_copy().size(11)
    } else {
        icon_square().size(11)
    };

    let window_controls = row![
        button(icon_minus().size(12))
            .padding([5, 9])
            .style(move |t, s| {
                let mut st = theme::ghost_icon_button(t, s);
                st.border.radius = 999.0.into();
                st
            })
            .on_press(ChromeEvent::MinimizeWindow),
        button(max_icon)
            .padding([5, 9])
            .style(move |t, s| {
                let mut st = theme::ghost_icon_button(t, s);
                st.border.radius = 999.0.into();
                st
            })
            .on_press(ChromeEvent::ToggleMaximizeWindow),
        button(icon_x().size(12))
            .padding([5, 9])
            .style(move |t, s| match s {
                button::Status::Hovered | button::Status::Pressed => {
                    let mut st = theme::destructive_button(t, s);
                    st.border.radius = 999.0.into();
                    st
                }
                _ => {
                    let mut st = theme::ghost_icon_button(t, s);
                    st.border.radius = 999.0.into();
                    st
                }
            })
            .on_press(ChromeEvent::CloseWindow),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    container(
        row![brand, ws_pill, ram_pill, drag_region, window_controls]
            .spacing(8)
            .padding([0, 12])
            .align_y(Alignment::Center)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(state.metrics.titlebar_height))
    .style(move |t| {
        let mut st = theme::elevated_toolbar(t);
        st.background = Some(Background::Color(p.canvas));
        st.border.width = 0.0;
        st
    })
    .into()
}

fn view_horizontal_tabstrip<'a>(
    state: &ChromeViewState<'a>,
    p: AetherPalette,
) -> Element<'a, ChromeEvent> {
    let active_tab_id = state.active_tab.map(|t| t.id.as_str()).unwrap_or("");
    let active_ws_private = state
        .workspaces
        .iter()
        .find(|w| w.id == state.active_workspace_id)
        .is_some_and(|w| w.is_private);

    let mut pinned_row = row![].spacing(4).align_y(Alignment::Center);
    let mut regular_row = row![].spacing(4).align_y(Alignment::Center);

    for tab in &state.workspace_tabs {
        let is_active = tab.id == active_tab_id;
        let is_visible_pane = state.pane_tabs.iter().any(|pt| pt.id == tab.id);

        if tab.pinned {
            let tab_id = tab.id.clone();
            let icon = tab_status_icon(tab, active_ws_private, p).size(13);
            pinned_row = pinned_row.push(
                button(
                    row![icon]
                        .padding([0, 2])
                        .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(move |t, s| theme::pill_tab(t, is_active || is_visible_pane, s))
                .on_press(ChromeEvent::SelectTab(tab_id)),
            );
        } else {
            regular_row = regular_row.push(horizontal_tab_pill(
                tab,
                is_active,
                is_visible_pane,
                active_ws_private,
                p,
            ));
        }
    }

    let scrollable_tabs = scrollable(regular_row.padding([0, 2]))
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::hidden(),
        ))
        .width(Length::Fill)
        .style(theme::aether_scrollable);

    let new_tab_btn = button(icon_plus().size(14))
        .padding([6, 9])
        .style(theme::ghost_icon_button)
        .on_press(ChromeEvent::NewTab);

    let mut ws_quick = row![].spacing(4).align_y(Alignment::Center);
    for ws in state.workspaces.iter().take(4) {
        let selected = ws.id == state.active_workspace_id;
        let ws_id = ws.id.clone();
        let ws_accent = theme::parse_hex_color(&ws.accent_color).unwrap_or(p.accent_text);
        let icon = workspace_icon(&ws.icon_name, ws.is_private)
            .size(12)
            .color(if selected { p.on_accent } else { ws_accent });
        ws_quick = ws_quick.push(
            button(
                row![icon, text(truncate_str(&ws.name, 10)).size(11)]
                    .spacing(4)
                    .align_y(Alignment::Center),
            )
            .padding([4, 9])
            .style(move |t, s| theme::subtle_pill_button(t, selected, s))
            .on_press(ChromeEvent::SelectWorkspace(ws_id)),
        );
    }

    let content = row![
        pinned_row,
        scrollable_tabs,
        new_tab_btn,
        rule::vertical(1).style(theme::subtle_rule),
        ws_quick,
        button(
            row![
                icon_flame().size(12).color(p.shred),
                text("Shred").size(11).color(p.shred),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
        )
        .padding([4, 8])
        .style(theme::ghost_icon_button)
        .on_press(ChromeEvent::NewShredTab),
    ]
    .spacing(6)
    .padding([0, 10])
    .align_y(Alignment::Center)
    .height(Length::Fill);

    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(state.metrics.horizontal_tabbar_height))
        .style(move |t| {
            let mut st = theme::elevated_toolbar(t);
            st.background = Some(Background::Color(p.canvas));
            st.border.width = 0.0;
            st
        })
        .into()
}

fn horizontal_tab_pill<'a>(
    tab: &'a TabState,
    is_active: bool,
    is_visible_pane: bool,
    is_private: bool,
    p: AetherPalette,
) -> Element<'a, ChromeEvent> {
    let tab_id = tab.id.clone();
    let close_id = tab.id.clone();
    let mute_id = tab.id.clone();

    let title_str = truncate_str(
        if tab.title.trim().is_empty() {
            "New Tab"
        } else {
            tab.title.as_str()
        },
        20,
    );

    let mut content = row![
        tab_status_icon(tab, is_private, p).size(13),
        text(title_str)
            .size(12)
            .color(if tab.suspended { p.text_muted } else { p.text }),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if tab.split_group.is_some() {
        content = content.push(icon_columns_2().size(11).color(p.accent_text));
    }

    if tab.muted {
        content = content.push(
            button(icon_volume_x().size(11).color(p.cta))
                .padding([2, 3])
                .style(theme::ghost_icon_button)
                .on_press(ChromeEvent::ToggleMuteTab(mute_id)),
        );
    }

    content = content.push(
        button(icon_x().size(11))
            .padding([2, 4])
            .style(theme::ghost_icon_button)
            .on_press(ChromeEvent::CloseTab(close_id)),
    );

    button(content)
        .padding([4, 8])
        .style(move |t, s| theme::pill_tab(t, is_active || is_visible_pane, s))
        .on_press(ChromeEvent::SelectTab(tab_id))
        .into()
}

fn view_toolbar<'a>(state: &ChromeViewState<'a>, p: AetherPalette) -> Element<'a, ChromeEvent> {
    let active_url = state.active_tab.map(|t| t.url.as_str()).unwrap_or("");
    let is_internal = parse_internal_route(active_url).is_some();
    let is_reader = state
        .active_tab
        .is_some_and(|t| t.reader_mode.is_some());
    let zoom = state.active_tab.map_or(1.0, |t| t.zoom);
    let blocked_count = state.active_tab.map_or(0, |t| t.blocked_count);

    let mut back_btn = button(icon_arrow_left().size(15))
        .padding([6, 8])
        .style(theme::ghost_icon_button);
    if state.can_go_back {
        back_btn = back_btn.on_press(ChromeEvent::GoBack);
    }

    let mut forward_btn = button(icon_arrow_right().size(15))
        .padding([6, 8])
        .style(theme::ghost_icon_button);
    if state.can_go_forward {
        forward_btn = forward_btn.on_press(ChromeEvent::GoForward);
    }

    let reload_icon = if state.is_loading {
        icon_x().size(15)
    } else {
        icon_rotate_cw().size(15)
    };
    let reload_btn = button(reload_icon)
        .padding([6, 8])
        .style(theme::ghost_icon_button)
        .on_press(ChromeEvent::ReloadOrStop);

    let is_shred_tab = state.active_tab.is_some_and(|t| t.is_shred);
    let security_chip: Element<'a, ChromeEvent> = if is_shred_tab {
        container(
            row![
                icon_flame().size(12).color(p.shred),
                text("SHRED").size(10).font(semibold_font()).color(p.shred),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([3, 8])
        .style(move |t| theme::badge_pill(t, p.shred))
        .into()
    } else if is_internal {
        container(
            row![
                icon_compass().size(12).color(p.accent_text),
                text("Aether").size(11).font(semibold_font()).color(p.accent_text),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([3, 8])
        .style(move |t| theme::badge_pill(t, p.accent_text))
        .into()
    } else if active_url.starts_with("https://") {
        container(icon_lock().size(12).color(p.shields_active))
            .padding([3, 7])
            .style(move |t| theme::badge_pill(t, p.shields_active))
            .into()
    } else {
        container(icon_unlock().size(12).color(p.cta))
            .padding([3, 7])
            .style(move |t| theme::badge_pill(t, p.cta))
            .into()
    };

    let mut omnibox_row = row![
        security_chip,
        text_input("Search or enter website name", state.omnibox_text)
            .id(Id::new(OMNIBOX_INPUT_ID))
            .on_input(ChromeEvent::OmniboxChanged)
            .on_submit(ChromeEvent::OmniboxSubmitted)
            .size(13)
            .padding([4, 8])
            .width(Length::Fill)
            .style(theme::omnibox_input),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if (zoom - 1.0).abs() > 0.01 {
        let pct = format!("{}%", (zoom * 100.0).round() as i32);
        omnibox_row = omnibox_row.push(
            button(text(pct).size(11).color(p.text_muted))
                .padding([3, 8])
                .style(move |t, s| theme::subtle_pill_button(t, false, s))
                .on_press(ChromeEvent::ResetZoom),
        );
    }

    let star_color = if state.is_bookmarked {
        p.cta
    } else {
        p.text_muted
    };
    omnibox_row = omnibox_row.push(
        button(icon_star().size(13).color(star_color))
            .padding([4, 7])
            .style(move |t, s| {
                let mut st = theme::ghost_icon_button(t, s);
                st.border.radius = 999.0.into();
                st
            })
            .on_press(ChromeEvent::ToggleBookmarkCurrent),
    );

    let omnibox_box = container(omnibox_row)
        .padding([3, 8])
        .width(Length::Fill)
        .style(theme::omnibox_capsule);

    let reader_btn = button(
        icon_book_open().size(15).color(if is_reader {
            p.on_accent
        } else {
            p.text_muted
        }),
    )
    .padding([6, 8])
    .style(move |t, s| {
        if is_reader {
            theme::accent_button(t, s)
        } else {
            theme::ghost_icon_button(t, s)
        }
    })
    .on_press(ChromeEvent::ToggleReaderMode);

    let pane_count = state.pane_tabs.len().max(1);
    let split_icon = if pane_count >= 3 {
        icon_layout_grid().size(14)
    } else {
        icon_columns_2().size(14)
    };
    let split_btn = button(
        row![
            split_icon.color(if pane_count > 1 {
                p.on_accent
            } else {
                p.text_muted
            }),
            text(format!("{pane_count}")).size(11).color(if pane_count > 1 {
                p.on_accent
            } else {
                p.text_muted
            }),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding([5, 8])
    .style(move |t, s| {
        if pane_count > 1 {
            theme::accent_button(t, s)
        } else {
            theme::ghost_icon_button(t, s)
        }
    })
    .on_press(ChromeEvent::CycleSplitView);

    let (shields_icon, shields_tint, shields_badge_bg) = match state.site_shields_mode {
        ShieldsMode::Disabled => (icon_shield_off().size(14), p.destructive, p.destructive),
        ShieldsMode::Aggressive => (icon_shield_check().size(14), p.accent_text, p.accent),
        ShieldsMode::Standard => (icon_shield_check().size(14), p.shields_active, p.shields_active),
    };
    let shields_badge = iced_aw::badge(text(format_badge_count(blocked_count)).size(10))
        .padding(3)
        .style(move |_, _| iced_aw::style::badge::Style {
            background: Background::Color(if blocked_count > 0 {
                shields_badge_bg
            } else {
                p.muted
            }),
            border_radius: Some(999.0),
            border_width: 0.0,
            border_color: None,
            text_color: if blocked_count > 0 {
                Color::WHITE
            } else {
                p.text_muted
            },
        });
    let shields_btn = button(
        row![shields_icon.color(shields_tint), shields_badge]
            .spacing(5)
            .align_y(Alignment::Center),
    )
    .padding([4, 9])
    .style(move |t, s| theme::subtle_pill_button(t, false, s))
    .on_press(ChromeEvent::ToggleShieldsPopover);

    let downloads_inner: Element<'a, ChromeEvent> = if state.active_downloads_count > 0 {
        let dl_badge = iced_aw::badge(text(state.active_downloads_count.to_string()).size(10))
            .padding(3)
            .style(move |_, _| iced_aw::style::badge::Style {
                background: Background::Color(p.accent),
                border_radius: Some(999.0),
                border_width: 0.0,
                border_color: None,
                text_color: p.on_accent,
            });
        row![icon_download().size(15).color(p.accent_text), dl_badge]
            .spacing(4)
            .align_y(Alignment::Center)
            .into()
    } else {
        icon_download().size(15).into()
    };
    let downloads_btn = button(downloads_inner)
        .padding([5, 8])
        .style(theme::ghost_icon_button)
        .on_press(ChromeEvent::ToggleDownloadsPopover);

    let cmd_btn = button(icon_command().size(15))
        .padding([6, 8])
        .style(theme::ghost_icon_button)
        .on_press(ChromeEvent::OpenCommandPalette);

    let layout_btn = button(
        icon_panel_left().size(15).color(if state.visibility.vertical_tabs {
            p.accent_text
        } else {
            p.text_muted
        }),
    )
    .padding([6, 8])
    .style(theme::ghost_icon_button)
    .on_press(ChromeEvent::ToggleVerticalTabs);

    let settings_btn = button(icon_settings().size(15))
        .padding([6, 8])
        .style(theme::ghost_icon_button)
        .on_press(ChromeEvent::OpenSettings);

    let toolbar_row = row![
        back_btn,
        forward_btn,
        reload_btn,
        omnibox_box,
        reader_btn,
        split_btn,
        shields_btn,
        downloads_btn,
        cmd_btn,
        layout_btn,
        settings_btn,
    ]
    .spacing(5)
    .padding([0, 10])
    .align_y(Alignment::Center)
    .height(Length::Fill);

    container(toolbar_row)
        .width(Length::Fill)
        .height(Length::Fixed(state.metrics.toolbar_height))
        .style(theme::elevated_toolbar)
        .into()
}

fn view_bookmarks_bar<'a>(
    state: &ChromeViewState<'a>,
    p: AetherPalette,
) -> Element<'a, ChromeEvent> {
    let mut items = row![].spacing(6).align_y(Alignment::Center);

    if state.bookmarks.is_empty() {
        items = items.push(
            text("Bookmarks bar empty — click the star in the address bar to save pages")
                .size(11)
                .color(p.text_muted),
        );
    } else {
        for bm in state.bookmarks.iter().take(24) {
            let url = bm.url.clone();
            let title = truncate_str(
                if bm.title.trim().is_empty() {
                    bm.url.as_str()
                } else {
                    bm.title.as_str()
                },
                20,
            );
            items = items.push(
                button(
                    row![
                        icon_globe().size(11).color(p.accent_text),
                        text(title).size(11).color(p.text),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([3, 9])
                .style(theme::ghost_icon_button)
                .on_press(ChromeEvent::OpenBookmarkUrl(url)),
            );
        }
    }

    let scroll = scrollable(items)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::hidden(),
        ))
        .width(Length::Fill)
        .style(theme::aether_scrollable);

    let all_btn = button(
        row![icon_bookmark().size(11), text("All").size(11)]
            .spacing(4)
            .align_y(Alignment::Center),
    )
    .padding([3, 8])
    .style(theme::ghost_icon_button)
    .on_press(ChromeEvent::OpenBookmarksPage);

    container(
        row![scroll, all_btn]
            .spacing(8)
            .padding([0, 10])
            .align_y(Alignment::Center)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(state.metrics.bookmarks_bar_height))
    .style(move |t| {
        let mut st = theme::elevated_toolbar(t);
        st.background = Some(Background::Color(p.surface));
        st
    })
    .into()
}

fn view_find_bar<'a>(state: &ChromeViewState<'a>, p: AetherPalette) -> Element<'a, ChromeEvent> {
    let matches_label = if state.find_query.is_empty() {
        "0 / 0".to_string()
    } else {
        format!("{} / {}", state.find_active_index, state.find_match_count)
    };

    let case_sensitive = state.find_case_sensitive;
    let bar = row![
        icon_search().size(14).color(p.text_muted),
        text_input("Find in page...", state.find_query)
            .id(Id::new(FIND_INPUT_ID))
            .on_input(ChromeEvent::FindQueryChanged)
            .on_submit(ChromeEvent::FindNext)
            .size(13)
            .padding([5, 10])
            .width(Length::Fixed(280.0))
            .style(theme::search_input),
        text(matches_label).size(12).color(p.text_muted),
        button(text("Aa").size(12).font(semibold_font()))
            .padding([4, 8])
            .style(move |t, s| theme::subtle_pill_button(t, case_sensitive, s))
            .on_press(ChromeEvent::FindCaseSensitiveToggled),
        button(icon_chevron_up().size(14))
            .padding([5, 7])
            .style(theme::ghost_icon_button)
            .on_press(ChromeEvent::FindPrevious),
        button(icon_chevron_down().size(14))
            .padding([5, 7])
            .style(theme::ghost_icon_button)
            .on_press(ChromeEvent::FindNext),
        space::horizontal(),
        button(icon_x().size(14))
            .padding([5, 8])
            .style(theme::ghost_icon_button)
            .on_press(ChromeEvent::CloseFindBar),
    ]
    .spacing(8)
    .padding([0, 12])
    .align_y(Alignment::Center)
    .height(Length::Fill);

    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(state.metrics.find_bar_height))
        .style(theme::elevated_toolbar)
        .into()
}

fn view_vertical_sidebar<'a>(
    state: &ChromeViewState<'a>,
    p: AetherPalette,
) -> Element<'a, ChromeEvent> {
    let vis = state.visibility;
    let active_tab_id = state.active_tab.map(|t| t.id.as_str()).unwrap_or("");
    let active_ws_private = state
        .workspaces
        .iter()
        .find(|w| w.id == state.active_workspace_id)
        .is_some_and(|w| w.is_private);

    if vis.compact_auto_hide && !vis.sidebar_hovered {
        let rail = container(
            container(space().width(Length::Fill).height(Length::Fill))
                .width(Length::Fixed(2.0))
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(0.55))),
                    ..container::Style::default()
                }),
        )
        .width(Length::Fixed(6.0))
        .height(Length::Fill)
        .style(theme::sidebar_container);

        return mouse_area(rail)
            .on_enter(ChromeEvent::SidebarHovered(true))
            .into();
    }

    let is_compact = vis.sidebar_collapsed && !vis.compact_auto_hide;
    let sidebar_width = if is_compact {
        state.metrics.sidebar_compact_width
    } else {
        state.metrics.sidebar_expanded_width
    };

    let sidebar_body: Element<'a, ChromeEvent> = if is_compact {
        let mut col = column![
            button(icon_panel_left_open().size(15))
                .padding(8)
                .style(theme::ghost_icon_button)
                .on_press(ChromeEvent::ToggleSidebarCollapsed),
            rule::horizontal(1).style(theme::subtle_rule),
        ]
        .spacing(6)
        .padding([8, 6])
        .align_x(Alignment::Center);

        for ws in state.workspaces {
            let selected = ws.id == state.active_workspace_id;
            let ws_id = ws.id.clone();
            let ws_accent = theme::parse_hex_color(&ws.accent_color).unwrap_or(p.accent_text);
            let icon = workspace_icon(&ws.icon_name, ws.is_private)
                .size(15)
                .color(if selected { p.on_accent } else { ws_accent });
            col = col.push(
                button(icon)
                    .padding(8)
                    .style(move |t, s| theme::subtle_pill_button(t, selected, s))
                    .on_press(ChromeEvent::SelectWorkspace(ws_id)),
            );
        }

        col = col.push(rule::horizontal(1).style(theme::subtle_rule));

        let mut tab_icons = column![].spacing(4).align_x(Alignment::Center);
        for tab in &state.workspace_tabs {
            let selected = tab.id == active_tab_id;
            let is_pane = state.pane_tabs.iter().any(|pt| pt.id == tab.id);
            let tab_id = tab.id.clone();
            tab_icons = tab_icons.push(
                button(tab_status_icon(tab, active_ws_private, p).size(15))
                    .padding(8)
                    .style(move |t, s| theme::pill_tab(t, selected || is_pane, s))
                    .on_press(ChromeEvent::SelectTab(tab_id)),
            );
        }

        col = col.push(
            scrollable(tab_icons)
                .height(Length::Fill)
                .style(theme::aether_scrollable),
        );
        col = col.push(
            button(icon_plus().size(15))
                .padding(8)
                .style(theme::accent_button)
                .on_press(ChromeEvent::NewTab),
        );

        col.width(Length::Fill).height(Length::Fill).into()
    } else {
        let top_controls = row![
            text("Workspaces")
                .size(12)
                .font(semibold_font())
                .color(p.text_muted),
            space::horizontal(),
            button(icon_plus().size(13))
                .padding([4, 6])
                .style(theme::ghost_icon_button)
                .on_press(ChromeEvent::CreateWorkspace { is_private: false }),
            button(icon_flame().size(13).color(p.shred))
                .padding([4, 6])
                .style(theme::ghost_icon_button)
                .on_press(ChromeEvent::NewShredTab),
            button(icon_panel_left_close().size(14))
                .padding([4, 6])
                .style(theme::ghost_icon_button)
                .on_press(ChromeEvent::ToggleSidebarCollapsed),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let mut ws_list = column![].spacing(4);
        for ws in state.workspaces {
            let selected = ws.id == state.active_workspace_id;
            let ws_id = ws.id.clone();
            let close_ws_id = ws.id.clone();
            let ws_accent = theme::parse_hex_color(&ws.accent_color).unwrap_or(p.accent_text);
            let icon = workspace_icon(&ws.icon_name, ws.is_private)
                .size(14)
                .color(if selected { p.on_accent } else { ws_accent });

            let mut ws_row = row![
                icon,
                text(truncate_str(&ws.name, 16))
                    .size(12)
                    .font(semibold_font())
                    .width(Length::Fill),
                text(ws.tab_ids.len().to_string()).size(11),
            ]
            .spacing(7)
            .align_y(Alignment::Center);

            if ws.id != "default" {
                ws_row = ws_row.push(
                    button(icon_x().size(11))
                        .padding([2, 4])
                        .style(theme::ghost_icon_button)
                        .on_press(ChromeEvent::CloseWorkspace(close_ws_id)),
                );
            }

            ws_list = ws_list.push(
                button(ws_row)
                    .padding([6, 9])
                    .width(Length::Fill)
                    .style(move |t, s| theme::subtle_pill_button(t, selected, s))
                    .on_press(ChromeEvent::SelectWorkspace(ws_id)),
            );
        }

        let mut pinned_row = row![].spacing(4).align_y(Alignment::Center);
        let mut has_pinned = false;
        let mut regular_tabs = column![].spacing(4);

        for tab in &state.workspace_tabs {
            let is_active = tab.id == active_tab_id;
            let is_pane = state.pane_tabs.iter().any(|pt| pt.id == tab.id);
            if tab.pinned {
                has_pinned = true;
                let tab_id = tab.id.clone();
                pinned_row = pinned_row.push(
                    button(
                        row![
                            tab_status_icon(tab, active_ws_private, p).size(13),
                            text(truncate_str(&tab.title, 8)).size(11),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 8])
                    .style(move |t, s| theme::pill_tab(t, is_active || is_pane, s))
                    .on_press(ChromeEvent::SelectTab(tab_id)),
                );
            } else {
                let tab_id = tab.id.clone();
                let close_id = tab.id.clone();
                let pin_id = tab.id.clone();
                let mute_id = tab.id.clone();
                let title_str = truncate_str(
                    if tab.title.trim().is_empty() {
                        "New Tab"
                    } else {
                        tab.title.as_str()
                    },
                    22,
                );

                let mut tab_row = row![
                    tab_status_icon(tab, active_ws_private, p).size(13),
                    text(title_str)
                        .size(12)
                        .color(if tab.suspended { p.text_muted } else { p.text })
                        .width(Length::Fill),
                ]
                .spacing(7)
                .align_y(Alignment::Center);

                if tab.split_group.is_some() {
                    tab_row = tab_row.push(icon_columns_2().size(11).color(p.accent_text));
                }
                if tab.muted {
                    tab_row = tab_row.push(
                        button(icon_volume_x().size(11).color(p.cta))
                            .padding([2, 3])
                            .style(theme::ghost_icon_button)
                            .on_press(ChromeEvent::ToggleMuteTab(mute_id)),
                    );
                } else {
                    tab_row = tab_row.push(
                        button(icon_pin().size(11))
                            .padding([2, 3])
                            .style(theme::ghost_icon_button)
                            .on_press(ChromeEvent::TogglePinTab(pin_id)),
                    );
                }
                tab_row = tab_row.push(
                    button(icon_x().size(11))
                        .padding([2, 4])
                        .style(theme::ghost_icon_button)
                        .on_press(ChromeEvent::CloseTab(close_id)),
                );

                regular_tabs = regular_tabs.push(
                    button(tab_row)
                        .padding([6, 8])
                        .width(Length::Fill)
                        .style(move |t, s| theme::pill_tab(t, is_active || is_pane, s))
                        .on_press(ChromeEvent::SelectTab(tab_id)),
                );
            }
        }

        let mut tab_section = column![].spacing(8);
        if has_pinned {
            tab_section = tab_section.push(pinned_row.wrap().vertical_spacing(4));
        }
        tab_section = tab_section.push(regular_tabs);

        let new_tab_btn = button(
            row![
                icon_plus().size(14),
                text("New Tab").size(12).font(semibold_font()),
                space::horizontal(),
                text("Ctrl+T").size(11),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 10])
        .width(Length::Fill)
        .style(theme::surface_button)
        .on_press(ChromeEvent::NewTab);

        column![
            top_controls,
            ws_list,
            rule::horizontal(1).style(theme::subtle_rule),
            scrollable(tab_section)
                .height(Length::Fill)
                .style(theme::aether_scrollable),
            new_tab_btn,
        ]
        .spacing(10)
        .padding(10)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    let sidebar_container = container(sidebar_body)
        .width(Length::Fixed(sidebar_width))
        .height(Length::Fill)
        .style(theme::sidebar_container);

    if vis.compact_auto_hide {
        mouse_area(sidebar_container)
            .on_exit(ChromeEvent::SidebarHovered(false))
            .into()
    } else {
        sidebar_container.into()
    }
}

fn view_content_area<'a>(
    state: &ChromeViewState<'a>,
    p: AetherPalette,
) -> Element<'a, ChromeEvent> {
    let active_tab_id = state.active_tab.map(|t| t.id.as_str()).unwrap_or("");
    let total_panes = state.pane_tabs.len();

    let pane_el = |tab: &'a TabState| -> Element<'a, ChromeEvent> {
        let is_active_pane = tab.id == active_tab_id;
        let tab_id = tab.id.clone();

        if let Some(article) = &tab.reader_mode {
            let reader_el = pages::view_reader_mode(article, &tab.url, state.dark).map(ChromeEvent::Page);
            return container(mouse_area(reader_el).on_press(ChromeEvent::SelectTab(tab_id)))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    border: Border {
                        color: if total_panes > 1 && is_active_pane {
                            p.accent
                        } else {
                            Color::TRANSPARENT
                        },
                        width: if total_panes > 1 && is_active_pane {
                            1.0
                        } else {
                            0.0
                        },
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                })
                .into();
        }
        if let Some(route) = parse_internal_route(&tab.url) {
            let internal_el =
                pages::view_internal_page(route, &state.page_state).map(ChromeEvent::Page);
            return container(mouse_area(internal_el).on_press(ChromeEvent::SelectTab(tab_id)))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    border: Border {
                        color: if total_panes > 1 && is_active_pane {
                            p.accent
                        } else {
                            Color::TRANSPARENT
                        },
                        width: if total_panes > 1 && is_active_pane {
                            1.0
                        } else {
                            0.0
                        },
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                })
                .into();
        }

        if let Some((blocked_url, verdict)) = state.page_state.active_threat
            && is_active_pane
        {
            let threat_el =
                pages::view_threat_warning(blocked_url, verdict, p).map(ChromeEvent::Page);
            return container(threat_el)
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        let backdrop_label: Element<'a, ChromeEvent> = if tab.discarded {
            column![
                icon_moon().size(28).color(p.text_muted),
                text("Tab Unloaded (0 MB RAM)")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
                text(&tab.url).size(12).color(p.text_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center)
            .into()
        } else if tab.suspended {
            column![
                icon_moon().size(28).color(p.text_muted),
                text("Tab Hibernated to Save Memory")
                    .size(14)
                    .font(semibold_font())
                    .color(p.text),
                text(&tab.url).size(12).color(p.text_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center)
            .into()
        } else {
            space().into()
        };

        let pane_box = container(backdrop_label)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.canvas)),
                border: Border {
                    color: if total_panes > 1 && is_active_pane {
                        p.accent
                    } else {
                        Color::TRANSPARENT
                    },
                    width: if total_panes > 1 && is_active_pane {
                        1.0
                    } else {
                        0.0
                    },
                    radius: 0.0.into(),
                },
                ..container::Style::default()
            });

        mouse_area(pane_box)
            .on_press(ChromeEvent::SelectTab(tab_id))
            .into()
    };

    let panes = &state.pane_tabs;
    let gap = state.metrics.split_gap;

    let body: Element<'a, ChromeEvent> = match panes.len() {
        0 => container(space())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::canvas_container)
            .into(),
        1 => pane_el(panes[0]),
        2 => row![pane_el(panes[0]), pane_el(panes[1])]
            .spacing(gap)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        3 => row![
            pane_el(panes[0]),
            column![pane_el(panes[1]), pane_el(panes[2])]
                .spacing(gap)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(gap)
        .width(Length::Fill)
        .height(Length::Fill)
        .into(),
        _ => column![
            row![pane_el(panes[0]), pane_el(panes[1])]
                .spacing(gap)
                .width(Length::Fill)
                .height(Length::Fill),
            row![pane_el(panes[2]), pane_el(panes[3])]
                .spacing(gap)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(gap)
        .width(Length::Fill)
        .height(Length::Fill)
        .into(),
    };

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::canvas_container)
        .into()
}

fn tab_status_icon<'a>(
    tab: &TabState,
    is_private: bool,
    p: AetherPalette,
) -> iced::widget::Text<'a> {
    if tab.is_shred || is_private {
        icon_flame().color(p.shred)
    } else if tab.discarded || tab.suspended {
        icon_moon().color(p.text_muted)
    } else if tab.pinned {
        icon_pin().color(p.accent_text)
    } else if parse_internal_route(&tab.url).is_some() {
        icon_compass().color(p.accent_text)
    } else if tab.muted {
        icon_volume_2().color(p.text_muted)
    } else {
        icon_globe().color(p.text_muted)
    }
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
        "star" => icon_star(),
        "layers" => icon_layers(),
        "home" => icon_home(),
        "user" | "personal" => icon_user(),
        "zap" => icon_zap(),
        "alert" => icon_alert_triangle(),
        _ => icon_compass(),
    }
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

fn format_badge_count(count: u64) -> String {
    if count >= 1000 {
        format!("{:.1}k", count as f64 / 1000.0)
    } else {
        count.to_string()
    }
}

const fn semibold_font() -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    }
}
