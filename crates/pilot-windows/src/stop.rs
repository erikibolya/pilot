//! Emergency stop watcher: pressing Esc twice within one second.

#![cfg_attr(not(windows), allow(dead_code))]
//!
//! On Windows [`StopWatcher`] installs a low-level keyboard hook
//! (`WH_KEYBOARD_LL`) on its own message-loop thread and never swallows input
//! (the hook always chains to `CallNextHookEx`). It is not started
//! automatically by `WindowsExecutor`; callers start it explicitly so tests
//! and short-lived commands never install global hooks.
//!
//! Note: a low-level keyboard hook does not observe input while an elevated
//! (Administrator) window has focus unless Pilot itself runs elevated, so Esc
//! twice may not work over elevated windows. The watcher also ignores
//! synthetic events injected by Pilot itself (tagged `dwExtraInfo`) and other
//! injected events (`LLKHF_INJECTED`), so Pilot's own `press esc` cannot stop
//! a task accidentally.

/// Maximum delay between the two Esc taps (down to down).
pub const ESC_DOUBLE_TAP_MS: u64 = 1000;

/// Pure state machine for "Esc down, release, Esc down within one second".
///
/// Auto-repeat downs while Esc stays held are ignored because a release is
/// required before the second tap counts. The same tracker logic is used by
/// the Windows hook and by unit tests (with synthetic timestamps).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EscTracker {
    esc_down: bool,
    last_down_ms: Option<u64>,
    stop: bool,
}

impl EscTracker {
    /// Register an Esc press at `now_ms` (monotonic milliseconds).
    pub fn key_down(&mut self, now_ms: u64) {
        if self.esc_down {
            return;
        }
        self.esc_down = true;
        if let Some(previous) = self.last_down_ms {
            if now_ms.saturating_sub(previous) <= ESC_DOUBLE_TAP_MS {
                self.stop = true;
            }
        }
        self.last_down_ms = Some(now_ms);
    }

    /// Register an Esc release.
    pub fn key_up(&mut self) {
        self.esc_down = false;
    }

    pub fn stop_requested(&self) -> bool {
        self.stop
    }

    /// Clear the stop request and forget the previous tap.
    pub fn reset(&mut self) {
        *self = EscTracker::default();
    }
}

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::StopWatcher;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::StopWatcher;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_taps_within_one_second_request_stop() {
        let mut tracker = EscTracker::default();
        tracker.key_down(100);
        tracker.key_up();
        assert!(!tracker.stop_requested());
        tracker.key_down(1000); // exactly 900 ms later
        assert!(tracker.stop_requested());

        // Exactly at the 1000 ms boundary still counts.
        let mut tracker = EscTracker::default();
        tracker.key_down(500);
        tracker.key_up();
        tracker.key_down(1500);
        assert!(tracker.stop_requested());
    }

    #[test]
    fn slow_taps_and_single_tap_do_not_stop() {
        let mut tracker = EscTracker::default();
        tracker.key_down(0);
        tracker.key_up();
        tracker.key_down(1001);
        assert!(!tracker.stop_requested());
        // The second tap becomes the new reference for a third tap.
        tracker.key_up();
        tracker.key_down(2000);
        assert!(tracker.stop_requested());

        let mut single = EscTracker::default();
        single.key_down(50);
        assert!(!single.stop_requested());
        single.key_up();
        assert!(!single.stop_requested());
    }

    #[test]
    fn holding_esc_with_auto_repeat_does_not_count_as_two_taps() {
        let mut tracker = EscTracker::default();
        tracker.key_down(0);
        // Auto-repeat downs without a release are ignored.
        for t in [50, 100, 150, 200] {
            tracker.key_down(t);
        }
        assert!(!tracker.stop_requested());
        // A real release + second tap does trigger.
        tracker.key_up();
        tracker.key_down(300);
        assert!(tracker.stop_requested());
    }

    #[test]
    fn reset_clears_stop_and_previous_tap() {
        let mut tracker = EscTracker::default();
        tracker.key_down(0);
        tracker.key_up();
        tracker.key_down(100);
        assert!(tracker.stop_requested());
        tracker.key_up();
        tracker.reset();
        assert!(!tracker.stop_requested());
        // Next tap alone is not a double tap even though it is soon after reset.
        tracker.key_down(200);
        assert!(!tracker.stop_requested());
        tracker.key_up();
        tracker.key_down(900);
        assert!(tracker.stop_requested());
    }
}
