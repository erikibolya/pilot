//! Pilot Windows backend: big on-screen text chip, desktop executor.
//!
//! Contract used by `pilot-cli`:
//!   - `Chip::spawn() -> Result<Chip, String>`, `Chip::show_text(&self, text)`
//!   - `show_chip_blocking(text, seconds) -> Result<(), String>`
//!   - `WindowsExecutor::new(mode, private_app) -> Result<Self, String>` + `pilot_client::Executor`
//!   - `WindowsExecutor::release_all(&mut self)`
//!   - `StopWatcher::start() -> Result<StopWatcher, String>`,
//!     `stop_requested(&self) -> bool`, `reset(&self)`
//!   - `windows_available() -> bool`
//!
//! `WindowsExecutor` enforces the client modes itself:
//!   - `DryRun`: echoes `[dry-run] <line>` and never touches the desktop.
//!   - `Guide`: refuses acting commands; draws ink commands on the
//!     click-through overlay.
//!   - `Background`: acts only on numbered `#N` elements through Windows UI
//!     Automation (snapshot, press, focus, targeted type); raw coordinate/key
//!     commands are refused with a message pointing to `--mode drive`.
//!   - `Drive`: real mouse/keyboard input via `SendInput`, `Open` via
//!     `ShellExecuteW`, `#N` element commands through UI Automation and ink
//!     commands on the overlay.
//!   - Password fields are never operated on, in any mode.
//!   - Held keys/buttons (`hold`, `hold mouse`) are released by `release_all`
//!     and when the executor drops.
//!
//! On non-Windows targets the same public API exists but every fallible entry
//! point returns a clear error and `windows_available()` is `false`.

mod display;
mod foreground;
mod helpers;

mod answer;
mod chip;
mod choice;
mod confirm;
mod control_frame;
mod executor;
mod ink;
mod listening;
mod overlay;
#[cfg(windows)]
mod render;
mod stop;
mod task_panel;

pub use answer::AnswerPanel;
pub use chip::{show_chip_blocking, Chip, ChipPosition};
pub use choice::ChoicePanel;
pub use confirm::{ConfirmBar, ConfirmDecision};
pub use control_frame::{ControlFrame, ControlFrameState};
pub use display::ensure_dpi_awareness;
pub use executor::WindowsExecutor;
pub use foreground::foreground_app_name;
pub use listening::{ListeningAction, ListeningOverlay};
pub use overlay::{
    default_answer_style, default_chip_style, default_confirm_style, default_listening_style,
    sanitize_control_frame_style, sanitize_overlay_style, ControlFrameStyle, OverlayDrag,
    OverlayDragSender, OverlayStyle, OverlayTarget,
};
pub use stop::StopWatcher;
pub use task_panel::TaskPanel;

/// True on a real Windows build.
pub fn windows_available() -> bool {
    cfg!(windows)
}

// The CLI stores the chip in a `Presenter` (which requires `Send`), passes the
// executor into client sessions and shares the overlays across threads; keep
// those bounds checked at compile time. `Chip` and `ControlFrame` expose
// thread-safe config setters, so they are `Sync` as well.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Chip>();
    assert_send::<WindowsExecutor>();
    assert_send_sync::<StopWatcher>();
    assert_send_sync::<ListeningOverlay>();
    assert_send_sync::<AnswerPanel>();
    assert_send_sync::<ChoicePanel>();
    assert_send_sync::<ControlFrame>();
    assert_send_sync::<ConfirmBar>();
    assert_send_sync::<TaskPanel>();
    assert_send_sync::<ChipPosition>();
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_available_matches_target() {
        assert_eq!(windows_available(), cfg!(windows));
    }

    #[cfg(windows)]
    #[test]
    fn executor_constructor_succeeds_on_windows() {
        use pilot_client::Executor;
        use pilot_protocol::Mode;
        let executor = WindowsExecutor::new(Mode::Drive, None).expect("windows executor");
        assert_eq!(executor.mode(), Mode::Drive);
    }

    #[cfg(not(windows))]
    #[test]
    fn stubs_return_errors_elsewhere() {
        use pilot_protocol::Mode;
        assert!(Chip::spawn().is_err());
        assert!(show_chip_blocking("ahoj", 1.0).is_err());
        assert!(WindowsExecutor::new(Mode::Drive, None).is_err());
        assert!(StopWatcher::start().is_err());
    }
}
