//! Test double for the listening overlay used only in unit-test builds
//! (`cfg(test)`).
//!
//! Cargo tests must never create desktop windows, so the unit-test build
//! selects this handle instead of the real layered window. Integration builds
//! and the real binary link `listening/win.rs`. The double mirrors the real
//! overlay's visibility/mode/partial state machine and uses a real
//! `tokio::sync::mpsc::unbounded_channel` for user actions, so tests exercise
//! the same receiver path without creating any window.

use std::sync::{Mutex, MutexGuard};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::{
    truncate_partial, ListeningAction, ListeningControl, ListeningMode, ListeningState,
};

struct TestState {
    visible: bool,
    mode: ListeningMode,
    partial: String,
}

/// A handle to the listening overlay (test double, no real window).
pub struct ListeningOverlay {
    actions_tx: UnboundedSender<ListeningAction>,
    actions_rx: Mutex<Option<UnboundedReceiver<ListeningAction>>>,
    state: Mutex<TestState>,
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
            }),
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

    /// Returns the receiver of overlay control actions (only the first call
    /// returns `Some`).
    pub fn take_action_receiver(&self) -> Option<UnboundedReceiver<ListeningAction>> {
        self.lock_rx().take()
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
    /// overlay is visible and the current mode shows controls; returns whether
    /// the click was delivered.
    pub(crate) fn click_control(&self, control: ListeningControl) -> bool {
        let state = self.lock_state();
        if !state.visible || !state.mode.has_controls() {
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
}
