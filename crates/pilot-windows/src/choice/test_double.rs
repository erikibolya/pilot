//! Test double for the structured question card (no windows created).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tokio::sync::oneshot;

use super::resolve_choice_answer;

struct Inner {
    pending: Option<oneshot::Sender<String>>,
    question: String,
    options: Vec<String>,
}

/// A handle to the question card (test double, no real window).
pub struct ChoicePanel {
    inner: Mutex<Inner>,
    active: AtomicBool,
}

impl ChoicePanel {
    pub fn spawn() -> Result<ChoicePanel, String> {
        Ok(ChoicePanel {
            inner: Mutex::new(Inner {
                pending: None,
                question: String::new(),
                options: Vec::new(),
            }),
            active: AtomicBool::new(false),
        })
    }

    pub fn ask(
        &self,
        question: &str,
        options: &[String],
    ) -> Result<oneshot::Receiver<String>, String> {
        if options.len() < 2 || options.len() > 6 {
            return Err("otázka potřebuje 2 až 6 možností".to_string());
        }
        let (tx, rx) = oneshot::channel();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.pending = Some(tx);
        inner.question = question.to_string();
        inner.options = options.to_vec();
        self.active.store(true, Ordering::SeqCst);
        Ok(rx)
    }

    /// Voice/custom answer path (same normalisation as a click).
    pub fn submit_answer(&self, text: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(tx) = inner.pending.take() else {
            return;
        };
        let answer = resolve_choice_answer(&inner.options, text);
        self.active.store(false, Ordering::SeqCst);
        inner.question.clear();
        inner.options.clear();
        let _ = tx.send(answer);
    }

    pub fn cancel_current(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.pending.take();
        inner.question.clear();
        inner.options.clear();
        self.active.store(false, Ordering::SeqCst);
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    #[allow(dead_code)]
    pub(crate) fn question(&self) -> String {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).question.clone()
    }

    #[allow(dead_code)]
    pub(crate) fn options(&self) -> Vec<String> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).options.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_double_resolves_click_and_voice_answer() {
        let panel = ChoicePanel::spawn().expect("spawn");
        assert!(!panel.is_active());
        let options = vec!["Dokumenty".to_string(), "Plocha".to_string()];
        let rx = panel.ask("Kam uložit?", &options).expect("ask");
        assert!(panel.is_active());
        assert_eq!(panel.question(), "Kam uložit?");
        assert_eq!(panel.options(), options);
        panel.submit_answer("bé");
        assert_eq!(rx.await.expect("answer"), "Plocha");
        assert!(!panel.is_active());
        panel.submit_answer("A");
        assert!(!panel.is_active(), "late answer ignored");

        let rx = panel.ask("Pokračovat?", &options).expect("ask2");
        panel.cancel_current();
        assert!(rx.await.is_err());
        assert!(!panel.is_active());
    }
}
