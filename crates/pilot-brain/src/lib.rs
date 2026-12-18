//! Pilot brain: WebSocket server + planner providers.
//!
//! Contract used by `pilot-cli` (implemented by the brain crate):
//!   - `BrainConfig { port, provider, language, confirm_timeout, opencode_url, opencode_password_file }`
//!   - `start_brain(config) -> Result<BrainHandle, BrainError>`
//!   - `BrainHandle { addr: SocketAddr, provider: String }`, `url()`, `shutdown()`
//!   - `preflight_provider(spec) -> Result<String, BrainError>`

pub mod automations;
pub mod knowledge;
pub mod prompt;
pub mod providers;
mod server;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

pub use prompt::{
    build_prompt, build_prompt_with_frames, build_user_prompt, build_user_prompt_with_frames,
    SYSTEM_PROMPT,
};
pub use providers::{
    fake_plan, hosted_services, parse_provider_spec, preflight_provider_with,
    read_opencode_password, resolve_provider, CompatFamily, FakePlanner, OpenAiCompatPlanner,
    OpenCodePlanner, PlanBackend, ProviderSpec, DEFAULT_OPENCODE_MODEL,
};

/// Brain version reported in `session_created` and `/health`.
pub const BRAIN_VERSION: &str = "pilot-brain/0.1.0";

#[derive(Debug, Clone)]
pub struct BrainConfig {
    /// 0 lets the OS choose a free loopback port.
    pub port: u16,
    /// Provider spec: `auto`, `fake:demo`, `opencode:deepseek/deepseek-flash`,
    /// `openai-compatible:<model>`, `ollama:<model>`, `openrouter:<model>`, `deepseek:<model>`.
    pub provider: String,
    pub language: String,
    pub confirm_timeout: Duration,
    pub opencode_url: String,
    pub opencode_password_file: PathBuf,
    /// Emit structured `level="trace"` log messages for Settings → Debug & Logs.
    /// Off by default so normal sessions, UIs and tests see no extra traffic.
    pub debug_trace: bool,
    /// Persistent knowledge SQLite database (`knowledge.db`). `None` keeps
    /// knowledge in memory only (used by tests and temporary CLI sessions).
    pub knowledge_path: Option<PathBuf>,
    /// Persistent automations SQLite database (`automations.db`). `None` keeps
    /// automations in memory only (tests).
    pub automations_path: Option<PathBuf>,
}

impl Default for BrainConfig {
    fn default() -> Self {
        let home = dirs_home();
        Self {
            port: 8765,
            provider: "auto".to_string(),
            language: "cs".to_string(),
            confirm_timeout: Duration::from_secs(30),
            opencode_url: "http://127.0.0.1:28894".to_string(),
            opencode_password_file: home.join(".config").join("opencode").join("service.json"),
            debug_trace: false,
            knowledge_path: None,
            automations_path: None,
        }
    }
}

fn dirs_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Debug, thiserror::Error)]
pub enum BrainError {
    #[error("chyba mozku: {0}")]
    Message(String),
}

impl BrainError {
    pub fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

pub struct BrainHandle {
    pub addr: SocketAddr,
    pub provider: String,
    pub shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

impl BrainHandle {
    pub fn url(&self) -> String {
        format!("ws://{}/v1/session", self.addr)
    }

    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

pub async fn start_brain(config: BrainConfig) -> Result<BrainHandle, BrainError> {
    let provider = resolve_provider(
        &config.provider,
        &config.opencode_url,
        &config.opencode_password_file,
    )
    .await?;
    let backend = providers::create_backend(
        &provider,
        &config.opencode_url,
        &config.opencode_password_file,
    )?;
    server::start(config, provider, backend).await
}

pub fn preflight_provider(spec: &str) -> Result<String, BrainError> {
    let defaults = BrainConfig::default();
    let env = |name: &str| std::env::var(name).ok();
    preflight_provider_with(
        spec,
        &defaults.opencode_url,
        &defaults.opencode_password_file,
        &env,
    )
}
