//! Non-Windows stub for the desktop executor.

use pilot_client::Executor;
use pilot_lines::Command;
use pilot_protocol::{ElementInfo, Mode};

const UNAVAILABLE: &str = "Pilot Windows backend je dostupný jen na Windows";

/// Desktop executor backed by Windows APIs (stub on non-Windows).
pub struct WindowsExecutor {
    mode: Mode,
    #[allow(dead_code)]
    private_app: Option<String>,
}

impl WindowsExecutor {
    pub fn new(mode: Mode, private_app: Option<String>) -> Result<Self, String> {
        let _ = (mode, private_app);
        Err(UNAVAILABLE.to_string())
    }

    /// Release every still-held key/button (no-op on non-Windows).
    pub fn release_all(&mut self) {}
}

impl Executor for WindowsExecutor {
    fn execute(&mut self, _command: &Command, _raw_line: &str) -> Result<String, String> {
        Err(UNAVAILABLE.to_string())
    }

    fn mode(&self) -> Mode {
        self.mode
    }

    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    fn snapshot_elements(&mut self) -> Vec<ElementInfo> {
        Vec::new()
    }

    fn secure_focus(&mut self) -> bool {
        false
    }
}
