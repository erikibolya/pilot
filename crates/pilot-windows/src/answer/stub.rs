//! Non-Windows stub for the large answer panel overlay.

#![allow(dead_code)]

use std::time::Duration;

use crate::overlay::{OverlayDragSender, OverlayStyle};

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the large answer panel (stub on non-Windows).
pub struct AnswerPanel;

impl AnswerPanel {
    pub fn spawn() -> Result<AnswerPanel, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn show_text(&self, _text: &str, _linger: Option<Duration>) {}

    pub fn show_preview(&self, _text: &str) {}

    pub fn hide(&self) {}

    pub fn set_style(&self, _style: OverlayStyle) {}

    pub fn set_editor(&self, _sender: Option<OverlayDragSender>) {}
}
