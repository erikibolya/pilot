//! Non-Windows stub for the listening overlay.

#![allow(dead_code)]

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the listening overlay thread (stub on non-Windows).
pub struct ListeningOverlay;

impl ListeningOverlay {
    pub fn spawn() -> Result<ListeningOverlay, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn show_listening(&self) {}

    pub fn show_transcribing(&self) {}

    pub fn show_thinking(&self) {}

    pub fn show_acting(&self) {}

    pub fn set_partial(&self, _text: &str) {}

    pub fn hide(&self) {}
}
