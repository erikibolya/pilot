//! Typed Pilot configuration, defaults, validation and atomic JSON persistence.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::autonomy::{AppNote, AutonomyConfig, AutonomyLevel};
use crate::error::SettingsError;

/// Current configuration schema version.
pub const CONFIG_VERSION: u32 = 1;

const DEFAULT_BRAIN_PROVIDER: &str = "auto";
const DEFAULT_OPENCODE_URL: &str = "http://127.0.0.1:28894";
const DEFAULT_OPENCODE_PASSWORD_FILE: &str = r"%USERPROFILE%\.config\opencode\service.json";
const DEFAULT_LOCAL_MODEL: &str = "small";
const DEFAULT_LOCAL_DEVICE: &str = "auto";
const DEFAULT_PTT_KEY: &str = "f9";
const DEFAULT_CLOUD_HTTP_MODEL: &str = "whisper-large-v3-turbo";
const DEFAULT_CLOUD_STREAM_PROVIDER: &str = "deepgram";
const DEFAULT_HYBRID_FINAL_ENGINE: &str = "cloud-http";

/// Root configuration persisted as `%APPDATA%\Pilot\config.json`.
///
/// Secrets are intentionally **not** part of this structure; they live in the
/// Windows Credential Manager (see [`crate::SecretStore`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PilotConfig {
    /// Schema version; always [`CONFIG_VERSION`] after validation.
    pub version: u32,
    /// General application behaviour.
    pub general: GeneralConfig,
    /// Voice input and speech-to-text engine settings.
    pub voice: VoiceConfig,
    /// Brain/LLM provider settings.
    pub brain: BrainConfig,
    /// Autonomy level and safety opt-ins.
    pub autonomy: AutonomyConfig,
    /// Overlay and settings-window appearance.
    pub appearance: AppearanceConfig,
    /// Built-in MCP server settings.
    pub mcp: McpConfig,
    /// Developer/debug tracing settings.
    pub debug: DebugConfig,
}

impl Default for PilotConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            general: GeneralConfig::default(),
            voice: VoiceConfig::default(),
            brain: BrainConfig::default(),
            autonomy: AutonomyConfig::default(),
            appearance: AppearanceConfig::default(),
            mcp: McpConfig::default(),
            debug: DebugConfig::default(),
        }
    }
}

/// Return a fresh default configuration.
pub fn default_config() -> PilotConfig {
    PilotConfig::default()
}

/// General application behaviour.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GeneralConfig {
    /// UI language: `"en"` or `"cs"`; default `"en"`.
    pub language: String,
    /// Launch Pilot when Windows starts; default `false`.
    pub start_with_windows: bool,
    /// Closing the window keeps Pilot in the tray; default `true`.
    pub close_to_tray: bool,
    /// Check for updates on startup; default `true`.
    pub check_updates_on_start: bool,
    /// Completed the first-run onboarding; default `false`.
    pub onboarding_completed: bool,
    /// Explicitly consented to data handling; default `false`.
    pub consent_given: bool,
    /// Multi-monitor target: `"active"` follows the foreground window's monitor,
    /// `"primary"` always uses the primary monitor and moves opened/foreground
    /// windows there before acting; default `"active"`.
    pub monitor_mode: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "en".into(),
            start_with_windows: false,
            close_to_tray: true,
            check_updates_on_start: true,
            onboarding_completed: false,
            consent_given: false,
            monitor_mode: "active".into(),
        }
    }
}

/// Speech-to-text engine backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SttEngineKind {
    /// Local GPU transcription (faster-whisper / CTranslate2).
    LocalGpu,
    /// Local CPU transcription.
    LocalCpu,
    /// Native ONNX runtime backend.
    NativeOnnx,
    /// Cloud HTTP batch transcription via an OpenAI-compatible endpoint.
    CloudHttp,
    /// Cloud streaming transcription via a WebSocket provider.
    CloudStream,
    /// Local streaming partials with a cloud final pass (or vice versa).
    Hybrid,
}

impl SttEngineKind {
    /// All engine kinds in display order.
    pub const ALL: [SttEngineKind; 6] = [
        SttEngineKind::LocalGpu,
        SttEngineKind::LocalCpu,
        SttEngineKind::NativeOnnx,
        SttEngineKind::CloudHttp,
        SttEngineKind::CloudStream,
        SttEngineKind::Hybrid,
    ];

    /// Kebab-case identifier (same spelling as the serde representation).
    pub fn as_str(self) -> &'static str {
        match self {
            SttEngineKind::LocalGpu => "local-gpu",
            SttEngineKind::LocalCpu => "local-cpu",
            SttEngineKind::NativeOnnx => "native-onnx",
            SttEngineKind::CloudHttp => "cloud-http",
            SttEngineKind::CloudStream => "cloud-stream",
            SttEngineKind::Hybrid => "hybrid",
        }
    }

    /// Parse an engine kind from its kebab-case (or legacy underscore) name.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "local-gpu" | "local_gpu" | "localgpu" | "gpu" => Some(SttEngineKind::LocalGpu),
            "local-cpu" | "local_cpu" | "localcpu" | "cpu" => Some(SttEngineKind::LocalCpu),
            "native-onnx" | "native_onnx" | "nativeonnx" | "onnx" => {
                Some(SttEngineKind::NativeOnnx)
            }
            "cloud-http" | "cloud_http" | "cloudhttp" => Some(SttEngineKind::CloudHttp),
            "cloud-stream" | "cloud_stream" | "cloudstream" => Some(SttEngineKind::CloudStream),
            "hybrid" => Some(SttEngineKind::Hybrid),
            _ => None,
        }
    }
}

impl Default for SttEngineKind {
    fn default() -> Self {
        SttEngineKind::LocalGpu
    }
}

impl std::fmt::Display for SttEngineKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Voice input and speech-to-text settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceConfig {
    /// STT engine backend; default [`SttEngineKind::LocalGpu`].
    pub engine: SttEngineKind,
    /// Dictation language: `"cs"` or `"en"`; default `"cs"`.
    pub language: String,
    /// Local model name or size; default `"small"`.
    pub local_model: String,
    /// Local compute device: `"auto"`, `"cuda"` or `"cpu"`; default `"auto"`.
    pub local_device: String,
    /// Emit live partial transcripts; default `true`.
    pub streaming_partials: bool,
    /// Hands-free mode (energy VAD) vs. push-to-talk; default `true`.
    pub hands_free: bool,
    /// Push-to-talk key name; default `"f9"`.
    pub push_to_talk_key: String,
    /// Energy VAD threshold (0.001..=0.2); default `0.012`.
    pub vad_threshold: f32,
    /// Silence duration in milliseconds before a turn ends (200..=5000); default `900`.
    pub silence_ms: u64,
    /// Preferred microphone device name; `None` = system default.
    pub microphone_device: Option<String>,
    /// OpenAI-compatible transcription base URL, e.g. `https://api.groq.com/openai/v1`; empty = unset.
    pub cloud_http_base_url: String,
    /// Model for the HTTP transcription endpoint; default `"whisper-large-v3-turbo"`.
    pub cloud_http_model: String,
    /// Streaming provider name; default `"deepgram"`.
    pub cloud_stream_provider: String,
    /// Streaming model; empty = provider default.
    pub cloud_stream_model: String,
    /// Final engine used by hybrid mode; default `"cloud-http"`.
    pub hybrid_final_engine: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            engine: SttEngineKind::LocalGpu,
            language: "cs".into(),
            local_model: DEFAULT_LOCAL_MODEL.into(),
            local_device: DEFAULT_LOCAL_DEVICE.into(),
            streaming_partials: true,
            hands_free: true,
            push_to_talk_key: DEFAULT_PTT_KEY.into(),
            vad_threshold: 0.012,
            silence_ms: 900,
            microphone_device: None,
            cloud_http_base_url: String::new(),
            cloud_http_model: DEFAULT_CLOUD_HTTP_MODEL.into(),
            cloud_stream_provider: DEFAULT_CLOUD_STREAM_PROVIDER.into(),
            cloud_stream_model: String::new(),
            hybrid_final_engine: DEFAULT_HYBRID_FINAL_ENGINE.into(),
        }
    }
}

/// Brain/LLM provider settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BrainConfig {
    /// Provider spec, e.g. `"auto"` or `"opencode:<provider>/<model>"`; default `"auto"`.
    pub provider: String,
    /// Local OpenCode service URL; default `"http://127.0.0.1:28894"`.
    pub opencode_url: String,
    /// Path to the OpenCode `service.json`; empty = default `%USERPROFILE%\.config\opencode\service.json`.
    pub opencode_password_file: String,
    /// Brain reply language: `"cs"` or `"en"`; default `"cs"`.
    pub language: String,
    /// Send screenshots / use vision input; default `true`.
    pub vision: bool,
    /// Seconds to wait for a confirmation before denying (5..=300); default `30`.
    pub confirm_timeout_secs: u64,
    /// Optional fast-tier model/effort spec for quick first turns, e.g.
    /// `opencode:deepseek/deepseek-flash#low`; empty = derive the lowest
    /// OpenCode effort variant of the main model.
    pub fast_model: String,
    /// Use adaptive effort routing: start simple tasks on the fast tier and
    /// escalate complex or multi-step work to the deep tier (`#max`/`#high`).
    pub adaptive_effort: bool,
    /// OpenAI-compatible API base URL; empty = not configured.
    pub openai_compatible_base_url: String,
    /// Ollama server URL; empty = not configured.
    pub ollama_url: String,
}

impl Default for BrainConfig {
    fn default() -> Self {
        Self {
            provider: DEFAULT_BRAIN_PROVIDER.into(),
            opencode_url: DEFAULT_OPENCODE_URL.into(),
            opencode_password_file: DEFAULT_OPENCODE_PASSWORD_FILE.into(),
            language: "cs".into(),
            vision: true,
            confirm_timeout_secs: 30,
            fast_model: String::new(),
            adaptive_effort: true,
            openai_compatible_base_url: String::new(),
            ollama_url: String::new(),
        }
    }
}

/// Geometry, opacity and accent colour of one floating overlay element
/// (response chip, listening pill or confirmation bar).
///
/// `x`/`y` are the normalized centre (0.0..=1.0) inside the work area of the
/// monitor under the cursor when the overlay is shown; `scale` multiplies the
/// monitor DPI scale; `opacity` multiplies the rendered alpha; `color` is an
/// optional `#rrggbb` accent override (empty = theme default).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OverlayElementStyleConfig {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
    pub color: String,
}

impl Default for OverlayElementStyleConfig {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            scale: 1.0,
            opacity: 1.0,
            color: String::new(),
        }
    }
}

/// Accent colour and border thickness of the full-screen control frame.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ControlFrameStyleConfig {
    /// Optional `#rrggbb` accent override; empty = state palette default.
    pub color: String,
    /// Border thickness multiplier (0.5..=2.0); default `1.0`.
    pub thickness: f32,
}

impl Default for ControlFrameStyleConfig {
    fn default() -> Self {
        Self {
            color: String::new(),
            thickness: 1.0,
        }
    }
}

/// Per-element layout and styling of the on-screen overlays.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OverlayLayoutConfig {
    /// Response chip: default above the listening pill so they do not overlap.
    pub chip: OverlayElementStyleConfig,
    /// Large rectangular answer panel for longer structured replies.
    pub answer: OverlayElementStyleConfig,
    /// Listening / paused pill: bottom-centre default.
    pub listening: OverlayElementStyleConfig,
    /// Confirmation card: bottom-right default.
    pub confirm: OverlayElementStyleConfig,
    /// Full-screen control frame glow.
    pub control_frame: ControlFrameStyleConfig,
}

impl Default for OverlayLayoutConfig {
    fn default() -> Self {
        Self {
            chip: OverlayElementStyleConfig {
                x: 0.5,
                y: 0.70,
                ..OverlayElementStyleConfig::default()
            },
            answer: OverlayElementStyleConfig {
                x: 0.5,
                y: 0.36,
                ..OverlayElementStyleConfig::default()
            },
            listening: OverlayElementStyleConfig {
                x: 0.5,
                y: 0.896,
                ..OverlayElementStyleConfig::default()
            },
            confirm: OverlayElementStyleConfig {
                x: 0.88,
                y: 0.88,
                ..OverlayElementStyleConfig::default()
            },
            control_frame: ControlFrameStyleConfig::default(),
        }
    }
}

/// Overlay and settings-window appearance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppearanceConfig {
    /// Theme: `"dark"`, `"light"` or `"system"`; default `"dark"`.
    pub theme: String,
    /// Accent colour: `"amber"`, `"indigo"`, `"cyan"` or `"violet"`; default `"amber"`.
    pub accent: String,
    /// Legacy CHIP position: `"bottom"` or `"top"`; kept for compatibility.
    /// Runtime placement uses [`OverlayLayoutConfig::chip`].
    pub chip_position: String,
    /// Show the listening animation overlay; default `true`.
    pub listening_animation: bool,
    /// Show the control-frame glow while Pilot drives the desktop; default `true`.
    pub control_frame: bool,
    /// Control-frame opacity (0.0..=1.0); default `0.85`.
    pub control_frame_opacity: f32,
    /// How long the last Pilot answer stays on screen: `0` = indefinitely until
    /// replaced/hidden by an overlay command, otherwise seconds (0..=3600).
    pub response_linger_secs: u64,
    /// Per-element overlay layout, size, opacity and accent colour.
    pub overlays: OverlayLayoutConfig,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            accent: "amber".into(),
            chip_position: "bottom".into(),
            listening_animation: true,
            control_frame: true,
            control_frame_opacity: 0.85,
            response_linger_secs: 0,
            overlays: OverlayLayoutConfig::default(),
        }
    }
}

/// Developer/debug tracing settings (Settings → Debug & Logs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DebugConfig {
    /// Record verbose task traces (planner prompts/outputs, commands, results,
    /// UI elements, screenshots) for diagnosing misbehaving actions.
    pub enabled: bool,
    /// Save captured screenshots into the trace folder while tracing.
    pub save_screenshots: bool,
    /// Number of most recent traces kept on disk (1..=100).
    pub max_traces: u32,
}

impl Default for DebugConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            save_screenshots: true,
            max_traces: 20,
        }
    }
}

/// Built-in MCP server settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct McpConfig {
    /// Enable the MCP server; default `true`.
    pub enabled: bool,
    /// TCP port (1024..=65535); default `8766`.
    pub port: u16,
    /// Allow drive/screen-control tools through MCP; default `false`.
    pub allow_drive: bool,
    /// IDs of app-integration MCP servers installed from Pilot's registry.
    /// Pilot re-registers them with the local OpenCode service at startup.
    pub installed: Vec<String>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: 8766,
            allow_drive: false,
            installed: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------- validation

fn non_empty_trimmed(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_language(value: &str, fallback: &str) -> String {
    let lower = value.trim().to_ascii_lowercase();
    if lower == "cs" || lower.starts_with("cs-") || lower.starts_with("cs_") {
        "cs".to_string()
    } else if lower == "en" || lower.starts_with("en-") || lower.starts_with("en_") {
        "en".to_string()
    } else {
        fallback.to_string()
    }
}

fn normalize_choice(value: &str, allowed: &[&str], fallback: &str) -> String {
    let lower = value.trim().to_ascii_lowercase();
    if allowed.contains(&lower.as_str()) {
        lower
    } else {
        fallback.to_string()
    }
}

/// Normalise an optional overlay accent colour: empty or `#rrggbb` lowercase;
/// any other value resets to "theme default" (empty).
fn normalize_hex_color(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        format!("#{}", hex.to_ascii_lowercase())
    } else {
        String::new()
    }
}

fn normalize_overlay_element(style: &mut OverlayElementStyleConfig, default_x: f32, default_y: f32) {
    style.x = clamp_finite(style.x, 0.0, 1.0, default_x);
    style.y = clamp_finite(style.y, 0.0, 1.0, default_y);
    style.scale = clamp_finite(style.scale, 0.6, 1.6, 1.0);
    style.opacity = clamp_finite(style.opacity, 0.35, 1.0, 1.0);
    style.color = normalize_hex_color(&style.color);
}

fn clamp_finite(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

/// Trim an optional HTTP(S) URL; empty, malformed or non-HTTP(S) values
/// become the empty string (unset).
fn normalize_optional_http_url(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://") {
        rest
    } else {
        return String::new();
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    if host.is_empty() || host.starts_with(':') || host.trim_matches('.').is_empty() {
        return String::new();
    }
    trimmed.to_string()
}

fn normalize_hybrid_engine(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return DEFAULT_HYBRID_FINAL_ENGINE.to_string();
    }
    match SttEngineKind::parse(trimmed) {
        Some(kind) => kind.as_str().to_string(),
        None => DEFAULT_HYBRID_FINAL_ENGINE.to_string(),
    }
}

impl PilotConfig {
    /// Sanitize every field in place: trim strings, whitelist choices, clamp
    /// numeric ranges and drop empty per-app notes.
    ///
    /// The method is idempotent: calling it twice yields the same configuration.
    pub fn validate(&mut self) {
        self.version = CONFIG_VERSION;

        // General
        self.general.language = normalize_language(&self.general.language, "en");
        self.general.monitor_mode =
            normalize_choice(&self.general.monitor_mode, &["active", "primary"], "active");

        // Voice
        let voice = &mut self.voice;
        voice.language = normalize_language(&voice.language, "cs");
        voice.local_model = non_empty_trimmed(&voice.local_model, DEFAULT_LOCAL_MODEL);
        voice.local_device =
            normalize_choice(&voice.local_device, &["auto", "cuda", "cpu"], DEFAULT_LOCAL_DEVICE);
        voice.push_to_talk_key =
            non_empty_trimmed(&voice.push_to_talk_key, DEFAULT_PTT_KEY).to_ascii_lowercase();
        voice.vad_threshold = clamp_finite(voice.vad_threshold, 0.001, 0.2, 0.012);
        voice.silence_ms = voice.silence_ms.clamp(200, 5000);
        voice.microphone_device = voice
            .microphone_device
            .take()
            .map(|device| device.trim().to_string())
            .filter(|device| !device.is_empty());
        voice.cloud_http_base_url = voice.cloud_http_base_url.trim().to_string();
        voice.cloud_http_model =
            non_empty_trimmed(&voice.cloud_http_model, DEFAULT_CLOUD_HTTP_MODEL);
        voice.cloud_stream_provider =
            non_empty_trimmed(&voice.cloud_stream_provider, DEFAULT_CLOUD_STREAM_PROVIDER);
        voice.cloud_stream_model = voice.cloud_stream_model.trim().to_string();
        voice.hybrid_final_engine = normalize_hybrid_engine(&voice.hybrid_final_engine);

        // Brain
        let brain = &mut self.brain;
        brain.provider = non_empty_trimmed(&brain.provider, DEFAULT_BRAIN_PROVIDER);
        brain.opencode_url = non_empty_trimmed(&brain.opencode_url, DEFAULT_OPENCODE_URL);
        brain.opencode_password_file = brain.opencode_password_file.trim().to_string();
        brain.language = normalize_language(&brain.language, "cs");
        brain.confirm_timeout_secs = brain.confirm_timeout_secs.clamp(5, 300);
        brain.fast_model = brain.fast_model.trim().to_string();
        brain.openai_compatible_base_url =
            normalize_optional_http_url(&brain.openai_compatible_base_url);
        brain.ollama_url = normalize_optional_http_url(&brain.ollama_url);

        // Autonomy
        self.autonomy.level = self.autonomy.level.min(AutonomyLevel::Full.as_u8());
        let notes = std::mem::take(&mut self.autonomy.per_app_notes);
        self.autonomy.per_app_notes = notes
            .into_iter()
            .filter_map(|note| {
                let app = note.app.trim().to_string();
                if app.is_empty() {
                    None
                } else {
                    Some(AppNote {
                        app,
                        note: note.note.trim().to_string(),
                    })
                }
            })
            .collect();

        // Appearance
        let appearance = &mut self.appearance;
        appearance.theme = normalize_choice(&appearance.theme, &["dark", "light", "system"], "dark");
        appearance.accent = normalize_choice(
            &appearance.accent,
            &["amber", "indigo", "cyan", "violet"],
            "amber",
        );
        appearance.chip_position =
            normalize_choice(&appearance.chip_position, &["bottom", "top"], "bottom");
        appearance.control_frame_opacity =
            clamp_finite(appearance.control_frame_opacity, 0.0, 1.0, 0.85);
        appearance.response_linger_secs = appearance.response_linger_secs.min(3600);
        normalize_overlay_element(&mut appearance.overlays.chip, 0.5, 0.70);
        normalize_overlay_element(&mut appearance.overlays.answer, 0.5, 0.36);
        normalize_overlay_element(&mut appearance.overlays.listening, 0.5, 0.896);
        normalize_overlay_element(&mut appearance.overlays.confirm, 0.88, 0.88);
        appearance.overlays.control_frame.color =
            normalize_hex_color(&appearance.overlays.control_frame.color);
        appearance.overlays.control_frame.thickness = clamp_finite(
            appearance.overlays.control_frame.thickness,
            0.5,
            2.0,
            1.0,
        );

        // MCP
        self.mcp.port = self.mcp.port.clamp(1024, 65535);
        let mut seen_installed = std::collections::BTreeSet::new();
        self.mcp.installed = self
            .mcp
            .installed
            .drain(..)
            .map(|id| id.trim().to_ascii_lowercase())
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 48
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    && seen_installed.insert(id.clone())
            })
            .collect();

        // Debug tracing
        self.debug.max_traces = self.debug.max_traces.clamp(1, 100);
    }
}

// ---------------------------------------------------------------- persistence

/// Upgrade an older (or version-less) configuration to the current schema.
///
/// Schema v1 is the first released version, so migration only bumps the version
/// number; missing fields were already filled from defaults by serde and
/// unknown fields are ignored.
fn migrate(config: &mut PilotConfig) {
    if config.version < CONFIG_VERSION {
        config.version = CONFIG_VERSION;
    }
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.json");
    let tmp_name = format!(".{file_name}.tmp-{pid}-{seq}-{nanos}");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

impl PilotConfig {
    /// Location of the active configuration file.
    ///
    /// Order: `PILOT_CONFIG_PATH` env override, `%APPDATA%\Pilot\config.json`,
    /// then `$HOME/.config/pilot/config.json` (falling back to `%USERPROFILE%`).
    pub fn config_path() -> PathBuf {
        if let Some(override_path) = std::env::var_os("PILOT_CONFIG_PATH") {
            if !override_path.is_empty() {
                return PathBuf::from(override_path);
            }
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join("Pilot").join("config.json");
            }
        }
        let home = std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()));
        if let Some(home) = home {
            return PathBuf::from(home)
                .join(".config")
                .join("pilot")
                .join("config.json");
        }
        PathBuf::from(".config").join("pilot").join("config.json")
    }

    /// Load the configuration from [`PilotConfig::config_path`].
    pub fn load() -> Result<Self, SettingsError> {
        Self::load_from(&Self::config_path())
    }

    /// Load configuration from `path`.
    ///
    /// * A missing file returns the default configuration (not an error).
    /// * Malformed JSON or schema mismatches return [`SettingsError::Parse`].
    /// * Missing fields use defaults, older/missing versions are migrated and
    ///   the result is validated before it is returned.
    pub fn load_from(path: &Path) -> Result<Self, SettingsError> {
        let display = path.display().to_string();
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(source) => return Err(SettingsError::Read { path: display, source }),
        };
        // Tolerate a UTF-8 BOM written by Windows editors/tools.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut config: PilotConfig = serde_json::from_str(text)
            .map_err(|source| SettingsError::Parse { path: display, source })?;
        migrate(&mut config);
        config.validate();
        Ok(config)
    }

    /// Save the configuration to [`PilotConfig::config_path`].
    pub fn save(&self) -> Result<(), SettingsError> {
        self.save_to(&Self::config_path())
    }

    /// Atomically write a validated copy of the configuration to `path`.
    ///
    /// Parent directories are created, the JSON is pretty-printed UTF-8 with a
    /// trailing newline, and the data is written to a sibling temporary file
    /// that is renamed over `path` only after a successful flush.
    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        let display = path.display().to_string();
        let mut clean = self.clone();
        clean.validate();
        let mut json = serde_json::to_string_pretty(&clean)
            .map_err(|source| SettingsError::Serialize { source })?;
        json.push('\n');

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| SettingsError::Write {
                    path: display.clone(),
                    source,
                })?;
            }
        }

        let tmp_path = temp_sibling_path(path);
        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if let Err(source) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(SettingsError::Write { path: display, source });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{MemorySecretStore, SecretStore};
    use crate::test_support::TempDir;
    use std::ffi::OsString;

    fn custom_config() -> PilotConfig {
        PilotConfig {
            version: CONFIG_VERSION,
            general: GeneralConfig {
                language: "cs".into(),
                start_with_windows: true,
                close_to_tray: false,
                check_updates_on_start: false,
                onboarding_completed: true,
                consent_given: true,
                monitor_mode: "primary".into(),
            },
            voice: VoiceConfig {
                engine: SttEngineKind::CloudHttp,
                language: "en".into(),
                local_model: "medium".into(),
                local_device: "cuda".into(),
                streaming_partials: false,
                hands_free: false,
                push_to_talk_key: "ctrl+space".into(),
                vad_threshold: 0.03,
                silence_ms: 1200,
                microphone_device: Some("USB Mic".into()),
                cloud_http_base_url: "https://api.groq.com/openai/v1".into(),
                cloud_http_model: "whisper-large-v3".into(),
                cloud_stream_provider: "deepgram".into(),
                cloud_stream_model: "nova-3".into(),
                hybrid_final_engine: "local-gpu".into(),
            },
            brain: BrainConfig {
                provider: "opencode:anthropic/claude".into(),
                opencode_url: "http://127.0.0.1:9999".into(),
                opencode_password_file: r"C:\Users\test\service.json".into(),
                language: "en".into(),
                vision: false,
                confirm_timeout_secs: 45,
                fast_model: "fast-model".into(),
                adaptive_effort: false,
                openai_compatible_base_url: "https://api.example.test/v1".into(),
                ollama_url: "http://127.0.0.1:11434".into(),
            },
            autonomy: AutonomyConfig {
                level: 3,
                allow_passwords: true,
                allow_payments: false,
                allow_terminal: false,
                allow_send_without_confirm: true,
                per_app_notes: vec![AppNote {
                    app: "explorer".into(),
                    note: "Pozor na mazání".into(),
                }],
            },
            appearance: AppearanceConfig {
                theme: "light".into(),
                accent: "violet".into(),
                chip_position: "top".into(),
                listening_animation: false,
                control_frame: false,
                control_frame_opacity: 0.5,
                response_linger_secs: 25,
                overlays: OverlayLayoutConfig {
                    chip: OverlayElementStyleConfig {
                        x: 0.25,
                        y: 0.2,
                        scale: 1.25,
                        opacity: 0.9,
                        color: "#ffb020".into(),
                    },
                    answer: OverlayElementStyleConfig {
                        x: 0.5,
                        y: 0.36,
                        scale: 1.0,
                        opacity: 1.0,
                        color: String::new(),
                    },
                    listening: OverlayElementStyleConfig {
                        x: 0.75,
                        y: 0.8,
                        scale: 0.85,
                        opacity: 0.8,
                        color: "#6366f1".into(),
                    },
                    confirm: OverlayElementStyleConfig {
                        x: 0.6,
                        y: 0.4,
                        scale: 1.1,
                        opacity: 0.95,
                        color: String::new(),
                    },
                    control_frame: ControlFrameStyleConfig {
                        color: "#22d3ee".into(),
                        thickness: 1.5,
                    },
                },
            },
            mcp: McpConfig {
                enabled: false,
                port: 9001,
                allow_drive: true,
                installed: Vec::new(),
            },
            debug: DebugConfig {
                enabled: true,
                save_screenshots: false,
                max_traces: 12,
            },
        }
    }

    #[test]
    fn defaults_match_specification() {
        let cfg = default_config();
        assert_eq!(CONFIG_VERSION, 1);
        assert_eq!(cfg.version, CONFIG_VERSION);

        assert_eq!(cfg.general.language, "en");
        assert!(!cfg.general.start_with_windows);
        assert!(cfg.general.close_to_tray);
        assert!(cfg.general.check_updates_on_start);
        assert!(!cfg.general.onboarding_completed);
        assert!(!cfg.general.consent_given);
        assert_eq!(cfg.general.monitor_mode, "active");

        assert_eq!(cfg.voice.engine, SttEngineKind::LocalGpu);
        assert_eq!(cfg.voice.language, "cs");
        assert_eq!(cfg.voice.local_model, "small");
        assert_eq!(cfg.voice.local_device, "auto");
        assert!(cfg.voice.streaming_partials);
        assert!(cfg.voice.hands_free);
        assert_eq!(cfg.voice.push_to_talk_key, "f9");
        assert_eq!(cfg.voice.vad_threshold, 0.012);
        assert_eq!(cfg.voice.silence_ms, 900);
        assert_eq!(cfg.voice.microphone_device, None);
        assert_eq!(cfg.voice.cloud_http_base_url, "");
        assert_eq!(cfg.voice.cloud_http_model, "whisper-large-v3-turbo");
        assert_eq!(cfg.voice.cloud_stream_provider, "deepgram");
        assert_eq!(cfg.voice.cloud_stream_model, "");
        assert_eq!(cfg.voice.hybrid_final_engine, "cloud-http");

        assert_eq!(cfg.brain.provider, "auto");
        assert_eq!(cfg.brain.opencode_url, "http://127.0.0.1:28894");
        assert_eq!(
            cfg.brain.opencode_password_file,
            r"%USERPROFILE%\.config\opencode\service.json"
        );
        assert_eq!(cfg.brain.language, "cs");
        assert!(cfg.brain.vision);
        assert_eq!(cfg.brain.confirm_timeout_secs, 30);
        assert_eq!(cfg.brain.fast_model, "");
        assert!(cfg.brain.adaptive_effort);
        assert_eq!(cfg.brain.openai_compatible_base_url, "");
        assert_eq!(cfg.brain.ollama_url, "");

        assert_eq!(cfg.autonomy.level, 2);
        assert!(!cfg.autonomy.allow_passwords);
        assert!(!cfg.autonomy.allow_payments);
        assert!(!cfg.autonomy.allow_send_without_confirm);
        assert!(cfg.autonomy.per_app_notes.is_empty());

        assert_eq!(cfg.appearance.theme, "dark");
        assert_eq!(cfg.appearance.accent, "amber");
        assert_eq!(cfg.appearance.chip_position, "bottom");
        assert!(cfg.appearance.listening_animation);
        assert!(cfg.appearance.control_frame);
        assert_eq!(cfg.appearance.control_frame_opacity, 0.85);

        assert!(cfg.mcp.enabled);
        assert_eq!(cfg.mcp.port, 8766);
        assert!(!cfg.mcp.allow_drive);

        // Defaults are already fully valid.
        let mut validated = cfg.clone();
        validated.validate();
        assert_eq!(validated, cfg);
    }

    #[test]
    fn default_config_helper_matches_default() {
        assert_eq!(default_config(), PilotConfig::default());
        assert_eq!(GeneralConfig::default(), default_config().general);
        assert_eq!(VoiceConfig::default(), default_config().voice);
        assert_eq!(BrainConfig::default(), default_config().brain);
        assert_eq!(AppearanceConfig::default(), default_config().appearance);
        assert_eq!(McpConfig::default(), default_config().mcp);
    }

    #[test]
    fn stt_engine_kind_kebab_serde_and_parse() {
        let cases = [
            (SttEngineKind::LocalGpu, "local-gpu"),
            (SttEngineKind::LocalCpu, "local-cpu"),
            (SttEngineKind::NativeOnnx, "native-onnx"),
            (SttEngineKind::CloudHttp, "cloud-http"),
            (SttEngineKind::CloudStream, "cloud-stream"),
            (SttEngineKind::Hybrid, "hybrid"),
        ];
        assert_eq!(SttEngineKind::ALL.len(), 6);
        for (kind, text) in cases {
            assert_eq!(kind.as_str(), text);
            assert_eq!(kind.to_string(), text);
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{text}\""));
            let back: SttEngineKind = serde_json::from_str(&format!("\"{text}\"")).unwrap();
            assert_eq!(back, kind);
            assert_eq!(SttEngineKind::parse(text), Some(kind));
            assert_eq!(SttEngineKind::parse(&text.to_uppercase()), Some(kind));
            assert!(SttEngineKind::ALL.contains(&kind));
        }
        assert_eq!(SttEngineKind::parse("local_gpu"), Some(SttEngineKind::LocalGpu));
        assert_eq!(SttEngineKind::parse(" cloud-http "), Some(SttEngineKind::CloudHttp));
        assert_eq!(SttEngineKind::parse("bogus"), None);
        assert_eq!(SttEngineKind::parse(""), None);
        assert_eq!(SttEngineKind::default(), SttEngineKind::LocalGpu);
        assert!(serde_json::from_str::<SttEngineKind>("\"bogus\"").is_err());
    }

    #[test]
    fn default_json_roundtrip_and_contains_all_sections() {
        let cfg = default_config();
        let json = serde_json::to_string(&cfg).unwrap();
        for key in [
            "\"version\"",
            "\"general\"",
            "\"voice\"",
            "\"brain\"",
            "\"autonomy\"",
            "\"appearance\"",
            "\"mcp\"",
        ] {
            assert!(json.contains(key), "missing {key} in {json}");
        }
        let back: PilotConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn custom_config_serde_roundtrip() {
        let cfg = custom_config();
        let json = serde_json::to_string_pretty(&cfg).unwrap();
        let back: PilotConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);
        // The fixture itself is valid, so validation is a no-op.
        let mut validated = cfg.clone();
        validated.validate();
        assert_eq!(validated, cfg);
    }

    #[test]
    fn load_from_missing_file_returns_default_config() {
        let dir = TempDir::new("missing");
        let missing = dir.join("does-not-exist").join("config.json");
        let cfg = PilotConfig::load_from(&missing).unwrap();
        assert_eq!(cfg, PilotConfig::default());
    }

    #[test]
    fn load_from_malformed_json_returns_error_with_path() {
        let dir = TempDir::new("malformed");
        let file = dir.join("config.json");
        fs::write(&file, "{ not valid json").unwrap();
        let err = PilotConfig::load_from(&file).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("JSON"), "message: {message}");
        assert!(message.contains(&file.display().to_string()), "message: {message}");
        match &err {
            SettingsError::Parse { path, .. } => {
                assert_eq!(path, &file.display().to_string());
            }
            other => panic!("expected Parse error, got {other:?}"),
        }
    }

    #[test]
    fn load_from_empty_file_returns_error() {
        let dir = TempDir::new("empty");
        let file = dir.join("config.json");
        fs::write(&file, "").unwrap();
        let err = PilotConfig::load_from(&file).unwrap_err();
        assert!(matches!(err, SettingsError::Parse { .. }));
    }

    #[test]
    fn load_from_bom_prefixed_file_works() {
        let dir = TempDir::new("bom");
        let file = dir.join("config.json");
        fs::write(&file, "\u{feff}{\"general\":{\"language\":\"cs\"}}").unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.general.language, "cs");
    }

    #[test]
    fn load_from_partial_config_fills_defaults() {
        let dir = TempDir::new("partial");
        let file = dir.join("config.json");
        fs::write(
            &file,
            r#"{"general":{"language":"cs"},"voice":{"engine":"cloud-http"},"mcp":{"port":9000}}"#,
        )
        .unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "cs");
        assert!(cfg.general.close_to_tray);
        assert_eq!(cfg.voice.engine, SttEngineKind::CloudHttp);
        assert_eq!(cfg.voice.language, "cs");
        assert_eq!(cfg.voice.local_model, "small");
        assert_eq!(cfg.brain.provider, "auto");
        assert_eq!(cfg.brain.confirm_timeout_secs, 30);
        assert_eq!(cfg.autonomy.level, 2);
        assert_eq!(cfg.appearance.theme, "dark");
        assert_eq!(cfg.mcp.port, 9000);
        assert!(cfg.mcp.enabled);
    }

    #[test]
    fn load_from_older_and_missing_version_migrates_to_current() {
        let dir = TempDir::new("migrate");
        let file = dir.join("config.json");

        // Version 0 with custom values: fields survive, version is upgraded.
        fs::write(
            &file,
            r#"{"version":0,"general":{"language":"cs"},"mcp":{"port":9100,"enabled":false}}"#,
        )
        .unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "cs");
        assert_eq!(cfg.mcp.port, 9100);
        assert!(!cfg.mcp.enabled);

        // Missing version: defaults + migration.
        fs::write(&file, r#"{"general":{"language":"cs"}}"#).unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "cs");
        assert_eq!(cfg.voice.engine, SttEngineKind::LocalGpu);

        // Future version numbers are normalised back to the supported schema.
        fs::write(&file, r#"{"version":42,"general":{"language":"cs"}}"#).unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "cs");
    }

    #[test]
    fn load_from_unknown_fields_are_ignored() {
        let dir = TempDir::new("unknown");
        let file = dir.join("config.json");
        fs::write(
            &file,
            r#"{
                "version": 1,
                "future_section": {"enabled": true, "nested": [1, 2, 3]},
                "general": {"language": "cs", "new_flag": "ignored"},
                "voice": {"engine": "hybrid", "experimental": 7},
                "autonomy": {"level": 3, "extra": null}
            }"#,
        )
        .unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.general.language, "cs");
        assert_eq!(cfg.voice.engine, SttEngineKind::Hybrid);
        assert_eq!(cfg.autonomy.level, 3);
        // Saving omits the unknown fields.
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("future_section"));
        assert!(!saved.contains("new_flag"));
        assert!(!saved.contains("experimental"));
    }

    #[test]
    fn load_from_invalid_values_are_sanitized() {
        let dir = TempDir::new("sanitize-load");
        let file = dir.join("config.json");
        fs::write(
            &file,
            r#"{
                "version": 7,
                "general": {"language": "de"},
                "voice": {
                    "language": "xx",
                    "local_device": "tpu",
                    "vad_threshold": 5.0,
                    "silence_ms": 1,
                    "cloud_http_model": "  ",
                    "cloud_stream_provider": "",
                    "hybrid_final_engine": "bogus"
                },
                "brain": {"confirm_timeout_secs": 1, "opencode_url": "  "},
                "autonomy": {"level": 9},
                "appearance": {"theme": "neon", "accent": "red", "control_frame_opacity": 4.0},
                "mcp": {"port": 80}
            }"#,
        )
        .unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "en");
        assert_eq!(cfg.voice.language, "cs");
        assert_eq!(cfg.voice.local_device, "auto");
        assert_eq!(cfg.voice.vad_threshold, 0.2);
        assert_eq!(cfg.voice.silence_ms, 200);
        assert_eq!(cfg.voice.cloud_http_model, "whisper-large-v3-turbo");
        assert_eq!(cfg.voice.cloud_stream_provider, "deepgram");
        assert_eq!(cfg.voice.hybrid_final_engine, "cloud-http");
        assert_eq!(cfg.brain.confirm_timeout_secs, 5);
        assert_eq!(cfg.brain.opencode_url, "http://127.0.0.1:28894");
        assert_eq!(cfg.autonomy.level, 4);
        assert_eq!(cfg.appearance.theme, "dark");
        assert_eq!(cfg.appearance.accent, "amber");
        assert_eq!(cfg.appearance.control_frame_opacity, 1.0);
        assert_eq!(cfg.mcp.port, 1024);
    }

    #[test]
    fn save_to_creates_parent_dirs_and_writes_pretty_utf8_with_newline() {
        let dir = TempDir::new("save-pretty");
        let nested = dir.join("nested").join("deeper");
        let file = nested.join("config.json");
        let mut cfg = default_config();
        cfg.general.language = "cs".into();
        cfg.autonomy.per_app_notes = vec![AppNote {
            app: "poznámky".into(),
            note: "Poznámka — účty a maily".into(),
        }];
        cfg.save_to(&file).unwrap();

        let raw = fs::read_to_string(&file).unwrap();
        assert!(raw.starts_with("{\n  \"version\": 1,"), "raw start: {}", &raw[..40.min(raw.len())]);
        assert!(raw.ends_with("}\n"));
        assert!(raw.contains("Poznámka — účty a maily"));
        // Pretty JSON uses two-space indentation.
        assert!(raw.contains("\n  \"general\": {"));
        // No temporary sibling files remain.
        let entries: Vec<_> = fs::read_dir(&nested).unwrap().collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].as_ref().unwrap().file_name(), "config.json");
        // Valid JSON with all fields.
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["voice"]["engine"], "local-gpu");
    }

    #[test]
    fn save_to_then_load_from_roundtrips_custom_config() {
        let dir = TempDir::new("save-load");
        let file = dir.join("settings").join("config.json");
        let cfg = custom_config();
        cfg.save_to(&file).unwrap();
        let loaded = PilotConfig::load_from(&file).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn save_to_overwrites_existing_atomically_without_leftover_temp_files() {
        let dir = TempDir::new("overwrite");
        let file = dir.join("config.json");

        let mut first = default_config();
        first.general.language = "cs".into();
        first.mcp.port = 8800;
        first.save_to(&file).unwrap();

        let mut second = default_config();
        second.general.language = "en".into();
        second.mcp.port = 9900;
        second.save_to(&file).unwrap();

        let loaded = PilotConfig::load_from(&file).unwrap();
        assert_eq!(loaded.general.language, "en");
        assert_eq!(loaded.mcp.port, 9900);

        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["config.json".to_string()]);
    }

    #[test]
    fn save_to_validates_copy_without_mutating_self() {
        let dir = TempDir::new("save-validates");
        let file = dir.join("config.json");
        let mut cfg = default_config();
        cfg.general.language = "de".into();
        cfg.mcp.port = 80;
        cfg.autonomy.level = 50;
        cfg.save_to(&file).unwrap();

        // Original is untouched.
        assert_eq!(cfg.general.language, "de");
        assert_eq!(cfg.mcp.port, 80);
        assert_eq!(cfg.autonomy.level, 50);

        // Persisted file is sanitized.
        let loaded = PilotConfig::load_from(&file).unwrap();
        assert_eq!(loaded.general.language, "en");
        assert_eq!(loaded.mcp.port, 1024);
        assert_eq!(loaded.autonomy.level, 4);
    }

    #[test]
    fn validate_clamps_ranges_and_whitelists_choices() {
        let mut cfg = default_config();
        cfg.version = 99;
        cfg.general.language = "DE".into();
        cfg.voice.engine = SttEngineKind::CloudStream;
        cfg.voice.language = "fr".into();
        cfg.voice.local_model = "   ".into();
        cfg.voice.local_device = "TPU".into();
        cfg.voice.vad_threshold = 2.0;
        cfg.voice.silence_ms = 10;
        cfg.voice.push_to_talk_key = "  ".into();
        cfg.voice.cloud_http_model = "".into();
        cfg.voice.cloud_stream_provider = "  ".into();
        cfg.voice.cloud_stream_model = "  nova-3 ".into();
        cfg.voice.hybrid_final_engine = "  ".into();
        cfg.brain.provider = "".into();
        cfg.brain.opencode_url = "   ".into();
        cfg.brain.language = "de".into();
        cfg.brain.confirm_timeout_secs = 1;
        cfg.brain.fast_model = "  fast ".into();
        cfg.autonomy.level = 250;
        cfg.appearance.theme = "NEON".into();
        cfg.appearance.accent = "red".into();
        cfg.appearance.chip_position = "left".into();
        cfg.appearance.control_frame_opacity = 2.5;
        cfg.mcp.port = 80;
        cfg.validate();

        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "en");
        assert_eq!(cfg.voice.engine, SttEngineKind::CloudStream);
        assert_eq!(cfg.voice.language, "cs");
        assert_eq!(cfg.voice.local_model, "small");
        assert_eq!(cfg.voice.local_device, "auto");
        assert_eq!(cfg.voice.vad_threshold, 0.2);
        assert_eq!(cfg.voice.silence_ms, 200);
        assert_eq!(cfg.voice.push_to_talk_key, "f9");
        assert_eq!(cfg.voice.cloud_http_model, "whisper-large-v3-turbo");
        assert_eq!(cfg.voice.cloud_stream_provider, "deepgram");
        assert_eq!(cfg.voice.cloud_stream_model, "nova-3");
        assert_eq!(cfg.voice.hybrid_final_engine, "cloud-http");
        assert_eq!(cfg.brain.provider, "auto");
        assert_eq!(cfg.brain.opencode_url, "http://127.0.0.1:28894");
        assert_eq!(cfg.brain.language, "cs");
        assert_eq!(cfg.brain.confirm_timeout_secs, 5);
        assert_eq!(cfg.brain.fast_model, "fast");
        assert_eq!(cfg.autonomy.level, 4);
        assert_eq!(cfg.appearance.theme, "dark");
        assert_eq!(cfg.appearance.accent, "amber");
        assert_eq!(cfg.appearance.chip_position, "bottom");
        assert_eq!(cfg.appearance.control_frame_opacity, 1.0);
        assert_eq!(cfg.mcp.port, 1024);
    }

    #[test]
    fn validate_normalizes_languages_and_preserves_valid_choices() {
        let mut cfg = default_config();
        cfg.general.language = " CS-cz ".into();
        cfg.voice.language = "EN-us".into();
        cfg.brain.language = " CS ".into();
        cfg.voice.engine = SttEngineKind::Hybrid;
        cfg.voice.local_model = " medium ".into();
        cfg.voice.local_device = " CUDA ".into();
        cfg.voice.push_to_talk_key = " F10 ".into();
        cfg.voice.cloud_http_base_url = " https://api.groq.com/openai/v1 ".into();
        cfg.voice.hybrid_final_engine = " local-gpu ".into();
        cfg.voice.microphone_device = Some("  USB Mic  ".into());
        cfg.brain.opencode_password_file = "  C:\\keys\\service.json  ".into();
        cfg.appearance.theme = " Light ".into();
        cfg.appearance.accent = " Violet ".into();
        cfg.appearance.chip_position = " Top ".into();
        cfg.appearance.control_frame_opacity = 0.5;
        cfg.voice.vad_threshold = 0.05;
        cfg.voice.silence_ms = 1200;
        cfg.brain.confirm_timeout_secs = 45;
        cfg.mcp.port = 9000;
        cfg.autonomy.level = 3;
        cfg.validate();

        assert_eq!(cfg.general.language, "cs");
        assert_eq!(cfg.voice.language, "en");
        assert_eq!(cfg.brain.language, "cs");
        assert_eq!(cfg.voice.engine, SttEngineKind::Hybrid);
        assert_eq!(cfg.voice.local_model, "medium");
        assert_eq!(cfg.voice.local_device, "cuda");
        assert_eq!(cfg.voice.push_to_talk_key, "f10");
        assert_eq!(cfg.voice.cloud_http_base_url, "https://api.groq.com/openai/v1");
        assert_eq!(cfg.voice.hybrid_final_engine, "local-gpu");
        assert_eq!(cfg.voice.microphone_device.as_deref(), Some("USB Mic"));
        assert_eq!(cfg.brain.opencode_password_file, r"C:\keys\service.json");
        assert_eq!(cfg.appearance.theme, "light");
        assert_eq!(cfg.appearance.accent, "violet");
        assert_eq!(cfg.appearance.chip_position, "top");
        assert_eq!(cfg.appearance.control_frame_opacity, 0.5);
        assert_eq!(cfg.voice.vad_threshold, 0.05);
        assert_eq!(cfg.voice.silence_ms, 1200);
        assert_eq!(cfg.brain.confirm_timeout_secs, 45);
        assert_eq!(cfg.mcp.port, 9000);
        assert_eq!(cfg.autonomy.level, 3);

        // Remaining whitelist values are preserved too.
        for theme in ["dark", "light", "system"] {
            let mut c = default_config();
            c.appearance.theme = theme.into();
            c.validate();
            assert_eq!(c.appearance.theme, theme);
        }
        for accent in ["amber", "indigo", "cyan", "violet"] {
            let mut c = default_config();
            c.appearance.accent = accent.into();
            c.validate();
            assert_eq!(c.appearance.accent, accent);
        }
        for device in ["auto", "cuda", "cpu"] {
            let mut c = default_config();
            c.voice.local_device = device.into();
            c.validate();
            assert_eq!(c.voice.local_device, device);
        }
    }

    #[test]
    fn validate_handles_non_finite_and_boundary_values() {
        // Lower bounds.
        let mut low = default_config();
        low.voice.vad_threshold = 0.0001;
        low.voice.silence_ms = 0;
        low.brain.confirm_timeout_secs = 0;
        low.appearance.control_frame_opacity = 0.0;
        low.mcp.port = 0;
        low.validate();
        assert_eq!(low.voice.vad_threshold, 0.001);
        assert_eq!(low.voice.silence_ms, 200);
        assert_eq!(low.brain.confirm_timeout_secs, 5);
        assert_eq!(low.appearance.control_frame_opacity, 0.0);
        assert_eq!(low.mcp.port, 1024);

        // Upper bounds.
        let mut high = default_config();
        high.voice.vad_threshold = 0.5;
        high.voice.silence_ms = 99_999;
        high.brain.confirm_timeout_secs = 1000;
        high.appearance.control_frame_opacity = -1.0;
        high.mcp.port = 65535;
        high.validate();
        assert_eq!(high.voice.vad_threshold, 0.2);
        assert_eq!(high.voice.silence_ms, 5000);
        assert_eq!(high.brain.confirm_timeout_secs, 300);
        assert_eq!(high.appearance.control_frame_opacity, 0.0);
        assert_eq!(high.mcp.port, 65535);

        // Non-finite floats fall back to their defaults.
        let mut weird = default_config();
        weird.voice.vad_threshold = f32::NAN;
        weird.appearance.control_frame_opacity = f32::NAN;
        weird.validate();
        assert_eq!(weird.voice.vad_threshold, 0.012);
        assert_eq!(weird.appearance.control_frame_opacity, 0.85);

        let mut infinite = default_config();
        infinite.voice.vad_threshold = f32::INFINITY;
        infinite.appearance.control_frame_opacity = f32::NEG_INFINITY;
        infinite.validate();
        assert_eq!(infinite.voice.vad_threshold, 0.012);
        assert_eq!(infinite.appearance.control_frame_opacity, 0.85);

        // Exact boundaries stay untouched.
        let mut exact = default_config();
        exact.voice.vad_threshold = 0.001;
        exact.voice.silence_ms = 5000;
        exact.brain.confirm_timeout_secs = 300;
        exact.appearance.control_frame_opacity = 1.0;
        exact.mcp.port = 1024;
        let before = exact.clone();
        exact.validate();
        assert_eq!(exact, before);
    }

    #[test]
    fn validate_normalizes_strings_and_microphone_device() {
        let mut cfg = default_config();
        cfg.voice.microphone_device = Some("   ".into());
        cfg.voice.cloud_http_base_url = "  https://example.test/v1  ".into();
        cfg.voice.cloud_stream_model = "  ".into();
        cfg.brain.provider = "  opencode:openai/gpt-5  ".into();
        cfg.brain.fast_model = "   ".into();
        cfg.validate();
        assert_eq!(cfg.voice.microphone_device, None);
        assert_eq!(cfg.voice.cloud_http_base_url, "https://example.test/v1");
        assert_eq!(cfg.voice.cloud_stream_model, "");
        assert_eq!(cfg.brain.provider, "opencode:openai/gpt-5");
        assert_eq!(cfg.brain.fast_model, "");

        cfg.voice.microphone_device = Some("  Headset  ".into());
        cfg.validate();
        assert_eq!(cfg.voice.microphone_device.as_deref(), Some("Headset"));
    }

    #[test]
    fn validate_sanitizes_autonomy_notes_and_level() {
        let mut cfg = default_config();
        cfg.autonomy.level = 9;
        cfg.autonomy.per_app_notes = vec![
            AppNote {
                app: "  explorer ".into(),
                note: "  Pozor na mazání ".into(),
            },
            AppNote {
                app: "   ".into(),
                note: "orphan".into(),
            },
            AppNote {
                app: "bank".into(),
                note: "  ".into(),
            },
        ];
        cfg.validate();
        assert_eq!(cfg.autonomy.level, 4);
        assert_eq!(
            cfg.autonomy.per_app_notes,
            vec![
                AppNote {
                    app: "explorer".into(),
                    note: "Pozor na mazání".into(),
                },
                AppNote {
                    app: "bank".into(),
                    note: String::new(),
                },
            ]
        );
    }

    #[test]
    fn validate_is_idempotent() {
        let mut cfg = default_config();
        cfg.version = 0;
        cfg.general.language = "  FR ".into();
        cfg.voice.language = "DE".into();
        cfg.voice.local_model = " ".into();
        cfg.voice.local_device = "vulkan".into();
        cfg.voice.push_to_talk_key = "".into();
        cfg.voice.vad_threshold = 9.0;
        cfg.voice.silence_ms = 1;
        cfg.voice.microphone_device = Some("  ".into());
        cfg.voice.cloud_http_model = "".into();
        cfg.voice.cloud_stream_provider = "".into();
        cfg.voice.hybrid_final_engine = "weird".into();
        cfg.brain.provider = "".into();
        cfg.brain.opencode_url = "".into();
        cfg.brain.language = "??".into();
        cfg.brain.confirm_timeout_secs = 9999;
        cfg.autonomy.level = 77;
        cfg.autonomy.per_app_notes = vec![
            AppNote { app: " a ".into(), note: " b ".into() },
            AppNote { app: "".into(), note: "x".into() },
        ];
        cfg.appearance.theme = "solarized".into();
        cfg.appearance.accent = "pink".into();
        cfg.appearance.chip_position = "middle".into();
        cfg.appearance.control_frame_opacity = f32::NAN;
        cfg.mcp.port = 1;

        let mut once = cfg.clone();
        once.validate();
        let mut twice = once.clone();
        twice.validate();
        assert_eq!(once, twice);
        let thrice: PilotConfig = serde_json::from_str(&serde_json::to_string(&once).unwrap()).unwrap();
        let mut thrice_validated = thrice.clone();
        thrice_validated.validate();
        assert_eq!(thrice_validated, once);
        assert_eq!(thrice, once);

        let mut defaulted = default_config();
        defaulted.validate();
        let mut defaulted_twice = defaulted.clone();
        defaulted_twice.validate();
        assert_eq!(defaulted, defaulted_twice);
        assert_eq!(defaulted, PilotConfig::default());
    }

    #[test]
    fn serde_missing_new_fields_uses_defaults() {
        let dir = TempDir::new("missing-new-fields");
        let file = dir.join("config.json");
        // Old schema: neither the new general flags nor the brain URLs exist.
        let old_json = r#"{
            "version": 1,
            "general": {
                "language": "cs",
                "start_with_windows": true,
                "close_to_tray": false,
                "check_updates_on_start": false
            },
            "brain": {
                "provider": "auto",
                "opencode_url": "http://127.0.0.1:28894",
                "opencode_password_file": "",
                "language": "cs",
                "vision": true,
                "confirm_timeout_secs": 30,
                "fast_model": ""
            }
        }"#;

        let direct: PilotConfig = serde_json::from_str(old_json).unwrap();
        assert!(!direct.general.onboarding_completed);
        assert!(!direct.general.consent_given);
        assert_eq!(direct.brain.openai_compatible_base_url, "");
        assert_eq!(direct.brain.ollama_url, "");

        fs::write(&file, old_json).unwrap();
        let loaded = PilotConfig::load_from(&file).unwrap();
        assert_eq!(loaded.general.language, "cs");
        assert!(loaded.general.start_with_windows);
        assert!(!loaded.general.onboarding_completed);
        assert!(!loaded.general.consent_given);
        assert_eq!(loaded.brain.openai_compatible_base_url, "");
        assert_eq!(loaded.brain.ollama_url, "");
        assert_eq!(loaded.brain.opencode_url, "http://127.0.0.1:28894");
    }

    #[test]
    fn save_load_roundtrip_includes_onboarding_consent_and_urls() {
        let dir = TempDir::new("new-fields-roundtrip");
        let file = dir.join("config.json");
        let mut cfg = default_config();
        cfg.general.onboarding_completed = true;
        cfg.general.consent_given = true;
        cfg.brain.openai_compatible_base_url = " https://api.example.test/v1 ".into();
        cfg.brain.ollama_url = " http://localhost:11434 ".into();
        cfg.save_to(&file).unwrap();

        let raw = fs::read_to_string(&file).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["general"]["onboarding_completed"], true);
        assert_eq!(value["general"]["consent_given"], true);
        assert_eq!(value["brain"]["openai_compatible_base_url"], "https://api.example.test/v1");
        assert_eq!(value["brain"]["ollama_url"], "http://localhost:11434");

        let loaded = PilotConfig::load_from(&file).unwrap();
        assert!(loaded.general.onboarding_completed);
        assert!(loaded.general.consent_given);
        assert_eq!(loaded.brain.openai_compatible_base_url, "https://api.example.test/v1");
        assert_eq!(loaded.brain.ollama_url, "http://localhost:11434");
    }

    #[test]
    fn validate_trims_and_clears_invalid_urls_and_keeps_consent_flags() {
        let mut cfg = default_config();
        cfg.general.onboarding_completed = true;
        cfg.general.consent_given = false;
        cfg.brain.openai_compatible_base_url = "  https://api.example.test/v1  ".into();
        cfg.brain.ollama_url = "  http://127.0.0.1:11434  ".into();
        cfg.validate();
        assert_eq!(cfg.brain.openai_compatible_base_url, "https://api.example.test/v1");
        assert_eq!(cfg.brain.ollama_url, "http://127.0.0.1:11434");
        assert!(cfg.general.onboarding_completed);
        assert!(!cfg.general.consent_given);
        // Validation is idempotent and does not force consent.
        let once = cfg.clone();
        cfg.validate();
        assert_eq!(cfg, once);

        for bad in [
            "ftp://example.test",
            "file:///c:/keys",
            "ws://127.0.0.1:11434",
            "example.test:11434",
            "http://",
            "https:///path",
            "http://bad host",
            "not a url",
        ] {
            let mut c = default_config();
            c.general.consent_given = true;
            c.brain.openai_compatible_base_url = bad.into();
            c.brain.ollama_url = bad.into();
            c.validate();
            assert_eq!(c.brain.openai_compatible_base_url, "", "accepted {bad:?}");
            assert_eq!(c.brain.ollama_url, "", "accepted {bad:?}");
            assert!(c.general.consent_given);
        }

        let mut empty = default_config();
        empty.brain.openai_compatible_base_url = "   ".into();
        empty.brain.ollama_url = "   ".into();
        empty.validate();
        assert_eq!(empty.brain.openai_compatible_base_url, "");
        assert_eq!(empty.brain.ollama_url, "");
    }

    #[test]
    fn load_from_old_config_without_new_fields_is_sanitized() {
        let dir = TempDir::new("old-config");
        let file = dir.join("config.json");
        fs::write(
            &file,
            r#"{
                "version": 0,
                "general": {"language": "cs"},
                "brain": {
                    "opencode_url": " http://127.0.0.1:28894 ",
                    "openai_compatible_base_url": "  ftp://bad  ",
                    "ollama_url": "  http://localhost:11434  "
                }
            }"#,
        )
        .unwrap();
        let cfg = PilotConfig::load_from(&file).unwrap();
        assert_eq!(cfg.version, CONFIG_VERSION);
        assert_eq!(cfg.general.language, "cs");
        assert!(!cfg.general.onboarding_completed);
        assert!(!cfg.general.consent_given);
        assert_eq!(cfg.brain.opencode_url, "http://127.0.0.1:28894");
        assert_eq!(cfg.brain.openai_compatible_base_url, "");
        assert_eq!(cfg.brain.ollama_url, "http://localhost:11434");
    }

    #[test]
    fn config_path_env_override_appdata_home_and_load_save() {
        struct RestoreEnv(Vec<(&'static str, Option<OsString>)>);
        impl Drop for RestoreEnv {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(value) => std::env::set_var(name, value),
                        None => std::env::remove_var(name),
                    }
                }
            }
        }

        let names = ["PILOT_CONFIG_PATH", "APPDATA", "HOME", "USERPROFILE"];
        let _restore = RestoreEnv(names.iter().map(|name| (*name, std::env::var_os(name))).collect());
        let dir = TempDir::new("config-path");

        // 1. Explicit env override wins and save()/load() use it.
        let custom = dir.join("custom").join("my-config.json");
        std::env::set_var("PILOT_CONFIG_PATH", &custom);
        assert_eq!(PilotConfig::config_path(), custom);
        let mut cfg = default_config();
        cfg.general.language = "cs".into();
        cfg.mcp.port = 9200;
        cfg.save().unwrap();
        assert!(custom.exists());
        let loaded = PilotConfig::load().unwrap();
        assert_eq!(loaded.general.language, "cs");
        assert_eq!(loaded.mcp.port, 9200);

        // 2. Empty override is ignored; APPDATA\Pilot\config.json is used.
        std::env::set_var("PILOT_CONFIG_PATH", "");
        let appdata = dir.join("AppData");
        std::env::set_var("APPDATA", &appdata);
        assert_eq!(
            PilotConfig::config_path(),
            appdata.join("Pilot").join("config.json")
        );

        // 3. Without APPDATA, HOME/.config/pilot/config.json is used.
        std::env::remove_var("APPDATA");
        let home = dir.join("Home");
        std::env::set_var("HOME", &home);
        assert_eq!(
            PilotConfig::config_path(),
            home.join(".config").join("pilot").join("config.json")
        );

        // 4. Without HOME, USERPROFILE/.config/pilot/config.json is the fallback.
        std::env::remove_var("HOME");
        let profile = dir.join("Profile");
        std::env::set_var("USERPROFILE", &profile);
        assert_eq!(
            PilotConfig::config_path(),
            profile.join(".config").join("pilot").join("config.json")
        );
    }

    #[test]
    fn saved_json_contains_no_secret_values() {
        let dir = TempDir::new("no-secrets");
        let file = dir.join("config.json");

        let cloud_secret = "sk-test-SUPER-SECRET-cloud-key";
        let mcp_secret = "mcp-SECRET-token-42";
        let store = MemorySecretStore::new();
        store.set("cloud_http_api_key", cloud_secret).unwrap();
        store.set("mcp_token", mcp_secret).unwrap();

        let mut cfg = default_config();
        cfg.voice.cloud_http_base_url = "https://api.groq.com/openai/v1".into();
        cfg.save_to(&file).unwrap();
        let raw = fs::read_to_string(&file).unwrap();

        // Secrets stored via SecretStore never leak into config.json.
        assert!(!raw.contains(cloud_secret));
        assert!(!raw.contains(mcp_secret));
        assert!(!raw.contains("SUPER-SECRET"));
        assert!(!raw.contains("SECRET-token"));
        // The schema has no dedicated secret fields either (only the path to
        // the OpenCode service.json).
        assert!(!raw.contains("\"api_key\""));
        assert!(!raw.contains("\"token\""));
        assert!(!raw.contains("\"secret\""));
        assert!(!raw.contains("\"password\""));
        // Secret store itself still holds the values.
        assert_eq!(store.get("cloud_http_api_key").unwrap().as_deref(), Some(cloud_secret));
        assert_eq!(store.get("mcp_token").unwrap().as_deref(), Some(mcp_secret));
    }

    #[test]
    fn overlay_defaults_avoid_chip_listening_overlap_and_customize_cleanly() {
        let cfg = default_config();
        let o = &cfg.appearance.overlays;
        assert_eq!((o.chip.x, o.chip.y), (0.5, 0.70));
        assert_eq!((o.listening.x, o.listening.y), (0.5, 0.896));
        assert_eq!((o.confirm.x, o.confirm.y), (0.88, 0.88));
        assert_eq!(o.chip.scale, 1.0);
        assert_eq!(o.chip.opacity, 1.0);
        assert_eq!(o.chip.color, "");
        assert_eq!(o.control_frame.thickness, 1.0);
        assert_eq!(o.control_frame.color, "");

        let mut parsed: PilotConfig = serde_json::from_str(
            r##"{"appearance":{"theme":"light","overlays":{"chip":{"x":0.1,"y":0.2,"scale":1.4,"opacity":0.7,"color":"#AABBCC"}}}}"##,
        )
        .unwrap();
        parsed.validate();
        assert_eq!(parsed.appearance.overlays.chip.color, "#aabbcc");
        assert_eq!(parsed.appearance.overlays.chip.scale, 1.4);
        // Unspecified elements fall back to defaults.
        assert_eq!(
            parsed.appearance.overlays.listening,
            OverlayLayoutConfig::default().listening
        );

        // Old JSON without `overlays` keeps loading with defaults.
        let old: PilotConfig = serde_json::from_str(
            r#"{"appearance":{"theme":"dark","accent":"amber","chip_position":"bottom","control_frame_opacity":0.5}}"#,
        )
        .unwrap();
        assert_eq!(old.appearance.overlays, OverlayLayoutConfig::default());
    }

    #[test]
    fn overlay_validation_clamps_ranges_and_sanitizes_colors() {
        let mut cfg = default_config();
        cfg.appearance.overlays.chip.x = 5.0;
        cfg.appearance.overlays.chip.y = -2.0;
        cfg.appearance.overlays.chip.scale = 9.0;
        cfg.appearance.overlays.chip.opacity = 0.01;
        cfg.appearance.overlays.chip.color = " #FF00aa ".into();
        cfg.appearance.overlays.listening.x = f32::NAN;
        cfg.appearance.overlays.listening.y = f32::INFINITY;
        cfg.appearance.overlays.listening.scale = 0.1;
        cfg.appearance.overlays.listening.opacity = 2.0;
        cfg.appearance.overlays.listening.color = "red".into();
        cfg.appearance.overlays.control_frame.color = "#12345".into();
        cfg.appearance.overlays.control_frame.thickness = 10.0;
        cfg.validate();
        let o = &cfg.appearance.overlays;
        assert_eq!((o.chip.x, o.chip.y), (1.0, 0.0));
        assert_eq!(o.chip.scale, 1.6);
        assert_eq!(o.chip.opacity, 0.35);
        assert_eq!(o.chip.color, "#ff00aa");
        assert_eq!((o.listening.x, o.listening.y), (0.5, 0.896));
        assert_eq!(o.listening.scale, 0.6);
        assert_eq!(o.listening.opacity, 1.0);
        assert_eq!(o.listening.color, "");
        assert_eq!(o.control_frame.color, "");
        assert_eq!(o.control_frame.thickness, 2.0);
    }

    #[test]
    fn debug_config_defaults_serde_and_clamp() {
        let cfg = default_config();
        assert!(!cfg.debug.enabled);
        assert!(cfg.debug.save_screenshots);
        assert_eq!(cfg.debug.max_traces, 20);

        let parsed: PilotConfig = serde_json::from_str(
            r#"{"debug":{"enabled":true,"save_screenshots":false,"max_traces":500}}"#,
        )
        .unwrap();
        assert!(parsed.debug.enabled);
        assert!(!parsed.debug.save_screenshots);
        let mut cfg = parsed;
        cfg.validate();
        assert_eq!(cfg.debug.max_traces, 100);
        cfg.debug.max_traces = 0;
        cfg.validate();
        assert_eq!(cfg.debug.max_traces, 1);

        // Old JSON without `debug` falls back to defaults.
        let old: PilotConfig = serde_json::from_str(r#"{"general":{"language":"cs"}}"#).unwrap();
        assert_eq!(old.debug, DebugConfig::default());
    }
}
