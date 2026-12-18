//! Non-Windows stub for the Esc stop watcher.

#![allow(dead_code)]

/// Watches for two Esc taps within one second (stub on non-Windows).
pub struct StopWatcher {
    _private: (),
}

impl StopWatcher {
    pub fn start() -> Result<StopWatcher, String> {
        Err("Sledovač Esc je dostupný jen na Windows.".to_string())
    }

    pub fn stop_requested(&self) -> bool {
        false
    }

    pub fn reset(&self) {}
}
