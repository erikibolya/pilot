//! Non-Windows stub for the control frame overlay.

#![allow(dead_code)]

use super::ControlFrameState;
use crate::overlay::ControlFrameStyle;

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the control frame overlay thread (stub on non-Windows).
pub struct ControlFrame;

impl ControlFrame {
    pub fn spawn() -> Result<ControlFrame, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn show(&self, _state: ControlFrameState) {}

    pub fn hide(&self) {}

    /// Set the opacity multiplier; no-op on non-Windows.
    pub fn set_opacity(&self, _opacity: f32) {}

    /// Set the frame style (colour override + thickness); no-op on non-Windows.
    pub fn set_style(&self, _style: ControlFrameStyle) {}
}
