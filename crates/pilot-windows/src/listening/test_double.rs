//! No-op listening overlay used only in unit-test builds (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real layered window. Integration builds
//! and the real binary link `listening/win.rs`.

/// A handle to the listening overlay thread (no-op test double).
pub struct ListeningOverlay;

impl ListeningOverlay {
    pub fn spawn() -> Result<ListeningOverlay, String> {
        Ok(ListeningOverlay)
    }

    pub fn show_listening(&self) {}

    pub fn show_transcribing(&self) {}

    pub fn show_thinking(&self) {}

    pub fn show_acting(&self) {}

    pub fn set_partial(&self, _text: &str) {}

    pub fn hide(&self) {}
}
