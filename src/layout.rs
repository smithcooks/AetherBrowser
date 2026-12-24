//! Pure-Rust chrome layout, DPI scaling, split-pane geometry, and popup positioning.

/// Logical pixel dimensions (at 1.0x scale) for all browser chrome elements.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromeMetrics {
    pub titlebar_height: f32,
    pub horizontal_tabbar_height: f32,
    pub toolbar_height: f32,
    pub bookmarks_bar_height: f32,
    pub find_bar_height: f32,
    pub sidebar_expanded_width: f32,
    pub sidebar_compact_width: f32,
    pub split_gap: f32,
}

impl Default for ChromeMetrics {
    fn default() -> Self {
        Self {
            titlebar_height: 36.0,
            horizontal_tabbar_height: 36.0,
            toolbar_height: 44.0,
            bookmarks_bar_height: 30.0,
            find_bar_height: 38.0,
            sidebar_expanded_width: 248.0,
            sidebar_compact_width: 56.0,
            split_gap: 4.0,
        }
    }
}

/// Visibility flags governing active chrome bars and sidebar state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChromeVisibility {
    pub vertical_tabs: bool,
    pub sidebar_collapsed: bool,
    pub compact_auto_hide: bool,
    pub sidebar_hovered: bool,
    pub show_bookmarks_bar: bool,
    pub show_find_bar: bool,
    pub fullscreen: bool,
}

/// Physical pixel rectangle for a single split-view pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneRect {
    pub pane_index: usize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Physical pixel rectangle for the content viewport area inside the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[inline]
fn sanitize_scale(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() {
        scale_factor.max(0.5)
    } else {
        1.0
    }
}

#[inline]
fn sanitize_non_negative(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

#[inline]
fn scale_round_i32(logical: f32, scale: f32) -> i32 {
    let scaled = sanitize_non_negative(logical) * scale;
    if scaled.is_finite() {
        scaled.round().clamp(0.0, i32::MAX as f32) as i32
    } else {
        0
    }
}

/// Computes the physical pixel viewport rectangle available for web content.
pub fn compute_viewport_rect(
    window_logical_width: f32,
    window_logical_height: f32,
    scale_factor: f32,
    metrics: ChromeMetrics,
    vis: ChromeVisibility,
) -> ViewportRect {
    let scale = sanitize_scale(scale_factor);
    let win_w_px = scale_round_i32(window_logical_width, scale);
    let win_h_px = scale_round_i32(window_logical_height, scale);

    if vis.fullscreen {
        return ViewportRect {
            x: 0,
            y: 0,
            width: win_w_px,
            height: win_h_px,
        };
    }

    let top_logical = sanitize_non_negative(metrics.titlebar_height)
        + if !vis.vertical_tabs {
            sanitize_non_negative(metrics.horizontal_tabbar_height)
        } else {
            0.0
        }
        + sanitize_non_negative(metrics.toolbar_height)
        + if vis.show_bookmarks_bar {
            sanitize_non_negative(metrics.bookmarks_bar_height)
        } else {
            0.0
        }
        + if vis.show_find_bar {
            sanitize_non_negative(metrics.find_bar_height)
        } else {
            0.0
        };

    let left_logical = if !vis.vertical_tabs {
        0.0
    } else if vis.compact_auto_hide && !vis.sidebar_hovered {
        6.0
    } else if vis.sidebar_collapsed {
        sanitize_non_negative(metrics.sidebar_compact_width)
    } else {
        sanitize_non_negative(metrics.sidebar_expanded_width)
    };

    let x = scale_round_i32(left_logical, scale).min(win_w_px);
    let y = scale_round_i32(top_logical, scale).min(win_h_px);

    ViewportRect {
        x,
        y,
        width: (win_w_px - x).max(0),
        height: (win_h_px - y).max(0),
    }
}

/// Computes non-overlapping physical pixel rectangles for 0..=4 split panes inside `viewport`.
pub fn compute_split_panes(
    viewport: ViewportRect,
    pane_count: usize,
    scale_factor: f32,
    split_gap_logical: f32,
) -> Vec<PaneRect> {
    if pane_count == 0 || viewport.width <= 0 || viewport.height <= 0 {
        return Vec::new();
    }

    let count = pane_count.min(4);
    if count == 1 {
        return vec![PaneRect {
            pane_index: 0,
            x: viewport.x,
            y: viewport.y,
            width: viewport.width,
            height: viewport.height,
        }];
    }

    let scale = sanitize_scale(scale_factor);
    let raw_gap_px = scale_round_i32(split_gap_logical, scale);

    // If the viewport is 1px wide, we cannot place two side-by-side panes of width >= 1.
    if viewport.width < 2 {
        return vec![PaneRect {
            pane_index: 0,
            x: viewport.x,
            y: viewport.y,
            width: viewport.width,
            height: viewport.height,
        }];
    }

    let gap_x = raw_gap_px.clamp(0, viewport.width - 2);
    let avail_w = viewport.width - gap_x;
    let left_w = avail_w / 2;
    let right_w = avail_w - left_w;
    let right_x = viewport.x.saturating_add(left_w).saturating_add(gap_x);

    if count == 2 {
        return vec![
            PaneRect {
                pane_index: 0,
                x: viewport.x,
                y: viewport.y,
                width: left_w,
                height: viewport.height,
            },
            PaneRect {
                pane_index: 1,
                x: right_x,
                y: viewport.y,
                width: right_w,
                height: viewport.height,
            },
        ];
    }

    // For 3 or 4 panes, vertical splitting requires height >= 2.
    if viewport.height < 2 {
        return vec![
            PaneRect {
                pane_index: 0,
                x: viewport.x,
                y: viewport.y,
                width: left_w,
                height: viewport.height,
            },
            PaneRect {
                pane_index: 1,
                x: right_x,
                y: viewport.y,
                width: right_w,
                height: viewport.height,
            },
        ];
    }

    let gap_y = raw_gap_px.clamp(0, viewport.height - 2);
    let avail_h = viewport.height - gap_y;
    let top_h = avail_h / 2;
    let bottom_h = avail_h - top_h;
    let bottom_y = viewport.y.saturating_add(top_h).saturating_add(gap_y);

    if count == 3 {
        return vec![
            PaneRect {
                pane_index: 0,
                x: viewport.x,
                y: viewport.y,
                width: left_w,
                height: viewport.height,
            },
            PaneRect {
                pane_index: 1,
                x: right_x,
                y: viewport.y,
                width: right_w,
                height: top_h,
            },
            PaneRect {
                pane_index: 2,
                x: right_x,
                y: bottom_y,
                width: right_w,
                height: bottom_h,
            },
        ];
    }

    vec![
        PaneRect {
            pane_index: 0,
            x: viewport.x,
            y: viewport.y,
            width: left_w,
            height: top_h,
        },
        PaneRect {
            pane_index: 1,
            x: right_x,
            y: viewport.y,
            width: right_w,
            height: top_h,
        },
        PaneRect {
            pane_index: 2,
            x: viewport.x,
            y: bottom_y,
            width: left_w,
            height: bottom_h,
        },
        PaneRect {
            pane_index: 3,
            x: right_x,
            y: bottom_y,
            width: right_w,
            height: bottom_h,
        },
    ]
}

/// Converts a window-relative logical anchor into clamped logical screen coordinates for popups.
pub fn compute_popup_position(
    anchor_logical_x: f32,
    anchor_logical_y: f32,
    popup_logical_w: f32,
    popup_logical_h: f32,
    window_physical_pos: (i32, i32),
    window_logical_size: (f32, f32),
    scale_factor: f32,
) -> (f32, f32) {
    let s = sanitize_scale(scale_factor);
    let win_logical_x = (window_physical_pos.0 as f32) / s;
    let win_logical_y = (window_physical_pos.1 as f32) / s;

    let win_w = sanitize_non_negative(window_logical_size.0);
    let win_h = sanitize_non_negative(window_logical_size.1);
    let pop_w = sanitize_non_negative(popup_logical_w);
    let pop_h = sanitize_non_negative(popup_logical_h);

    let max_x = (win_w - pop_w).max(0.0);
    let max_y = (win_h - pop_h).max(0.0);

    let clamped_x = sanitize_non_negative(anchor_logical_x).clamp(0.0, max_x);
    let clamped_y = sanitize_non_negative(anchor_logical_y).clamp(0.0, max_y);

    (win_logical_x + clamped_x, win_logical_y + clamped_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DPI_SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];

    fn assert_approx_eq(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "expected {expected}, got {actual}"
        );
    }

    fn assert_pane_invariants(viewport: ViewportRect, panes: &[PaneRect]) {
        for (idx, pane) in panes.iter().enumerate() {
            assert_eq!(pane.pane_index, idx);
            assert!(pane.width >= 1, "pane {idx} width < 1: {pane:?}");
            assert!(pane.height >= 1, "pane {idx} height < 1: {pane:?}");
            assert!(pane.x >= viewport.x, "pane {idx} x < viewport.x: {pane:?}");
            assert!(pane.y >= viewport.y, "pane {idx} y < viewport.y: {pane:?}");
            assert!(
                pane.x + pane.width <= viewport.x + viewport.width,
                "pane {idx} exceeds right edge of {viewport:?}: {pane:?}"
            );
            assert!(
                pane.y + pane.height <= viewport.y + viewport.height,
                "pane {idx} exceeds bottom edge of {viewport:?}: {pane:?}"
            );
        }

        for i in 0..panes.len() {
            for j in (i + 1)..panes.len() {
                let a = panes[i];
                let b = panes[j];
                let separated = a.x + a.width <= b.x
                    || b.x + b.width <= a.x
                    || a.y + a.height <= b.y
                    || b.y + b.height <= a.y;
                assert!(separated, "panes {i} and {j} overlap: {a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn chrome_metrics_default_matches_spec() {
        let m = ChromeMetrics::default();
        assert_approx_eq(m.titlebar_height, 36.0);
        assert_approx_eq(m.horizontal_tabbar_height, 36.0);
        assert_approx_eq(m.toolbar_height, 44.0);
        assert_approx_eq(m.bookmarks_bar_height, 30.0);
        assert_approx_eq(m.find_bar_height, 38.0);
        assert_approx_eq(m.sidebar_expanded_width, 248.0);
        assert_approx_eq(m.sidebar_compact_width, 56.0);
        assert_approx_eq(m.split_gap, 4.0);
    }

    #[test]
    fn viewport_rect_horizontal_tabs_and_bar_toggles_across_dpis() {
        let metrics = ChromeMetrics::default();
        let win_w = 1280.0;
        let win_h = 800.0;

        for scale in DPI_SCALES {
            let win_w_px = (win_w * scale).round() as i32;
            let win_h_px = (win_h * scale).round() as i32;

            // Base horizontal layout: titlebar (36) + tabbar (36) + toolbar (44) = 116
            let base = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility::default(),
            );
            assert_eq!(base.x, 0);
            assert_eq!(base.y, (116.0 * scale).round() as i32);
            assert_eq!(base.width, win_w_px);
            assert_eq!(base.y + base.height, win_h_px);

            // With bookmarks bar (+30 = 146)
            let with_bm = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    show_bookmarks_bar: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(with_bm.x, 0);
            assert_eq!(with_bm.y, (146.0 * scale).round() as i32);
            assert_eq!(with_bm.y + with_bm.height, win_h_px);

            // With find bar (+38 = 154)
            let with_find = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    show_find_bar: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(with_find.y, (154.0 * scale).round() as i32);
            assert_eq!(with_find.y + with_find.height, win_h_px);

            // With both bookmarks + find bar (+68 = 184)
            let with_both = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    show_bookmarks_bar: true,
                    show_find_bar: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(with_both.y, (184.0 * scale).round() as i32);
            assert_eq!(with_both.y + with_both.height, win_h_px);
        }
    }

    #[test]
    fn viewport_rect_vertical_sidebar_modes_across_dpis() {
        let metrics = ChromeMetrics::default();
        let win_w = 1440.0;
        let win_h = 900.0;

        for scale in DPI_SCALES {
            let win_w_px = (win_w * scale).round() as i32;
            let win_h_px = (win_h * scale).round() as i32;
            // Vertical tabs omit horizontal_tabbar_height: 36 + 44 = 80
            let expected_y = (80.0 * scale).round() as i32;

            // Expanded sidebar (248)
            let expanded = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    vertical_tabs: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(expanded.x, (248.0 * scale).round() as i32);
            assert_eq!(expanded.y, expected_y);
            assert_eq!(expanded.x + expanded.width, win_w_px);
            assert_eq!(expanded.y + expanded.height, win_h_px);

            // Collapsed sidebar (56)
            let collapsed = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    vertical_tabs: true,
                    sidebar_collapsed: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(collapsed.x, (56.0 * scale).round() as i32);
            assert_eq!(collapsed.y, expected_y);
            assert_eq!(collapsed.x + collapsed.width, win_w_px);

            // Compact auto-hide unhovered (6)
            let auto_hidden = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    vertical_tabs: true,
                    compact_auto_hide: true,
                    sidebar_hovered: false,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(auto_hidden.x, (6.0 * scale).round() as i32);
            assert_eq!(auto_hidden.y, expected_y);
            assert_eq!(auto_hidden.x + auto_hidden.width, win_w_px);

            // Compact auto-hide hovered (expanded width 248)
            let auto_hovered = compute_viewport_rect(
                win_w,
                win_h,
                scale,
                metrics,
                ChromeVisibility {
                    vertical_tabs: true,
                    compact_auto_hide: true,
                    sidebar_hovered: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(auto_hovered.x, (248.0 * scale).round() as i32);
            assert_eq!(auto_hovered.x + auto_hovered.width, win_w_px);
        }
    }

    #[test]
    fn viewport_rect_fullscreen_and_degenerate_inputs() {
        let metrics = ChromeMetrics::default();

        for scale in DPI_SCALES {
            let fs = compute_viewport_rect(
                1920.0,
                1080.0,
                scale,
                metrics,
                ChromeVisibility {
                    vertical_tabs: true,
                    show_bookmarks_bar: true,
                    show_find_bar: true,
                    fullscreen: true,
                    ..ChromeVisibility::default()
                },
            );
            assert_eq!(
                fs,
                ViewportRect {
                    x: 0,
                    y: 0,
                    width: (1920.0 * scale).round() as i32,
                    height: (1080.0 * scale).round() as i32,
                }
            );
        }

        // Tiny window smaller than chrome clamps width and height to >= 0
        let tiny = compute_viewport_rect(
            100.0,
            50.0,
            1.0,
            metrics,
            ChromeVisibility {
                vertical_tabs: true,
                show_bookmarks_bar: true,
                show_find_bar: true,
                ..ChromeVisibility::default()
            },
        );
        assert_eq!(tiny.width, 0);
        assert_eq!(tiny.height, 0);
        assert_eq!(tiny.x, 100);
        assert_eq!(tiny.y, 50);

        // Low scale factor clamps to 0.5, negative/NaN dimensions clamp safely
        let low_scale = compute_viewport_rect(400.0, 400.0, 0.1, metrics, ChromeVisibility::default());
        assert_eq!(low_scale.y, (116.0_f32 * 0.5).round() as i32);
        assert_eq!(low_scale.width, 200);

        let nan_inputs = compute_viewport_rect(f32::NAN, -50.0, f32::NAN, metrics, ChromeVisibility::default());
        assert_eq!(
            nan_inputs,
            ViewportRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            }
        );
    }

    #[test]
    fn split_panes_one_through_four_and_clamping() {
        for scale in DPI_SCALES {
            let vp = compute_viewport_rect(
                1280.0,
                800.0,
                scale,
                ChromeMetrics::default(),
                ChromeVisibility {
                    vertical_tabs: true,
                    sidebar_collapsed: true,
                    show_bookmarks_bar: true,
                    ..ChromeVisibility::default()
                },
            );
            let gap_px = (4.0 * scale).round() as i32;

            assert!(compute_split_panes(vp, 0, scale, 4.0).is_empty());

            let p1 = compute_split_panes(vp, 1, scale, 4.0);
            assert_eq!(p1.len(), 1);
            assert_eq!(
                p1[0],
                PaneRect {
                    pane_index: 0,
                    x: vp.x,
                    y: vp.y,
                    width: vp.width,
                    height: vp.height,
                }
            );
            assert_pane_invariants(vp, &p1);

            let p2 = compute_split_panes(vp, 2, scale, 4.0);
            assert_eq!(p2.len(), 2);
            assert_eq!(p2[1].x - (p2[0].x + p2[0].width), gap_px);
            assert_eq!(p2[0].height, vp.height);
            assert_eq!(p2[1].height, vp.height);
            assert_pane_invariants(vp, &p2);

            let p3 = compute_split_panes(vp, 3, scale, 4.0);
            assert_eq!(p3.len(), 3);
            assert_eq!(p3[0].height, vp.height);
            assert_eq!(p3[1].x - (p3[0].x + p3[0].width), gap_px);
            assert_eq!(p3[2].y - (p3[1].y + p3[1].height), gap_px);
            assert_eq!(p3[1].x, p3[2].x);
            assert_eq!(p3[1].width, p3[2].width);
            assert_pane_invariants(vp, &p3);

            let p4 = compute_split_panes(vp, 4, scale, 4.0);
            assert_eq!(p4.len(), 4);
            assert_eq!(p4[1].x - (p4[0].x + p4[0].width), gap_px);
            assert_eq!(p4[2].y - (p4[0].y + p4[0].height), gap_px);
            assert_pane_invariants(vp, &p4);

            // 5+ panes clamps cleanly to 4
            let p5 = compute_split_panes(vp, 5, scale, 4.0);
            assert_eq!(p5, p4);
            let p9 = compute_split_panes(vp, 9, scale, 4.0);
            assert_eq!(p9, p4);
        }
    }

    #[test]
    fn split_panes_handle_tiny_and_empty_viewports_without_underflow() {
        let empty_w = ViewportRect {
            x: 10,
            y: 20,
            width: 0,
            height: 100,
        };
        assert!(compute_split_panes(empty_w, 4, 1.0, 4.0).is_empty());

        let negative_h = ViewportRect {
            x: 0,
            y: 0,
            width: 100,
            height: -5,
        };
        assert!(compute_split_panes(negative_h, 2, 1.0, 4.0).is_empty());

        // Minimal 2x2 viewport with oversized gap clamps gap to 0 and keeps 1x1 panes
        let tiny_2x2 = ViewportRect {
            x: 5,
            y: 7,
            width: 2,
            height: 2,
        };
        for count in 1..=4 {
            let panes = compute_split_panes(tiny_2x2, count, 2.0, 50.0);
            assert_eq!(panes.len(), count);
            assert_pane_invariants(tiny_2x2, &panes);
        }

        // Odd 5x5 viewport with 4 panes and large gap
        let tiny_5x5 = ViewportRect {
            x: 0,
            y: 0,
            width: 5,
            height: 5,
        };
        let panes_5 = compute_split_panes(tiny_5x5, 4, 1.5, 100.0);
        assert_eq!(panes_5.len(), 4);
        assert_pane_invariants(tiny_5x5, &panes_5);

        // 1x1 viewport does not panic, overlap, or overflow
        let unit = ViewportRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        for count in 1..=4 {
            let panes = compute_split_panes(unit, count, 1.0, 4.0);
            assert!(!panes.is_empty());
            assert_pane_invariants(unit, &panes);
        }
    }

    #[test]
    fn popup_position_scales_and_clamps_across_dpis() {
        for scale in DPI_SCALES {
            let win_phys_x = (100.0 * scale).round() as i32;
            let win_phys_y = (200.0 * scale).round() as i32;

            // Normal centered anchor
            let (x, y) = compute_popup_position(
                240.0,
                76.0,
                320.0,
                400.0,
                (win_phys_x, win_phys_y),
                (1280.0, 800.0),
                scale,
            );
            assert_approx_eq(x, 100.0 + 240.0);
            assert_approx_eq(y, 200.0 + 76.0);

            // Clamp against right and bottom edges of window
            let (rx, ry) = compute_popup_position(
                1200.0,
                750.0,
                320.0,
                400.0,
                (win_phys_x, win_phys_y),
                (1280.0, 800.0),
                scale,
            );
            assert_approx_eq(rx, 100.0 + (1280.0 - 320.0));
            assert_approx_eq(ry, 200.0 + (800.0 - 400.0));
        }

        // Scale factor < 0.5 clamps to 0.5
        let (sx, sy) = compute_popup_position(
            10.0,
            20.0,
            100.0,
            100.0,
            (100, 200),
            (800.0, 600.0),
            0.25,
        );
        assert_approx_eq(sx, 200.0 + 10.0);
        assert_approx_eq(sy, 400.0 + 20.0);

        // Negative monitor coordinates & popup larger than window & negative anchor
        let (nx, ny) = compute_popup_position(
            -30.0,
            50.0,
            500.0,
            500.0,
            (-1920, -1080),
            (300.0, 400.0),
            1.5,
        );
        assert_approx_eq(nx, -1920.0 / 1.5);
        assert_approx_eq(ny, -1080.0 / 1.5);
    }
}
