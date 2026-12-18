//! No-op control frame used only in unit-test builds (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real full-screen layered window.

use super::ControlFrameState;

/// A handle to the control frame overlay thread (no-op test double).
pub struct ControlFrame;

impl ControlFrame {
    pub fn spawn() -> Result<ControlFrame, String> {
        Ok(ControlFrame)
    }

    pub fn show(&self, _state: ControlFrameState) {}

    pub fn hide(&self) {}
}
