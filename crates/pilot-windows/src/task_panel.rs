//! Paused-task panel overlay.
//!
//! When the user pauses running work (Pause in the overlay, or Pause Listening
//! while a task/automation runs), a small dark-glass card anchored bottom-right
//! above the taskbar — styled like the Allow/Deny confirmation card — names the
//! last task so it stays visible while the user decides whether to Play
//! (resume) or Stop (turn Pilot off). It is display-only and fully
//! click-through, excluded from screen captures, and never steals focus.
//!
//! The pure layout helper below is always compiled and tested. On Windows the
//! real layered window lives in `task_panel/win.rs`; unit-test builds use a
//! recording test double and other platforms a no-op stub.

/// Card width in logical pixels at 96 DPI (same width as the confirmation card).
pub const TASK_PANEL_CARD_WIDTH: i32 = 404;
/// Card height in logical pixels at 96 DPI.
pub const TASK_PANEL_CARD_HEIGHT: i32 = 146;
/// Shadow/glow margin around the card inside the layered window.
pub const TASK_PANEL_SHADOW_MARGIN: i32 = 14;
/// Layered window width in logical pixels (card + margins).
#[allow(dead_code)]
pub const TASK_PANEL_WINDOW_WIDTH: i32 = TASK_PANEL_CARD_WIDTH + 2 * TASK_PANEL_SHADOW_MARGIN;
/// Layered window height in logical pixels (card + margins).
#[allow(dead_code)]
pub const TASK_PANEL_WINDOW_HEIGHT: i32 = TASK_PANEL_CARD_HEIGHT + 2 * TASK_PANEL_SHADOW_MARGIN;
/// Fade-in duration in milliseconds.
#[allow(dead_code)]
pub const TASK_PANEL_FADE_IN_MS: u32 = 150;

/// A rectangle in panel window (canvas) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaskPanelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[allow(dead_code)]
impl TaskPanelRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Layout of the paused-task panel in window-local pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskPanelLayout {
    /// Screen position of the layered window.
    pub window_x: i32,
    pub window_y: i32,
    pub window_width: i32,
    pub window_height: i32,
    /// Card body (excluding shadow margins).
    pub card: TaskPanelRect,
}

/// Compute the paused-task card geometry: bottom-right of the work area
/// `(left, top, right, bottom)`, above the taskbar, scaled for DPI and clamped
/// inside the work area.
#[allow(dead_code)]
pub fn task_panel_layout(work: (i32, i32, i32, i32), scale: f32) -> TaskPanelLayout {
    use crate::helpers::{sanitize_scale, scale_px};
    let s = sanitize_scale(scale);
    let (wl, wt, wr, wb) = work;
    let margin = scale_px(TASK_PANEL_SHADOW_MARGIN, s);
    let card_w = scale_px(TASK_PANEL_CARD_WIDTH, s);
    let card_h = scale_px(TASK_PANEL_CARD_HEIGHT, s);
    let window_width = card_w + 2 * margin;
    let window_height = card_h + 2 * margin;
    let margin_x = scale_px(20, s);
    let margin_y = scale_px(16, s);
    let max_x = (wr - window_width).max(wl);
    let max_y = (wb - window_height).max(wt);
    let window_x = (wr - window_width - margin_x).clamp(wl, max_x);
    let window_y = (wb - window_height - margin_y).clamp(wt, max_y);
    TaskPanelLayout {
        window_x,
        window_y,
        window_width,
        window_height,
        card: TaskPanelRect {
            left: margin,
            top: margin,
            right: margin + card_w,
            bottom: margin + card_h,
        },
    }
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::TaskPanel;

#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::TaskPanel;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::TaskPanel;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_places_card_bottom_right_above_taskbar() {
        let layout = task_panel_layout((0, 0, 1920, 1040), 1.0);
        assert_eq!(layout.window_width, 432);
        assert_eq!(layout.window_height, 174);
        assert_eq!(layout.window_x, 1920 - 432 - 20);
        assert_eq!(layout.window_y, 1040 - 174 - 16);
        assert_eq!(
            layout.card,
            TaskPanelRect {
                left: 14,
                top: 14,
                right: 418,
                bottom: 160,
            }
        );
        assert_eq!(layout.card.width(), 404);
        assert_eq!(layout.card.height(), 146);
        assert!(layout.card.contains(layout.card.left, layout.card.top));
        assert!(!layout.card.contains(layout.card.right, layout.card.top));
        assert!(!layout.card.contains(layout.card.left, layout.card.bottom));
        assert!(layout.window_x >= 0 && layout.window_y >= 0);
        assert!(layout.window_x + layout.window_width <= 1920);
        assert!(layout.window_y + layout.window_height <= 1040);

        // 150 % DPI scales every metric consistently.
        let scaled = task_panel_layout((0, 0, 1920, 1040), 1.5);
        assert_eq!(scaled.window_width, 648);
        assert_eq!(scaled.window_height, 261);
        assert_eq!(scaled.card.width(), 606);
        assert_eq!(scaled.card.height(), 219);
        assert!(scaled.card.height() > layout.card.height());
        assert!(scaled.window_x >= 0 && scaled.window_x + scaled.window_width <= 1920);

        // Invalid scale falls back to 100 %.
        assert_eq!(task_panel_layout((0, 0, 1920, 1040), f32::NAN), layout);

        // Secondary monitor with non-zero origin.
        let shifted = task_panel_layout((1920, 0, 3840, 1000), 1.0);
        assert_eq!(shifted.window_x, 3840 - 432 - 20);
        assert_eq!(shifted.window_y, 1000 - 174 - 16);

        // Work area smaller than the card clamps to its origin.
        let tiny = task_panel_layout((10, 20, 200, 150), 1.0);
        assert_eq!(tiny.window_x, 10);
        assert_eq!(tiny.window_y, 20);
    }
}
