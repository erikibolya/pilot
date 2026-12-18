//! Pilot configuration, autonomy policy and secure secret storage.
//!
//! * [`PilotConfig`] is the versioned, serde-serializable configuration saved
//!   atomically to `%APPDATA%\Pilot\config.json` (override with
//!   `PILOT_CONFIG_PATH`).
//! * [`AutonomyLevel`] / [`AutonomyPolicy`] translate the configured autonomy
//!   level and explicit safety opt-ins into concrete gate permissions.
//! * [`SecretStore`] stores secrets (API keys, tokens) in the Windows
//!   Credential Manager via [`SystemSecretStore`]; [`MemorySecretStore`] is
//!   used by tests and as the non-Windows fallback. Secrets never enter
//!   `config.json`.

mod autonomy;
mod config;
mod error;
mod secrets;

pub use autonomy::{AppNote, AutonomyConfig, AutonomyLevel, AutonomyPolicy};
pub use config::{
    default_config, AppearanceConfig, BrainConfig, ControlFrameStyleConfig, DebugConfig,
    GeneralConfig, McpConfig, OverlayElementStyleConfig, OverlayLayoutConfig, PilotConfig,
    SttEngineKind, VoiceConfig, CONFIG_VERSION,
};
pub use error::SettingsError;
pub use secrets::{secret_store, MemorySecretStore, SecretStore, SystemSecretStore};

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    /// Minimal self-cleaning temporary directory for tests (no extra dev-deps).
    pub(crate) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub(crate) fn new(label: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "pilot-settings-test-{label}-{}-{id}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("create test temp dir");
            Self { path }
        }

        pub(crate) fn path(&self) -> &Path {
            &self.path
        }

        pub(crate) fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
