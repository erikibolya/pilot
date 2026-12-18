//! Test double for the chip overlay used only in unit-test builds
//! (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real layered popup. It mirrors the tiny
//! amount of chip state the tests care about (visible text and configured
//! vertical position) behind a mutex so the handle stays `Send + Sync`.

use std::sync::{Mutex, MutexGuard};

use super::ChipPosition;

struct TestState {
    visible: bool,
    text: String,
    position: ChipPosition,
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
            }),
        })
    }

    pub fn show_text(&self, text: &str) {
        let mut state = self.lock_state();
        if text.trim().is_empty() {
            state.visible = false;
            state.text.clear();
        } else {
            state.visible = true;
            state.text = text.trim().to_string();
        }
    }

    pub fn hide(&self) {
        let mut state = self.lock_state();
        state.visible = false;
        state.text.clear();
    }

    pub fn close(self) {}

    /// Set the vertical placement; the default is [`ChipPosition::Bottom`].
    pub fn set_position(&self, position: ChipPosition) {
        self.lock_state().position = position;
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
}

/// Show the chip with `text` for `seconds`, then hide it (test double: no
/// window, no sleep).
pub fn show_chip_blocking(_text: &str, _seconds: f32) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_double_records_position_and_visibility() {
        let chip = Chip::spawn().expect("spawn test double");
        assert_eq!(chip.position(), ChipPosition::Bottom);
        assert!(!chip.is_visible());

        chip.set_position(ChipPosition::Top);
        assert_eq!(chip.position(), ChipPosition::Top);
        chip.set_position(ChipPosition::Bottom);
        assert_eq!(chip.position(), ChipPosition::Bottom);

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
