//! Test double for the chip overlay used only in unit-test builds
//! (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real layered popup. It mirrors the tiny
//! amount of chip state the tests care about (visible text, preview mode,
//! configured vertical position, style and editor drag sender) behind a mutex
//! so the handle stays `Send + Sync`.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use super::{chip_style_for_position, ChipPosition};
use crate::overlay::{
    default_chip_style, sanitize_overlay_style, OverlayDragSender, OverlayStyle,
};

struct TestState {
    visible: bool,
    text: String,
    position: ChipPosition,
    style: OverlayStyle,
    preview: bool,
    editor: Option<OverlayDragSender>,
    linger_ms: Option<Option<u64>>,
}

/// A handle to the speech chip overlay (test double, no real window).
pub struct Chip {
    state: Mutex<TestState>,
}

impl Chip {
    pub fn spawn() -> Result<Chip, String> {
        Ok(Chip {
            state: Mutex::new(TestState {
                visible: false,
                text: String::new(),
                position: ChipPosition::Bottom,
                style: default_chip_style(),
                preview: false,
                editor: None,
                linger_ms: None,
            }),
        })
    }

    pub fn show_text(&self, text: &str) {
        let mut state = self.lock_state();
        state.preview = false;
        state.linger_ms = None;
        if text.trim().is_empty() {
            state.visible = false;
            state.text.clear();
        } else {
            state.visible = true;
            state.text = text.trim().to_string();
        }
    }

    /// Show `text` with `linger` None = sticky or Some(duration) auto-hide.
    pub fn show_text_linger(&self, text: &str, linger: Option<Duration>) {
        let mut state = self.lock_state();
        state.preview = false;
        if text.trim().is_empty() {
            state.visible = false;
            state.text.clear();
            state.linger_ms = None;
        } else {
            state.visible = true;
            state.text = text.trim().to_string();
            state.linger_ms = Some(linger.map(|d| d.as_millis() as u64));
        }
    }

    /// Sticky preview: shows `text` without any auto-hide mode; empty text
    /// hides the chip.
    pub fn show_preview(&self, text: &str) {
        let mut state = self.lock_state();
        if text.trim().is_empty() {
            state.visible = false;
            state.text.clear();
            state.preview = false;
        } else {
            state.visible = true;
            state.text = text.trim().to_string();
            state.preview = true;
        }
    }

    pub fn hide(&self) {
        let mut state = self.lock_state();
        state.visible = false;
        state.text.clear();
        state.preview = false;
    }

    pub fn close(self) {}

    /// Set the vertical placement; the default is [`ChipPosition::Bottom`].
    pub fn set_position(&self, position: ChipPosition) {
        let mut state = self.lock_state();
        state.position = position;
        state.style = sanitize_overlay_style(chip_style_for_position(position));
    }

    /// Set and record the sanitised overlay style (persists across hide/show).
    pub fn set_style(&self, style: OverlayStyle) {
        self.lock_state().style = sanitize_overlay_style(style);
    }

    /// Enable (or disable) editor drag mode.
    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        self.lock_state().editor = sender;
    }

    fn lock_state(&self) -> MutexGuard<'_, TestState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn position(&self) -> ChipPosition {
        self.lock_state().position
    }

    #[cfg(test)]
    pub(crate) fn is_visible(&self) -> bool {
        self.lock_state().visible
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        self.lock_state().text.clone()
    }

    #[cfg(test)]
    pub(crate) fn style(&self) -> OverlayStyle {
        self.lock_state().style
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn linger_ms(&self) -> Option<Option<u64>> {
        self.lock_state().linger_ms
    }

    #[cfg(test)]
    pub(crate) fn is_preview(&self) -> bool {
        self.lock_state().preview
    }

    #[cfg(test)]
    pub(crate) fn editor_active(&self) -> bool {
        self.lock_state().editor.is_some()
    }
}

/// Show the chip with `text` for `seconds`, then hide it (test double: no
/// window, no sleep).
pub fn show_chip_blocking(_text: &str, _seconds: f32) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::OverlayDrag;

    #[test]
    fn test_double_records_position_and_visibility() {
        let chip = Chip::spawn().expect("spawn test double");
        assert_eq!(chip.position(), ChipPosition::Bottom);
        assert_eq!(chip.style(), default_chip_style());
        assert!(!chip.is_visible());

        chip.set_position(ChipPosition::Top);
        assert_eq!(chip.position(), ChipPosition::Top);
        assert_eq!(chip.style().y, 0.15);
        chip.set_position(ChipPosition::Bottom);
        assert_eq!(chip.position(), ChipPosition::Bottom);
        assert_eq!(chip.style(), default_chip_style());

        // Changing position does not affect visibility or text.
        chip.set_position(ChipPosition::Top);
        chip.show_text("  Ahoj  ");
        assert!(chip.is_visible());
        assert_eq!(chip.text(), "Ahoj");
        assert_eq!(chip.position(), ChipPosition::Top);
        chip.hide();
        assert!(!chip.is_visible());
        assert_eq!(chip.text(), "");
        assert_eq!(chip.position(), ChipPosition::Top);
        // Position is kept across hide/show, like the real overlay.
        chip.show_text("Znovu");
        assert_eq!(chip.position(), ChipPosition::Top);
        chip.close();
    }

    #[test]
    fn test_double_records_style_with_clamp_and_persists_across_hide_show() {
        let chip = Chip::spawn().expect("spawn test double");
        assert_eq!(chip.style(), default_chip_style());

        let requested = OverlayStyle {
            x: 2.0,
            y: -1.0,
            scale: 9.0,
            opacity: 0.0,
            accent: Some([10, 20, 30]),
        };
        chip.set_style(requested);
        let clean = chip.style();
        assert_eq!(clean.x, 1.0);
        assert_eq!(clean.y, 0.0);
        assert_eq!(clean.scale, 1.6);
        assert_eq!(clean.opacity, 0.35);
        assert_eq!(clean.accent, Some([10, 20, 30]));

        let valid = OverlayStyle {
            x: 0.3,
            y: 0.4,
            scale: 1.2,
            opacity: 0.8,
            accent: Some([1, 2, 3]),
        };
        chip.set_style(valid);
        chip.show_text("Ahoj");
        chip.hide();
        chip.show_text("Znovu");
        assert_eq!(chip.style(), valid);
        // Changing style does not alter the visible text.
        chip.set_style(OverlayStyle {
            opacity: 0.5,
            ..valid
        });
        assert!(chip.is_visible());
        assert_eq!(chip.text(), "Znovu");
        assert_eq!(chip.style().opacity, 0.5);
    }

    #[test]
    fn test_double_preview_is_sticky_until_hidden_or_show_text() {
        let chip = Chip::spawn().expect("spawn test double");
        chip.show_preview("  Náhled  ");
        assert!(chip.is_visible());
        assert_eq!(chip.text(), "Náhled");
        assert!(chip.is_preview());

        // Style changes keep the preview visible.
        let style = OverlayStyle {
            x: 0.25,
            y: 0.5,
            accent: Some([255, 0, 0]),
            ..default_chip_style()
        };
        chip.set_style(style);
        assert!(chip.is_visible());
        assert_eq!(chip.text(), "Náhled");
        assert!(chip.is_preview());
        assert_eq!(chip.style(), style);

        // show_text exits preview mode.
        chip.show_text("Normal");
        assert!(chip.is_visible());
        assert_eq!(chip.text(), "Normal");
        assert!(!chip.is_preview());

        // hide clears preview mode and text.
        chip.show_preview("Preview again");
        assert!(chip.is_preview());
        chip.hide();
        assert!(!chip.is_visible());
        assert!(!chip.is_preview());
        assert_eq!(chip.text(), "");

        // Empty preview hides the chip and clears preview mode.
        chip.show_preview("Something");
        chip.show_preview("   ");
        assert!(!chip.is_visible());
        assert!(!chip.is_preview());
        assert_eq!(chip.text(), "");
    }

    #[test]
    fn test_double_records_editor_sender() {
        let chip = Chip::spawn().expect("spawn test double");
        assert!(!chip.editor_active());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<OverlayDrag>();
        chip.set_editor(Some(tx));
        assert!(chip.editor_active());
        // The recorded sender is the active one; the handle is still usable.
        assert!(rx.try_recv().is_err());
        chip.show_preview("Editor");
        assert!(chip.editor_active());
        chip.hide();
        assert!(chip.editor_active());
        chip.set_editor(None);
        assert!(!chip.editor_active());
        drop(rx);
    }

    #[test]
    fn test_double_handle_is_send_sync_and_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Chip>();
        let chip = std::sync::Arc::new(Chip::spawn().expect("spawn test double"));
        let handle = std::thread::spawn(move || {
            chip.set_position(ChipPosition::Top);
            chip.position()
        });
        assert_eq!(handle.join().expect("thread joins"), ChipPosition::Top);
    }
}
