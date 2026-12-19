//! Non-Windows stub for the listening overlay.

#![allow(dead_code)]

use tokio::sync::mpsc::UnboundedReceiver;

use super::ListeningAction;
use crate::overlay::{OverlayDragSender, OverlayStyle};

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

    /// Show the compact paused state (no-op; the overlay is unavailable).
    pub fn show_paused(&self) {}

    pub fn set_partial(&self, _text: &str) {}

    pub fn hide(&self) {}

    /// Show or hide the muted state; no-op on non-Windows.
    pub fn set_muted(&self, _muted: bool) {}

    /// Returns a receiver of overlay control actions; always `None` here
    /// because the overlay cannot be spawned off Windows.
    pub fn take_action_receiver(&self) -> Option<UnboundedReceiver<ListeningAction>> {
        None
    }

    /// Set the overlay style; no-op on non-Windows.
    pub fn set_style(&self, _style: OverlayStyle) {}

    /// Enable or disable editor drag mode; no-op on non-Windows.
    pub fn set_editor(&self, _sender: Option<OverlayDragSender>) {}
}
