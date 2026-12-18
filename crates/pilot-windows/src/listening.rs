//! Listening / voice assistant state overlay.
//!
//! On Windows this is a top-most, click-through, non-activating layered popup
//! owned by a dedicated UI thread: a bottom-centre dark-glass pill with an
//! animated visualizer (listening waveform orb + bars, transcribing shimmer,
//! thinking spinner, acting pulse) and an optional live partial transcript in a
//! caption bubble above the pill. On other platforms it is a stub. In unit-test
//! builds a no-op test double is selected so `cargo test` never creates desktop
//! windows; the pure helpers below are always compiled and tested.

/// Amber accent (`#FFB020`).
pub const LISTENING_ACCENT_AMBER: [u8; 3] = [0xFF, 0xB0, 0x20];
/// Indigo accent (`#6366F1`).
pub const LISTENING_ACCENT_INDIGO: [u8; 3] = [0x63, 0x66, 0xF1];
/// Dark glass surface (`#12141B`).
#[allow(dead_code)]
pub const LISTENING_BACKGROUND: [u8; 3] = [18, 20, 27];
/// Subtle 1 px border (`#464E60`).
pub const LISTENING_BORDER: [u8; 3] = [70, 78, 96];
/// Primary text.
pub const LISTENING_TEXT: [u8; 3] = [246, 247, 250];
/// Muted secondary text.
#[allow(dead_code)]
pub const LISTENING_MUTED_TEXT: [u8; 3] = [176, 184, 204];

/// Maximum length of the partial transcript shown in the caption bubble.
pub const LISTENING_MAX_PARTIAL_CHARS: usize = 120;
/// Pill width in logical pixels at 96 DPI.
pub const LISTENING_PILL_WIDTH: i32 = 460;
/// Pill height in logical pixels at 96 DPI.
pub const LISTENING_PILL_HEIGHT: i32 = 104;
/// Overlay window width in logical pixels (pill + glow margins).
pub const LISTENING_WINDOW_WIDTH: i32 = 540;
/// Overlay window height in logical pixels (caption area + pill + glow).
pub const LISTENING_WINDOW_HEIGHT: i32 = 226;
/// Gap between the pill bottom and the bottom of the work area.
pub const LISTENING_BOTTOM_MARGIN: i32 = 56;
/// Animation timer interval (about 30 fps).
#[allow(dead_code)]
pub const LISTENING_TICK_MS: u32 = 33;

/// The four visual states of the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListeningState {
    Listening,
    Transcribing,
    Thinking,
    Acting,
}

impl ListeningState {
    pub fn label(self) -> &'static str {
        match self {
            ListeningState::Listening => "Listening",
            ListeningState::Transcribing => "Transcribing",
            ListeningState::Thinking => "Thinking",
            ListeningState::Acting => "Acting",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            ListeningState::Listening => "Speak now…",
            ListeningState::Transcribing => "Converting speech to text…",
            ListeningState::Thinking => "Planning the next step…",
            ListeningState::Acting => "Carrying out the action…",
        }
    }
}

/// Normalise and trim a live partial transcript:
/// whitespace runs (including newlines) collapse to single spaces, and text
/// longer than [`LISTENING_MAX_PARTIAL_CHARS`] is cut and suffixed with `…`.
/// Empty or whitespace-only input yields an empty string.
pub fn truncate_partial(text: &str) -> String {
    let mut normalized = String::new();
    for word in text.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(word);
    }
    if normalized.chars().count() <= LISTENING_MAX_PARTIAL_CHARS {
        return normalized;
    }
    let mut out: String = normalized
        .chars()
        .take(LISTENING_MAX_PARTIAL_CHARS - 1)
        .collect();
    out.push('…');
    out
}

/// Progress through a repeating animation period, in `0.0..1.0`.
/// A zero period never advances and yields `0.0`.
pub fn frame_phase(elapsed_ms: u64, period_ms: u32) -> f32 {
    if period_ms == 0 {
        return 0.0;
    }
    (elapsed_ms % period_ms as u64) as f32 / period_ms as f32
}

/// Staggered copy of `phase` for the `index`-th element of `count`, in
/// `0.0..1.0`, used to animate dots and bars out of step.
pub fn staggered_phase(phase: f32, index: usize, count: usize) -> f32 {
    if count == 0 || !phase.is_finite() {
        return 0.0;
    }
    let offset = index as f32 / count as f32;
    (phase + offset).rem_euclid(1.0)
}

/// Deterministic normalised height (`0.0..=1.0`) of waveform bar `index` out
/// of `count` at animation `phase` (`0.0..1.0`) scaled by `energy` (`0..=1`).
/// Bars near the centre are slightly taller, giving a natural speech envelope.
pub fn waveform_bar(index: usize, count: usize, phase: f32, energy: f32) -> f32 {
    if count == 0 || !phase.is_finite() || !energy.is_finite() {
        return 0.0;
    }
    let energy = energy.clamp(0.0, 1.0);
    if energy <= 0.0 {
        return 0.0;
    }
    let i = index.min(count - 1) as f32;
    let n = count as f32;
    let p = phase * std::f32::consts::TAU;
    let centered = (i - (n - 1.0) * 0.5).abs() / (n * 0.5).max(1.0);
    let envelope = 1.0 - 0.4 * centered * centered;
    let s1 = 0.5 + 0.5 * (p + i * 1.7).sin();
    let s2 = 0.5 + 0.5 * (p * 2.0 + i * 0.9 + 0.7).sin();
    ((0.65 * s1 + 0.35 * s2) * envelope * energy).clamp(0.0, 1.0)
}

/// Geometry of the listening overlay in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListeningLayout {
    /// Screen x of the overlay window (includes glow margin).
    pub window_x: i32,
    /// Screen y of the overlay window (includes glow + caption area).
    pub window_y: i32,
    pub window_width: i32,
    pub window_height: i32,
    /// Pill rectangle relative to the overlay window.
    pub pill_left: i32,
    pub pill_top: i32,
    pub pill_width: i32,
    pub pill_height: i32,
    /// Bottom edge (window-local y) of the caption bubble above the pill.
    pub caption_bottom: i32,
}

/// Compute the overlay geometry from the primary work area
/// `(left, top, right, bottom)` and DPI scale.
pub fn listening_layout(work: (i32, i32, i32, i32), scale: f32) -> ListeningLayout {
    use crate::helpers::{sanitize_scale, scale_px};
    let scale = sanitize_scale(scale);
    let window_width = scale_px(LISTENING_WINDOW_WIDTH, scale);
    let window_height = scale_px(LISTENING_WINDOW_HEIGHT, scale);
    let pill_width = scale_px(LISTENING_PILL_WIDTH, scale);
    let pill_height = scale_px(LISTENING_PILL_HEIGHT, scale);
    let pill_left = ((window_width - pill_width) / 2).max(0);
    let pill_top = (window_height - scale_px(30, scale) - pill_height).max(0);
    let caption_bottom = (pill_top - scale_px(10, scale)).max(0);
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1);
    let mut window_x = left + ((work_w - window_width) / 2).max(0);
    let mut window_y = bottom - scale_px(LISTENING_BOTTOM_MARGIN, scale) - (pill_top + pill_height);
    if window_y < top {
        window_y = top;
    }
    if window_x + window_width > right {
        window_x = (right - window_width).max(left);
    }
    ListeningLayout {
        window_x,
        window_y,
        window_width,
        window_height,
        pill_left,
        pill_top,
        pill_width,
        pill_height,
        caption_bottom,
    }
}

#[cfg(all(windows, not(test)))]
mod win;
#[cfg(all(windows, not(test)))]
pub use win::ListeningOverlay;

// No-op double for unit tests: cargo test must never create desktop windows.
#[cfg(all(windows, test))]
mod test_double;
#[cfg(all(windows, test))]
pub use test_double::ListeningOverlay;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::ListeningOverlay;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_partial_collapses_whitespace_and_caps_length() {
        assert_eq!(truncate_partial(""), "");
        assert_eq!(truncate_partial("   \t\n  "), "");
        assert_eq!(
            truncate_partial("  ahoj\n  svete \t jak se máš "),
            "ahoj svete jak se máš"
        );

        let exact = "a".repeat(LISTENING_MAX_PARTIAL_CHARS);
        let kept = truncate_partial(&exact);
        assert_eq!(kept, exact);
        assert_eq!(kept.chars().count(), 120);

        let long = "b".repeat(LISTENING_MAX_PARTIAL_CHARS + 30);
        let cut = truncate_partial(&long);
        assert_eq!(cut.chars().count(), LISTENING_MAX_PARTIAL_CHARS);
        assert!(cut.ends_with('…'));
        assert_eq!(cut.chars().filter(|c| *c == 'b').count(), 119);

        // Multi-byte characters count as single characters.
        let czech = "ě".repeat(200);
        let cut = truncate_partial(&czech);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn frame_phase_cycles_and_handles_zero_period() {
        assert_eq!(frame_phase(0, 1000), 0.0);
        assert!((frame_phase(250, 1000) - 0.25).abs() < 1e-6);
        assert!((frame_phase(1500, 1000) - 0.5).abs() < 1e-6);
        assert!((frame_phase(999, 1000) - 0.999).abs() < 1e-3);
        assert_eq!(frame_phase(123456, 0), 0.0);
        for t in [0u64, 7, 33, 500, 12_345] {
            let p = frame_phase(t, 900);
            assert!((0.0..1.0).contains(&p), "phase {p} out of range");
        }
    }

    #[test]
    fn waveform_bars_and_stagger_are_bounded_and_deterministic() {
        for i in 0..5 {
            for step in 0..20 {
                let phase = step as f32 / 20.0;
                let level = waveform_bar(i, 5, phase, 1.0);
                assert!((0.0..=1.0).contains(&level), "bar {i} at {phase}: {level}");
                assert_eq!(level, waveform_bar(i, 5, phase, 1.0));
            }
        }
        // Zero energy silences all bars.
        assert_eq!(waveform_bar(2, 5, 0.3, 0.0), 0.0);
        // Degenerate input never panics.
        assert_eq!(waveform_bar(0, 0, 0.5, 1.0), 0.0);
        assert!(waveform_bar(99, 5, 0.5, 1.0).is_finite());
        // Phase changes the heights of the visualizer.
        let a: Vec<f32> = (0..5).map(|i| waveform_bar(i, 5, 0.0, 1.0)).collect();
        let b: Vec<f32> = (0..5).map(|i| waveform_bar(i, 5, 0.37, 1.0)).collect();
        assert_ne!(a, b);

        // Staggered phases stay in 0..1 and wrap around.
        assert!((staggered_phase(0.9, 1, 3) - 0.2333).abs() < 1e-3);
        assert_eq!(staggered_phase(0.5, 0, 0), 0.0);
        for i in 0..4 {
            let p = staggered_phase(0.8, i, 4);
            assert!((0.0..1.0).contains(&p));
        }
    }

    #[test]
    fn listening_layout_is_bottom_centered_and_scales() {
        // 1920x1080, work area above a 40 px taskbar.
        let layout = listening_layout((0, 0, 1920, 1040), 1.0);
        assert_eq!(layout.window_width, LISTENING_WINDOW_WIDTH);
        assert_eq!(layout.window_height, LISTENING_WINDOW_HEIGHT);
        assert_eq!(layout.pill_width, LISTENING_PILL_WIDTH);
        assert_eq!(layout.pill_height, LISTENING_PILL_HEIGHT);
        assert_eq!(layout.pill_left, 40);
        assert_eq!(layout.pill_top, 92);
        assert_eq!(layout.caption_bottom, 82);
        // Pill is horizontally centred.
        assert_eq!(layout.window_x * 2 + layout.window_width, 1920);
        // Pill bottom sits LISTENING_BOTTOM_MARGIN above the work area bottom.
        let pill_bottom = layout.window_y + layout.pill_top + layout.pill_height;
        assert_eq!(pill_bottom, 1040 - LISTENING_BOTTOM_MARGIN);
        // Caption bubble area fits inside the window above the pill.
        assert!(layout.caption_bottom > 0 && layout.caption_bottom < layout.pill_top);

        // At 150 % DPI everything scales.
        let scaled = listening_layout((0, 0, 1920, 1040), 1.5);
        assert_eq!(scaled.window_width, 810);
        assert_eq!(scaled.window_height, 339);
        assert_eq!(scaled.pill_width, 690);
        assert_eq!(scaled.pill_height, 156);
        let pill_bottom = scaled.window_y + scaled.pill_top + scaled.pill_height;
        assert_eq!(pill_bottom, 1040 - 84);
        assert!((scaled.window_x * 2 + scaled.window_width - 1920).abs() <= 1);
        // Invalid scale falls back to 1.0.
        assert_eq!(listening_layout((0, 0, 1920, 1040), f32::NAN), layout);

        // Secondary work area with a non-zero origin keeps the overlay inside.
        let shifted = listening_layout((100, 50, 1100, 650), 1.0);
        assert!(shifted.window_x >= 100);
        assert!(shifted.window_y >= 50);
        assert!(shifted.window_x + shifted.window_width <= 1100);

        // Tiny work area still produces a clamped, valid layout.
        let tiny = listening_layout((0, 0, 200, 100), 1.0);
        assert_eq!(tiny.window_x, 0);
        assert_eq!(tiny.window_y, 0);
    }

    #[test]
    fn colour_constants_and_state_labels() {
        assert_eq!(LISTENING_ACCENT_AMBER, [0xFF, 0xB0, 0x20]);
        assert_eq!(LISTENING_ACCENT_INDIGO, [0x63, 0x66, 0xF1]);
        assert_eq!(LISTENING_BACKGROUND, [18, 20, 27]);
        assert_eq!(LISTENING_BORDER, [70, 78, 96]);
        // Dark surface must be darker than text and border lighter than surface.
        assert!(LISTENING_TEXT[0] > LISTENING_BORDER[0]);
        assert!(LISTENING_BORDER[0] > LISTENING_BACKGROUND[0]);
        assert_eq!(ListeningState::Listening.label(), "Listening");
        assert_eq!(ListeningState::Transcribing.label(), "Transcribing");
        assert_eq!(ListeningState::Thinking.label(), "Thinking");
        assert_eq!(ListeningState::Acting.label(), "Acting");
        for state in [
            ListeningState::Listening,
            ListeningState::Transcribing,
            ListeningState::Thinking,
            ListeningState::Acting,
        ] {
            assert!(!state.subtitle().is_empty());
        }
    }
}
