//! Shared overlay layout/editor types used by the chip, listening pill,
//! confirmation bar and control frame.
//!
//! Everything here is pure data and deterministic helpers so it can be unit
//! tested on every platform without creating windows.

use tokio::sync::mpsc::UnboundedSender;

use crate::helpers::sanitize_scale;

/// Lowest allowed user overlay scale multiplier.
pub(crate) const OVERLAY_SCALE_MIN: f32 = 0.6;
/// Highest allowed user overlay scale multiplier.
pub(crate) const OVERLAY_SCALE_MAX: f32 = 1.6;
/// Lowest allowed rendered opacity multiplier.
pub(crate) const OVERLAY_OPACITY_MIN: f32 = 0.35;
/// Highest allowed rendered opacity multiplier.
pub(crate) const OVERLAY_OPACITY_MAX: f32 = 1.0;
/// Lowest allowed control-frame thickness multiplier.
pub(crate) const CONTROL_FRAME_THICKNESS_MIN: f32 = 0.5;
/// Highest allowed control-frame thickness multiplier.
pub(crate) const CONTROL_FRAME_THICKNESS_MAX: f32 = 2.0;

/// Normalised placement and appearance of a movable overlay element.
///
/// `x`/`y` are the normalised centre of the visual element inside the work
/// area of the monitor under the cursor (`0..=1`). `scale` multiplies the
/// monitor DPI scale; `opacity` multiplies the rendered alpha. `accent` is an
/// optional accent colour override (ignored by surfaces that keep fixed
/// semantic colours, such as the confirmation card risk palette).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayStyle {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
    pub accent: Option<[u8; 3]>,
}

impl Default for OverlayStyle {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            scale: 1.0,
            opacity: 1.0,
            accent: None,
        }
    }
}

/// Default style of the text chip: bottom centre, above the listening pill.
pub fn default_chip_style() -> OverlayStyle {
    OverlayStyle {
        x: 0.5,
        y: 0.70,
        scale: 1.0,
        opacity: 1.0,
        accent: None,
    }
}

/// Default style of the large rectangular answer panel: upper centre.
pub fn default_answer_style() -> OverlayStyle {
    OverlayStyle {
        x: 0.5,
        y: 0.36,
        scale: 1.0,
        opacity: 1.0,
        accent: None,
    }
}

/// Default style of the listening pill: bottom centre.
pub fn default_listening_style() -> OverlayStyle {
    OverlayStyle {
        x: 0.5,
        y: 0.896,
        scale: 1.0,
        opacity: 1.0,
        accent: None,
    }
}

/// Default style of the confirmation card: bottom right.
pub fn default_confirm_style() -> OverlayStyle {
    OverlayStyle {
        x: 0.88,
        y: 0.88,
        scale: 1.0,
        opacity: 1.0,
        accent: None,
    }
}

fn sanitize_style_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(OVERLAY_SCALE_MIN, OVERLAY_SCALE_MAX)
    } else {
        1.0
    }
}

/// Clamp an overlay style to sane ranges. Non-finite values fall back to the
/// defaults (`x`/`y` 0.5, scale 1, opacity 1); the accent is preserved.
pub fn sanitize_overlay_style(style: OverlayStyle) -> OverlayStyle {
    OverlayStyle {
        x: if style.x.is_finite() {
            style.x.clamp(0.0, 1.0)
        } else {
            0.5
        },
        y: if style.y.is_finite() {
            style.y.clamp(0.0, 1.0)
        } else {
            0.5
        },
        scale: sanitize_style_scale(style.scale),
        opacity: if style.opacity.is_finite() {
            style.opacity.clamp(OVERLAY_OPACITY_MIN, OVERLAY_OPACITY_MAX)
        } else {
            1.0
        },
        accent: style.accent,
    }
}

/// Effective rendering scale: sanitised monitor DPI scale times the sanitised
/// user scale multiplier.
#[allow(dead_code)]
pub(crate) fn effective_overlay_scale(dpi_scale: f32, style_scale: f32) -> f32 {
    sanitize_scale(dpi_scale) * sanitize_style_scale(style_scale)
}

/// Style of the control frame: optional border/label accent colour and glow
/// thickness multiplier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlFrameStyle {
    pub color: Option<[u8; 3]>,
    pub thickness: f32,
}

impl Default for ControlFrameStyle {
    fn default() -> Self {
        Self {
            color: None,
            thickness: 1.0,
        }
    }
}

/// Clamp control-frame thickness to `0.5..=2.0`; non-finite falls back to 1.0.
pub fn sanitize_control_frame_style(style: ControlFrameStyle) -> ControlFrameStyle {
    ControlFrameStyle {
        color: style.color,
        thickness: if style.thickness.is_finite() {
            style
                .thickness
                .clamp(CONTROL_FRAME_THICKNESS_MIN, CONTROL_FRAME_THICKNESS_MAX)
        } else {
            1.0
        },
    }
}

/// Which overlay element is being edited/dragged in the layout editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayTarget {
    Chip,
    Answer,
    Listening,
    Confirm,
}

/// Editor drag notification sent from the overlay UI thread to the runtime.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayDrag {
    pub target: OverlayTarget,
    pub x: f32,
    pub y: f32,
    pub done: bool,
}

/// Channel sender used by the editor drag mode.
pub type OverlayDragSender = UnboundedSender<OverlayDrag>;

/// Mix two RGB colours (`t` clamped to `0..=1`).
#[allow(dead_code)]
pub(crate) fn mix_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8,
    ]
}

/// Gradient stops of the chip accent bar for `accent`: lighter top (mixed
/// with white 35 %) and the accent itself at the bottom.
#[allow(dead_code)]
pub(crate) fn accent_bar_gradient(accent: [u8; 3]) -> ([u8; 3], [u8; 3]) {
    (mix_rgb(accent, [255, 255, 255], 0.35), accent)
}

/// Compute the new normalised anchor while dragging: the element centre
/// follows the cursor delta from the drag start and is clamped to the work
/// area `(left, top, right, bottom)`.
#[allow(dead_code)]
pub(crate) fn drag_style_position(
    start_centre: (f32, f32),
    start_cursor: (i32, i32),
    cursor: (i32, i32),
    work: (i32, i32, i32, i32),
) -> (f32, f32) {
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1) as f32;
    let work_h = (bottom - top).max(1) as f32;
    let centre_x = start_centre.0 + (cursor.0 - start_cursor.0) as f32;
    let centre_y = start_centre.1 + (cursor.1 - start_cursor.1) as f32;
    let x = ((centre_x - left as f32) / work_w).clamp(0.0, 1.0);
    let y = ((centre_y - top as f32) / work_h).clamp(0.0, 1.0);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_documented_values() {
        let style = OverlayStyle::default();
        assert_eq!(style.x, 0.5);
        assert_eq!(style.y, 0.5);
        assert_eq!(style.scale, 1.0);
        assert_eq!(style.opacity, 1.0);
        assert_eq!(style.accent, None);

        let chip = default_chip_style();
        assert_eq!((chip.x, chip.y), (0.5, 0.70));
        assert_eq!((chip.scale, chip.opacity, chip.accent), (1.0, 1.0, None));

        let listening = default_listening_style();
        assert_eq!((listening.x, listening.y), (0.5, 0.896));
        assert_eq!(
            (listening.scale, listening.opacity, listening.accent),
            (1.0, 1.0, None)
        );

        let answer = default_answer_style();
        assert_eq!((answer.x, answer.y), (0.5, 0.36));
        assert_eq!(
            (answer.scale, answer.opacity, answer.accent),
            (1.0, 1.0, None)
        );

        let confirm = default_confirm_style();
        assert_eq!((confirm.x, confirm.y), (0.88, 0.88));
        assert_eq!(
            (confirm.scale, confirm.opacity, confirm.accent),
            (1.0, 1.0, None)
        );
        // Chip sits above the listening pill on a 1080p work area (smaller
        // normalised y is higher on screen).
        assert!(chip.y < listening.y);

        let frame = ControlFrameStyle::default();
        assert_eq!(frame.color, None);
        assert_eq!(frame.thickness, 1.0);
    }

    #[test]
    fn sanitize_clamps_ranges_and_replaces_non_finite_values() {
        let style = OverlayStyle {
            x: 2.5,
            y: -3.0,
            scale: 0.1,
            opacity: 5.0,
            accent: Some([1, 2, 3]),
        };
        let clean = sanitize_overlay_style(style);
        assert_eq!(clean.x, 1.0);
        assert_eq!(clean.y, 0.0);
        assert_eq!(clean.scale, OVERLAY_SCALE_MIN);
        assert_eq!(clean.opacity, OVERLAY_OPACITY_MAX);
        assert_eq!(clean.accent, Some([1, 2, 3]));

        let low = sanitize_overlay_style(OverlayStyle {
            x: -1.0,
            y: 0.25,
            scale: 9.0,
            opacity: 0.0,
            accent: None,
        });
        assert_eq!(low.x, 0.0);
        assert_eq!(low.y, 0.25);
        assert_eq!(low.scale, OVERLAY_SCALE_MAX);
        assert_eq!(low.opacity, OVERLAY_OPACITY_MIN);

        // In-range values are preserved exactly.
        let valid = OverlayStyle {
            x: 0.88,
            y: 0.70,
            scale: 1.25,
            opacity: 0.6,
            accent: Some([255, 0, 128]),
        };
        assert_eq!(sanitize_overlay_style(valid), valid);

        // Non-finite values fall back to sensible defaults.
        let nan = sanitize_overlay_style(OverlayStyle {
            x: f32::NAN,
            y: f32::INFINITY,
            scale: f32::NAN,
            opacity: f32::NEG_INFINITY,
            accent: Some([9, 8, 7]),
        });
        assert_eq!(nan.x, 0.5);
        assert_eq!(nan.y, 0.5);
        assert_eq!(nan.scale, 1.0);
        assert_eq!(nan.opacity, 1.0);
        assert_eq!(nan.accent, Some([9, 8, 7]));
    }

    #[test]
    fn control_frame_style_clamps_thickness_and_keeps_color() {
        let clean = sanitize_control_frame_style(ControlFrameStyle {
            color: Some([10, 200, 30]),
            thickness: 0.1,
        });
        assert_eq!(clean.color, Some([10, 200, 30]));
        assert_eq!(clean.thickness, CONTROL_FRAME_THICKNESS_MIN);

        let thick = sanitize_control_frame_style(ControlFrameStyle {
            color: None,
            thickness: 9.0,
        });
        assert_eq!(thick.thickness, CONTROL_FRAME_THICKNESS_MAX);

        let valid = ControlFrameStyle {
            color: Some([1, 2, 3]),
            thickness: 1.75,
        };
        assert_eq!(sanitize_control_frame_style(valid), valid);

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let fallback = sanitize_control_frame_style(ControlFrameStyle {
                color: Some([4, 5, 6]),
                thickness: bad,
            });
            assert_eq!(fallback.thickness, 1.0);
            assert_eq!(fallback.color, Some([4, 5, 6]));
        }
    }

    #[test]
    fn effective_scale_multiplies_dpi_and_user_scale() {
        assert!((effective_overlay_scale(1.0, 1.0) - 1.0).abs() < 1e-6);
        assert!((effective_overlay_scale(1.5, 1.2) - 1.8).abs() < 1e-6);
        assert!((effective_overlay_scale(2.0, 0.6) - 1.2).abs() < 1e-6);
        // Non-finite inputs fall back to neutral factors.
        assert!((effective_overlay_scale(f32::NAN, 1.2) - 1.2).abs() < 1e-6);
        assert!((effective_overlay_scale(1.5, f32::NAN) - 1.5).abs() < 1e-6);
        // User scale is clamped to 0.6..=1.6 before multiplying.
        assert!((effective_overlay_scale(1.0, 10.0) - 1.6).abs() < 1e-6);
        assert!((effective_overlay_scale(1.0, 0.0) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn accent_gradient_lightens_top_and_keeps_accent_bottom() {
        let accent = [255, 176, 32];
        let (top, bottom) = accent_bar_gradient(accent);
        assert_eq!(bottom, accent);
        assert_eq!(top, [255, 204, 110]);
        assert!(top[1] > accent[1] && top[2] > accent[2]);
        assert_eq!(mix_rgb([0, 0, 0], [255, 255, 255], 0.5), [128, 128, 128]);
        assert_eq!(mix_rgb([10, 20, 30], [10, 20, 30], 1.0), [10, 20, 30]);
        // Out-of-range mix factors clamp.
        assert_eq!(mix_rgb([1, 2, 3], [9, 9, 9], -1.0), [1, 2, 3]);
        assert_eq!(mix_rgb([1, 2, 3], [9, 9, 9], 2.0), [9, 9, 9]);
    }

    #[test]
    fn drag_position_follows_cursor_and_clamps_to_work_area() {
        let work = (0, 0, 1920, 1040);
        // Grab at the centre of the element; no cursor delta keeps the anchor.
        let (x, y) = drag_style_position((960.0, 728.0), (1000, 750), (1000, 750), work);
        assert!((x - 0.5).abs() < 1e-6);
        assert!((y - 0.7).abs() < 1e-6);

        // Moving right by 192 px moves the normalised x by 0.1.
        let (x, _) = drag_style_position((960.0, 728.0), (1000, 750), (1192, 750), work);
        assert!((x - 0.6).abs() < 1e-6);

        // Dragging beyond the work area clamps to 0..=1.
        let (x, y) = drag_style_position((960.0, 728.0), (1000, 750), (-5000, -5000), work);
        assert_eq!((x, y), (0.0, 0.0));
        let (x, y) = drag_style_position((960.0, 728.0), (1000, 750), (9000, 9000), work);
        assert_eq!((x, y), (1.0, 1.0));

        // Secondary monitor with a negative origin.
        let left = (-1920, 0, 0, 1000);
        let (x, y) = drag_style_position((-960.0, 500.0), (0, 0), (0, 0), left);
        assert!((x - 0.5).abs() < 1e-6);
        assert!((y - 0.5).abs() < 1e-6);

        // Degenerate work area never divides by zero.
        let (x, y) = drag_style_position((0.0, 0.0), (0, 0), (0, 0), (5, 5, 5, 5));
        assert_eq!((x, y), (0.0, 0.0));
    }

    #[test]
    fn overlay_drag_types_are_plain_values() {
        let drag = OverlayDrag {
            target: OverlayTarget::Chip,
            x: 0.25,
            y: 0.75,
            done: false,
        };
        let copy = drag;
        assert_eq!(drag, copy);
        assert_ne!(OverlayTarget::Chip, OverlayTarget::Listening);
        assert_ne!(OverlayTarget::Listening, OverlayTarget::Confirm);
        assert!(format!("{:?}", drag).contains("Chip"));
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<OverlayDragSender>();
    }
}
