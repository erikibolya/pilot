//! Non-Windows stub for the structured question card.

#![allow(dead_code)]

use tokio::sync::oneshot;

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the question card (stub on non-Windows).
pub struct ChoicePanel;

impl ChoicePanel {
    pub fn spawn() -> Result<ChoicePanel, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn ask(
        &self,
        _question: &str,
        _options: &[String],
    ) -> Result<oneshot::Receiver<String>, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn submit_answer(&self, _text: &str) {}

    pub fn cancel_current(&self) {}

    pub fn is_active(&self) -> bool {
        false
    }
}
