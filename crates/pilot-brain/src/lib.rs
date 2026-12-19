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
pub mod routing;
mod server;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

pub use prompt::{
    build_prompt, build_prompt_with_frames, build_user_prompt, build_user_prompt_with_frames,
    SYSTEM_PROMPT,
};
pub use providers::{
    choose_effort_variants, fake_plan, hosted_services, opencode_model_variants,
    parse_model_variants, parse_provider_spec, preflight_provider_with, read_opencode_password,
    resolve_provider, CompatFamily, FakePlanner, OpenAiCompatPlanner, OpenCodePlanner,
    PlanBackend, ProviderSpec, DEFAULT_OPENCODE_MODEL,
};
pub use routing::{derive_effort_specs, looks_complex};

/// Brain version reported in `session_created` and `/health`.
pub const BRAIN_VERSION: &str = "pilot-brain/0.1.0";

#[derive(Debug, Clone)]
pub struct BrainConfig {
    /// 0 lets the OS choose a free loopback port.
    pub port: u16,
    /// Provider spec: `auto`, `fake:demo`, `opencode:deepseek/deepseek-flash`,
    /// `openai-compatible:<model>`, `ollama:<model>`, `openrouter:<model>`, `deepseek:<model>`.
    pub provider: String,
    /// Optional explicit fast-tier provider spec (for example
    /// `opencode:deepseek/deepseek-flash#low`). Empty = derive the lowest
    /// OpenCode effort variant of the main model when `adaptive_effort` is on.
    pub fast_provider: String,
    /// Use the fast tier for simple first turns and escalate to the deep tier
    /// (`#max`/`#high`) for complex work, open tasks, follow-ups and multi-step
    /// tasks.
    pub adaptive_effort: bool,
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
            fast_provider: String::new(),
            adaptive_effort: true,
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
    let mut effective_provider = provider;
    let mut fast_spec: Option<String> = None;
    if config.adaptive_effort && effective_provider != "fake:demo" {
        let explicit_fast = config.fast_provider.trim().to_string();
        if let Ok(ProviderSpec::OpenCode {
            provider: opencode_provider,
            model,
            variant,
        }) = parse_provider_spec(&effective_provider)
        {
            let need_variants = variant.is_none() || explicit_fast.is_empty();
            let variants = if need_variants {
                match providers::opencode_model_variants(
                    &config.opencode_url,
                    &config.opencode_password_file,
                    &opencode_provider,
                    &model,
                )
                .await
                {
                    Ok(variants) => variants,
                    Err(error) => {
                        tracing::debug!(
                            "OpenCode varianty pro {opencode_provider}/{model} nejdou načíst: {}",
                            error.message
                        );
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            let (strong, auto_fast) =
                routing::derive_effort_specs(&effective_provider, true, &variants)?;
            effective_provider = strong;
            fast_spec = auto_fast;
        }
        if !explicit_fast.is_empty() {
            let resolved_fast = resolve_provider(
                &explicit_fast,
                &config.opencode_url,
                &config.opencode_password_file,
            )
            .await?;
            if resolved_fast != "fake:demo" {
                fast_spec = Some(resolved_fast);
            }
        }
    }
    if fast_spec.as_deref() == Some(effective_provider.as_str())
        || fast_spec.as_deref() == Some("fake:demo")
    {
        fast_spec = None;
    }
    let backend = providers::create_backend(
        &effective_provider,
        &config.opencode_url,
        &config.opencode_password_file,
    )?;
    let fast_backend = match fast_spec {
        Some(spec) => Some(providers::create_backend(
            &spec,
            &config.opencode_url,
            &config.opencode_password_file,
        )?),
        None => None,
    };
    server::start_with_fast(config, effective_provider, backend, fast_backend).await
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
