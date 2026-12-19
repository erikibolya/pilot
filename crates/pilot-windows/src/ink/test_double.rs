//! No-op ink overlay used only in unit-test builds (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so `WindowsExecutor`'s ink
//! path gets this handle instead of the real layered window. Integration
//! builds and the real binary link the actual overlay in `ink/win.rs`.

use super::InkItem;

/// A handle to the guide-ink overlay thread (no-op test double).
pub struct InkOverlay;

impl InkOverlay {
    pub fn spawn() -> Result<InkOverlay, String> {
        Ok(InkOverlay)
    }

    pub fn draw(&self, _item: InkItem) {}

    pub fn clear(&self) {}
}
