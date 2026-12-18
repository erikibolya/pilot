//! Non-Windows stub for the chip overlay.

use super::ChipPosition;

const UNAVAILABLE: &str = "Pilot Windows overlay je dostupný jen na Windows";

/// A handle to the speech chip overlay thread (stub on non-Windows).
pub struct Chip {
    _private: (),
}

impl Chip {
    /// Start the overlay thread. On non-Windows this returns an error.
    pub fn spawn() -> Result<Chip, String> {
        Err(UNAVAILABLE.to_string())
    }

    /// Show `text` in the chip. Non-blocking; auto-hides after a moment.
    pub fn show_text(&self, _text: &str) {}

    /// Hide the chip right away.
    pub fn hide(&self) {}

    /// Set the vertical placement; no-op on non-Windows.
    pub fn set_position(&self, _position: ChipPosition) {}

    /// Close the overlay and wait for its thread to exit.
    pub fn close(self) {}
}

/// Show the chip with `text` for `seconds`, then hide it. Blocking helper for
/// `pilot chip "..."`.
pub fn show_chip_blocking(_text: &str, _seconds: f32) -> Result<(), String> {
    Err(UNAVAILABLE.to_string())
}
