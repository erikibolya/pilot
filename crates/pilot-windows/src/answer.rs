//! Large rectangular answer panel overlay.
//!
//! Shows longer structured Pilot replies (several sentences / paragraphs) in a
//! larger glass rectangle with a smaller font than the quick speech chip,
//! similar to a chat answer. It is movable/scalable/stylable in Appearance and
//! stays visible according to the configured response linger policy (by
//! default until the next answer or a hide/overlay command).

/// Logical panel width at 96 DPI before style scale and work-area clamping.
pub const ANSWER_PANEL_WIDTH: i32 = 680;
/// Logical minimum card height.
pub const ANSWER_PANEL_MIN_HEIGHT: i32 = 160;
/// Logical maximum card height; longer text is ellipsized.
pub const ANSWER_PANEL_MAX_HEIGHT: i32 = 560;
/// Logical font size (smaller than the 30 px quick chip).
pub const ANSWER_PANEL_FONT_PX: i32 = 17;
/// Maximum wrapped text lines shown in the panel.
#[allow(dead_code)]
pub const ANSWER_PANEL_MAX_LINES: i32 = 22;

/// A rectangle in answer panel window (canvas) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnswerRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[allow(dead_code)]
impl AnswerRect {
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

/// Layout of the answer card in window-local pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnswerLayout {
    pub window_x: i32,
    pub window_y: i32,
    pub window_width: i32,
    pub window_height: i32,
    pub card: AnswerRect,
    pub text: AnswerRect,
}

/// Pure: compute the answer panel geometry for a text area of
/// `measured_text_w × measured_text_h` (already in effective pixels) inside
/// `work`, using the overlay style anchor and effective scale.
#[allow(dead_code)]
pub fn answer_panel_layout(
    work: (i32, i32, i32, i32),
    scale: f32,
    style: crate::overlay::OverlayStyle,
    measured_text_w: i32,
    measured_text_h: i32,
) -> AnswerLayout {
    use crate::helpers::{sanitize_scale, scale_px};
    use crate::overlay::sanitize_overlay_style;
    let style = sanitize_overlay_style(style);
    let s = sanitize_scale(scale);
    let glow = scale_px(24, s);
    let pad_x = scale_px(28, s);
    let pad_y = scale_px(24, s);
    let accent = scale_px(46, s);
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1);
    let work_h = (bottom - top).max(1);
    let max_card_w = ((work_w as f32 * 0.78).round() as i32).max(scale_px(280, s));
    let card_w = scale_px(ANSWER_PANEL_WIDTH, s)
        .min(max_card_w)
        .max(scale_px(280, s));
    let min_h = scale_px(ANSWER_PANEL_MIN_HEIGHT, s);
    let max_h = scale_px(ANSWER_PANEL_MAX_HEIGHT, s).min((work_h - 2 * glow).max(min_h));
    let text_w = (measured_text_w.max(1) + accent + 2 * pad_x + scale_px(16, s)).min(card_w);
    let card_w = card_w.max(text_w.min(max_card_w));
    let content_h = measured_text_h.max(scale_px(ANSWER_PANEL_FONT_PX, s));
    let card_h = (content_h + 2 * pad_y).clamp(min_h, max_h);
    let text = AnswerRect {
        left: glow + accent + pad_x,
        top: glow + pad_y,
        right: glow + card_w - pad_x,
        bottom: glow + card_h - pad_y,
    };
    let card = AnswerRect {
        left: glow,
        top: glow,
        right: glow + card_w,
        bottom: glow + card_h,
    };
    let window_w = card_w + 2 * glow;
    let window_h = card_h + 2 * glow;
    let cx = left as f32 + style.x * work_w as f32;
    let cy = top as f32 + style.y * work_h as f32;
    let max_x = (right - window_w).max(left);
    let max_y = (bottom - window_h).max(top);
    let window_x = ((cx - window_w as f32 * 0.5).round() as i32).clamp(left, max_x);
    let window_y = ((cy - window_h as f32 * 0.5).round() as i32).clamp(top, max_y);
    AnswerLayout {
        window_x,
        window_y,
        window_width: window_w,
        window_height: window_h,
        card,
        text,
    }
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::AnswerPanel;

#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::AnswerPanel;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::AnswerPanel;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::default_answer_style;

    #[test]
    fn answer_panel_is_wider_taller_and_centered_inside_work_area() {
        let layout = answer_panel_layout(
            (0, 0, 1920, 1040),
            1.0,
            default_answer_style(),
            620,
            220,
        );
        assert_eq!(layout.card.width(), 680);
        assert!(layout.card.height() >= 160);
        assert!(layout.card.height() <= 560);
        assert_eq!(layout.window_x + layout.window_width / 2, 960);
        assert_eq!(layout.window_y + layout.window_height / 2, 374);
        assert!(layout.text.left > layout.card.left);
        assert!(layout.text.right < layout.card.right);
        assert!(layout.text.top > layout.card.top);
        assert!(layout.text.bottom <= layout.card.bottom);
        assert!(layout.window_x >= 0 && layout.window_x + layout.window_width <= 1920);
        assert!(layout.window_y >= 0 && layout.window_y + layout.window_height <= 1040);

        // Large text clamps to the maximum panel height.
        let tall = answer_panel_layout(
            (0, 0, 1920, 1040),
            1.0,
            default_answer_style(),
            620,
            2000,
        );
        assert_eq!(tall.card.height(), ANSWER_PANEL_MAX_HEIGHT);

        // DPI scales every dimension.
        let scaled = answer_panel_layout(
            (0, 0, 1920, 1040),
            1.5,
            default_answer_style(),
            930,
            330,
        );
        assert_eq!(scaled.card.width(), 1020);
        assert!(scaled.card.height() > layout.card.height());
        assert!(scaled.window_x >= 0 && scaled.window_x + scaled.window_width <= 1920);

        // Work area smaller than the panel clamps inside it.
        let tiny = answer_panel_layout((10, 20, 420, 300), 1.0, default_answer_style(), 300, 100);
        assert!(tiny.window_x >= 10);
        assert!(tiny.window_y >= 20);
        assert!(tiny.window_x + tiny.window_width <= 420);
        assert!(tiny.window_y + tiny.window_height <= 300);
    }
}
