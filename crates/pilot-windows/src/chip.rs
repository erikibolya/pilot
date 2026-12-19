//! On-screen text chip overlay.
//!
//! On Windows this is a layered, top-most, click-through, non-activating popup
//! window owned by a dedicated UI thread. Other platforms get a stub. In
//! unit-test builds a no-op test double is selected so `cargo test` never
//! creates desktop windows; the pure placement helpers below are always
//! compiled and tested.

use crate::overlay::{default_chip_style, sanitize_overlay_style, OverlayStyle};

/// Vertical placement of the chip inside the work area of the monitor under
/// the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChipPosition {
    /// Bottom centre, above the taskbar (default).
    #[default]
    Bottom,
    /// Top centre, below the top edge of the work area.
    Top,
}

/// Gap between the card and the bottom of the work area (logical px at 96 DPI).
pub(crate) const CHIP_BOTTOM_MARGIN: i32 = 110;
/// Gap between the card and the top of the work area (logical px at 96 DPI).
pub(crate) const CHIP_TOP_MARGIN: i32 = 72;

/// Pure: absolute screen y of the card's top edge inside `work`
/// `(left, top, right, bottom)` for `position` and DPI `scale`.
///
/// The card is clamped to stay inside the vertical work area.
#[allow(dead_code)]
pub(crate) fn chip_card_top(
    work: (i32, i32, i32, i32),
    card_h: i32,
    scale: f32,
    position: ChipPosition,
) -> i32 {
    use crate::helpers::{sanitize_scale, scale_px};
    let (_, top, _, bottom) = work;
    let s = sanitize_scale(scale);
    let card_h = card_h.max(0);
    let max_top = (bottom - card_h).max(top);
    let raw = match position {
        ChipPosition::Bottom => bottom - scale_px(CHIP_BOTTOM_MARGIN, s) - card_h,
        ChipPosition::Top => top + scale_px(CHIP_TOP_MARGIN, s),
    };
    raw.clamp(top, max_top)
}

/// Pure: absolute screen x of the chip window (card + glow margins) centred
/// horizontally in `work` `(left, top, right, bottom)` and clamped inside it.
#[allow(dead_code)]
pub(crate) fn chip_window_x(work: (i32, i32, i32, i32), window_w: i32) -> i32 {
    let (left, _, right, _) = work;
    let work_w = (right - left).max(1);
    let window_w = window_w.max(0);
    let mut x = left + ((work_w - window_w) / 2).max(0);
    if x + window_w > right {
        x = (right - window_w).max(left);
    }
    if x < left {
        x = left;
    }
    x
}

/// Pure: map the legacy vertical [`ChipPosition`] to an overlay style.
/// `Bottom` is [`default_chip_style`]; `Top` uses the same style with
/// `y = 0.15`.
#[allow(dead_code)]
pub(crate) fn chip_style_for_position(position: ChipPosition) -> OverlayStyle {
    match position {
        ChipPosition::Bottom => default_chip_style(),
        ChipPosition::Top => OverlayStyle {
            y: 0.15,
            ..default_chip_style()
        },
    }
}

/// Pure: absolute screen position of the chip window for `style`. The anchor
/// `(style.x, style.y)` is the normalised centre of the card (== window centre
/// because glow margins are symmetrical) inside the work area; the window is
/// clamped fully inside the work area.
#[allow(dead_code)]
pub(crate) fn chip_window_pos_styled(
    work: (i32, i32, i32, i32),
    window_w: i32,
    window_h: i32,
    style: OverlayStyle,
) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let style = sanitize_overlay_style(style);
    let work_w = (right - left).max(1) as f32;
    let work_h = (bottom - top).max(1) as f32;
    let window_w = window_w.max(0);
    let window_h = window_h.max(0);
    let cx = left as f32 + style.x * work_w;
    let cy = top as f32 + style.y * work_h;
    let raw_x = (cx - window_w as f32 * 0.5).round() as i32;
    let raw_y = (cy - window_h as f32 * 0.5).round() as i32;
    let max_x = (right - window_w).max(left);
    let max_y = (bottom - window_h).max(top);
    (raw_x.clamp(left, max_x), raw_y.clamp(top, max_y))
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::{show_chip_blocking, Chip};

// No-op double for unit tests: cargo test must never create desktop windows.
#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::{show_chip_blocking, Chip};

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::{show_chip_blocking, Chip};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_card_top_places_bottom_and_top_with_scale_and_monitor_offset() {
        let work = (0, 0, 1920, 1040);
        assert_eq!(ChipPosition::default(), ChipPosition::Bottom);
        // Bottom (default): 110 logical px above the work-area bottom.
        assert_eq!(
            chip_card_top(work, 84, 1.0, ChipPosition::Bottom),
            1040 - 110 - 84
        );
        // Top: 72 logical px below the work-area top.
        assert_eq!(chip_card_top(work, 84, 1.0, ChipPosition::Top), 72);

        // At 150 % DPI margins and card scale together.
        assert_eq!(
            chip_card_top(work, 126, 1.5, ChipPosition::Bottom),
            1040 - 165 - 126
        );
        assert_eq!(chip_card_top(work, 126, 1.5, ChipPosition::Top), 108);

        // Secondary monitor left of the primary one (negative x) and above
        // the primary one (negative y): placement is relative to that
        // monitor's work area.
        let left = (-1920, 0, 0, 1000);
        assert_eq!(
            chip_card_top(left, 84, 1.0, ChipPosition::Bottom),
            1000 - 110 - 84
        );
        assert_eq!(chip_card_top(left, 84, 1.0, ChipPosition::Top), 72);
        let above = (0, -1080, 1920, -40);
        assert_eq!(chip_card_top(above, 84, 1.0, ChipPosition::Top), -1080 + 72);
        assert_eq!(
            chip_card_top(above, 84, 1.0, ChipPosition::Bottom),
            -40 - 110 - 84
        );

        // A card taller than the work area clamps to the work-area top.
        assert_eq!(
            chip_card_top((10, 20, 100, 60), 84, 1.0, ChipPosition::Bottom),
            20
        );
        assert_eq!(
            chip_card_top((10, 20, 100, 60), 84, 1.0, ChipPosition::Top),
            20
        );
        // Invalid scale falls back to 100 %.
        assert_eq!(
            chip_card_top(work, 84, f32::NAN, ChipPosition::Top),
            72
        );
    }

    #[test]
    fn chip_window_x_centers_inside_cursor_monitor_work_area() {
        // Single monitor.
        assert_eq!(chip_window_x((0, 0, 1920, 1040), 400), 760);
        // Secondary monitor to the left and to the right.
        assert_eq!(chip_window_x((-1920, 0, 0, 1040), 400), -1920 + 760);
        assert_eq!(chip_window_x((1920, 0, 3840, 1040), 400), 1920 + 760);
        // Work area narrower than the window clamps to its left edge.
        assert_eq!(chip_window_x((100, 50, 300, 650), 400), 100);
        assert_eq!(chip_window_x((50, 0, 1920, 1040), 400), (50 + (1870 - 400) / 2));
    }

    #[test]
    fn chip_style_for_position_maps_bottom_and_top() {
        let bottom = chip_style_for_position(ChipPosition::Bottom);
        assert_eq!(bottom, default_chip_style());
        assert_eq!((bottom.x, bottom.y), (0.5, 0.70));
        let top = chip_style_for_position(ChipPosition::Top);
        assert_eq!(top.x, 0.5);
        assert_eq!(top.y, 0.15);
        assert_eq!(top.scale, 1.0);
        assert_eq!(top.opacity, 1.0);
        assert_eq!(top.accent, None);
    }

    #[test]
    fn styled_chip_position_anchors_card_centre_and_clamps() {
        let work = (0, 0, 1920, 1040);
        let style = default_chip_style();
        // Window 400 x 200 (card + symmetrical glow): anchor (960, 728).
        let (x, y) = chip_window_pos_styled(work, 400, 200, style);
        assert_eq!(x, 960 - 200);
        assert_eq!(y, 728 - 100);
        // Window centre equals the normalised anchor.
        assert_eq!(x + 200, 960);
        assert_eq!(y + 100, 728);

        // Arbitrary anchor.
        let custom = OverlayStyle {
            x: 0.25,
            y: 0.4,
            ..style
        };
        let (x, y) = chip_window_pos_styled(work, 400, 200, custom);
        assert_eq!(x, (0.25_f32 * 1920.0 - 200.0).round() as i32);
        assert_eq!(y, (0.4_f32 * 1040.0 - 100.0).round() as i32);

        // Clamped fully inside the work area at both extremes.
        let top_left = OverlayStyle {
            x: 0.0,
            y: 0.0,
            ..style
        };
        assert_eq!(chip_window_pos_styled(work, 400, 200, top_left), (0, 0));
        let bottom_right = OverlayStyle {
            x: 1.0,
            y: 1.0,
            ..style
        };
        assert_eq!(
            chip_window_pos_styled(work, 400, 200, bottom_right),
            (1920 - 400, 1040 - 200)
        );
        // Window larger than the work area clamps to its origin.
        assert_eq!(
            chip_window_pos_styled((10, 20, 300, 150), 400, 200, style),
            (10, 20)
        );

        // Secondary monitor left of the primary with a negative x origin.
        let left = (-1920, 0, 0, 1000);
        let (x, y) = chip_window_pos_styled(left, 400, 200, style);
        assert_eq!(x, -1920 + 960 - 200);
        assert_eq!(y, (0.70_f32 * 1000.0 - 100.0).round() as i32);
        // Secondary monitor above the primary with a negative y origin.
        let above = (0, -1080, 1920, -40);
        let (x, y) = chip_window_pos_styled(above, 400, 200, style);
        assert_eq!(x, 960 - 200);
        assert_eq!(y, (-1080.0_f32 + 0.70 * 1040.0 - 100.0).round() as i32);
        assert!(y >= -1080 && y + 200 <= -40);

        // Scaling the window (effective scale 1.5x -> 600 x 300) keeps the
        // anchor at the card centre.
        let effective = crate::overlay::effective_overlay_scale(1.5, 1.0);
        let scaled_w = crate::helpers::scale_px(400, effective);
        let scaled_h = crate::helpers::scale_px(200, effective);
        assert_eq!((scaled_w, scaled_h), (600, 300));
        let (x, y) = chip_window_pos_styled(work, scaled_w, scaled_h, style);
        assert_eq!(x + scaled_w / 2, 960);
        assert_eq!(y + scaled_h / 2, 728);

        // Non-finite style coordinates sanitize to the 0.5/0.5 default.
        let nan = OverlayStyle {
            x: f32::NAN,
            y: f32::NAN,
            ..style
        };
        let (x, y) = chip_window_pos_styled(work, 400, 200, nan);
        assert_eq!(x + 200, 960);
        assert_eq!(y + 100, 520);
    }
}
