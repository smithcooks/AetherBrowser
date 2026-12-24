use iced::theme::Palette as IcedPalette;
use iced::widget::{button, container, progress_bar, rule, scrollable, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Theme, Vector, border, color};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AetherPalette {
    pub is_dark: bool,
    pub canvas: Color,
    pub surface: Color,
    pub surface_elevated: Color,
    pub muted: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_text: Color,
    pub accent_subtle: Color,
    pub shields_active: Color,
    pub shred: Color,
    pub cta: Color,
    pub cta_hover: Color,
    pub on_cta: Color,
    pub destructive: Color,
    pub destructive_hover: Color,
    pub on_accent: Color,
}

/// Apple Liquid Glass Dark palette with translucent depth and WCAG AA contrast.
pub const fn dark_palette() -> AetherPalette {
    AetherPalette {
        is_dark: true,
        canvas: color!(0x111216),
        surface: Color::from_rgba(36.0 / 255.0, 38.0 / 255.0, 45.0 / 255.0, 0.90),
        surface_elevated: Color::from_rgba(44.0 / 255.0, 46.0 / 255.0, 56.0 / 255.0, 0.94),
        muted: Color::from_rgba(1.0, 1.0, 1.0, 0.065),
        border: Color::from_rgba(1.0, 1.0, 1.0, 0.13),
        border_strong: Color::from_rgba(1.0, 1.0, 1.0, 0.22),
        text: color!(0xF5F5F7),
        text_muted: color!(0xA1A1AA),
        accent: color!(0x006BE6),
        accent_hover: color!(0x0A84FF),
        accent_text: color!(0x60A5FA),
        accent_subtle: Color::from_rgba(10.0 / 255.0, 132.0 / 255.0, 1.0, 0.20),
        shields_active: color!(0x30D158),
        shred: color!(0xA78BFA),
        cta: color!(0xFF9F0A),
        cta_hover: color!(0xFFB340),
        on_cta: color!(0x1D1D1F),
        destructive: color!(0xFF453A),
        destructive_hover: color!(0xFF6961),
        on_accent: Color::WHITE,
    }
}

/// Apple Liquid Glass Light palette with frosted alabaster layers and crisp specular edges.
pub const fn light_palette() -> AetherPalette {
    AetherPalette {
        is_dark: false,
        canvas: color!(0xF1F4F9),
        surface: Color::from_rgba(1.0, 1.0, 1.0, 0.86),
        surface_elevated: Color::from_rgba(252.0 / 255.0, 253.0 / 255.0, 1.0, 0.93),
        muted: Color::from_rgba(22.0 / 255.0, 26.0 / 255.0, 34.0 / 255.0, 0.055),
        border: Color::from_rgba(15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.10),
        border_strong: Color::from_rgba(15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.18),
        text: color!(0x1D1D1F),
        text_muted: color!(0x52525B),
        accent: color!(0x0066D6),
        accent_hover: color!(0x007AFF),
        accent_text: color!(0x0066D6),
        accent_subtle: Color::from_rgba(0.0, 102.0 / 255.0, 214.0 / 255.0, 0.13),
        shields_active: color!(0x1D7D35),
        shred: color!(0x6D28D9),
        cta: color!(0xB35300),
        cta_hover: color!(0x9A4700),
        on_cta: Color::WHITE,
        destructive: color!(0xC91D12),
        destructive_hover: color!(0xA8160C),
        on_accent: Color::WHITE,
    }
}

pub const fn palette(dark: bool) -> AetherPalette {
    if dark {
        dark_palette()
    } else {
        light_palette()
    }
}

pub fn palette_from_theme(theme: &Theme) -> AetherPalette {
    palette(theme.extended_palette().is_dark)
}

pub fn iced_theme(dark: bool) -> Theme {
    let p = palette(dark);
    let iced_pal = IcedPalette {
        background: p.canvas,
        text: p.text,
        primary: p.accent,
        success: p.shields_active,
        warning: p.cta,
        danger: p.destructive,
    };
    let name = if dark {
        "Aether Apple Dark"
    } else {
        "Aether Apple Light"
    };
    Theme::custom(name, iced_pal)
}

pub fn parse_hex_color(hex: &str) -> Option<Color> {
    let s = hex.trim().strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color::from_rgb8(r, g, b))
}

pub fn canvas_container(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.canvas)),
        text_color: Some(p.text),
        ..container::Style::default()
    }
}

pub fn surface_card(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.surface)),
        text_color: Some(p.text),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 14.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.24 } else { 0.06 }),
            offset: Vector::new(0.0, 3.0),
            blur_radius: 12.0,
        },
        snap: true,
    }
}

pub fn muted_card(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.muted)),
        text_color: Some(p.text),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn segmented_track(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.muted)),
        text_color: Some(p.text),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn elevated_toolbar(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.surface_elevated)),
        text_color: Some(p.text),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, if p.is_dark { 0.10 } else { 0.72 }),
            width: 1.0,
            radius: 0.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.18 } else { 0.05 }),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 6.0,
        },
        ..container::Style::default()
    }
}

pub fn sidebar_container(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.surface)),
        text_color: Some(p.text),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn popup_window(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(p.surface_elevated)),
        text_color: Some(p.text),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, if p.is_dark { 0.20 } else { 0.85 }),
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.50 } else { 0.18 }),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 26.0,
        },
        snap: true,
    }
}

pub fn badge_pill(theme: &Theme, tint: Color) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(Color { a: 0.15, ..tint })),
        text_color: Some(if p.is_dark { p.text } else { tint }),
        border: Border {
            color: Color { a: 0.30, ..tint },
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    }
}

/// Safari-style rounded squircle tab pill with calm elevation when active.
pub fn pill_tab(theme: &Theme, active: bool, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, text_color, shadow) = if active {
        let sh = Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.24 } else { 0.07 }),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 4.0,
        };
        let fill = if p.is_dark {
            p.surface_elevated
        } else {
            p.surface
        };
        match status {
            button::Status::Hovered => (p.muted, p.border_strong, p.text, sh),
            button::Status::Pressed => (fill, p.accent_text, p.text, sh),
            button::Status::Disabled => (p.surface, p.border, p.text_muted, Shadow::default()),
            button::Status::Active => (fill, p.border_strong, p.text, sh),
        }
    } else {
        match status {
            button::Status::Hovered => (p.muted.scale_alpha(0.72), p.border, p.text, Shadow::default()),
            button::Status::Pressed => (p.muted, p.border_strong, p.text, Shadow::default()),
            button::Status::Disabled => (Color::TRANSPARENT, Color::TRANSPARENT, p.text_muted, Shadow::default()),
            button::Status::Active => (Color::TRANSPARENT, Color::TRANSPARENT, p.text_muted, Shadow::default()),
        }
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: if active || matches!(status, button::Status::Hovered | button::Status::Pressed) {
                1.0
            } else {
                0.0
            },
            radius: 9.0.into(),
        },
        shadow,
        snap: true,
    }
}

/// Spotlight / macOS menu selection row: crisp Apple blue fill with white text when selected.
pub fn spotlight_row(theme: &Theme, selected: bool, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, text_color) = if selected {
        let fill = match status {
            button::Status::Hovered => p.accent_hover,
            _ => p.accent,
        };
        (fill, fill, p.on_accent)
    } else {
        match status {
            button::Status::Hovered => (p.muted, p.border, p.text),
            button::Status::Pressed => (p.muted, p.border_strong, p.text),
            button::Status::Disabled => (Color::TRANSPARENT, Color::TRANSPARENT, p.text_muted),
            button::Status::Active => (Color::TRANSPARENT, Color::TRANSPARENT, p.text),
        }
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: if selected || matches!(status, button::Status::Hovered | button::Status::Pressed) {
                1.0
            } else {
                0.0
            },
            radius: 10.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Apple NSSegmentedControl-style pill inside a grouped segmented track.
pub fn segmented_button(theme: &Theme, selected: bool, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, text_color, shadow) = if selected {
        let sh = Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.28 } else { 0.09 }),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        };
        let fill = if p.is_dark {
            p.surface_elevated
        } else {
            p.surface
        };
        match status {
            button::Status::Hovered => (fill, p.border_strong, p.text, sh),
            _ => (fill, p.border, p.text, sh),
        }
    } else {
        match status {
            button::Status::Hovered => (p.surface.scale_alpha(0.45), Color::TRANSPARENT, p.text, Shadow::default()),
            _ => (Color::TRANSPARENT, Color::TRANSPARENT, p.text_muted, Shadow::default()),
        }
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: if selected { 1.0 } else { 0.0 },
            radius: 8.0.into(),
        },
        shadow,
        snap: true,
    }
}

pub fn subtle_pill_button(theme: &Theme, active: bool, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, text_color) = if active {
        let fill = match status {
            button::Status::Hovered => p.accent_hover,
            _ => p.accent,
        };
        (fill, fill, p.on_accent)
    } else {
        match status {
            button::Status::Hovered => (p.muted, p.border_strong, p.text),
            button::Status::Pressed => (p.surface_elevated, p.border_strong, p.text),
            button::Status::Disabled => (p.surface, p.border, p.text_muted),
            button::Status::Active => (p.surface, p.border, p.text),
        }
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn ghost_icon_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, text_color) = match status {
        button::Status::Active => (Color::TRANSPARENT, p.text_muted),
        button::Status::Hovered => (p.muted, p.text),
        button::Status::Pressed => (p.border_strong, p.text),
        button::Status::Disabled => (Color::TRANSPARENT, p.text_muted.scale_alpha(0.45)),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn surface_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, text_color) = match status {
        button::Status::Active => (p.surface, p.border, p.text),
        button::Status::Hovered => (p.muted, p.border_strong, p.text),
        button::Status::Pressed => (p.surface_elevated, p.accent_text, p.text),
        button::Status::Disabled => (p.surface, p.border, p.text_muted.scale_alpha(0.5)),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 10.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.14 } else { 0.04 }),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        },
        snap: true,
    }
}

pub fn accent_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let bg = match status {
        button::Status::Active => p.accent,
        button::Status::Hovered => p.accent_hover,
        button::Status::Pressed => p.accent,
        button::Status::Disabled => p.accent.scale_alpha(0.45),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Disabled) {
            p.on_accent.scale_alpha(0.6)
        } else {
            p.on_accent
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn cta_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let bg = match status {
        button::Status::Active => p.cta,
        button::Status::Hovered => p.cta_hover,
        button::Status::Pressed => p.cta,
        button::Status::Disabled => p.cta.scale_alpha(0.45),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Disabled) {
            p.on_cta.scale_alpha(0.6)
        } else {
            p.on_cta
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn destructive_button(theme: &Theme, status: button::Status) -> button::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, text_color) = match status {
        button::Status::Active => (
            Color {
                a: 0.14,
                ..p.destructive
            },
            Color {
                a: 0.32,
                ..p.destructive
            },
            p.destructive,
        ),
        button::Status::Hovered => (p.destructive, p.destructive, p.on_accent),
        button::Status::Pressed => (p.destructive_hover, p.destructive_hover, p.on_accent),
        button::Status::Disabled => (
            p.surface,
            p.border,
            p.text_muted.scale_alpha(0.45),
        ),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 10.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Seamless Safari-capsule input style (sits inside the omnibox pill without a double box).
pub fn omnibox_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, border_width) = match status {
        text_input::Status::Active => (Color::TRANSPARENT, Color::TRANSPARENT, 0.0),
        text_input::Status::Hovered => (Color::TRANSPARENT, Color::TRANSPARENT, 0.0),
        text_input::Status::Focused { .. } => (p.surface, p.accent_text, 1.5),
        text_input::Status::Disabled => (p.muted, p.border, 0.0),
    };

    text_input::Style {
        background: Background::Color(bg),
        border: Border {
            color: border_color,
            width: border_width,
            radius: 999.0.into(),
        },
        icon: p.text_muted,
        placeholder: p.text_muted,
        value: p.text,
        selection: p.accent_subtle,
    }
}

/// Safari pill container wrapping the omnibox security chip, input, and page actions.
pub fn omnibox_capsule(theme: &Theme) -> container::Style {
    let p = palette_from_theme(theme);
    container::Style {
        background: Some(Background::Color(if p.is_dark { p.canvas } else { p.muted.scale_alpha(0.75) })),
        text_color: Some(p.text),
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.16 } else { 0.04 }),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 4.0,
        },
        snap: true,
    }
}

pub fn search_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let p = palette_from_theme(theme);
    let (bg, border_color, border_width) = match status {
        text_input::Status::Active => (p.surface, p.border, 1.0),
        text_input::Status::Hovered => (p.surface, p.border_strong, 1.0),
        text_input::Status::Focused { .. } => (p.surface, p.accent_text, 1.5),
        text_input::Status::Disabled => (p.muted, p.border, 1.0),
    };

    text_input::Style {
        background: Background::Color(bg),
        border: Border {
            color: border_color,
            width: border_width,
            radius: 10.0.into(),
        },
        icon: p.text_muted,
        placeholder: p.text_muted,
        value: p.text,
        selection: p.accent_subtle,
    }
}

pub fn aether_scrollable(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let p = palette_from_theme(theme);
    let rail = scrollable::Rail {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: border::rounded(4),
        scroller: scrollable::Scroller {
            background: Background::Color(p.border_strong),
            border: border::rounded(4),
        },
    };
    let hovered_rail = scrollable::Rail {
        scroller: scrollable::Scroller {
            background: Background::Color(p.text_muted),
            border: border::rounded(4),
        },
        ..rail
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(p.surface.scale_alpha(0.95)),
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
            offset: Vector::ZERO,
            blur_radius: 4.0,
        },
        icon: p.text,
    };

    match status {
        scrollable::Status::Active { .. } => scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll,
        },
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
            ..
        }
        | scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged: is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_dragged: is_vertical_scrollbar_hovered,
            ..
        } => scrollable::Style {
            container: container::Style::default(),
            vertical_rail: if is_vertical_scrollbar_hovered {
                hovered_rail
            } else {
                rail
            },
            horizontal_rail: if is_horizontal_scrollbar_hovered {
                hovered_rail
            } else {
                rail
            },
            gap: None,
            auto_scroll,
        },
    }
}

pub fn subtle_rule(theme: &Theme) -> rule::Style {
    let p = palette_from_theme(theme);
    rule::Style {
        color: p.border,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}

pub fn aether_toggler(theme: &Theme, status: toggler::Status) -> toggler::Style {
    let p = palette_from_theme(theme);
    let (background, foreground, border_color) = match status {
        toggler::Status::Active { is_toggled } => {
            if is_toggled {
                (p.shields_active, Color::WHITE, p.shields_active)
            } else {
                (p.muted, p.surface, p.border_strong)
            }
        }
        toggler::Status::Hovered { is_toggled } => {
            if is_toggled {
                (p.shields_active, Color::WHITE, p.shields_active)
            } else {
                (p.border_strong, p.surface, p.border_strong)
            }
        }
        toggler::Status::Disabled { is_toggled } => {
            if is_toggled {
                (p.shields_active.scale_alpha(0.4), Color::WHITE.scale_alpha(0.6), p.border)
            } else {
                (p.surface, p.text_muted.scale_alpha(0.5), p.border)
            }
        }
    };

    toggler::Style {
        background: Background::Color(background),
        background_border_width: 1.0,
        background_border_color: border_color,
        foreground: Background::Color(foreground),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: Some(p.text),
        border_radius: None,
        padding_ratio: 0.12,
    }
}

pub fn aether_progress_bar(theme: &Theme) -> progress_bar::Style {
    let p = palette_from_theme(theme);
    progress_bar::Style {
        background: Background::Color(p.muted),
        bar: Background::Color(p.accent),
        border: Border {
            color: p.border,
            width: 0.0,
            radius: 999.0.into(),
        },
    }
}
