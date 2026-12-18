//! Non-Windows stub for the confirmation bar overlay.

#![allow(dead_code)]

use std::time::Duration;

use pilot_protocol::RiskLevel;
use tokio::sync::oneshot;

use super::ConfirmDecision;

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the confirmation overlay thread (stub on non-Windows).
pub struct ConfirmBar;

impl ConfirmBar {
    pub fn spawn() -> Result<ConfirmBar, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn ask(
        &self,
        _summary: &str,
        _detail: Option<&str>,
        _risk: RiskLevel,
        _timeout: Duration,
    ) -> Result<oneshot::Receiver<ConfirmDecision>, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn cancel(&self) {}
}
