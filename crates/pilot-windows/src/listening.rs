//! Listening / voice assistant state overlay.
//!
//! On Windows this is a top-most, non-activating layered popup owned by a
//! dedicated UI thread: a bottom-centre dark-glass pill with an animated
//! visualizer (listening waveform orb + bars, transcribing shimmer, thinking
//! spinner, acting pulse) and an optional live partial transcript in a caption
//! bubble above the pill. The pill is click-through everywhere except on its
//! round control buttons, so the user can mute the microphone, pause/resume
//! work or stop Pilot without opening the app. Every state shows three fixed
//! slots (Mute, Pause/Play, Stop), but per state some are disabled and
//! click-through: while working Mute+Pause are active and Stop is disabled
//! (pause first); while idle listening Mute+Stop are active and Pause is
//! disabled; while paused Mute+Play+Stop are active. On other
//! platforms it is a stub. In unit-test builds a test double backed by real
//! `tokio::sync::mpsc` channels is selected so `cargo test` never creates
//! desktop windows; the pure helpers below are always compiled and tested.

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
/// Diameter of a round overlay control button in logical pixels at 96 DPI.
pub const LISTENING_BUTTON_SIZE: i32 = 34;
/// Horizontal gap between the two control buttons in logical pixels.
pub const LISTENING_BUTTON_GAP: i32 = 8;
/// Distance from the pill's right edge to the stop button in logical pixels.
pub const LISTENING_BUTTON_MARGIN: i32 = 16;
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

/// User action emitted by the controls inside the listening overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListeningAction {
    /// Toggle the microphone mute state (ignore voice).
    ToggleMute,
    /// Pause running work, or Play to resume the paused task/listening.
    TogglePause,
    /// Idle: pause listening (like Pause). Paused: turn Pilot fully off until
    /// restarted from the tray. Disabled while Pilot is working.
    Stop,
}

/// Internal visual mode of the overlay: the four states of [`ListeningState`]
/// plus the compact paused state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum ListeningMode {
    Listening,
    Transcribing,
    Thinking,
    Acting,
    Paused,
}

impl From<ListeningState> for ListeningMode {
    fn from(state: ListeningState) -> Self {
        match state {
            ListeningState::Listening => ListeningMode::Listening,
            ListeningState::Transcribing => ListeningMode::Transcribing,
            ListeningState::Thinking => ListeningMode::Thinking,
            ListeningState::Acting => ListeningMode::Acting,
        }
    }
}

#[allow(dead_code)]
impl ListeningMode {
    pub fn label(self) -> &'static str {
        match self {
            ListeningMode::Listening => ListeningState::Listening.label(),
            ListeningMode::Transcribing => ListeningState::Transcribing.label(),
            ListeningMode::Thinking => ListeningState::Thinking.label(),
            ListeningMode::Acting => ListeningState::Acting.label(),
            ListeningMode::Paused => "Paused",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            ListeningMode::Listening => ListeningState::Listening.subtitle(),
            ListeningMode::Transcribing => ListeningState::Transcribing.subtitle(),
            ListeningMode::Thinking => ListeningState::Thinking.subtitle(),
            ListeningMode::Acting => ListeningState::Acting.subtitle(),
            ListeningMode::Paused => "Click play to resume",
        }
    }

    /// Whether this mode shows the pause/stop control buttons. Every mode
    /// shows at least the mute button (see [`listening_controls`]).
    pub fn has_controls(self) -> bool {
        matches!(self, ListeningMode::Listening | ListeningMode::Paused)
    }

    /// Pause/Play is meaningful while a task is running or paused; in plain
    /// listening it is disabled (Mute + Stop are the active controls there).
    pub fn pause_enabled(self) -> bool {
        matches!(
            self,
            ListeningMode::Paused
                | ListeningMode::Transcribing
                | ListeningMode::Thinking
                | ListeningMode::Acting
        )
    }

    /// Stop (fully turn Pilot off until restarted from the tray) is enabled
    /// while idle/listening and while paused; while working the user must pause
    /// first, so Stop is disabled there.
    pub fn stop_enabled(self) -> bool {
        matches!(self, ListeningMode::Listening | ListeningMode::Paused)
    }

    /// Whether a control accepts mouse input in this mode. Disabled controls
    /// are still rendered dimmed but stay click-through.
    pub fn control_enabled(self, control: ListeningControl) -> bool {
        match control {
            ListeningControl::Mute => true,
            ListeningControl::TogglePause => self.pause_enabled(),
            ListeningControl::Stop => self.stop_enabled(),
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
#[allow(dead_code)]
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

/// Styled variant of [`listening_layout`]: anchors the pill centre at the
/// normalised `(style.x, style.y)` inside `work`, scales every metric by the
/// effective scale (`dpi_scale * style.scale`) and clamps the overlay window
/// fully inside the work area.
#[allow(dead_code)]
pub(crate) fn listening_layout_styled(
    work: (i32, i32, i32, i32),
    dpi_scale: f32,
    style: crate::overlay::OverlayStyle,
) -> ListeningLayout {
    use crate::helpers::scale_px;
    use crate::overlay::{effective_overlay_scale, sanitize_overlay_style};
    let style = sanitize_overlay_style(style);
    let s = effective_overlay_scale(dpi_scale, style.scale);
    let window_width = scale_px(LISTENING_WINDOW_WIDTH, s);
    let window_height = scale_px(LISTENING_WINDOW_HEIGHT, s);
    let pill_width = scale_px(LISTENING_PILL_WIDTH, s);
    let pill_height = scale_px(LISTENING_PILL_HEIGHT, s);
    let pill_left = ((window_width - pill_width) / 2).max(0);
    let pill_top = (window_height - scale_px(30, s) - pill_height).max(0);
    let caption_bottom = (pill_top - scale_px(10, s)).max(0);
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1) as f32;
    let work_h = (bottom - top).max(1) as f32;
    let cx = left as f32 + style.x * work_w;
    let cy = top as f32 + style.y * work_h;
    let raw_x = (cx - (pill_left as f32 + pill_width as f32 * 0.5)).round() as i32;
    let raw_y = (cy - (pill_top as f32 + pill_height as f32 * 0.5)).round() as i32;
    let max_x = (right - window_width).max(left);
    let max_y = (bottom - window_height).max(top);
    let window_x = raw_x.clamp(left, max_x);
    let window_y = raw_y.clamp(top, max_y);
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

/// A rectangle in overlay window (canvas) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub(crate) struct ListeningRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[allow(dead_code)]
impl ListeningRect {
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

/// Which control button an overlay pointer position hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum ListeningControl {
    /// Toggle the microphone mute state.
    Mute,
    /// Pause running work while working, Play/resume while paused; disabled
    /// while idle listening.
    TogglePause,
    /// Pause idle listening, or turn Pilot fully off while paused; disabled
    /// while working (pause first).
    Stop,
}

#[allow(dead_code)]
impl ListeningControl {
    /// Action emitted when this control is clicked.
    pub fn action(self) -> ListeningAction {
        match self {
            ListeningControl::Mute => ListeningAction::ToggleMute,
            ListeningControl::TogglePause => ListeningAction::TogglePause,
            ListeningControl::Stop => ListeningAction::Stop,
        }
    }
}

/// Rectangles of the three fixed pill control slots, relative to the overlay
/// window, ordered left to right: `[Mute, TogglePause/Play, Stop]`. All three
/// are always rendered (disabled ones dimmed), and only controls enabled for
/// the current mode accept clicks. Buttons are round, 34 logical px in
/// diameter, vertically centred inside the pill and anchored to its right edge.
#[allow(dead_code)]
pub(crate) fn listening_controls(
    layout: &ListeningLayout,
    scale: f32,
    mode: ListeningMode,
) -> Vec<(ListeningControl, ListeningRect)> {
    let _ = mode;
    use crate::helpers::scale_px;
    let size = scale_px(LISTENING_BUTTON_SIZE, scale);
    let gap = scale_px(LISTENING_BUTTON_GAP, scale);
    let margin = scale_px(LISTENING_BUTTON_MARGIN, scale);
    let pill_right = layout.pill_left + layout.pill_width;
    let top = layout.pill_top + (layout.pill_height - size) / 2;
    let bottom = top + size;
    let stop_right = pill_right - margin;
    let stop_left = stop_right - size;
    let stop = ListeningRect {
        left: stop_left,
        top,
        right: stop_right,
        bottom,
    };
    let toggle_right = stop_left - gap;
    let toggle_left = toggle_right - size;
    let toggle = ListeningRect {
        left: toggle_left,
        top,
        right: toggle_right,
        bottom,
    };
    let mute_right = toggle_left - gap;
    let mute_left = mute_right - size;
    let mute = ListeningRect {
        left: mute_left,
        top,
        right: mute_right,
        bottom,
    };
    vec![
        (ListeningControl::Mute, mute),
        (ListeningControl::TogglePause, toggle),
        (ListeningControl::Stop, stop),
    ]
}

/// Hit-test a point in window-local pixels against the enabled control
/// buttons. Disabled buttons stay click-through (`None`), as do the pill body,
/// caption area and glow margins.
#[allow(dead_code)]
pub(crate) fn hit_listening_control(
    layout: &ListeningLayout,
    scale: f32,
    mode: ListeningMode,
    x: i32,
    y: i32,
) -> Option<ListeningControl> {
    listening_controls(layout, scale, mode)
        .into_iter()
        .filter(|(control, _)| mode.control_enabled(*control))
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(control, _)| control)
}

/// Whether the listening overlay must be click-through (`WS_EX_TRANSPARENT`)
/// at this moment. Everything except the visible control buttons is
/// click-through, so the pill, caption and transparent margins never block
/// clicks aimed at an application underneath. During editor drag mode or while
/// a control button is pressed the whole window stays interactive.
#[allow(dead_code)]
pub(crate) fn listening_wants_click_through(
    visible: bool,
    editor: bool,
    pressed: bool,
    cursor_screen: Option<(i32, i32)>,
    layout: &ListeningLayout,
    scale: f32,
    mode: ListeningMode,
) -> bool {
    if !visible {
        return true;
    }
    if editor || pressed {
        return false;
    }
    let Some((screen_x, screen_y)) = cursor_screen else {
        return true;
    };
    let lx = screen_x - layout.window_x;
    let ly = screen_y - layout.window_y;
    hit_listening_control(layout, scale, mode, lx, ly).is_none()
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
    fn listening_layout_follows_cursor_monitor_work_area_and_dpi() {
        use crate::helpers::scale_px;
        // Secondary monitor right of the primary: 2560x1440 at 125 % with a
        // 48 px taskbar, work area (1920, 0, 4480, 1392).
        let layout = listening_layout((1920, 0, 4480, 1392), 1.25);
        let pill_center = layout.window_x + layout.pill_left + layout.pill_width / 2;
        assert!((pill_center - (1920 + 1280)).abs() <= 2);
        let pill_bottom = layout.window_y + layout.pill_top + layout.pill_height;
        assert_eq!(pill_bottom, 1392 - scale_px(LISTENING_BOTTOM_MARGIN, 1.25));
        assert!(layout.window_x >= 1920);
        assert!(layout.window_x + layout.window_width <= 4480);
        assert!(layout.window_y >= 0);
        assert!(layout.window_y + layout.window_height <= 1392);

        // Secondary monitor above the primary with a negative origin at 150 %.
        let above = listening_layout((0, -1080, 1920, 0), 1.5);
        let pill_bottom = above.window_y + above.pill_top + above.pill_height;
        assert_eq!(pill_bottom, -scale_px(LISTENING_BOTTOM_MARGIN, 1.5));
        assert!(above.window_y >= -1080);
        assert!(above.window_x >= 0 && above.window_x + above.window_width <= 1920);
    }

    #[test]
    fn styled_listening_layout_anchors_pill_centre_and_clamps() {
        use crate::helpers::scale_px;
        use crate::overlay::{default_listening_style, OverlayStyle};

        let work = (0, 0, 1920, 1040);
        let old = listening_layout(work, 1.0);
        let styled = listening_layout_styled(work, 1.0, default_listening_style());
        // The default style approximates the legacy bottom-centre placement on
        // a 1080p work area.
        assert_eq!(styled.window_x, old.window_x);
        assert_eq!(styled.window_y, old.window_y);
        assert_eq!(styled.window_width, old.window_width);
        assert_eq!(styled.window_height, old.window_height);
        assert_eq!(styled.pill_left, old.pill_left);
        assert_eq!(styled.pill_top, old.pill_top);
        let pill_cx = styled.window_x + styled.pill_left + styled.pill_width / 2;
        let pill_cy = styled.window_y + styled.pill_top + styled.pill_height / 2;
        assert!((pill_cx as f32 - 0.5 * 1920.0).abs() <= 1.0);
        assert!((pill_cy as f32 - 0.896 * 1040.0).abs() <= 1.0);

        // Explicit centre anchor puts the pill centre at the work-area centre.
        let centred = OverlayStyle {
            x: 0.5,
            y: 0.5,
            ..default_listening_style()
        };
        let layout = listening_layout_styled(work, 1.0, centred);
        let pill_cx = layout.window_x + layout.pill_left + layout.pill_width / 2;
        let pill_cy = layout.window_y + layout.pill_top + layout.pill_height / 2;
        assert!((pill_cx - 960).abs() <= 1);
        assert!((pill_cy - 520).abs() <= 1);

        // Effective scale = DPI scale * style.scale (1.25 * 1.2 = 1.5):
        // dimensions match the legacy 1.5x layout and the anchor still holds
        // on a secondary monitor with a positive origin.
        let style_scaled = OverlayStyle {
            scale: 1.2,
            ..default_listening_style()
        };
        let second_work = (1920, 0, 4480, 1392);
        let second = listening_layout_styled(second_work, 1.25, style_scaled);
        let expected = listening_layout((0, 0, 1920, 1040), 1.5);
        assert_eq!(second.window_width, expected.window_width);
        assert_eq!(second.window_height, expected.window_height);
        assert_eq!(second.pill_width, expected.pill_width);
        assert_eq!(second.pill_height, expected.pill_height);
        let pill_cx = second.window_x + second.pill_left + second.pill_width / 2;
        let pill_cy = second.window_y + second.pill_top + second.pill_height / 2;
        assert!((pill_cx as f32 - (1920.0 + 0.5 * 2560.0)).abs() <= 1.0);
        assert!((pill_cy as f32 - 0.896 * 1392.0).abs() <= 1.0);
        assert!(second.window_x >= 1920 && second.window_x + second.window_width <= 4480);
        assert!(second.window_y >= 0 && second.window_y + second.window_height <= 1392);

        // Secondary monitor above the primary with a negative origin.
        let above = listening_layout_styled((0, -1080, 1920, 0), 1.0, centred);
        let pill_cx = above.window_x + above.pill_left + above.pill_width / 2;
        let pill_cy = above.window_y + above.pill_top + above.pill_height / 2;
        assert!((pill_cx - 960).abs() <= 1);
        assert!((pill_cy + 540).abs() <= 1);

        // Corners clamp the window fully inside the work area.
        let top_left = OverlayStyle {
            x: 0.0,
            y: 0.0,
            ..default_listening_style()
        };
        let tl = listening_layout_styled(work, 1.0, top_left);
        assert_eq!((tl.window_x, tl.window_y), (0, 0));
        let bottom_right = OverlayStyle {
            x: 1.0,
            y: 1.0,
            ..default_listening_style()
        };
        let br = listening_layout_styled(work, 1.0, bottom_right);
        assert_eq!(br.window_x, 1920 - br.window_width);
        assert_eq!(br.window_y, 1040 - br.window_height);

        // Non-finite style values sanitize to the 0.5/0.5 default.
        let nan = OverlayStyle {
            x: f32::NAN,
            y: f32::NAN,
            scale: f32::NAN,
            opacity: f32::NAN,
            accent: None,
        };
        assert_eq!(
            listening_layout_styled(work, 1.0, nan),
            listening_layout_styled(work, 1.0, centred)
        );

        // Tiny work area clamps to the origin.
        let tiny = listening_layout_styled((0, 0, 200, 100), 1.0, default_listening_style());
        assert_eq!((tiny.window_x, tiny.window_y), (0, 0));
        assert_eq!(tiny.window_width, scale_px(LISTENING_WINDOW_WIDTH, 1.0));

        // The existing legacy layout API is unchanged.
        assert_eq!(old.window_x, 690);
        assert_eq!(old.window_y, 788);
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

    #[test]
    fn paused_mode_and_control_actions() {
        assert_eq!(ListeningMode::Paused.label(), "Paused");
        assert_eq!(ListeningMode::Paused.subtitle(), "Click play to resume");
        for state in [
            ListeningState::Listening,
            ListeningState::Transcribing,
            ListeningState::Thinking,
            ListeningState::Acting,
        ] {
            let mode = ListeningMode::from(state);
            assert_eq!(mode.label(), state.label());
            assert_eq!(mode.subtitle(), state.subtitle());
        }
        assert!(ListeningMode::Listening.has_controls());
        assert!(ListeningMode::Paused.has_controls());
        assert!(!ListeningMode::Transcribing.has_controls());
        assert!(!ListeningMode::Thinking.has_controls());
        assert!(!ListeningMode::Acting.has_controls());

        assert_eq!(
            ListeningControl::Mute.action(),
            ListeningAction::ToggleMute
        );
        assert_eq!(
            ListeningControl::TogglePause.action(),
            ListeningAction::TogglePause
        );
        assert_eq!(ListeningControl::Stop.action(), ListeningAction::Stop);
    }

    #[test]
    fn overlay_is_click_through_except_over_visible_control_buttons() {
        let layout = listening_layout((0, 0, 1920, 1040), 1.0);
        let mode = ListeningMode::Listening;
        let controls = listening_controls(&layout, 1.0, mode);
        let screen = |lx: i32, ly: i32| Some((layout.window_x + lx, layout.window_y + ly));
        // Pill body, waveform/text area, caption area and outside are click-through.
        for local in [
            (layout.pill_left + 120, layout.pill_top + layout.pill_height / 2),
            (layout.pill_left + layout.pill_width / 2, 20),
            (layout.window_width - 2, layout.window_height - 2),
            (-50, -50),
        ] {
            assert!(
                listening_wants_click_through(
                    true,
                    false,
                    false,
                    screen(local.0, local.1),
                    &layout,
                    1.0,
                    mode
                ),
                "point {local:?} must be click-through"
            );
        }
        // Listening: Mute and Stop accept clicks; Pause is disabled/click-through.
        let (mute_rect, toggle_rect, stop_rect) = (controls[0].1, controls[1].1, controls[2].1);
        for (control, rect) in &controls {
            let interactive = !listening_wants_click_through(
                true,
                false,
                false,
                screen(rect.left + rect.width() / 2, rect.top + rect.height() / 2),
                &layout,
                1.0,
                mode,
            );
            assert_eq!(
                interactive,
                control != &ListeningControl::TogglePause,
                "listening control {control:?}"
            );
        }
        // Paused: all three controls are interactive (Stop and Play enabled).
        for (control, rect) in &controls {
            assert!(
                !listening_wants_click_through(
                    true,
                    false,
                    false,
                    screen(rect.left + rect.width() / 2, rect.top + rect.height() / 2),
                    &layout,
                    1.0,
                    ListeningMode::Paused,
                ),
                "paused control {control:?} must accept clicks"
            );
        }
        // Working (Thinking): Mute and Pause/Play-slot Pause are interactive;
        // Stop is disabled/click-through until the task is paused first.
        let thinking = ListeningMode::Thinking;
        let thinking_controls = listening_controls(&layout, 1.0, thinking);
        assert_eq!(thinking_controls.len(), 3);
        assert_eq!(thinking_controls, controls);
        for (control, rect) in &thinking_controls {
            let interactive = !listening_wants_click_through(
                true,
                false,
                false,
                screen(rect.left + 2, rect.top + 2),
                &layout,
                1.0,
                thinking,
            );
            assert_eq!(
                interactive,
                control != &ListeningControl::Stop,
                "working control {control:?}"
            );
        }
        let _ = (mute_rect, toggle_rect, stop_rect);
        // Hidden overlay, editor mode and held button press keep/interrupt
        // click-through safely.
        assert!(listening_wants_click_through(false, false, false, screen(0, 0), &layout, 1.0, mode));
        assert!(listening_wants_click_through(true, false, false, None, &layout, 1.0, mode));
        assert!(!listening_wants_click_through(
            true,
            true,
            false,
            screen(layout.pill_left + 120, layout.pill_top + 10),
            &layout,
            1.0,
            mode
        ));
        assert!(!listening_wants_click_through(
            true,
            false,
            true,
            screen(layout.pill_left + 120, layout.pill_top + 10),
            &layout,
            1.0,
            mode
        ));
    }

    #[test]
    fn control_buttons_layout_and_hit_testing() {
        let layout = listening_layout((0, 0, 1920, 1040), 1.0);
        let controls = listening_controls(&layout, 1.0, ListeningMode::Listening);
        assert_eq!(controls.len(), 3);
        let (mute_control, mute) = controls[0];
        let (toggle_control, toggle) = controls[1];
        let (stop_control, stop) = controls[2];
        assert_eq!(mute_control, ListeningControl::Mute);
        assert_eq!(toggle_control, ListeningControl::TogglePause);
        assert_eq!(stop_control, ListeningControl::Stop);

        let pill_right = layout.pill_left + layout.pill_width;
        let pill_cy = layout.pill_top + layout.pill_height / 2;
        for rect in [mute, toggle, stop] {
            assert_eq!(rect.width(), LISTENING_BUTTON_SIZE);
            assert_eq!(rect.height(), LISTENING_BUTTON_SIZE);
            assert!(rect.left >= layout.pill_left);
            assert!(rect.right <= pill_right);
            assert!(rect.top >= layout.pill_top);
            assert!(rect.bottom <= layout.pill_top + layout.pill_height);
            assert_eq!(rect.top + rect.height() / 2, pill_cy);
        }
        // The three buttons sit in the right half of the pill, ordered left to
        // right [Mute, TogglePause, Stop], separated by the gap, with Stop
        // honouring the right margin.
        assert!(mute.left > layout.pill_left + layout.pill_width / 2);
        assert!(mute.left >= layout.pill_left + 100 + 170);
        assert_eq!(mute.right + LISTENING_BUTTON_GAP, toggle.left);
        assert_eq!(toggle.right + LISTENING_BUTTON_GAP, stop.left);
        assert_eq!(stop.right, pill_right - LISTENING_BUTTON_MARGIN);

        // Hit-testing in the listening state: Mute + Stop enabled, Pause
        // disabled (click-through).
        let mode = ListeningMode::Listening;
        for (rect, expected) in [
            (mute, Some(ListeningControl::Mute)),
            (toggle, None),
            (stop, Some(ListeningControl::Stop)),
        ] {
            assert_eq!(
                hit_listening_control(&layout, 1.0, mode, rect.left, rect.top),
                expected
            );
            assert_eq!(
                hit_listening_control(&layout, 1.0, mode, rect.right - 1, rect.bottom - 1),
                expected
            );
            // Rectangles are half-open: the right/bottom edges are outside.
            assert_eq!(
                hit_listening_control(&layout, 1.0, mode, rect.right, rect.top),
                None
            );
            assert_eq!(
                hit_listening_control(&layout, 1.0, mode, rect.left, rect.bottom),
                None
            );
        }
        // Gaps between the buttons, pill body (icon and text area), caption
        // area, glow margins and points outside the window never hit.
        assert_eq!(
            hit_listening_control(&layout, 1.0, mode, mute.right + 1, mute.top + 5),
            None
        );
        assert_eq!(
            hit_listening_control(&layout, 1.0, mode, toggle.right + 1, toggle.top + 5),
            None
        );
        assert_eq!(
            hit_listening_control(&layout, 1.0, mode, mute.left - 1, pill_cy),
            None
        );
        assert_eq!(
            hit_listening_control(&layout, 1.0, mode, layout.pill_left + 56, pill_cy),
            None
        );
        assert_eq!(
            hit_listening_control(&layout, 1.0, mode, layout.pill_left + 120, pill_cy),
            None
        );
        assert_eq!(
            hit_listening_control(
                &layout,
                1.0,
                mode,
                layout.window_width / 2,
                layout.caption_bottom - 5
            ),
            None
        );
        assert_eq!(
            hit_listening_control(&layout, 1.0, mode, layout.pill_left - 1, pill_cy),
            None
        );
        assert_eq!(hit_listening_control(&layout, 1.0, mode, 0, 0), None);
        assert_eq!(hit_listening_control(&layout, 1.0, mode, -5, -5), None);
        assert_eq!(
            hit_listening_control(
                &layout,
                1.0,
                mode,
                layout.window_width + 10,
                layout.window_height + 10
            ),
            None
        );

        // Paused state: same three buttons, TogglePause is now play/resume.
        let paused = listening_controls(&layout, 1.0, ListeningMode::Paused);
        assert_eq!(paused, controls);
        assert_eq!(
            hit_listening_control(
                &layout,
                1.0,
                ListeningMode::Paused,
                mute.left + 4,
                mute.top + 4
            ),
            Some(ListeningControl::Mute)
        );
        assert_eq!(
            hit_listening_control(
                &layout,
                1.0,
                ListeningMode::Paused,
                toggle.left + 4,
                toggle.top + 4
            ),
            Some(ListeningControl::TogglePause)
        );
        assert_eq!(
            hit_listening_control(
                &layout,
                1.0,
                ListeningMode::Paused,
                stop.right - 1,
                stop.top
            ),
            Some(ListeningControl::Stop)
        );
        assert_eq!(
            hit_listening_control(&layout, 1.0, ListeningMode::Paused, layout.pill_left + 20, pill_cy),
            None
        );

        // Working modes render all three fixed slots but enable only Mute and
        // Pause (Stop is disabled until the user pauses first).
        for working in [
            ListeningMode::Transcribing,
            ListeningMode::Thinking,
            ListeningMode::Acting,
        ] {
            let list = listening_controls(&layout, 1.0, working);
            assert_eq!(list, controls);
            for (control, rect) in &list {
                let cx = rect.left + rect.width() / 2;
                let cy = rect.top + rect.height() / 2;
                let expected = match control {
                    ListeningControl::Mute | ListeningControl::TogglePause => Some(*control),
                    ListeningControl::Stop => None,
                };
                assert_eq!(
                    hit_listening_control(&layout, 1.0, working, cx, cy),
                    expected,
                    "working {control:?} centre"
                );
                assert_eq!(
                    hit_listening_control(&layout, 1.0, working, rect.left, rect.top),
                    expected,
                    "working {control:?} top-left"
                );
            }
        }

        // At 150 % DPI the buttons scale with the layout and remain inside.
        let scaled_layout = listening_layout((0, 0, 1920, 1040), 1.5);
        let scaled = listening_controls(&scaled_layout, 1.5, ListeningMode::Listening);
        assert_eq!(scaled.len(), 3);
        let (_, scaled_mute) = scaled[0];
        let (_, scaled_toggle) = scaled[1];
        let (_, scaled_stop) = scaled[2];
        for rect in [scaled_mute, scaled_toggle, scaled_stop] {
            assert_eq!(rect.width(), 51);
            assert_eq!(rect.height(), 51);
            assert!(rect.left >= scaled_layout.pill_left);
            assert!(rect.right <= scaled_layout.pill_left + scaled_layout.pill_width);
        }
        assert_eq!(scaled_mute.right + 12, scaled_toggle.left);
        assert_eq!(scaled_toggle.right + 12, scaled_stop.left);
        assert!(scaled_stop.right <= scaled_layout.pill_left + scaled_layout.pill_width - 24);
        assert!(scaled_mute.left > scaled_layout.pill_left + scaled_layout.pill_width / 2);
        for (rect, expected) in [
            (scaled_mute, ListeningControl::Mute),
            (scaled_toggle, ListeningControl::TogglePause),
            (scaled_stop, ListeningControl::Stop),
        ] {
            let cx = rect.left + rect.width() / 2;
            let cy = rect.top + rect.height() / 2;
            assert_eq!(
                hit_listening_control(&scaled_layout, 1.5, ListeningMode::Paused, cx, cy),
                Some(expected)
            );
        }
        // Working mode at 150 %: same three slots, Mute + Pause clickable,
        // disabled Stop ignored.
        let scaled_working =
            listening_controls(&scaled_layout, 1.5, ListeningMode::Thinking);
        assert_eq!(scaled_working.len(), 3);
        assert_eq!(scaled_working, scaled);
        for (control, rect) in &scaled_working {
            let wcx = rect.left + rect.width() / 2;
            let wcy = rect.top + rect.height() / 2;
            let expected = match control {
                ListeningControl::Stop => None,
                _ => Some(*control),
            };
            assert_eq!(
                hit_listening_control(&scaled_layout, 1.5, ListeningMode::Acting, wcx, wcy),
                expected
            );
        }

        // An invalid scale falls back to 1.0, matching `listening_layout`.
        assert_eq!(
            listening_controls(&layout, f32::NAN, ListeningMode::Listening),
            controls
        );
    }

    #[test]
    fn test_double_delivers_actions_from_controls() {
        let overlay = ListeningOverlay::spawn().expect("test double spawn");
        let mut rx = overlay
            .take_action_receiver()
            .expect("first take returns the receiver");
        assert!(
            overlay.take_action_receiver().is_none(),
            "second take returns None"
        );

        // Hidden overlay: clicks are not delivered.
        assert!(!overlay.click_control(ListeningControl::Mute));
        assert!(!overlay.click_control(ListeningControl::Stop));
        assert!(!overlay.click_control(ListeningControl::TogglePause));
        assert!(rx.try_recv().is_err());

        overlay.show_listening();
        assert!(overlay.click_control(ListeningControl::Mute));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::ToggleMute));
        // Pause is disabled while idle/listening.
        assert!(!overlay.click_control(ListeningControl::TogglePause));
        assert!(rx.try_recv().is_err());
        assert!(overlay.click_control(ListeningControl::Stop));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::Stop));

        // Paused: mute, play/resume and stop all emit their actions.
        overlay.show_paused();
        assert!(overlay.click_control(ListeningControl::Mute));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::ToggleMute));
        assert!(overlay.click_control(ListeningControl::TogglePause));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::TogglePause));
        assert!(overlay.click_control(ListeningControl::Stop));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::Stop));

        // Transcribing / thinking / acting enable Mute and Pause; Stop is
        // disabled until the user pauses the running task first.
        for show in [
            ListeningOverlay::show_transcribing as fn(&ListeningOverlay),
            ListeningOverlay::show_thinking,
            ListeningOverlay::show_acting,
        ] {
            show(&overlay);
            assert!(overlay.click_control(ListeningControl::Mute));
            assert_eq!(rx.try_recv().ok(), Some(ListeningAction::ToggleMute));
            assert!(overlay.click_control(ListeningControl::TogglePause));
            assert_eq!(rx.try_recv().ok(), Some(ListeningAction::TogglePause));
            assert!(!overlay.click_control(ListeningControl::Stop));
            assert!(rx.try_recv().is_err());
        }

        // Test hook: simulated actions arrive through the same channel.
        overlay.push_action(ListeningAction::Stop);
        overlay.push_action(ListeningAction::TogglePause);
        overlay.push_action(ListeningAction::ToggleMute);
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::Stop));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::TogglePause));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::ToggleMute));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn test_double_show_paused_and_hide_transitions() {
        let overlay = ListeningOverlay::spawn().expect("test double spawn");
        assert!(!overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Listening);

        // Listening with a partial caption.
        overlay.show_listening();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Listening);
        overlay.set_partial("  ahoj   svete ");
        assert_eq!(overlay.partial(), "ahoj svete");

        // Paused keeps the caption bubble and can show the last task label.
        overlay.show_paused();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Paused);
        assert_eq!(overlay.partial(), "ahoj svete");
        overlay.set_partial("Poslední úkol: objednej jízdenku");
        assert_eq!(overlay.partial(), "Poslední úkol: objednej jízdenku");

        // Resume: show_listening switches back; partial updates normally.
        overlay.show_listening();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Listening);
        assert_eq!(overlay.partial(), "Poslední úkol: objednej jízdenku");
        overlay.set_partial("novy text");
        assert_eq!(overlay.partial(), "novy text");

        // Paused -> hide clears everything; show_paused from hidden re-shows.
        overlay.show_paused();
        overlay.hide();
        assert!(!overlay.is_visible());
        assert_eq!(overlay.partial(), "");
        overlay.show_paused();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Paused);
        assert_eq!(overlay.partial(), "");

        // Other states switch away from paused and the overlay stays visible.
        overlay.show_transcribing();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Transcribing);
        overlay.show_paused();
        overlay.show_thinking();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Thinking);
        overlay.show_paused();
        overlay.show_acting();
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Acting);

        overlay.hide();
        assert!(!overlay.is_visible());
        assert_eq!(overlay.partial(), "");
    }

    #[test]
    fn overlay_and_action_types_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        fn assert_action_traits<T: Send + Sync + Copy + Clone + PartialEq + Eq + std::fmt::Debug>() {
        }
        assert_send_sync::<ListeningOverlay>();
        assert_action_traits::<ListeningAction>();

        let action = ListeningAction::TogglePause;
        let copied = action;
        assert_eq!(action, copied);
        assert_ne!(ListeningAction::TogglePause, ListeningAction::Stop);
        assert_ne!(ListeningAction::ToggleMute, ListeningAction::TogglePause);
        assert_ne!(ListeningAction::ToggleMute, ListeningAction::Stop);
        assert!(format!("{:?}", ListeningAction::Stop).contains("Stop"));
        assert!(format!("{:?}", ListeningAction::ToggleMute).contains("ToggleMute"));

        // The handle is Sync, so it can be shared and the receiver taken from
        // another thread.
        let overlay = std::sync::Arc::new(ListeningOverlay::spawn().expect("test double spawn"));
        let handle = std::thread::spawn(move || overlay.take_action_receiver().is_some());
        assert!(handle.join().expect("thread joins"));
    }
}
