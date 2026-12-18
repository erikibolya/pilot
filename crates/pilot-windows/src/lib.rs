//! Pilot Windows backend: big on-screen text chip, desktop executor.
//!
//! Contract used by `pilot-cli`:
//!   - `Chip::spawn() -> Result<Chip, String>`, `Chip::show_text(&self, text)`
//!   - `show_chip_blocking(text, seconds) -> Result<(), String>`
//!   - `WindowsExecutor::new(mode, private_app) -> Result<Self, String>` + `pilot_client::Executor`
//!   - `windows_available() -> bool`
//!
//! `WindowsExecutor` enforces the client modes itself:
//!   - `DryRun`: echoes `[dry-run] <line>` and never touches the desktop.
//!   - `Guide`: refuses acting commands, reports ink commands without drawing.
//!   - `Background`: acts only on numbered `#N` elements through Windows UI
//!     Automation (snapshot, press, focus, targeted type); raw coordinate/key
//!     commands are refused with a message pointing to `--mode drive`.
//!   - `Drive`: real mouse/keyboard input via `SendInput`, `Open` via
//!     `ShellExecuteW`, and `#N` element commands through UI Automation too.
//!   - Password fields are never operated on, in any mode.
//!
//! On non-Windows targets the same public API exists but every fallible entry
//! point returns a clear error and `windows_available()` is `false`.

mod helpers;

mod chip;
mod executor;

pub use chip::{show_chip_blocking, Chip};
pub use executor::WindowsExecutor;

/// True on a real Windows build.
pub fn windows_available() -> bool {
    cfg!(windows)
}

// The CLI stores the chip in a `Presenter` (which requires `Send`) and passes
// the executor into client sessions; keep those bounds checked at compile time.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<Chip>();
    assert_send::<WindowsExecutor>();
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
    }
}
