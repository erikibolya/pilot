//! Pilot client core.
//!
//! The client is a thin, safe shell around a brain WebSocket session. It owns
//! the connection, sends user requests, receives speech/commands/confirmation
//! requests and delegates actual desktop effects to an [`Executor`] and UI
//! output to a [`Presenter`]. There is no text-to-speech here: speech is text
//! shown in the on-screen chip.

use std::time::Duration;

use pilot_lines::Command;
use pilot_protocol::{
    AppNoteEntry, AutonomySettings, ElementInfo, FrameImage, Mode, Platform, RiskLevel, SpeechKind,
    TaskStatus,
};

pub const CLIENT_NAME: &str = concat!("pilot/", env!("CARGO_PKG_VERSION"));

/// Which monitor Pilot captures and controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MonitorMode {
    /// Follow the monitor that owns the foreground window (fallback: cursor/primary).
    #[default]
    Active,
    /// Always use the primary monitor; move the foreground window there before acting.
    Primary,
}

impl MonitorMode {
    pub fn as_str(self) -> &'static str {
        match self {
            MonitorMode::Active => "active",
            MonitorMode::Primary => "primary",
        }
    }
}

/// Configuration of one client session.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Full WebSocket URL, e.g. `ws://127.0.0.1:8765/v1/session`.
    pub brain_url: String,
    pub client_name: String,
    pub platform: Platform,
    pub mode: Mode,
    pub private_app: Option<String>,
    pub language: Option<String>,
    /// Autonomy level and opt-ins sent to the brain with `session_create`.
    /// `None` lets the brain apply the cautious defaults.
    pub autonomy: Option<AutonomySettings>,
    /// Per-app notes sent to the brain with `session_create`.
    pub app_notes: Vec<AppNoteEntry>,
    /// Application currently in the foreground, when known.
    pub active_app: Option<String>,
    /// How long one task may take before the client gives up.
    pub run_timeout: Duration,
    /// Capture the active monitor and send it to the brain before the task.
    /// Defaults to `false` so tests do not touch the real desktop; the CLI
    /// enables it for real (non-fake) runs unless `--no-vision` is passed.
    pub capture_screens: bool,
    /// Multi-monitor target: follow the foreground window's monitor or stay on
    /// the primary monitor and bring opened windows there.
    pub monitor_mode: MonitorMode,
    /// Pre-built frames for tests; when `Some`, these are sent instead of
    /// calling the real screen capture (even if `capture_screens` is false).
    pub test_frames: Option<Vec<FrameImage>>,
}

impl ClientConfig {
    pub fn new(brain_url: impl Into<String>, platform: Platform, mode: Mode) -> Self {
        Self {
            brain_url: brain_url.into(),
            client_name: CLIENT_NAME.to_string(),
            platform,
            mode,
            private_app: None,
            language: Some("cs".to_string()),
            autonomy: None,
            app_notes: Vec::new(),
            active_app: None,
            run_timeout: Duration::from_secs(120),
            capture_screens: false,
            monitor_mode: MonitorMode::Active,
            test_frames: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("nelze se připojit k mozku {url}: {message}")]
    Connect { url: String, message: String },
    #[error("chyba komunikace s mozkem: {0}")]
    Transport(String),
    #[error("mozek odmítl požadavek ({code}): {message}")]
    Brain { code: String, message: String },
    #[error("úloha selhala: {0}")]
    TaskFailed(String),
    #[error("vypršel čas za {0:?}")]
    Timeout(Duration),
    #[error("neplatný příkaz: {0}")]
    BadCommand(String),
    #[error("neplatná odpověď mozku: {0}")]
    Protocol(String),
}

/// Result of one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutcome {
    pub task_id: String,
    pub status: TaskStatus,
    pub summary: String,
}

/// Executes parsed commands on the desktop (or on a fake desktop in tests).
pub trait Executor: Send {
    /// Run one command line in the client's current mode. Returns a short,
    /// human-readable outcome for the log.
    fn execute(&mut self, command: &Command, raw_line: &str) -> Result<String, String>;
    fn mode(&self) -> Mode;
    fn set_mode(&mut self, _mode: Mode) {}
    /// Accessibility elements visible right now; sent to the brain before a task.
    fn snapshot_elements(&mut self) -> Vec<ElementInfo> {
        Vec::new()
    }
    /// True when the focused control is a password field.
    fn secure_focus(&mut self) -> bool {
        false
    }
    /// Let go of anything the executor still holds (keys, mouse buttons).
    fn release_all(&mut self) {}

    /// Screen origin `(left, top)` of the currently captured monitor; raw
    /// coordinate commands from the plan are relative to that monitor.
    /// `None` resets the viewport to the primary monitor origin `(0, 0)`.
    fn set_capture_viewport(&mut self, _origin: Option<(i32, i32)>) {}
}

/// Receives text for the chip, logs and state changes. No audio output.
pub trait Presenter: Send {
    fn speech(&mut self, _text: &str, _kind: SpeechKind) {}
    fn log(&mut self, _level: &str, _message: &str) {}
    fn state(&mut self, _state: &str) {}

    /// Apply a live overlay control command (scale, move, colour, opacity,
    /// show/hide). The tray runtime implements this against the real overlay
    /// windows and persists the updated appearance; other presenters return an
    /// error so the command fails visibly instead of silently doing nothing.
    fn control_overlay(&mut self, _command: &Command) -> Result<String, String> {
        Err("ovládání overlayů není v této konzoli dostupné".to_string())
    }

    /// Manage app-integration MCP servers (`mcp install/remove/list`).
    fn control_mcp(&mut self, _command: &Command) -> Result<String, String> {
        Err("správa MCP integrací není v této konzoli dostupná".to_string())
    }

    /// Structured debug trace hook (Settings → Debug & Logs). The default is a
    /// no-op so normal UIs and tests carry zero overhead.
    fn trace(&mut self, _category: &str, _data: serde_json::Value) {}

    /// Persist a captured screenshot for debug traces; returns a short saved
    /// path/label when handling is enabled. Default is a no-op.
    fn save_debug_screenshot(
        &mut self,
        _label: &str,
        _jpeg: &[u8],
        _width: u32,
        _height: u32,
        _monitor: u32,
    ) -> Option<String> {
        None
    }
}

/// Answers a confirmation request from the brain.
pub trait Confirmer: Send + Sync {
    fn confirm(&self, summary: &str, risk: RiskLevel) -> bool;

    /// Async confirmation used by `run_text` so GUI confirmations can wait
    /// without blocking a runtime worker (and can be cancelled by dropping the
    /// future). Synchronous implementations get this default automatically.
    fn confirm_async<'a>(
        &'a self,
        summary: &'a str,
        risk: RiskLevel,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { self.confirm(summary, risk) })
    }

    /// Ask the user a structured question with labelled options. Returns the
    /// chosen option text or a custom dictated/typed answer; `None` means no
    /// UI/answer is available (the brain receives "bez odpovědi").
    fn ask_async<'a>(
        &'a self,
        _question: &'a str,
        _options: &'a [String],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async { None })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DenyConfirmer;

impl Confirmer for DenyConfirmer {
    fn confirm(&self, _summary: &str, _risk: RiskLevel) -> bool {
        false
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ApproveConfirmer;

impl Confirmer for ApproveConfirmer {
    fn confirm(&self, _summary: &str, _risk: RiskLevel) -> bool {
        true
    }
}

/// Offline executor for tests and `--fake` runs. Never touches the desktop.
#[derive(Debug, Default)]
pub struct FakeExecutor {
    mode: Mode,
    /// Raw lines that actually executed (not dry-run / refused).
    pub executed: Vec<String>,
    pub elements: Vec<ElementInfo>,
    pub secure_focus: bool,
}

impl FakeExecutor {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            executed: Vec::new(),
            elements: Vec::new(),
            secure_focus: false,
        }
    }

    pub fn with_elements(mut self, elements: Vec<ElementInfo>) -> Self {
        self.elements = elements;
        self
    }

    pub fn with_secure_focus(mut self, secure: bool) -> Self {
        self.secure_focus = secure;
        self
    }
}

impl Executor for FakeExecutor {
    fn execute(&mut self, command: &Command, raw_line: &str) -> Result<String, String> {
        match self.mode {
            Mode::DryRun if command.is_acting() || command.is_ink() => {
                Ok(format!("[dry-run] {raw_line}"))
            }
            Mode::Guide if command.is_acting() => {
                Err("Guide režim neprovádí akce na ploše.".to_string())
            }
            _ => {
                self.executed.push(raw_line.to_string());
                Ok(format!("[fake] {raw_line}"))
            }
        }
    }

    fn mode(&self) -> Mode {
        self.mode
    }

    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    fn snapshot_elements(&mut self) -> Vec<ElementInfo> {
        self.elements.clone()
    }

    fn secure_focus(&mut self) -> bool {
        self.secure_focus
    }
}

mod session;

pub use session::{run_text, ClientSession};

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_lines::parse_line;

    #[test]
    fn fake_executor_respects_modes() {
        let mut dry = FakeExecutor::new(Mode::DryRun);
        let click = parse_line("click 10 20").unwrap();
        assert_eq!(
            dry.execute(&click, "click 10 20").unwrap(),
            "[dry-run] click 10 20"
        );
        assert!(dry.executed.is_empty());

        let mut drive = FakeExecutor::new(Mode::Drive);
        assert_eq!(
            drive.execute(&click, "click 10 20").unwrap(),
            "[fake] click 10 20"
        );
        assert_eq!(drive.executed, vec!["click 10 20"]);

        let mut guide = FakeExecutor::new(Mode::Guide);
        assert!(guide.execute(&click, "click 10 20").is_err());
    }
}
