//! Confirmation bar overlay: a modern dark-glass card (bottom-right, above the
//! taskbar) that asks the user to allow or deny a risky action.
//!
//! On Windows the card is a clickable, top-most, non-activating layered popup
//! (`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`,
//! deliberately *without* `WS_EX_TRANSPARENT` so the Allow/Deny buttons receive
//! clicks without stealing focus) owned by a dedicated UI thread. Global
//! hotkeys `Ctrl+Alt+Enter` (Allow) and `Ctrl+Alt+Esc` (Deny) are registered
//! while a request is pending, and a countdown progress bar resolves the
//! request as `Timeout` when it expires.
//!
//! On other platforms it is a stub. In unit-test builds a test double backed by
//! real `tokio::sync::oneshot` channels is selected so tests can resolve
//! Allow / Deny / Timeout / cancel without creating windows or hotkeys. The
//! pure geometry, risk and countdown helpers below are always compiled and
//! tested.

use std::time::Duration;

/// Decision for a confirmation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmDecision {
    Allow,
    Deny,
    Timeout,
}

/// Which button a pointer position hits on the confirmation card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmHit {
    Allow,
    Deny,
}

/// Card width in logical pixels at 96 DPI.
pub const CONFIRM_CARD_WIDTH: i32 = 404;
/// Card height in logical pixels at 96 DPI.
pub const CONFIRM_CARD_HEIGHT: i32 = 184;
/// Shadow/glow margin around the card inside the layered window.
pub const CONFIRM_SHADOW_MARGIN: i32 = 14;
/// Layered window width in logical pixels (card + margins).
#[allow(dead_code)]
pub const CONFIRM_WINDOW_WIDTH: i32 = CONFIRM_CARD_WIDTH + 2 * CONFIRM_SHADOW_MARGIN;
/// Layered window height in logical pixels (card + margins).
#[allow(dead_code)]
pub const CONFIRM_WINDOW_HEIGHT: i32 = CONFIRM_CARD_HEIGHT + 2 * CONFIRM_SHADOW_MARGIN;
/// Countdown/animation timer interval (about 30 fps).
#[allow(dead_code)]
pub const CONFIRM_TICK_MS: u32 = 33;
/// Upper clamp for confirmation timeouts (24 hours).
pub const CONFIRM_MAX_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1000;

/// A rectangle in overlay window (canvas) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConfirmRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ConfirmRect {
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

/// Layout of the confirmation card in window-local pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfirmLayout {
    /// Screen position of the layered window.
    pub window_x: i32,
    pub window_y: i32,
    pub window_width: i32,
    pub window_height: i32,
    /// Card body (excluding shadow margins).
    pub card: ConfirmRect,
    /// Allow button hit rectangle.
    pub allow: ConfirmRect,
    /// Deny button hit rectangle.
    pub deny: ConfirmRect,
    /// Countdown progress track.
    pub progress_track: ConfirmRect,
}

/// Compute the confirmation card geometry: bottom-right of the work area
/// `(left, top, right, bottom)`, above the taskbar, scaled for DPI.
#[allow(dead_code)]
pub fn confirm_layout(work: (i32, i32, i32, i32), scale: f32) -> ConfirmLayout {
    use crate::helpers::{sanitize_scale, scale_px};
    let s = sanitize_scale(scale);
    let (wl, wt, wr, wb) = work;
    let margin = scale_px(CONFIRM_SHADOW_MARGIN, s);
    let card_w = scale_px(CONFIRM_CARD_WIDTH, s);
    let card_h = scale_px(CONFIRM_CARD_HEIGHT, s);
    let window_width = card_w + 2 * margin;
    let window_height = card_h + 2 * margin;

    let margin_x = scale_px(20, s);
    let margin_y = scale_px(16, s);
    let max_x = (wr - window_width).max(wl);
    let max_y = (wb - window_height).max(wt);
    let window_x = (wr - window_width - margin_x).clamp(wl, max_x);
    let window_y = (wb - window_height - margin_y).clamp(wt, max_y);
    confirm_layout_at(s, window_x, window_y)
}

/// Styled variant of [`confirm_layout`]: anchors the card centre at the
/// normalised `(style.x, style.y)` inside `work`, scales every metric by the
/// effective scale (`dpi_scale * style.scale`) and clamps the whole window
/// inside the work area.
#[allow(dead_code)]
pub(crate) fn confirm_layout_styled(
    work: (i32, i32, i32, i32),
    dpi_scale: f32,
    style: crate::overlay::OverlayStyle,
) -> ConfirmLayout {
    use crate::helpers::scale_px;
    use crate::overlay::{effective_overlay_scale, sanitize_overlay_style};
    let style = sanitize_overlay_style(style);
    let s = effective_overlay_scale(dpi_scale, style.scale);
    let (wl, wt, wr, wb) = work;
    let margin = scale_px(CONFIRM_SHADOW_MARGIN, s);
    let card_w = scale_px(CONFIRM_CARD_WIDTH, s);
    let card_h = scale_px(CONFIRM_CARD_HEIGHT, s);
    let window_width = card_w + 2 * margin;
    let window_height = card_h + 2 * margin;
    let work_w = (wr - wl).max(1) as f32;
    let work_h = (wb - wt).max(1) as f32;
    let cx = wl as f32 + style.x * work_w;
    let cy = wt as f32 + style.y * work_h;
    let raw_x = (cx - window_width as f32 * 0.5).round() as i32;
    let raw_y = (cy - window_height as f32 * 0.5).round() as i32;
    let max_x = (wr - window_width).max(wl);
    let max_y = (wb - window_height).max(wt);
    let window_x = raw_x.clamp(wl, max_x);
    let window_y = raw_y.clamp(wt, max_y);
    confirm_layout_at(s, window_x, window_y)
}

fn confirm_layout_at(s: f32, window_x: i32, window_y: i32) -> ConfirmLayout {
    use crate::helpers::{sanitize_scale, scale_px};
    let s = sanitize_scale(s);
    let margin = scale_px(CONFIRM_SHADOW_MARGIN, s);
    let card_w = scale_px(CONFIRM_CARD_WIDTH, s);
    let card_h = scale_px(CONFIRM_CARD_HEIGHT, s);
    let window_width = card_w + 2 * margin;
    let window_height = card_h + 2 * margin;

    let card = ConfirmRect {
        left: margin,
        top: margin,
        right: margin + card_w,
        bottom: margin + card_h,
    };

    let pad_x = scale_px(18, s);
    let progress_h = scale_px(4, s);
    let progress_bottom = card.bottom - scale_px(10, s);
    let progress_track = ConfirmRect {
        left: card.left + pad_x,
        top: progress_bottom - progress_h,
        right: card.right - pad_x,
        bottom: progress_bottom,
    };

    let btn_h = scale_px(34, s);
    let btn_gap = scale_px(10, s);
    let allow_w = scale_px(104, s);
    let deny_w = scale_px(92, s);
    let btn_bottom = progress_track.top - scale_px(12, s);
    let btn_top = btn_bottom - btn_h;
    let allow = ConfirmRect {
        left: card.right - pad_x - allow_w,
        top: btn_top,
        right: card.right - pad_x,
        bottom: btn_bottom,
    };
    let deny = ConfirmRect {
        left: allow.left - btn_gap - deny_w,
        top: btn_top,
        right: allow.left - btn_gap,
        bottom: btn_bottom,
    };

    ConfirmLayout {
        window_x,
        window_y,
        window_width,
        window_height,
        card,
        allow,
        deny,
        progress_track,
    }
}

/// Hit-test a point in window-local pixel coordinates against the buttons.
pub fn confirm_hit(layout: &ConfirmLayout, x: i32, y: i32) -> Option<ConfirmHit> {
    if layout.allow.contains(x, y) {
        Some(ConfirmHit::Allow)
    } else if layout.deny.contains(x, y) {
        Some(ConfirmHit::Deny)
    } else {
        None
    }
}

/// Clamp a timeout duration to whole milliseconds accepted by the overlay.
pub fn clamp_timeout_ms(timeout: Duration) -> u64 {
    timeout.as_millis().min(CONFIRM_MAX_TIMEOUT_MS as u128) as u64
}

/// Remaining countdown time after `elapsed_ms`, saturating at zero.
pub fn remaining_ms(elapsed_ms: u64, total_ms: u64) -> u64 {
    total_ms.saturating_sub(elapsed_ms)
}

/// Remaining fraction (`0.0..=1.0`) of the countdown for the progress bar.
/// A zero total timeout has no progress to draw and yields `0.0`.
pub fn progress_fraction(remaining_ms: u64, total_ms: u64) -> f32 {
    if total_ms == 0 {
        return 0.0;
    }
    (remaining_ms.min(total_ms) as f64 / total_ms as f64).clamp(0.0, 1.0) as f32
}

/// Rounded-up remaining seconds for the countdown label.
#[allow(dead_code)]
pub fn remaining_secs(remaining_ms: u64) -> u64 {
    remaining_ms.saturating_add(999) / 1000
}

/// Short risk badge label.
pub fn risk_label(risk: pilot_protocol::RiskLevel) -> &'static str {
    match risk {
        pilot_protocol::RiskLevel::Low => "Low risk",
        pilot_protocol::RiskLevel::Medium => "Medium risk",
        pilot_protocol::RiskLevel::High => "High risk",
    }
}

/// Accent colour of a risk level (emerald / amber / red-orange).
pub fn risk_color(risk: pilot_protocol::RiskLevel) -> [u8; 3] {
    match risk {
        pilot_protocol::RiskLevel::Low => [72, 199, 142],
        pilot_protocol::RiskLevel::Medium => [255, 176, 32],
        pilot_protocol::RiskLevel::High => [255, 86, 64],
    }
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::ConfirmBar;

// Test double backed by real tokio oneshot channels; never creates windows.
#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::ConfirmBar;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::ConfirmBar;

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_protocol::RiskLevel;

    #[test]
    fn countdown_helpers_track_remaining_time() {
        assert_eq!(remaining_ms(0, 5000), 5000);
        assert_eq!(remaining_ms(1200, 5000), 3800);
        assert_eq!(remaining_ms(5000, 5000), 0);
        assert_eq!(remaining_ms(9000, 5000), 0);

        assert_eq!(progress_fraction(5000, 5000), 1.0);
        assert_eq!(progress_fraction(0, 5000), 0.0);
        assert!((progress_fraction(2500, 5000) - 0.5).abs() < 1e-6);
        assert_eq!(progress_fraction(9000, 5000), 1.0);
        assert_eq!(progress_fraction(1000, 0), 0.0);
        // Progress is monotonically decreasing as time elapses.
        let mut prev = progress_fraction(remaining_ms(0, 8000), 8000);
        for elapsed in (100..=8000).step_by(250) {
            let cur = progress_fraction(remaining_ms(elapsed, 8000), 8000);
            assert!(cur <= prev + 1e-6);
            prev = cur;
        }

        assert_eq!(remaining_secs(0), 0);
        assert_eq!(remaining_secs(1), 1);
        assert_eq!(remaining_secs(1000), 1);
        assert_eq!(remaining_secs(1001), 2);
        assert_eq!(remaining_secs(12_000), 12);

        assert_eq!(clamp_timeout_ms(Duration::from_millis(0)), 0);
        assert_eq!(clamp_timeout_ms(Duration::from_millis(1500)), 1500);
        assert_eq!(
            clamp_timeout_ms(Duration::from_secs(60 * 60 * 48)),
            CONFIRM_MAX_TIMEOUT_MS
        );
        assert_eq!(
            clamp_timeout_ms(Duration::from_millis(CONFIRM_MAX_TIMEOUT_MS + 50)),
            CONFIRM_MAX_TIMEOUT_MS
        );
    }

    #[test]
    fn layout_places_card_bottom_right_above_taskbar() {
        // 1920x1080 with a 40 px taskbar: work area 0,0,1920,1040.
        let layout = confirm_layout((0, 0, 1920, 1040), 1.0);
        assert_eq!(layout.window_width, 432);
        assert_eq!(layout.window_height, 212);
        assert_eq!(layout.window_x, 1920 - 432 - 20);
        assert_eq!(layout.window_y, 1040 - 212 - 16);
        assert_eq!(
            layout.card,
            ConfirmRect {
                left: 14,
                top: 14,
                right: 418,
                bottom: 198
            }
        );
        assert_eq!(layout.allow.width(), 104);
        assert_eq!(layout.allow.height(), 34);
        assert_eq!(layout.deny.width(), 92);
        assert_eq!(layout.deny.height(), 34);
        // Buttons sit side by side inside the card, Deny left of Allow.
        assert!(layout.deny.right < layout.allow.left);
        assert!(layout.allow.left >= layout.card.left);
        assert!(layout.allow.right <= layout.card.right);
        assert_eq!(layout.deny.top, layout.allow.top);
        assert_eq!(layout.deny.bottom, layout.allow.bottom);
        // Progress track spans the card width inside the bottom padding.
        assert_eq!(layout.progress_track.left, layout.card.left + 18);
        assert_eq!(layout.progress_track.right, layout.card.right - 18);
        assert_eq!(layout.progress_track.height(), 4);
        assert!(layout.allow.bottom < layout.progress_track.top);
        assert!(layout.progress_track.bottom < layout.card.bottom);
        // Whole window stays inside the work area.
        assert!(layout.window_x >= 0 && layout.window_y >= 0);
        assert!(layout.window_x + layout.window_width <= 1920);
        assert!(layout.window_y + layout.window_height <= 1040);

        // 150 % DPI scales every rectangle consistently.
        let scaled = confirm_layout((0, 0, 1920, 1040), 1.5);
        assert_eq!(scaled.window_width, 648);
        assert_eq!(scaled.window_height, 318);
        assert_eq!(scaled.card.left, 21);
        assert_eq!(scaled.allow.width(), 156);
        assert_eq!(scaled.allow.height(), 51);
        assert_eq!(scaled.progress_track.height(), 6);
        assert!(scaled.window_x >= 0 && scaled.window_x + scaled.window_width <= 1920);

        // Invalid scale falls back to 100 %.
        assert_eq!(confirm_layout((0, 0, 1920, 1040), f32::NAN), layout);

        // Work area on a secondary monitor with a non-zero origin.
        let shifted = confirm_layout((1920, 0, 3840, 1000), 1.0);
        assert_eq!(shifted.window_x, 3840 - 432 - 20);
        assert_eq!(shifted.window_y, 1000 - 212 - 16);

        // Work area smaller than the card clamps to its origin.
        let tiny = confirm_layout((10, 20, 200, 150), 1.0);
        assert_eq!(tiny.window_x, 10);
        assert_eq!(tiny.window_y, 20);
    }

    #[test]
    fn layout_follows_cursor_monitor_work_area_and_dpi() {
        use crate::helpers::scale_px;
        // Secondary monitor to the left at 200 %: work area (-1920, 0, 0, 1000).
        let layout = confirm_layout((-1920, 0, 0, 1000), 2.0);
        assert_eq!(layout.window_width, scale_px(CONFIRM_WINDOW_WIDTH, 2.0));
        assert_eq!(layout.window_height, scale_px(CONFIRM_WINDOW_HEIGHT, 2.0));
        assert_eq!(
            layout.window_x,
            -(layout.window_width + scale_px(20, 2.0))
        );
        assert_eq!(
            layout.window_y,
            1000 - layout.window_height - scale_px(16, 2.0)
        );
        assert_eq!(layout.allow.width(), scale_px(104, 2.0));
        assert_eq!(layout.allow.height(), scale_px(34, 2.0));
        assert_eq!(layout.progress_track.height(), scale_px(4, 2.0));
        // The whole window stays inside that monitor's work area.
        assert!(layout.window_x >= -1920);
        assert!(layout.window_x + layout.window_width <= 0);
        assert!(layout.window_y >= 0);
        assert!(layout.window_y + layout.window_height <= 1000);
        // Hit-testing uses the same scaled window-local coordinates.
        let cx = (layout.allow.left + layout.allow.right) / 2;
        let cy = (layout.allow.top + layout.allow.bottom) / 2;
        assert_eq!(confirm_hit(&layout, cx, cy), Some(ConfirmHit::Allow));
    }

    #[test]
    fn styled_confirm_layout_anchors_card_centre_clamps_and_scales() {
        use crate::helpers::scale_px;
        use crate::overlay::{default_confirm_style, OverlayStyle};

        let work = (0, 0, 1920, 1040);
        let style = default_confirm_style();
        let layout = confirm_layout_styled(work, 1.0, style);
        assert_eq!(layout.window_width, CONFIRM_WINDOW_WIDTH);
        assert_eq!(layout.window_height, CONFIRM_WINDOW_HEIGHT);
        // Default 0.88/0.88 approximates the legacy bottom-right placement.
        assert_eq!(layout.window_x, 1474);
        assert_eq!(layout.window_y, 809);
        assert!(layout.window_x >= 0 && layout.window_x + layout.window_width <= 1920);
        assert!(layout.window_y >= 0 && layout.window_y + layout.window_height <= 1040);
        // The card centre sits on the normalised anchor (within rounding).
        let card_cx = layout.window_x + (layout.card.left + layout.card.right) / 2;
        let card_cy = layout.window_y + (layout.card.top + layout.card.bottom) / 2;
        assert!((card_cx as f32 - 0.88 * 1920.0).abs() <= 1.0);
        assert!((card_cy as f32 - 0.88 * 1040.0).abs() <= 1.0);

        // Explicit centre anchor places the card exactly in the middle.
        let centred = OverlayStyle {
            x: 0.5,
            y: 0.5,
            ..style
        };
        let layout = confirm_layout_styled(work, 1.0, centred);
        let card_cx = layout.window_x + (layout.card.left + layout.card.right) / 2;
        let card_cy = layout.window_y + (layout.card.top + layout.card.bottom) / 2;
        assert_eq!((card_cx, card_cy), (960, 520));
        assert_eq!(layout.window_x, 960 - CONFIRM_WINDOW_WIDTH / 2);
        assert_eq!(layout.window_y, 520 - CONFIRM_WINDOW_HEIGHT / 2);

        // Clamped fully inside the work area at all corners.
        let top_left = OverlayStyle {
            x: 0.0,
            y: 0.0,
            ..style
        };
        assert_eq!(
            {
                let l = confirm_layout_styled(work, 1.0, top_left);
                (l.window_x, l.window_y)
            },
            (0, 0)
        );
        let bottom_right = OverlayStyle {
            x: 1.0,
            y: 1.0,
            ..style
        };
        let br = confirm_layout_styled(work, 1.0, bottom_right);
        assert_eq!(
            (br.window_x, br.window_y),
            (1920 - CONFIRM_WINDOW_WIDTH, 1040 - CONFIRM_WINDOW_HEIGHT)
        );
        // Work area smaller than the card clamps to its origin.
        let tiny = confirm_layout_styled((10, 20, 200, 150), 1.0, style);
        assert_eq!((tiny.window_x, tiny.window_y), (10, 20));

        // Secondary monitor with a positive origin.
        let second_work = (1920, 0, 4480, 1392);
        let second = confirm_layout_styled(second_work, 1.0, centred);
        let card_cx = second.window_x + (second.card.left + second.card.right) / 2;
        let card_cy = second.window_y + (second.card.top + second.card.bottom) / 2;
        assert!((card_cx - (1920 + 1280)).abs() <= 1);
        assert!((card_cy - 696).abs() <= 1);
        assert!(second.window_x >= 1920 && second.window_x + second.window_width <= 4480);
        assert!(second.window_y >= 0 && second.window_y + second.window_height <= 1392);

        // Secondary monitor to the left with a negative origin.
        let left_work = (-1920, 0, 0, 1000);
        let left = confirm_layout_styled(left_work, 1.0, centred);
        let card_cx = left.window_x + (left.card.left + left.card.right) / 2;
        let card_cy = left.window_y + (left.card.top + left.card.bottom) / 2;
        assert!((card_cx + 960).abs() <= 1);
        assert!((card_cy - 500).abs() <= 1);

        // Effective scale = DPI scale * style.scale (1.25 * 1.2 = 1.5):
        // dimensions match a 150 % DPI layout and buttons/progress scale too.
        let style_scaled = OverlayStyle {
            scale: 1.2,
            ..style
        };
        let scaled = confirm_layout_styled(work, 1.25, style_scaled);
        let dpi_scaled = confirm_layout_styled(work, 1.5, style);
        assert_eq!(scaled.window_width, dpi_scaled.window_width);
        assert_eq!(scaled.window_height, dpi_scaled.window_height);
        assert_eq!(scaled.card, dpi_scaled.card);
        assert_eq!(scaled.allow, dpi_scaled.allow);
        assert_eq!(scaled.deny, dpi_scaled.deny);
        assert_eq!(
            scaled.window_width,
            scale_px(CONFIRM_CARD_WIDTH, 1.5) + 2 * scale_px(CONFIRM_SHADOW_MARGIN, 1.5)
        );
        assert!(scaled.window_width > CONFIRM_WINDOW_WIDTH);
        // At 0.88/0.88 the larger card would overflow the bottom-right corner,
        // so the window clamps flush with the work-area edges.
        assert_eq!(scaled.window_x, 1920 - scaled.window_width);
        assert_eq!(scaled.window_y, 1040 - scaled.window_height);
        // With a centred anchor the larger card centre stays on the anchor.
        let scaled_centred = confirm_layout_styled(
            work,
            1.25,
            OverlayStyle {
                x: 0.5,
                y: 0.5,
                ..style_scaled
            },
        );
        assert_eq!(scaled_centred.window_width, scaled.window_width);
        assert_eq!(scaled_centred.window_height, scaled.window_height);
        let card_cx = scaled_centred.window_x + (scaled_centred.card.left + scaled_centred.card.right) / 2;
        let card_cy = scaled_centred.window_y + (scaled_centred.card.top + scaled_centred.card.bottom) / 2;
        assert!((card_cx - 960).abs() <= 1);
        assert!((card_cy - 520).abs() <= 1);

        // Non-finite style values sanitize to the centred 0.5/0.5 default
        // with scale 1.0.
        let nan = OverlayStyle {
            x: f32::NAN,
            y: f32::NAN,
            scale: f32::NAN,
            opacity: f32::NAN,
            accent: None,
        };
        assert_eq!(
            confirm_layout_styled(work, 1.0, nan),
            confirm_layout_styled(work, 1.0, centred)
        );
    }

    #[test]
    fn hit_test_matches_buttons_and_ignores_everything_else() {
        let layout = confirm_layout((0, 0, 1920, 1040), 1.0);

        let allow_cx = (layout.allow.left + layout.allow.right) / 2;
        let allow_cy = (layout.allow.top + layout.allow.bottom) / 2;
        assert_eq!(
            confirm_hit(&layout, allow_cx, allow_cy),
            Some(ConfirmHit::Allow)
        );
        assert_eq!(
            confirm_hit(&layout, layout.allow.left, layout.allow.top),
            Some(ConfirmHit::Allow)
        );
        // Half-open rectangles: right/bottom edges are outside.
        assert_eq!(confirm_hit(&layout, layout.allow.right, allow_cy), None);
        assert_eq!(confirm_hit(&layout, allow_cx, layout.allow.bottom), None);

        let deny_cx = (layout.deny.left + layout.deny.right) / 2;
        let deny_cy = (layout.deny.top + layout.deny.bottom) / 2;
        assert_eq!(
            confirm_hit(&layout, deny_cx, deny_cy),
            Some(ConfirmHit::Deny)
        );
        assert_eq!(
            confirm_hit(&layout, layout.deny.left, layout.deny.top),
            Some(ConfirmHit::Deny)
        );

        // Gap between buttons, card background, shadow margin and outside.
        let gap_x = (layout.deny.right + layout.allow.left) / 2;
        assert_eq!(confirm_hit(&layout, gap_x, allow_cy), None);
        assert_eq!(confirm_hit(&layout, layout.card.left + 5, allow_cy), None);
        assert_eq!(confirm_hit(&layout, 2, 2), None);
        assert_eq!(confirm_hit(&layout, -10, -10), None);
        assert_eq!(confirm_hit(&layout, 5000, 5000), None);
        // Scaled layout hit-tests in scaled pixels.
        let scaled = confirm_layout((0, 0, 1920, 1040), 1.5);
        let cx = (scaled.deny.left + scaled.deny.right) / 2;
        let cy = (scaled.deny.top + scaled.deny.bottom) / 2;
        assert_eq!(confirm_hit(&scaled, cx, cy), Some(ConfirmHit::Deny));
    }

    #[test]
    fn risk_badges_have_distinct_labels_and_colors() {
        assert_eq!(risk_label(RiskLevel::Low), "Low risk");
        assert_eq!(risk_label(RiskLevel::Medium), "Medium risk");
        assert_eq!(risk_label(RiskLevel::High), "High risk");
        let low = risk_color(RiskLevel::Low);
        let medium = risk_color(RiskLevel::Medium);
        let high = risk_color(RiskLevel::High);
        assert_ne!(low, medium);
        assert_ne!(medium, high);
        assert_ne!(low, high);
        // Low is green-leaning, medium amber, high red-orange.
        assert!(low[1] > low[0] && low[1] > low[2]);
        assert!(medium[0] > 240 && medium[1] > 150 && medium[2] < 80);
        assert!(high[0] > 240 && high[1] < 120 && high[2] < 100);
    }

    #[cfg(all(windows, test))]
    mod double_tests {
        use super::*;
        use std::time::Duration;

        fn rt() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("tokio runtime")
        }

        #[test]
        fn test_double_resolves_allow_deny_timeout_and_cancel() {
            let rt = rt();
            let bar = ConfirmBar::spawn().expect("spawn test double");

            // Allow.
            let rx = bar
                .ask(
                    "Open the report",
                    Some("C:\\docs\\report.pdf"),
                    RiskLevel::Low,
                    Duration::from_secs(10),
                )
                .unwrap();
            let info = bar.pending_info().expect("pending request");
            assert_eq!(info.summary, "Open the report");
            assert_eq!(info.detail.as_deref(), Some("C:\\docs\\report.pdf"));
            assert_eq!(info.risk, RiskLevel::Low);
            assert_eq!(info.total_ms, 10_000);
            assert!(bar.simulate(ConfirmDecision::Allow));
            assert_eq!(rt.block_on(rx).unwrap(), ConfirmDecision::Allow);
            assert!(bar.pending_info().is_none());

            // Deny.
            let rx = bar
                .ask("Delete file", None, RiskLevel::High, Duration::from_millis(1500))
                .unwrap();
            assert_eq!(bar.pending_info().unwrap().risk, RiskLevel::High);
            assert_eq!(bar.pending_info().unwrap().detail, None);
            assert!(bar.simulate(ConfirmDecision::Deny));
            assert_eq!(rt.block_on(rx).unwrap(), ConfirmDecision::Deny);

            // Timeout.
            let rx = bar
                .ask("Close app", None, RiskLevel::Medium, Duration::from_secs(5))
                .unwrap();
            assert!(bar.simulate(ConfirmDecision::Timeout));
            assert_eq!(rt.block_on(rx).unwrap(), ConfirmDecision::Timeout);

            // cancel() resolves the pending request as Deny.
            let rx = bar
                .ask("Cancel me", None, RiskLevel::Medium, Duration::from_secs(5))
                .unwrap();
            bar.cancel();
            assert_eq!(rt.block_on(rx).unwrap(), ConfirmDecision::Deny);

            // cancel()/simulate() with nothing pending are harmless no-ops.
            bar.cancel();
            assert!(!bar.simulate(ConfirmDecision::Allow));
        }

        #[test]
        fn test_double_new_ask_cancels_previous_as_deny() {
            let rt = rt();
            let bar = ConfirmBar::spawn().unwrap();
            let first = bar
                .ask("First", None, RiskLevel::Low, Duration::from_secs(5))
                .unwrap();
            let second = bar
                .ask("Second", Some("detail"), RiskLevel::High, Duration::from_secs(3))
                .unwrap();
            assert_eq!(rt.block_on(first).unwrap(), ConfirmDecision::Deny);
            let info = bar.pending_info().expect("second pending");
            assert_eq!(info.summary, "Second");
            assert_eq!(info.detail.as_deref(), Some("detail"));
            assert_eq!(info.risk, RiskLevel::High);
            assert_eq!(info.total_ms, 3000);
            bar.cancel();
            assert_eq!(rt.block_on(second).unwrap(), ConfirmDecision::Deny);
        }

        #[test]
        fn test_double_zero_timeout_resolves_immediately_as_timeout() {
            let rt = rt();
            let bar = ConfirmBar::spawn().unwrap();
            let rx = bar
                .ask("Instant", None, RiskLevel::Low, Duration::from_millis(0))
                .unwrap();
            assert_eq!(rt.block_on(rx).unwrap(), ConfirmDecision::Timeout);
            assert!(bar.pending_info().is_none());
        }
    }
}
