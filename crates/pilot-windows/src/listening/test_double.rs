//! Test double for the listening overlay used only in unit-test builds
//! (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real layered window. Integration builds
//! and the real binary link `listening/win.rs`. The double mirrors the real
//! overlay's visibility/mode/partial/style/editor state machine and uses a
//! real `tokio::sync::mpsc::unbounded_channel` for user actions, so tests
//! exercise the same receiver path without creating any window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::{
    truncate_partial, ListeningAction, ListeningControl, ListeningMode, ListeningState,
};
use crate::overlay::{
    default_listening_style, sanitize_overlay_style, OverlayDragSender, OverlayStyle,
};

struct TestState {
    visible: bool,
    mode: ListeningMode,
    partial: String,
    style: OverlayStyle,
    editor: Option<OverlayDragSender>,
}

/// A handle to the listening overlay (test double, no real window).
pub struct ListeningOverlay {
    actions_tx: UnboundedSender<ListeningAction>,
    actions_rx: Mutex<Option<UnboundedReceiver<ListeningAction>>>,
    state: Mutex<TestState>,
    muted: AtomicBool,
}

impl ListeningOverlay {
    pub fn spawn() -> Result<ListeningOverlay, String> {
        let (actions_tx, actions_rx) = mpsc::unbounded_channel::<ListeningAction>();
        Ok(ListeningOverlay {
            actions_tx,
            actions_rx: Mutex::new(Some(actions_rx)),
            state: Mutex::new(TestState {
                visible: false,
                mode: ListeningMode::Listening,
                partial: String::new(),
                style: default_listening_style(),
                editor: None,
            }),
            muted: AtomicBool::new(false),
        })
    }

    pub fn show_listening(&self) {
        self.show(ListeningState::Listening.into());
    }

    pub fn show_transcribing(&self) {
        self.show(ListeningState::Transcribing.into());
    }

    pub fn show_thinking(&self) {
        self.show(ListeningState::Thinking.into());
    }

    pub fn show_acting(&self) {
        self.show(ListeningState::Acting.into());
    }

    /// Show the compact paused state; clears the partial caption.
    pub fn show_paused(&self) {
        self.show(ListeningMode::Paused);
    }

    pub fn set_partial(&self, text: &str) {
        let mut state = self.lock_state();
        if state.mode == ListeningMode::Paused {
            // The partial caption stays cleared/hidden while paused.
            state.partial.clear();
        } else {
            state.partial = truncate_partial(text);
        }
    }

    pub fn hide(&self) {
        let mut state = self.lock_state();
        state.visible = false;
        state.partial.clear();
    }

    /// Show or hide the muted state of the microphone control. Thread-safe;
    /// persists across mode changes and hide/show.
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
    }

    /// Returns the receiver of overlay control actions (only the first call
    /// returns `Some`).
    pub fn take_action_receiver(&self) -> Option<UnboundedReceiver<ListeningAction>> {
        self.lock_rx().take()
    }

    /// Set and record the sanitised overlay style (persists across hide/show).
    pub fn set_style(&self, style: OverlayStyle) {
        self.lock_state().style = sanitize_overlay_style(style);
    }

    /// Enable (or disable) editor drag mode.
    pub fn set_editor(&self, sender: Option<OverlayDragSender>) {
        self.lock_state().editor = sender;
    }

    fn show(&self, mode: ListeningMode) {
        let mut state = self.lock_state();
        state.visible = true;
        state.mode = mode;
        if mode == ListeningMode::Paused {
            state.partial.clear();
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, TestState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock_rx(&self) -> MutexGuard<'_, Option<UnboundedReceiver<ListeningAction>>> {
        self.actions_rx.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Test hook: deliver `action` as if a control button had been clicked.
    pub(crate) fn push_action(&self, action: ListeningAction) {
        let _ = self.actions_tx.send(action);
    }

    /// Test hook: simulate clicking `control`. Emits its action only while the
    /// overlay is visible, editor drag mode is not active and the current mode
    /// actually shows that control (Mute and Stop in every mode; TogglePause
    /// only in Listening/Paused); returns whether the click was delivered.
    pub(crate) fn click_control(&self, control: ListeningControl) -> bool {
        let state = self.lock_state();
        if !state.visible || state.editor.is_some() {
            return false;
        }
        if matches!(control, ListeningControl::TogglePause) && !state.mode.has_controls() {
            return false;
        }
        let _ = self.actions_tx.send(control.action());
        true
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.lock_state().visible
    }

    pub(crate) fn mode(&self) -> ListeningMode {
        self.lock_state().mode
    }

    pub(crate) fn partial(&self) -> String {
        self.lock_state().partial.clone()
    }

    pub(crate) fn style(&self) -> OverlayStyle {
        self.lock_state().style
    }

    pub(crate) fn editor_active(&self) -> bool {
        self.lock_state().editor.is_some()
    }

    pub(crate) fn muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::OverlayDrag;

    #[test]
    fn test_double_records_style_with_clamp_and_persists_across_hide_show() {
        let overlay = ListeningOverlay::spawn().expect("test double spawn");
        assert_eq!(overlay.style(), default_listening_style());

        overlay.set_style(OverlayStyle {
            x: -2.0,
            y: 4.0,
            scale: 0.1,
            opacity: 9.0,
            accent: Some([10, 20, 30]),
        });
        let clean = overlay.style();
        assert_eq!(clean.x, 0.0);
        assert_eq!(clean.y, 1.0);
        assert_eq!(clean.scale, 0.6);
        assert_eq!(clean.opacity, 1.0);
        assert_eq!(clean.accent, Some([10, 20, 30]));

        let valid = OverlayStyle {
            x: 0.25,
            y: 0.75,
            scale: 1.3,
            opacity: 0.55,
            accent: Some([200, 100, 50]),
        };
        overlay.set_style(valid);
        overlay.show_listening();
        overlay.hide();
        overlay.show_acting();
        assert_eq!(overlay.style(), valid);
        assert!(overlay.is_visible());
        assert_eq!(overlay.mode(), ListeningMode::Acting);
    }

    #[test]
    fn test_double_editor_mode_disables_controls_and_is_recorded() {
        let overlay = ListeningOverlay::spawn().expect("test double spawn");
        let mut rx = overlay
            .take_action_receiver()
            .expect("first take returns receiver");
        assert!(!overlay.editor_active());

        let (tx, mut drag_rx) = tokio::sync::mpsc::unbounded_channel::<OverlayDrag>();
        overlay.set_editor(Some(tx));
        assert!(overlay.editor_active());
        overlay.show_listening();
        // Button clicks do nothing while editor drag mode is active.
        assert!(!overlay.click_control(ListeningControl::Mute));
        assert!(!overlay.click_control(ListeningControl::Stop));
        assert!(!overlay.click_control(ListeningControl::TogglePause));
        assert!(rx.try_recv().is_err());
        assert!(drag_rx.try_recv().is_err());

        // Editor mode survives hide/show.
        overlay.hide();
        assert!(overlay.editor_active());
        overlay.show_paused();
        assert!(overlay.editor_active());
        assert!(!overlay.click_control(ListeningControl::Stop));
        assert!(!overlay.click_control(ListeningControl::Mute));

        // Leaving editor mode restores normal control clicks.
        overlay.set_editor(None);
        assert!(!overlay.editor_active());
        assert!(overlay.click_control(ListeningControl::Stop));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::Stop));
        assert!(overlay.click_control(ListeningControl::Mute));
        assert_eq!(rx.try_recv().ok(), Some(ListeningAction::ToggleMute));
        drop(drag_rx);
    }

    #[test]
    fn test_double_set_muted_is_thread_safe_and_persists() {
        let overlay = std::sync::Arc::new(ListeningOverlay::spawn().expect("test double spawn"));
        assert!(!overlay.muted());
        overlay.set_muted(true);
        assert!(overlay.muted());

        // Mute state survives mode changes, pause and hide/show.
        overlay.show_listening();
        assert!(overlay.muted());
        overlay.show_thinking();
        assert!(overlay.muted());
        overlay.show_paused();
        assert!(overlay.muted());
        overlay.hide();
        overlay.show_acting();
        assert!(overlay.muted());

        // Thread-safe shared handle.
        let shared = std::sync::Arc::clone(&overlay);
        let handle = std::thread::spawn(move || {
            shared.set_muted(false);
            shared.muted()
        });
        assert!(!handle.join().expect("thread joins"));
        assert!(!overlay.muted());
    }
}
