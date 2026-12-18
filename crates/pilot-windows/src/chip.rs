//! On-screen text chip overlay.
//!
//! On Windows this is a layered, top-most, click-through, non-activating popup
//! window owned by a dedicated UI thread. Other platforms get a stub.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{show_chip_blocking, Chip};

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::{show_chip_blocking, Chip};
