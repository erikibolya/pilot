//! Non-Windows stub for the chip overlay.

use super::ChipPosition;
use crate::overlay::{OverlayDragSender, OverlayStyle};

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

    /// Show `text` with a sticky (`None`) or timed linger policy.
    pub fn show_text_linger(&self, _text: &str, _linger: Option<std::time::Duration>) {}

    /// Hide the chip right away.
    pub fn hide(&self) {}

    /// Set the vertical placement; no-op on non-Windows.
    pub fn set_position(&self, _position: ChipPosition) {}

    /// Set the overlay style; no-op on non-Windows.
    pub fn set_style(&self, _style: OverlayStyle) {}

    /// Show a sticky preview; no-op on non-Windows.
    pub fn show_preview(&self, _text: &str) {}

    /// Enable or disable editor drag mode; no-op on non-Windows.
    pub fn set_editor(&self, _sender: Option<OverlayDragSender>) {}

    /// Close the overlay and wait for its thread to exit.
    pub fn close(self) {}
}

/// Show the chip with `text` for `seconds`, then hide it. Blocking helper for
/// `pilot chip "..."`.
pub fn show_chip_blocking(_text: &str, _seconds: f32) -> Result<(), String> {
    Err(UNAVAILABLE.to_string())
}
