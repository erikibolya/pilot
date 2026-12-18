//! Desktop executor backed by Windows APIs.
//!
//! On Windows this is the real executor: `SendInput`/`ShellExecuteW` for
//! `Drive` mode plus a best-effort UI Automation client for element snapshots
//! and `#N` element commands. Other platforms get a stub that returns clear
//! errors.

#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod uia;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::WindowsExecutor;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::WindowsExecutor;
