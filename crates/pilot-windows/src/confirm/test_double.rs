//! Test double for the confirmation bar used only in unit-test builds.
//!
//! Real `tokio::sync::oneshot` channels are used so unit tests exercise the
//! same async decision path as production, but no window, timer or global
//! hotkey is ever created. Tests drive decisions through `simulate`,
//! `cancel` and the zero-timeout path.

use std::sync::Mutex;
use std::time::Duration;

use pilot_protocol::RiskLevel;
use tokio::sync::oneshot;

use super::{clamp_timeout_ms, ConfirmDecision};

/// Recorded request metadata visible to unit tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingInfo {
    pub summary: String,
    pub detail: Option<String>,
    pub risk: RiskLevel,
    pub total_ms: u64,
}

struct Inner {
    pending: Option<(oneshot::Sender<ConfirmDecision>, PendingInfo)>,
}

/// A handle to the confirmation overlay (test double, no real window).
pub struct ConfirmBar {
    inner: Mutex<Inner>,
}

impl ConfirmBar {
    pub fn spawn() -> Result<ConfirmBar, String> {
        Ok(ConfirmBar {
            inner: Mutex::new(Inner { pending: None }),
        })
    }

    /// Register a pending confirmation request. A new `ask` resolves any
    /// previous pending request as `Deny`. A zero timeout resolves immediately
    /// as `Timeout` without becoming pending.
    pub fn ask(
        &self,
        summary: &str,
        detail: Option<&str>,
        risk: RiskLevel,
        timeout: Duration,
    ) -> Result<oneshot::Receiver<ConfirmDecision>, String> {
        let total_ms = clamp_timeout_ms(timeout);
        let (tx, rx) = oneshot::channel();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((old_tx, _)) = inner.pending.take() {
            let _ = old_tx.send(ConfirmDecision::Deny);
        }
        if total_ms == 0 {
            let _ = tx.send(ConfirmDecision::Timeout);
            return Ok(rx);
        }
        inner.pending = Some((
            tx,
            PendingInfo {
                summary: summary.to_string(),
                detail: detail.map(str::to_string),
                risk,
                total_ms,
            },
        ));
        Ok(rx)
    }

    /// Cancel the pending request (resolves as `Deny`); no-op when idle.
    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((tx, _)) = inner.pending.take() {
            let _ = tx.send(ConfirmDecision::Deny);
        }
    }

    /// Test hook: resolve the pending request with `decision`. Returns `false`
    /// when nothing is pending.
    pub(crate) fn simulate(&self, decision: ConfirmDecision) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        match inner.pending.take() {
            Some((tx, _)) => {
                let _ = tx.send(decision);
                true
            }
            None => false,
        }
    }

    /// Test hook: metadata of the currently pending request.
    pub(crate) fn pending_info(&self) -> Option<PendingInfo> {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.pending.as_ref().map(|(_, info)| info.clone())
    }
}
