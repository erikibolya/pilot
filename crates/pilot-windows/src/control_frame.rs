//! Control frame overlay: a thin colored glow frame around the outer edge of
//! the whole virtual screen plus a small status label.
//!
//! On Windows this is a top-most, click-through, non-activating layered popup
//! spanning all monitors, owned by a dedicated UI thread. On other platforms
//! it is a stub. In unit-test builds a no-op test double is selected so
//! `cargo test` never creates desktop windows; the pure geometry helpers below
//! are always compiled and tested.

/// Depth of the gradient glow border in logical pixels at 96 DPI.
#[allow(dead_code)]
pub const FRAME_THICKNESS: i32 = 16;
/// Animation timer interval (about 30 fps).
#[allow(dead_code)]
pub const FRAME_TICK_MS: u32 = 33;
/// Lowest allowed control-frame opacity multiplier.
pub(crate) const FRAME_OPACITY_MIN: f32 = 0.2;
/// Highest allowed control-frame opacity multiplier.
pub(crate) const FRAME_OPACITY_MAX: f32 = 1.0;
/// Default control-frame opacity multiplier.
pub(crate) const FRAME_OPACITY_DEFAULT: f32 = 0.85;

/// Clamp a requested control-frame opacity to `0.2..=1.0`. Non-finite values
/// fall back to the default.
pub(crate) fn clamp_frame_opacity(opacity: f32) -> f32 {
    if opacity.is_finite() {
        opacity.clamp(FRAME_OPACITY_MIN, FRAME_OPACITY_MAX)
    } else {
        FRAME_OPACITY_DEFAULT
    }
}

/// Visual state of the control frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlFrameState {
    /// Pilot is actively driving the computer (amber).
    Acting,
    /// Pilot waits for the user's confirmation (red/orange, pulsing).
    WaitingConfirmation,
    /// Pilot only guides with ink and never acts (violet).
    Guide,
}

/// Two-color gradient palette of a frame state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePalette {
    pub primary: [u8; 3],
    pub secondary: [u8; 3],
}

/// Palette for `state`: Acting = amber, WaitingConfirmation = red/orange,
/// Guide = violet/indigo.
pub fn state_palette(state: ControlFrameState) -> FramePalette {
    match state {
        ControlFrameState::Acting => FramePalette {
            primary: [0xFF, 0xB0, 0x20],
            secondary: [0xFF, 0x7A, 0x30],
        },
        ControlFrameState::WaitingConfirmation => FramePalette {
            primary: [0xFF, 0x56, 0x40],
            secondary: [0xFF, 0x9C, 0x30],
        },
        ControlFrameState::Guide => FramePalette {
            primary: [0x9A, 0x76, 0xFF],
            secondary: [0x63, 0x66, 0xF1],
        },
    }
}

/// Palette for `state`, overridden by `style.color` when set: the custom
/// colour becomes primary and secondary is mixed with white 25 %.
#[allow(dead_code)]
pub(crate) fn palette_for_style(
    state: ControlFrameState,
    style: crate::overlay::ControlFrameStyle,
) -> FramePalette {
    use crate::overlay::{mix_rgb, sanitize_control_frame_style};
    let style = sanitize_control_frame_style(style);
    match style.color {
        Some(color) => FramePalette {
            primary: color,
            secondary: mix_rgb(color, [255, 255, 255], 0.25),
        },
        None => state_palette(state),
    }
}

/// Thickness of the frame glow in device pixels: `FRAME_THICKNESS` multiplied
/// by the sanitised style thickness, rounded, scaled for DPI and clamped to at
/// least 1 px.
#[allow(dead_code)]
pub(crate) fn frame_thickness_px(
    style: crate::overlay::ControlFrameStyle,
    scale: f32,
) -> i32 {
    use crate::helpers::scale_px;
    use crate::overlay::sanitize_control_frame_style;
    let style = sanitize_control_frame_style(style);
    let logical = (FRAME_THICKNESS as f32 * style.thickness).round() as i32;
    scale_px(logical, scale).max(1)
}

/// Short status label shown bottom-centre while the frame is visible.
pub fn label_for(state: ControlFrameState) -> &'static str {
    match state {
        ControlFrameState::Acting => "Pilot is controlling the computer · Esc Esc to stop",
        ControlFrameState::WaitingConfirmation => {
            "Waiting for your confirmation · Ctrl+Alt+Enter to allow · Ctrl+Alt+Esc to deny"
        }
        ControlFrameState::Guide => "Pilot guide mode · Esc Esc to stop",
    }
}

/// Distance in pixels from `(x, y)` to the nearest edge of a `width` x
/// `height` rectangle (0 on the outermost pixel ring). Out-of-bounds points
/// clamp to 0.
#[allow(dead_code)]
pub fn edge_distance(x: i32, y: i32, width: i32, height: i32) -> i32 {
    if width <= 0 || height <= 0 {
        return 0;
    }
    let d = x.min(y).min(width - 1 - x).min(height - 1 - y);
    d.max(0)
}

/// Alpha profile of the inner glow border at `distance` pixels from the edge:
/// a crisp bright outer edge followed by a smooth glow fading to zero at
/// `thickness`.
pub fn border_alpha(distance: f32, thickness: f32) -> f32 {
    if !distance.is_finite() || !thickness.is_finite() || distance < 0.0 || thickness <= 0.0 {
        return 0.0;
    }
    let t = distance / thickness;
    if t >= 1.0 {
        return 0.0;
    }
    let glow = (1.0 - t).powf(2.2);
    let edge = (1.0 - distance / 1.8).clamp(0.0, 1.0);
    (glow * 0.62 + edge * 0.38).clamp(0.0, 1.0)
}

/// Smooth 0..1..0 pulse for a phase in `0.0..1.0`.
pub fn pulse_level(phase: f32) -> f32 {
    if !phase.is_finite() {
        return 0.0;
    }
    0.5 - 0.5 * (phase.clamp(0.0, 1.0) * std::f32::consts::TAU).cos()
}

/// Progress through a repeating period, in `0.0..1.0`.
pub fn cycle_phase(elapsed_ms: u64, period_ms: u32) -> f32 {
    if period_ms == 0 {
        return 0.0;
    }
    (elapsed_ms % period_ms as u64) as f32 / period_ms as f32
}

/// Overall intensity multiplier of the border for `state` at `elapsed_ms`:
/// WaitingConfirmation pulses strongly (~0.55..1.0, 900 ms), Acting breathes
/// gently (~0.86..1.0, 2.6 s) and Guide is steady.
pub fn frame_intensity(state: ControlFrameState, elapsed_ms: u64) -> f32 {
    match state {
        ControlFrameState::WaitingConfirmation => {
            0.55 + 0.45 * pulse_level(cycle_phase(elapsed_ms, 900))
        }
        ControlFrameState::Acting => 0.86 + 0.14 * pulse_level(cycle_phase(elapsed_ms, 2600)),
        ControlFrameState::Guide => 0.92,
    }
}

/// Colour of the border gradient at normalised position `t` (`0.0..=1.0`)
/// along an edge: a smooth two-stop wave between the palette colours.
pub fn edge_color(palette: FramePalette, t: f32) -> [u8; 3] {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let wave = 0.5 - 0.5 * (t * std::f32::consts::TAU * 1.5 + 0.6).cos();
    let a = palette.primary;
    let b = palette.secondary;
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * wave).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * wave).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * wave).round() as u8,
    ]
}

/// Top-left position (in overlay canvas pixels) of the status label pill,
/// placed bottom-centre on the primary monitor.
///
/// `virtual_rect` is `(left, top, width, height)` of the virtual screen;
/// `primary_size` is `(width, height)` of the primary monitor, whose origin is
/// `(0, 0)` in virtual-screen coordinates.
pub fn label_position(
    virtual_rect: (i32, i32, i32, i32),
    primary_size: (i32, i32),
    label_w: i32,
    label_h: i32,
    scale: f32,
) -> (i32, i32) {
    use crate::helpers::{sanitize_scale, scale_px};
    let (vx, vy, vw, vh) = virtual_rect;
    let s = sanitize_scale(scale);
    let label_w = label_w.max(0);
    let label_h = label_h.max(0);
    let margin = scale_px(24, s);
    let px = primary_size.0 / 2 - label_w / 2 - vx;
    let py = primary_size.1 - margin - label_h - vy;
    let max_x = (vw - label_w).max(0);
    let max_y = (vh - label_h).max(0);
    (px.clamp(0, max_x), py.clamp(0, max_y))
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::ControlFrame;

// No-op double for unit tests: cargo test must never create desktop windows.
#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::ControlFrame;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::ControlFrame;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_and_intensity_are_bounded_and_periodic() {
        assert!((pulse_level(0.0) - 0.0).abs() < 1e-6);
        assert!((pulse_level(0.5) - 1.0).abs() < 1e-6);
        assert!((pulse_level(0.25) - 0.5).abs() < 1e-6);
        assert_eq!(pulse_level(f32::NAN), 0.0);
        assert_eq!(cycle_phase(123, 0), 0.0);
        assert!((cycle_phase(250, 1000) - 0.25).abs() < 1e-6);

        // WaitingConfirmation pulses strongly and is periodic.
        let mut min_wait = f32::MAX;
        let mut max_wait = f32::MIN;
        for t in (0..900).step_by(30) {
            let v = frame_intensity(ControlFrameState::WaitingConfirmation, t);
            assert!((0.55..=1.0).contains(&v), "waiting intensity {v}");
            min_wait = min_wait.min(v);
            max_wait = max_wait.max(v);
        }
        assert!(min_wait < 0.6, "min {min_wait}");
        assert!(max_wait > 0.95, "max {max_wait}");
        let a = frame_intensity(ControlFrameState::WaitingConfirmation, 100);
        let b = frame_intensity(ControlFrameState::WaitingConfirmation, 1000);
        assert!((a - b).abs() < 1e-5, "periodic: {a} vs {b}");

        // Acting breathes gently, Guide is steady.
        for t in (0..2600).step_by(100) {
            let v = frame_intensity(ControlFrameState::Acting, t);
            assert!((0.86..=1.0).contains(&v), "acting intensity {v}");
        }
        assert_eq!(frame_intensity(ControlFrameState::Guide, 0), 0.92);
        assert_eq!(frame_intensity(ControlFrameState::Guide, 12_345), 0.92);
        // Waiting and acting differ at the same instant.
        assert_ne!(
            frame_intensity(ControlFrameState::WaitingConfirmation, 250),
            frame_intensity(ControlFrameState::Acting, 250)
        );
    }

    #[test]
    fn border_profile_is_bright_at_edge_and_fades_to_zero() {
        assert!((border_alpha(0.0, 16.0) - 1.0).abs() < 1e-3);
        assert!(border_alpha(0.5, 16.0) > border_alpha(2.0, 16.0));
        assert!(border_alpha(2.0, 16.0) > border_alpha(8.0, 16.0));
        assert!(border_alpha(8.0, 16.0) > 0.0);
        assert_eq!(border_alpha(16.0, 16.0), 0.0);
        assert_eq!(border_alpha(20.0, 16.0), 0.0);
        assert_eq!(border_alpha(-1.0, 16.0), 0.0);
        assert_eq!(border_alpha(1.0, 0.0), 0.0);
        assert_eq!(border_alpha(f32::NAN, 16.0), 0.0);
        // Monotonic over the whole band.
        let mut prev = border_alpha(0.0, 16.0);
        for d in 1..=16 {
            let cur = border_alpha(d as f32, 16.0);
            assert!(cur <= prev + 1e-6, "not monotonic at {d}: {prev} -> {cur}");
            prev = cur;
        }
    }

    #[test]
    fn edge_distance_measures_nearest_side() {
        assert_eq!(edge_distance(0, 0, 1920, 1080), 0);
        assert_eq!(edge_distance(1919, 1079, 1920, 1080), 0);
        assert_eq!(edge_distance(10, 500, 1920, 1080), 10);
        assert_eq!(edge_distance(1900, 500, 1920, 1080), 19);
        assert_eq!(edge_distance(500, 1070, 1920, 1080), 9);
        assert_eq!(edge_distance(500, 540, 1920, 1080), 500);
        assert_eq!(edge_distance(960, 540, 1920, 1080), 539);
        // Degenerate rectangles and out-of-bounds points clamp to zero.
        assert_eq!(edge_distance(5, 5, 0, 100), 0);
        assert_eq!(edge_distance(-5, 10, 100, 100), 0);
        assert_eq!(edge_distance(10, 200, 100, 100), 0);
    }

    #[test]
    fn state_palettes_and_labels_distinguish_states() {
        let acting = state_palette(ControlFrameState::Acting);
        let waiting = state_palette(ControlFrameState::WaitingConfirmation);
        let guide = state_palette(ControlFrameState::Guide);
        // Acting is amber (red + green, low blue), waiting is red/orange
        // (red dominant, low blue), guide is violet (blue > green).
        assert!(acting.primary[0] > 240 && acting.primary[1] > 150 && acting.primary[2] < 80);
        assert!(waiting.primary[0] > 240 && waiting.primary[1] < 120);
        assert!(guide.primary[2] > guide.primary[1] && guide.primary[0] > 100);
        assert_ne!(acting, waiting);
        assert_ne!(acting, guide);
        assert_ne!(waiting, guide);

        assert!(label_for(ControlFrameState::Acting).contains("controlling"));
        assert!(label_for(ControlFrameState::Acting).contains("Esc Esc"));
        assert!(label_for(ControlFrameState::WaitingConfirmation).contains("confirmation"));
        assert!(label_for(ControlFrameState::Guide).to_lowercase().contains("guide"));

        // Gradient colour stays finite, bounded and varies along the edge.
        let c0 = edge_color(acting, 0.0);
        let c1 = edge_color(acting, 0.4);
        let c2 = edge_color(acting, 1.0);
        assert_ne!(c0, c1);
        assert!(c0 != c2 || c1 != c2);
        // Out-of-range and NaN positions clamp to the first/last sample.
        assert_eq!(edge_color(guide, f32::NAN), edge_color(guide, 0.0));
        assert_eq!(edge_color(guide, 2.0), edge_color(guide, 1.0));
        assert_eq!(edge_color(guide, -1.0), edge_color(guide, 0.0));
    }

    #[test]
    fn style_overrides_palette_and_thickness() {
        use crate::overlay::{mix_rgb, ControlFrameStyle};
        for state in [
            ControlFrameState::Acting,
            ControlFrameState::WaitingConfirmation,
            ControlFrameState::Guide,
        ] {
            // Default style keeps the state palette.
            assert_eq!(
                palette_for_style(state, ControlFrameStyle::default()),
                state_palette(state)
            );
        }
        let custom = ControlFrameStyle {
            color: Some([10, 120, 240]),
            thickness: 1.0,
        };
        let pal = palette_for_style(ControlFrameState::WaitingConfirmation, custom);
        assert_eq!(pal.primary, [10, 120, 240]);
        assert_eq!(pal.secondary, mix_rgb([10, 120, 240], [255, 255, 255], 0.25));
        assert_eq!(pal.secondary, [71, 154, 244]);
        assert_ne!(pal, state_palette(ControlFrameState::WaitingConfirmation));

        // Non-finite colour-less style falls back to the state palette.
        let nan = ControlFrameStyle {
            color: None,
            thickness: f32::NAN,
        };
        assert_eq!(
            palette_for_style(ControlFrameState::Guide, nan),
            state_palette(ControlFrameState::Guide)
        );

        // Thickness multiplier scales FRAME_THICKNESS and clamps 0.5..=2.0.
        let default = ControlFrameStyle::default();
        assert_eq!(frame_thickness_px(default, 1.0), FRAME_THICKNESS);
        assert_eq!(frame_thickness_px(default, 1.5), 24);
        assert_eq!(
            frame_thickness_px(
                ControlFrameStyle {
                    thickness: 2.0,
                    ..default
                },
                1.0
            ),
            32
        );
        assert_eq!(
            frame_thickness_px(
                ControlFrameStyle {
                    thickness: 0.5,
                    ..default
                },
                1.0
            ),
            8
        );
        assert_eq!(
            frame_thickness_px(
                ControlFrameStyle {
                    thickness: 99.0,
                    ..default
                },
                1.0
            ),
            32
        );
        assert_eq!(
            frame_thickness_px(
                ControlFrameStyle {
                    thickness: 0.01,
                    ..default
                },
                1.0
            ),
            8
        );
        // Non-finite thickness falls back to 1.0; tiny scale stays >= 1 px.
        assert_eq!(
            frame_thickness_px(
                ControlFrameStyle {
                    thickness: f32::INFINITY,
                    ..default
                },
                1.0
            ),
            16
        );
        // Invalid scales are sanitised by scale_px (minimum 0.5).
        assert_eq!(frame_thickness_px(default, 0.01), 8);
        assert_eq!(frame_thickness_px(default, f32::NAN), 16);
    }

    #[test]
    fn frame_opacity_clamps_to_valid_range() {
        assert!((clamp_frame_opacity(0.5) - 0.5).abs() < 1e-6);
        assert!((clamp_frame_opacity(0.85) - 0.85).abs() < 1e-6);
        assert_eq!(clamp_frame_opacity(0.0), FRAME_OPACITY_MIN);
        assert_eq!(clamp_frame_opacity(-3.0), FRAME_OPACITY_MIN);
        assert_eq!(clamp_frame_opacity(0.19), FRAME_OPACITY_MIN);
        assert_eq!(clamp_frame_opacity(1.0), FRAME_OPACITY_MAX);
        assert_eq!(clamp_frame_opacity(5.0), FRAME_OPACITY_MAX);
        assert_eq!(clamp_frame_opacity(f32::NAN), FRAME_OPACITY_DEFAULT);
        assert_eq!(clamp_frame_opacity(f32::INFINITY), FRAME_OPACITY_DEFAULT);
        assert_eq!(clamp_frame_opacity(f32::NEG_INFINITY), FRAME_OPACITY_DEFAULT);
        // The default itself is inside the allowed range.
        assert!((FRAME_OPACITY_MIN..=FRAME_OPACITY_MAX).contains(&FRAME_OPACITY_DEFAULT));
    }

    #[test]
    fn label_sits_bottom_center_of_primary_monitor() {
        // Single 1920x1080 monitor, 300x34 label.
        let (x, y) = label_position((0, 0, 1920, 1080), (1920, 1080), 300, 34, 1.0);
        assert_eq!(x, (1920 - 300) / 2);
        assert_eq!(y, 1080 - 24 - 34);

        // Secondary monitor to the left: virtual origin is -1920, the primary
        // monitor still occupies virtual (0..1920).
        let (x, y) = label_position((-1920, 0, 3840, 1080), (1920, 1080), 300, 34, 1.0);
        assert_eq!(x, 810 + 1920);
        assert_eq!(y, 1022);

        // Secondary monitor above: virtual origin y = -1080.
        let (x, y) = label_position((-1920, -1080, 3840, 2160), (1920, 1080), 300, 34, 1.0);
        assert_eq!(x, 810 + 1920);
        assert_eq!(y, 1022 + 1080);

        // Scaling moves the label up by the scaled margin.
        let (_, scaled_y) = label_position((0, 0, 2880, 1620), (2880, 1620), 450, 51, 1.5);
        assert_eq!(scaled_y, 1620 - 36 - 51);

        // A label larger than the virtual screen clamps to the origin.
        let (x, y) = label_position((0, 0, 100, 40), (100, 40), 300, 34, 1.0);
        assert_eq!((x, y), (0, 0));
    }
}
