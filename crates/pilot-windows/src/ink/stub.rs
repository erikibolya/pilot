//! Non-Windows stub for the guide-ink overlay.

#![allow(dead_code)]

use super::InkItem;

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the guide-ink overlay thread (stub on non-Windows).
pub struct InkOverlay;

impl InkOverlay {
    pub fn spawn() -> Result<InkOverlay, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn draw(&self, _item: InkItem) {}

    pub fn clear(&self) {}
}
