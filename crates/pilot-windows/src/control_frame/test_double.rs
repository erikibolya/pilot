//! No-op control frame used only in unit-test builds (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real full-screen layered window. It
//! records the configured opacity and style behind mutexes so the handle stays
//! `Send + Sync` and tests can assert the persisted values.

use std::sync::{Mutex, MutexGuard};

use super::{clamp_frame_opacity, ControlFrameState, FRAME_OPACITY_DEFAULT};
use crate::overlay::{sanitize_control_frame_style, ControlFrameStyle};

/// A handle to the control frame overlay thread (test double, no real window).
pub struct ControlFrame {
    opacity: Mutex<f32>,
    style: Mutex<ControlFrameStyle>,
}

impl ControlFrame {
    pub fn spawn() -> Result<ControlFrame, String> {
        Ok(ControlFrame {
            opacity: Mutex::new(FRAME_OPACITY_DEFAULT),
            style: Mutex::new(ControlFrameStyle::default()),
        })
    }

    pub fn show(&self, _state: ControlFrameState) {}

    pub fn hide(&self) {}

    /// Record the opacity multiplier, clamped to `0.2..=1.0`.
    pub fn set_opacity(&self, opacity: f32) {
        *self.lock_opacity() = clamp_frame_opacity(opacity);
    }

    /// Record the sanitised frame style (colour override + thickness).
    pub fn set_style(&self, style: ControlFrameStyle) {
        *self.lock_style() = sanitize_control_frame_style(style);
    }

    fn lock_opacity(&self) -> MutexGuard<'_, f32> {
        self.opacity.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock_style(&self) -> MutexGuard<'_, ControlFrameStyle> {
        self.style.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn opacity(&self) -> f32 {
        *self.lock_opacity()
    }

    #[cfg(test)]
    pub(crate) fn style(&self) -> ControlFrameStyle {
        *self.lock_style()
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
    fn test_double_records_style_with_clamp_and_persists_across_hide_show() {
        let frame = ControlFrame::spawn().expect("spawn test double");
        assert_eq!(frame.style(), ControlFrameStyle::default());
        assert_eq!(frame.style().color, None);
        assert_eq!(frame.style().thickness, 1.0);

        frame.set_style(ControlFrameStyle {
            color: Some([9, 8, 7]),
            thickness: 9.0,
        });
        assert_eq!(frame.style().color, Some([9, 8, 7]));
        assert_eq!(frame.style().thickness, 2.0);

        frame.set_style(ControlFrameStyle {
            color: None,
            thickness: 0.1,
        });
        assert_eq!(frame.style().color, None);
        assert_eq!(frame.style().thickness, 0.5);

        let valid = ControlFrameStyle {
            color: Some([10, 200, 30]),
            thickness: 1.5,
        };
        frame.set_style(valid);
        frame.show(ControlFrameState::Acting);
        frame.hide();
        frame.show(ControlFrameState::Guide);
        assert_eq!(frame.style(), valid);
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
