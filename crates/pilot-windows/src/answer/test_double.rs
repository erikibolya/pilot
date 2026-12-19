//! Test double for the large answer panel (no window created).

use std::sync::Mutex;
use std::time::Duration;

use super::ANSWER_PANEL_MAX_HEIGHT;
use crate::overlay::{
    default_answer_style, sanitize_overlay_style, OverlayDragSender, OverlayStyle,
};

struct Inner {
    visible: bool,
    text: String,
    preview: bool,
    style: OverlayStyle,
    editor: Option<OverlayDragSender>,
    linger_ms: Option<u64>,
}

/// A handle to the large answer panel (test double, no real window).
pub struct AnswerPanel {
    inner: Mutex<Inner>,
}

impl AnswerPanel {
    pub fn spawn() -> Result<AnswerPanel, String> {
        Ok(AnswerPanel {
            inner: Mutex::new(Inner {
                visible: false,
                text: String::new(),
                preview: false,
                style: default_answer_style(),
                editor: None,
                linger_ms: None,
            }),
        })
    }

    /// Show a long answer; `linger` None = sticky until replaced/hidden.
    pub fn show_text(&self, text: &str, linger: Option<Duration>) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let trimmed = text.trim();
        if trimmed.is_empty() {
            inner.visible = false;
            inner.text.clear();
            inner.preview = false;
            inner.linger_ms = None;
            return;
        }
        inner.visible = true;
        inner.text = trimmed.to_string();
        inner.preview = false;
        inner.linger_ms = linger.map(|d| d.as_millis() as u64);
    }

    /// Show a sticky preview (Appearance drag/editor), never auto-hides.
    pub fn show_preview(&self, text: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let trimmed = text.trim();
        if trimmed.is_empty() {
            inner.visible = false;
            inner.text.clear();
            inner.preview = false;
            return;
        }
        inner.visible = true;
        inner.text = trimmed.to_string();
        inner.preview = true;
        inner.linger_ms = None;
    }

    pub fn hide(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.visible = false;
        inner.text.clear();
        inner.preview = false;
        inner.linger_ms = None;
    }

    pub fn set_style(&self, style: OverlayStyle) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).style =
            sanitize_overlay_style(style);
    }

    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).editor = sender;
    }

    #[allow(dead_code)]
    pub(crate) fn is_visible(&self) -> bool {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).visible
    }

    #[allow(dead_code)]
    pub(crate) fn text(&self) -> String {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).text.clone()
    }

    #[allow(dead_code)]
    pub(crate) fn style(&self) -> OverlayStyle {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).style
    }

    #[allow(dead_code)]
    pub(crate) fn is_preview(&self) -> bool {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).preview
    }

    #[allow(dead_code)]
    pub(crate) fn linger_ms(&self) -> Option<u64> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).linger_ms
    }

    #[allow(dead_code)]
    pub(crate) const MAX_HEIGHT: i32 = ANSWER_PANEL_MAX_HEIGHT;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_double_tracks_long_text_sticky_and_timed_linger() {
        let panel = AnswerPanel::spawn().expect("spawn");
        assert!(!panel.is_visible());
        panel.show_text("Krátký text", None);
        assert!(panel.is_visible());
        assert_eq!(panel.text(), "Krátký text");
        assert_eq!(panel.linger_ms(), None, "None means sticky");
        panel.show_text("Druhý text", Some(Duration::from_secs(15)));
        assert_eq!(panel.linger_ms(), Some(15_000));
        panel.show_preview("Náhled dlouhé odpovědi");
        assert!(panel.is_preview());
        assert_eq!(panel.linger_ms(), None);
        panel.show_text("   ", None);
        assert!(!panel.is_visible());
        panel.show_text("Znovu", None);
        panel.hide();
        assert!(!panel.is_visible());
        assert!(panel.text().is_empty());
    }
}
