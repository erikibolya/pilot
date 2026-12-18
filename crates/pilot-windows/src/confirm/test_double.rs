//! Test double for the confirmation bar used only in unit-test builds.
//!
//! Real `tokio::sync::oneshot` channels are used so unit tests exercise the
//! same async decision path as production, but no window, timer or global
//! hotkey is ever created. Tests drive decisions through `simulate`,
//! `cancel` and the zero-timeout path; preview mode records its sample
//! content and never resolves any decision.

use std::sync::Mutex;
use std::time::Duration;

use pilot_protocol::RiskLevel;
use tokio::sync::oneshot;

use super::{clamp_timeout_ms, ConfirmDecision};
use crate::overlay::{
    default_confirm_style, sanitize_overlay_style, OverlayDragSender, OverlayStyle,
};

/// Recorded request metadata visible to unit tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingInfo {
    pub summary: String,
    pub detail: Option<String>,
    pub risk: RiskLevel,
    pub total_ms: u64,
}

/// Recorded sticky preview content visible to unit tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewInfo {
    pub summary: String,
    pub detail: Option<String>,
    pub risk: RiskLevel,
}

struct Inner {
    pending: Option<(oneshot::Sender<ConfirmDecision>, PendingInfo)>,
    preview: Option<PreviewInfo>,
    style: OverlayStyle,
    editor: Option<OverlayDragSender>,
}

/// A handle to the confirmation overlay (test double, no real window).
pub struct ConfirmBar {
    inner: Mutex<Inner>,
}

impl ConfirmBar {
    pub fn spawn() -> Result<ConfirmBar, String> {
        Ok(ConfirmBar {
            inner: Mutex::new(Inner {
                pending: None,
                preview: None,
                style: default_confirm_style(),
                editor: None,
            }),
        })
    }

    /// Register a pending confirmation request. A new `ask` resolves any
    /// previous pending request as `Deny` and clears any preview. A zero
    /// timeout resolves immediately as `Timeout` without becoming pending.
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
        inner.preview = None;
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

    /// Cancel the pending request (resolves as `Deny`) and hide any preview;
    /// no-op when idle.
    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.preview = None;
        if let Some((tx, _)) = inner.pending.take() {
            let _ = tx.send(ConfirmDecision::Deny);
        }
    }

    /// Show a sticky preview of the confirmation card. Never registers a real
    /// request, never resolves a decision and replaces any previous pending
    /// request or preview.
    pub fn show_preview(&self, summary: &str, detail: Option<&str>, risk: RiskLevel) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((old_tx, _)) = inner.pending.take() {
            let _ = old_tx.send(ConfirmDecision::Deny);
        }
        inner.preview = Some(PreviewInfo {
            summary: summary.to_string(),
            detail: detail.map(str::to_string),
            risk,
        });
    }

    /// Set and record the sanitised overlay style (persists across shows).
    pub fn set_style(&self, style: OverlayStyle) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).style =
            sanitize_overlay_style(style);
    }

    /// Enable (or disable) editor drag mode.
    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).editor = sender;
    }

    /// Test hook: resolve the pending request with `decision`. Returns `false`
    /// when nothing is pending (previews never resolve decisions).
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

    /// Test hook: content of the current sticky preview, if any.
    pub(crate) fn preview_info(&self) -> Option<PreviewInfo> {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.preview.clone()
    }

    /// Test hook: true while either a pending request or a preview is shown.
    pub(crate) fn is_visible(&self) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.pending.is_some() || inner.preview.is_some()
    }

    pub(crate) fn style(&self) -> OverlayStyle {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).style
    }

    pub(crate) fn editor_active(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .editor
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{OverlayDrag, OverlayStyle};

    #[test]
    fn test_double_records_preview_style_and_editor() {
        let bar = ConfirmBar::spawn().expect("spawn test double");
        assert_eq!(bar.style(), default_confirm_style());
        assert!(!bar.is_visible());
        assert!(!bar.editor_active());

        // Style is clamped and persists across shows.
        bar.set_style(OverlayStyle {
            x: 2.0,
            y: -1.0,
            scale: 0.0,
            opacity: 5.0,
            accent: Some([1, 2, 3]),
        });
        let clean = bar.style();
        assert_eq!(clean.x, 1.0);
        assert_eq!(clean.y, 0.0);
        assert_eq!(clean.scale, 0.6);
        assert_eq!(clean.opacity, 1.0);
        assert_eq!(clean.accent, Some([1, 2, 3]));

        // Preview records content, has no pending request and never resolves.
        bar.show_preview("Delete file", Some("C:\\tmp\\x"), RiskLevel::High);
        assert!(bar.is_visible());
        assert!(bar.pending_info().is_none());
        let info = bar.preview_info().expect("preview info");
        assert_eq!(info.summary, "Delete file");
        assert_eq!(info.detail.as_deref(), Some("C:\\tmp\\x"));
        assert_eq!(info.risk, RiskLevel::High);
        assert!(!bar.simulate(ConfirmDecision::Allow));
        assert!(!bar.simulate(ConfirmDecision::Deny));
        assert!(bar.is_visible());

        // Editor drag mode is recorded and persists while previewing/asking.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<OverlayDrag>();
        bar.set_editor(Some(tx));
        assert!(bar.editor_active());
        bar.show_preview("Next", None, RiskLevel::Low);
        assert!(bar.editor_active());
        let replaced = bar.preview_info().expect("replaced preview");
        assert_eq!(replaced.summary, "Next");
        assert_eq!(replaced.detail, None);
        assert_eq!(replaced.risk, RiskLevel::Low);
        assert_eq!(bar.style().scale, 0.6);
        bar.set_editor(None);
        assert!(!bar.editor_active());
        drop(rx);

        // cancel() hides the preview.
        bar.cancel();
        assert!(!bar.is_visible());
        assert!(bar.preview_info().is_none());
    }

    #[test]
    fn test_double_ask_and_new_preview_replace_preview() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("tokio runtime");
        let bar = ConfirmBar::spawn().expect("spawn test double");

        // A real ask replaces the preview and registers a pending request.
        bar.show_preview("Preview", None, RiskLevel::Low);
        let rx = bar
            .ask("Real ask", Some("detail"), RiskLevel::Medium, Duration::from_secs(5))
            .expect("ask");
        assert!(bar.preview_info().is_none());
        assert_eq!(bar.pending_info().expect("pending").summary, "Real ask");
        assert!(bar.simulate(ConfirmDecision::Allow));
        assert_eq!(rt.block_on(rx).expect("decision"), ConfirmDecision::Allow);
        assert!(!bar.is_visible());

        // A zero-timeout ask also clears the preview and resolves Timeout.
        bar.show_preview("Preview", None, RiskLevel::Low);
        let rx = bar
            .ask("Instant", None, RiskLevel::Low, Duration::from_millis(0))
            .expect("ask");
        assert_eq!(rt.block_on(rx).expect("decision"), ConfirmDecision::Timeout);
        assert!(bar.preview_info().is_none());
        assert!(!bar.is_visible());

        // A new preview replaces a real pending ask (resolving it as Deny).
        let rx = bar
            .ask("Pending", None, RiskLevel::High, Duration::from_secs(5))
            .expect("ask");
        bar.show_preview("Preview wins", None, RiskLevel::Low);
        assert_eq!(rt.block_on(rx).expect("decision"), ConfirmDecision::Deny);
        assert!(bar.pending_info().is_none());
        assert_eq!(bar.preview_info().expect("preview").summary, "Preview wins");
        assert!(bar.is_visible());
        bar.cancel();
        assert!(!bar.is_visible());
    }
}
