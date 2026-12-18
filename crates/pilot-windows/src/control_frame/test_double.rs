//! No-op control frame used only in unit-test builds (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real full-screen layered window. It
//! records the configured opacity behind a mutex so the handle stays
//! `Send + Sync` and tests can assert the persisted value.

use std::sync::{Mutex, MutexGuard};

use super::{clamp_frame_opacity, ControlFrameState, FRAME_OPACITY_DEFAULT};

/// A handle to the control frame overlay thread (test double, no real window).
pub struct ControlFrame {
    opacity: Mutex<f32>,
}

impl ControlFrame {
    pub fn spawn() -> Result<ControlFrame, String> {
        Ok(ControlFrame {
            opacity: Mutex::new(FRAME_OPACITY_DEFAULT),
        })
    }

    pub fn show(&self, _state: ControlFrameState) {}

    pub fn hide(&self) {}

    /// Record the opacity multiplier, clamped to `0.2..=1.0`.
    pub fn set_opacity(&self, opacity: f32) {
        *self.lock_opacity() = clamp_frame_opacity(opacity);
    }

    fn lock_opacity(&self) -> MutexGuard<'_, f32> {
        self.opacity.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn opacity(&self) -> f32 {
        *self.lock_opacity()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FRAME_OPACITY_MAX, FRAME_OPACITY_MIN};
    use super::*;

    #[test]
    fn test_double_records_opacity_with_default_and_clamp() {
        let frame = ControlFrame::spawn().expect("spawn test double");
        assert!((frame.opacity() - FRAME_OPACITY_DEFAULT).abs() < 1e-6);
        frame.show(ControlFrameState::Acting);
        frame.set_opacity(0.5);
        assert!((frame.opacity() - 0.5).abs() < 1e-6);
        frame.set_opacity(0.05);
        assert!((frame.opacity() - FRAME_OPACITY_MIN).abs() < 1e-6);
        frame.set_opacity(2.0);
        assert!((frame.opacity() - FRAME_OPACITY_MAX).abs() < 1e-6);
        frame.set_opacity(f32::NAN);
        assert!((frame.opacity() - FRAME_OPACITY_DEFAULT).abs() < 1e-6);
        frame.hide();
        // The value is kept across hide/show.
        assert!((frame.opacity() - FRAME_OPACITY_DEFAULT).abs() < 1e-6);
        frame.show(ControlFrameState::Guide);
        frame.set_opacity(0.7);
        frame.hide();
        frame.show(ControlFrameState::WaitingConfirmation);
        assert!((frame.opacity() - 0.7).abs() < 1e-6);
    }

    #[test]
    fn test_double_handle_is_send_sync_and_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ControlFrame>();
        let frame = std::sync::Arc::new(ControlFrame::spawn().expect("spawn test double"));
        let handle = std::thread::spawn(move || {
            frame.set_opacity(0.4);
            frame.opacity()
        });
        let value = handle.join().expect("thread joins");
        assert!((value - 0.4).abs() < 1e-6);
    }
}
