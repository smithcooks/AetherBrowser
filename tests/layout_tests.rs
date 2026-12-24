use aether_browser::layout::{
    ChromeMetrics, ChromeVisibility, PaneRect, ViewportRect, compute_popup_position,
    compute_split_panes, compute_viewport_rect,
};

const DPI_SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];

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
            let non_overlapping = a.x + a.width <= b.x
                || b.x + b.width <= a.x
                || a.y + a.height <= b.y
                || b.y + b.height <= a.y;
            assert!(
                non_overlapping,
                "panes {i} and {j} overlap: {a:?} vs {b:?}"
            );
        }
    }
}

#[test]
fn viewport_rect_horizontal_bars_and_fullscreen_across_dpis() {
    let metrics = ChromeMetrics::default();
    let win_w = 1280.0;
    let win_h = 800.0;

    for scale in DPI_SCALES {
        let win_w_px = (win_w * scale).round() as i32;
        let win_h_px = (win_h * scale).round() as i32;

        // Horizontal: titlebar (36) + tabbar (36) + toolbar (44) = 116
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

        // Bookmarks bar toggle (+30 = 146)
        let with_bookmarks = compute_viewport_rect(
            win_w,
            win_h,
            scale,
            metrics,
            ChromeVisibility {
                show_bookmarks_bar: true,
                ..ChromeVisibility::default()
            },
        );
        assert_eq!(with_bookmarks.y, (146.0 * scale).round() as i32);
        assert_eq!(with_bookmarks.y + with_bookmarks.height, win_h_px);

        // Find bar toggle (+38 = 154)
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

        // Both bookmarks + find bar (+68 = 184)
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

        // Fullscreen ignores all chrome offsets
        let fullscreen = compute_viewport_rect(
            win_w,
            win_h,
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
            fullscreen,
            ViewportRect {
                x: 0,
                y: 0,
                width: win_w_px,
                height: win_h_px,
            }
        );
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
        // Vertical tabs omit horizontal tabbar: titlebar (36) + toolbar (44) = 80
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

        // Compact auto-hide unhovered (6px trigger rail)
        let compact_unhovered = compute_viewport_rect(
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
        assert_eq!(compact_unhovered.x, (6.0 * scale).round() as i32);
        assert_eq!(compact_unhovered.y, expected_y);
        assert_eq!(compact_unhovered.x + compact_unhovered.width, win_w_px);

        // Compact auto-hide hovered (expanded 248)
        let compact_hovered = compute_viewport_rect(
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
        assert_eq!(compact_hovered.x, (248.0 * scale).round() as i32);
        assert_eq!(compact_hovered.y, expected_y);
        assert_eq!(compact_hovered.x + compact_hovered.width, win_w_px);
    }
}

#[test]
fn split_panes_zero_through_four_across_dpis() {
    let metrics = ChromeMetrics::default();

    for scale in DPI_SCALES {
        let viewport = compute_viewport_rect(
            1280.0,
            800.0,
            scale,
            metrics,
            ChromeVisibility {
                vertical_tabs: true,
                sidebar_collapsed: true,
                show_bookmarks_bar: true,
                ..ChromeVisibility::default()
            },
        );
        let gap_px = (metrics.split_gap * scale).round() as i32;

        assert!(compute_split_panes(viewport, 0, scale, metrics.split_gap).is_empty());

        let p1 = compute_split_panes(viewport, 1, scale, metrics.split_gap);
        assert_eq!(p1.len(), 1);
        assert_eq!(
            p1[0],
            PaneRect {
                pane_index: 0,
                x: viewport.x,
                y: viewport.y,
                width: viewport.width,
                height: viewport.height,
            }
        );
        assert_pane_invariants(viewport, &p1);

        let p2 = compute_split_panes(viewport, 2, scale, metrics.split_gap);
        assert_eq!(p2.len(), 2);
        assert_eq!(p2[1].x - (p2[0].x + p2[0].width), gap_px);
        assert_eq!(p2[0].height, viewport.height);
        assert_eq!(p2[1].height, viewport.height);
        assert_pane_invariants(viewport, &p2);

        let p3 = compute_split_panes(viewport, 3, scale, metrics.split_gap);
        assert_eq!(p3.len(), 3);
        assert_eq!(p3[0].height, viewport.height);
        assert_eq!(p3[1].x - (p3[0].x + p3[0].width), gap_px);
        assert_eq!(p3[2].y - (p3[1].y + p3[1].height), gap_px);
        assert_pane_invariants(viewport, &p3);

        let p4 = compute_split_panes(viewport, 4, scale, metrics.split_gap);
        assert_eq!(p4.len(), 4);
        assert_eq!(p4[1].x - (p4[0].x + p4[0].width), gap_px);
        assert_eq!(p4[2].y - (p4[0].y + p4[0].height), gap_px);
        assert_eq!(p4[3].x - (p4[2].x + p4[2].width), gap_px);
        assert_eq!(p4[3].y - (p4[1].y + p4[1].height), gap_px);
        assert_pane_invariants(viewport, &p4);
    }

    // Minimal 2x2 viewport keeps every pane inside bounds with width >= 1, height >= 1
    let tiny = ViewportRect {
        x: 4,
        y: 8,
        width: 2,
        height: 2,
    };
    for count in 1..=4 {
        let panes = compute_split_panes(tiny, count, 2.0, 20.0);
        assert_eq!(panes.len(), count);
        assert_pane_invariants(tiny, &panes);
    }
}

#[test]
fn popup_position_scales_and_clamps_across_dpis() {
    for scale in DPI_SCALES {
        let win_phys_x = (120.0 * scale).round() as i32;
        let win_phys_y = (80.0 * scale).round() as i32;

        let (x, y) = compute_popup_position(
            300.0,
            76.0,
            340.0,
            420.0,
            (win_phys_x, win_phys_y),
            (1280.0, 800.0),
            scale,
        );
        assert!((x - 420.0).abs() < 1e-3, "x={x}");
        assert!((y - 156.0).abs() < 1e-3, "y={y}");

        // Right/bottom edge clamping inside window bounds
        let (cx, cy) = compute_popup_position(
            1200.0,
            780.0,
            340.0,
            420.0,
            (win_phys_x, win_phys_y),
            (1280.0, 800.0),
            scale,
        );
        assert!((cx - (120.0 + 1280.0 - 340.0)).abs() < 1e-3, "cx={cx}");
        assert!((cy - (80.0 + 800.0 - 420.0)).abs() < 1e-3, "cy={cy}");
    }
}
