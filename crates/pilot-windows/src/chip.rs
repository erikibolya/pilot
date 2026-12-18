//! On-screen text chip overlay.
//!
//! On Windows this is a layered, top-most, click-through, non-activating popup
//! window owned by a dedicated UI thread. Other platforms get a stub. In
//! unit-test builds a no-op test double is selected so `cargo test` never
//! creates desktop windows; the pure placement helpers below are always
//! compiled and tested.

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
}
