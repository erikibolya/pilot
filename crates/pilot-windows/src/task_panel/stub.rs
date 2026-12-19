//! Non-Windows stub for the paused-task panel overlay.

#![allow(dead_code)]

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// A handle to the paused-task panel (stub on non-Windows).
pub struct TaskPanel;

impl TaskPanel {
    pub fn spawn() -> Result<TaskPanel, String> {
        Err(UNAVAILABLE.to_string())
    }

    pub fn show(&self, _task: &str) {}

    pub fn hide(&self) {}
}
