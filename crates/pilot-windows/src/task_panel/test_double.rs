//! Test double for the paused-task panel used only in unit-test builds.
//!
//! Records the currently shown task label without creating any window so the
//! overlay state machine can be exercised in `cargo test`.

use std::sync::Mutex;

struct Inner {
    visible: bool,
    task: Option<String>,
}

/// A handle to the paused-task panel (test double, no real window).
pub struct TaskPanel {
    inner: Mutex<Inner>,
}

impl TaskPanel {
    pub fn spawn() -> Result<TaskPanel, String> {
        Ok(TaskPanel {
            inner: Mutex::new(Inner {
                visible: false,
                task: None,
            }),
        })
    }

    /// Show the panel naming `task`; replaces any previous text.
    pub fn show(&self, task: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.visible = true;
        inner.task = Some(task.to_string());
    }

    /// Hide the paused-task panel.
    pub fn hide(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.visible = false;
        inner.task = None;
    }

    /// Test hook: whether the panel is currently visible.
    #[allow(dead_code)]
    pub(crate) fn is_visible(&self) -> bool {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).visible
    }

    /// Test hook: the task label currently displayed, if any.
    #[allow(dead_code)]
    pub(crate) fn shown_task(&self) -> Option<String> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).task.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_double_tracks_shown_task_and_visibility() {
        let panel = TaskPanel::spawn().expect("spawn");
        assert!(!panel.is_visible());
        assert_eq!(panel.shown_task(), None);
        panel.show("Objednej jízdenku do Brna");
        assert!(panel.is_visible());
        assert_eq!(panel.shown_task().as_deref(), Some("Objednej jízdenku do Brna"));
        panel.show("Pošli fakturu");
        assert_eq!(panel.shown_task().as_deref(), Some("Pošli fakturu"));
        panel.hide();
        assert!(!panel.is_visible());
        assert_eq!(panel.shown_task(), None);
    }
}
