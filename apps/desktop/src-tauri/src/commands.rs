//! Tauri commands exposed to the Pilot Settings window.
//!
//! Everything here is `Send`-friendly and avoids blocking the UI thread:
//! network checks, installer launches and provider preflights run either as
//! async futures or on `tokio::task::spawn_blocking`.

use std::path::{Path, PathBuf};

use pilot_settings::{AppearanceConfig, PilotConfig, SecretStore};
use pilot_update::{UpdateClient, UpdateStatus};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::state::{self, AppState, StatusSnapshot, SttTestSnapshot};

/// Secret store keys the frontend may read/write (kept in sync with
/// `src/lib/types.ts::SECRET_KEYS`). Only used for diagnostics reporting.
const KNOWN_SECRET_KEYS: [&str; 7] = [
    "stt_cloud_http_api_key",
    "stt_cloud_stream_api_key",
    "brain_openai_api_key",
    "brain_openrouter_api_key",
    "brain_deepseek_api_key",
    "brain_openai_compatible_api_key",
    "mcp_token",
];

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// Returns the currently loaded, validated configuration.
#[tauri::command]
pub fn get_config(state: State<'_, AppState>) -> Result<PilotConfig, String> {
    Ok(state.config())
}

/// Validates, persists and applies a configuration update.
///
/// Also registers/unregisters Windows autostart to match
/// `general.start_with_windows` (best effort) and broadcasts `pilot://status`
/// with the updated provider.
#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut config: PilotConfig,
) -> Result<PilotConfig, String> {
    config.validate();
    config.save().map_err(|error| error.to_string())?;
    let normalized = state.set_config(config);
    state.bump_generation();
    apply_autostart(&app, normalized.general.start_with_windows);
    let snapshot = state.status();
    state::emit_status(&app, &snapshot);
    Ok(normalized)
}

/// Enables or disables autostart registration; logs and ignores failures
/// (for example when the registry is unavailable in a portable/dev run).
pub(crate) fn apply_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    match manager.is_enabled() {
        Ok(current) if current == enabled => return,
        Ok(_) => {}
        Err(error) => eprintln!("[pilot-desktop] autostart state unavailable: {error}"),
    }
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    if let Err(error) = result {
        eprintln!(
            "[pilot-desktop] autostart {} failed: {error}",
            if enabled { "enable" } else { "disable" }
        );
    }
}

// ---------------------------------------------------------------------------
// Persistent knowledge / memory
// ---------------------------------------------------------------------------

fn open_knowledge_store() -> Result<pilot_brain::knowledge::KnowledgeStore, String> {
    let path = pilot_brain::knowledge::default_knowledge_path();
    pilot_brain::knowledge::KnowledgeStore::load_strict(&path)
}

/// Returns all durable structured knowledge items Pilot has saved.
#[tauri::command]
pub fn get_knowledge() -> Result<Vec<pilot_brain::knowledge::KnowledgeEntry>, String> {
    open_knowledge_store()?.entries()
}

/// Full-text search with optional category filter (empty query lists recent).
#[tauri::command]
pub fn search_knowledge(
    query: String,
    category: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<pilot_brain::knowledge::KnowledgeEntry>, String> {
    open_knowledge_store()?.search(&query, category.as_deref(), limit.unwrap_or(100) as usize)
}

/// Category names with entry counts.
#[tauri::command]
pub fn get_knowledge_categories() -> Result<Vec<pilot_brain::knowledge::KnowledgeCategory>, String> {
    open_knowledge_store()?.categories()
}

/// Adds or updates a manual structured knowledge item and returns the list.
#[tauri::command]
pub fn add_knowledge_entry(
    category: String,
    title: String,
    text: String,
    tags: Vec<String>,
) -> Result<Vec<pilot_brain::knowledge::KnowledgeEntry>, String> {
    let mut store = open_knowledge_store()?;
    store.add(&category, &title, &text, &tags)?;
    store.entries()
}

/// Removes one knowledge item by ID and returns the remaining list.
#[tauri::command]
pub fn delete_knowledge_entry(
    id: u32,
) -> Result<Vec<pilot_brain::knowledge::KnowledgeEntry>, String> {
    let mut store = open_knowledge_store()?;
    store.forget(id)?;
    store.entries()
}

/// Removes all knowledge items and returns the empty list.
#[tauri::command]
pub fn clear_knowledge() -> Result<Vec<pilot_brain::knowledge::KnowledgeEntry>, String> {
    let mut store = open_knowledge_store()?;
    store.clear()?;
    store.entries()
}

// ---------------------------------------------------------------------------
// Scheduled / recurring automations
// ---------------------------------------------------------------------------

fn open_automation_store() -> Result<pilot_brain::automations::AutomationStore, String> {
    let path = pilot_brain::automations::default_automations_path();
    pilot_brain::automations::AutomationStore::load_strict(&path)
}

/// Returns all scheduled/recurring automations.
#[tauri::command]
pub fn get_automations() -> Result<Vec<pilot_brain::automations::Automation>, String> {
    open_automation_store()?.entries()
}

/// Creates a new automation from the Settings UI and returns all entries.
#[tauri::command]
pub fn add_automation(
    instruction: String,
    schedule_kind: String,
    interval_minutes: Option<u32>,
    time_of_day: Option<String>,
    run_at: Option<String>,
) -> Result<Vec<pilot_brain::automations::Automation>, String> {
    use pilot_brain::automations::ScheduleSpec;
    let spec = match schedule_kind.trim().to_ascii_lowercase().as_str() {
        "interval" | "every" => {
            let minutes = interval_minutes.unwrap_or(0);
            if minutes == 0 {
                return Err("Zadejte počet minut intervalu (alespoň 1).".to_string());
            }
            ScheduleSpec::Every {
                seconds: minutes.saturating_mul(60),
            }
        }
        "daily" => {
            let time = time_of_day.unwrap_or_default();
            if time.trim().is_empty() {
                return Err("Zadejte čas ve formátu HH:MM.".to_string());
            }
            ScheduleSpec::Daily { time_of_day: time }
        }
        "once" => {
            let at = run_at.unwrap_or_default();
            if at.trim().is_empty() {
                return Err("Zadejte datum a čas jednorázové automatizace.".to_string());
            }
            ScheduleSpec::Once { at }
        }
        other => return Err(format!("Neznámý typ plánu: {other}")),
    };
    let mut store = open_automation_store()?;
    store.add("", &instruction, &spec, pilot_brain::automations::now_epoch())?;
    store.entries()
}

#[tauri::command]
pub fn set_automation_enabled(
    id: u32,
    enabled: bool,
) -> Result<Vec<pilot_brain::automations::Automation>, String> {
    let mut store = open_automation_store()?;
    store.set_enabled(id, enabled)?;
    store.entries()
}

#[tauri::command]
pub fn delete_automation(
    id: u32,
) -> Result<Vec<pilot_brain::automations::Automation>, String> {
    let mut store = open_automation_store()?;
    store.remove(id)?;
    store.entries()
}

#[tauri::command]
pub fn run_automation_now(
    id: u32,
) -> Result<Vec<pilot_brain::automations::Automation>, String> {
    let mut store = open_automation_store()?;
    store.trigger_now(id)?;
    store.entries()
}

// ---------------------------------------------------------------------------
// Secrets (Windows Credential Manager via pilot-settings)
// ---------------------------------------------------------------------------

/// Validates secret key names: `[a-z0-9_.-]`, 1–64 characters.
pub fn validate_secret_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > 64 {
        return Err("Secret key must be between 1 and 64 characters long.".to_string());
    }
    if !key
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err("Secret key may only contain a-z, 0-9, '_', '.' and '-'.".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn set_secret(state: State<'_, AppState>, key: String, value: String) -> Result<(), String> {
    validate_secret_key(&key)?;
    if value.is_empty() {
        return Err("Secret value must not be empty.".to_string());
    }
    state
        .secret_store()
        .set(&key, &value)
        .map_err(|error| error.to_string())?;
    state.bump_generation();
    Ok(())
}

#[tauri::command]
pub fn secret_exists(state: State<'_, AppState>, key: String) -> Result<bool, String> {
    validate_secret_key(&key)?;
    state
        .secret_store()
        .get(&key)
        .map(|value| value.is_some_and(|secret| !secret.is_empty()))
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn delete_secret(state: State<'_, AppState>, key: String) -> Result<(), String> {
    validate_secret_key(&key)?;
    state
        .secret_store()
        .delete(&key)
        .map_err(|error| error.to_string())?;
    state.bump_generation();
    Ok(())
}

// ---------------------------------------------------------------------------
// Updates (pilot-update)
// ---------------------------------------------------------------------------

/// GitHub repository checked for releases (`PILOT_GITHUB_REPO` override).
pub fn update_repo() -> String {
    std::env::var("PILOT_GITHUB_REPO")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| pilot_update::DEFAULT_REPO.to_string())
}

/// Maps a [`UpdateStatus`] into the JSON contract consumed by the frontend.
pub fn update_status_json(current_fallback: &str, status: UpdateStatus) -> serde_json::Value {
    match status {
        UpdateStatus::UpToDate { current, latest } => serde_json::json!({
            "status": "up_to_date",
            "current": current,
            "latest": latest,
        }),
        UpdateStatus::NoReleases => serde_json::json!({
            "status": "no_releases",
            "current": current_fallback,
        }),
        UpdateStatus::Available {
            current,
            latest,
            release,
        } => serde_json::json!({
            "status": "available",
            "current": current,
            "latest": latest,
            "release": {
                "version": release.version,
                "tag": release.tag,
                "name": release.name,
                "notes": release.notes,
                "html_url": release.html_url,
                "installer_name": release.installer.as_ref().map(|asset| asset.name.clone()),
            },
        }),
    }
}

/// Checks GitHub Releases for a newer version than this shell build.
#[tauri::command]
pub async fn check_update() -> Result<serde_json::Value, String> {
    let current = env!("CARGO_PKG_VERSION");
    let client = UpdateClient::new(update_repo());
    let status = client
        .check(current)
        .await
        .map_err(|error| error.to_string())?;
    Ok(update_status_json(current, status))
}

/// Checks for an update, downloads the installer, verifies its SHA-256
/// checksum against the release's `SHA256SUMS` asset and runs the installer
/// silently. Returns a short status message for the UI.
#[tauri::command]
pub async fn install_update() -> Result<String, String> {
    let current = env!("CARGO_PKG_VERSION");
    let client = UpdateClient::new(update_repo());
    let status = client
        .check(current)
        .await
        .map_err(|error| error.to_string())?;
    let (latest, release) = match status {
        UpdateStatus::Available {
            latest, release, ..
        } => (latest, release),
        UpdateStatus::UpToDate { latest, .. } => {
            return Ok(format!("Pilot {latest} is already up to date."));
        }
        UpdateStatus::NoReleases => {
            return Err("No published Pilot release is available yet.".to_string());
        }
    };

    let destination = std::env::temp_dir().join("PilotUpdates");
    let downloaded = client
        .download(&release, &destination)
        .await
        .map_err(|error| error.to_string())?;

    // Running the installer blocks until it exits, so keep it off the async runtime.
    let installer_path = downloaded.path;
    tokio::task::spawn_blocking(move || pilot_update::run_installer(&installer_path))
        .await
        .map_err(|error| format!("Installer task failed: {error}"))?
        .map_err(|error| error.to_string())?;

    Ok(format!(
        "Pilot {latest} installer finished. Restart Pilot to use the new version."
    ))
}

// ---------------------------------------------------------------------------
// Runtime status / listening toggle
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> StatusSnapshot {
    state.status()
}

/// Pauses or resumes listening. Updates the state + tray menu label and emits
/// `pilot://status` and `pilot://toggle-listening`.
///
/// Runtime hook: the future voice loop should listen for
/// `pilot://toggle-listening` (or poll `AppState::is_listening()`) and
/// start/stop microphone capture accordingly; it then drives status with
/// `AppState::transition` + `state::emit_status`.
#[tauri::command]
pub fn set_listening(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<StatusSnapshot, String> {
    let snapshot = state.apply_listening(enabled);
    crate::tray::update_tray_toggle(&app, enabled);
    state::emit_status(&app, &snapshot);
    state::emit_toggle_listening(&app, enabled);
    Ok(snapshot)
}

// ---------------------------------------------------------------------------
// One-click MCP app-integration registry
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_mcp_catalog(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::mcp_registry::McpCatalogView, String> {
    let config = state.config();
    Ok(crate::mcp_registry::list_integrations(&app, &config).await)
}

#[tauri::command]
pub async fn install_mcp_catalog_entry(
    app: AppHandle,
    id: String,
) -> Result<crate::mcp_registry::McpCatalogView, String> {
    crate::mcp_registry::install_integration(&app, &id).await
}

#[tauri::command]
pub async fn remove_mcp_catalog_entry(
    app: AppHandle,
    id: String,
) -> Result<crate::mcp_registry::McpCatalogView, String> {
    crate::mcp_registry::remove_integration(&app, &id).await
}

// ---------------------------------------------------------------------------
// Brain / speech testing
// ---------------------------------------------------------------------------

/// Expands a leading `%USERPROFILE%` placeholder and resolves the OpenCode
/// `service.json` path. Empty values and the documented `%USERPROFILE%`
/// default fall back to the real home-directory path used by pilot-brain.
pub fn resolve_opencode_password_file(configured: &str, default_path: &Path) -> PathBuf {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        return default_path.to_path_buf();
    }
    if let Some(rest) = trimmed.strip_prefix("%USERPROFILE%") {
        let home = std::env::var("USERPROFILE")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|value| !value.trim().is_empty()));
        let Some(home) = home else {
            return default_path.to_path_buf();
        };
        let rest = rest.trim_start_matches(['\\', '/']);
        let mut path = PathBuf::from(home);
        for segment in rest.split(['\\', '/']).filter(|segment| !segment.is_empty()) {
            path.push(segment);
        }
        return path;
    }
    PathBuf::from(trimmed)
}

/// Uses the configured OpenCode URL when present, otherwise the pilot-brain default.
pub fn resolve_opencode_url(configured: &str, default_url: &str) -> String {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        default_url.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Looks up a provider environment variable, falling back to the matching
/// secret from the Windows Credential Manager (`brain_*_api_key`).
fn secret_or_env(secrets: &dyn SecretStore, env_name: &str) -> Option<String> {
    if let Ok(value) = std::env::var(env_name) {
        if !value.trim().is_empty() {
            return Some(value);
        }
    }
    let secret_key = match env_name {
        "OPENAI_API_KEY" => "brain_openai_api_key",
        "OPENROUTER_API_KEY" => "brain_openrouter_api_key",
        "DEEPSEEK_API_KEY" => "brain_deepseek_api_key",
        "PILOT_OPENAI_API_KEY" => "brain_openai_compatible_api_key",
        _ => return None,
    };
    secrets
        .get(secret_key)
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
}

/// Runs `pilot_brain::preflight_provider_with` for `spec`, using the saved
/// OpenCode URL / service.json path and secret-store API keys when present.
#[tauri::command]
pub async fn test_brain(state: State<'_, AppState>, spec: String) -> Result<String, String> {
    let config = state.config();
    let secrets = state.secret_store_arc();
    let spec = if spec.trim().is_empty() {
        config.brain.provider.clone()
    } else {
        spec.trim().to_string()
    };
    tokio::task::spawn_blocking(move || {
        let defaults = pilot_brain::BrainConfig::default();
        let url = resolve_opencode_url(&config.brain.opencode_url, &defaults.opencode_url);
        let password_file = resolve_opencode_password_file(
            &config.brain.opencode_password_file,
            &defaults.opencode_password_file,
        );
        let env_lookup = |name: &str| secret_or_env(secrets.as_ref(), name);
        pilot_brain::preflight_provider_with(&spec, &url, &password_file, &env_lookup)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("Preflight task failed: {error}"))?
}

/// Returns the current live STT test snapshot (used when the Voice page mounts).
#[tauri::command]
pub fn get_stt_test(state: State<'_, AppState>) -> SttTestSnapshot {
    state.stt_test_snapshot()
}

/// Starts a temporary live microphone test using the saved STT engine.
///
/// The voice runtime pauses regular listening, captures one utterance directly
/// into the speech engine (no brain, no actions) and emits `pilot://stt-test`
/// updates with live partials, the final transcript and timing.
#[tauri::command]
pub fn start_stt_test(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<SttTestSnapshot, String> {
    let config = state.config();
    if !config.general.consent_given {
        return Err("Consent is required before testing speech recognition.".to_string());
    }
    let snapshot = state.request_stt_test(config.voice.engine.as_str());
    state::emit_stt_test(&app, &snapshot);
    Ok(snapshot)
}

/// Requests the runtime to stop the active STT test (finishes the utterance if
/// speech was already detected, otherwise cancels).
#[tauri::command]
pub fn stop_stt_test(state: State<'_, AppState>) -> SttTestSnapshot {
    state.stop_stt_test()
}

// ---------------------------------------------------------------------------
// Debug & Logs (task traces)
// ---------------------------------------------------------------------------

/// Lists recorded task traces, newest first.
#[tauri::command]
pub fn list_debug_traces(state: State<'_, AppState>) -> Vec<crate::trace::DebugTraceInfo> {
    state.tracer().list_traces()
}

/// Builds an annotated Markdown debug report for one trace (latest when
/// `trace_id` is None), optionally including the user's bug note.
#[tauri::command]
pub fn get_debug_report(
    state: State<'_, AppState>,
    trace_id: Option<String>,
    note: Option<String>,
) -> Result<String, String> {
    state
        .tracer()
        .build_report(trace_id.as_deref(), note.as_deref(), env!("CARGO_PKG_VERSION"))
}

/// Opens the trace folder in Explorer (creating it when needed) and returns
/// its path.
#[tauri::command]
pub fn open_debug_folder(state: State<'_, AppState>) -> Result<String, String> {
    let root = state.tracer().trace_root();
    std::fs::create_dir_all(&root)
        .map_err(|error| format!("Could not create the debug folder: {error}"))?;
    open::that_detached(&root)
        .map_err(|error| format!("Could not open the debug folder: {error}"))?;
    Ok(root.display().to_string())
}

// ---------------------------------------------------------------------------
// On-screen overlay editor (Settings → Appearance)
// ---------------------------------------------------------------------------

/// Returns whether the live overlay editor is currently active.
#[tauri::command]
pub fn get_overlay_editor(state: State<'_, AppState>) -> bool {
    state.overlay_editor_active()
}

/// Enters live overlay editing: the runtime pauses normal listening and shows
/// all overlay elements on the real screen so they can be dragged/styles.
#[tauri::command]
pub fn start_overlay_editor(state: State<'_, AppState>) -> Result<(), String> {
    if !state.overlay_editor_active() {
        state.set_overlay_preview(Some(state.config().appearance));
        state.set_overlay_editor(true);
    }
    Ok(())
}

/// Leaves live overlay editing and clears the preview override.
#[tauri::command]
pub fn stop_overlay_editor(state: State<'_, AppState>) -> Result<(), String> {
    state.set_overlay_editor(false);
    Ok(())
}

/// Updates the unsaved appearance used by the live overlay preview (called on
/// every slider/colour change before the 200 ms config autosave fires).
#[tauri::command]
pub fn update_overlay_preview(
    state: State<'_, AppState>,
    appearance: AppearanceConfig,
) -> Result<(), String> {
    let mut config = state.config();
    config.appearance = appearance;
    config.validate();
    state.set_overlay_preview(Some(config.appearance));
    Ok(())
}

/// `pilot-voice` currently captures the system default device (`WAVE_MAPPER`)
/// and does not enumerate input devices, so the shell lists the default entry.
#[tauri::command]
pub fn list_microphones() -> Vec<String> {
    vec!["Default microphone".to_string()]
}

// ---------------------------------------------------------------------------
// App info, links and diagnostics
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AppInfo {
    pub version: String,
    pub config_path: String,
    pub data_dir: String,
    pub platform: String,
}

fn data_dir_for(app: &AppHandle) -> PathBuf {
    let dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("dev.erikibolya.pilot"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn platform_label() -> String {
    if cfg!(windows) {
        format!("Windows ({})", std::env::consts::ARCH)
    } else {
        format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
    }
}

#[tauri::command]
pub fn get_app_info(app: AppHandle) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        config_path: PilotConfig::config_path().display().to_string(),
        data_dir: data_dir_for(&app).display().to_string(),
        platform: platform_label(),
    }
}

/// Opens Explorer at the configuration file (or its folder if not created yet).
#[tauri::command]
pub fn open_config_folder() -> Result<(), String> {
    let path = PilotConfig::config_path();
    let parent = path.parent().map(Path::to_path_buf);
    if let Some(parent) = &parent {
        let _ = std::fs::create_dir_all(parent);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new("explorer");
        // Explorer needs the `/select,"<path>"` form verbatim; `raw_arg` keeps the
        // quotes around paths that contain spaces.
        if path.exists() {
            command.raw_arg(format!("/select,\"{}\"", path.display()));
        } else if let Some(parent) = &parent {
            command.raw_arg(format!("\"{}\"", parent.display()));
        } else {
            command.arg(&path);
        }
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Could not open Explorer: {error}"))
    }
    #[cfg(not(windows))]
    {
        let target = parent.unwrap_or(path);
        open::that_detached(target).map_err(|error| format!("Could not open the config folder: {error}"))
    }
}

/// Only plain `http://` and `https://` links without whitespace are allowed.
pub fn is_allowed_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://") && lower.len() > "http://".len())
        || (lower.starts_with("https://") && lower.len() > "https://".len())
}

/// Opens an external `http(s)` link in the default browser.
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    if !is_allowed_url(&url) {
        return Err("Only http:// and https:// links can be opened.".to_string());
    }
    open::that_detached(url.trim()).map_err(|error| format!("Could not open the link: {error}"))
}

/// Builds doctor-style diagnostic lines (never includes secret values).
pub fn build_diagnostics(
    config: &PilotConfig,
    secrets: &dyn SecretStore,
    data_dir: &str,
) -> Vec<String> {
    let version = env!("CARGO_PKG_VERSION");
    let mut lines = Vec::new();
    lines.push(format!("Pilot {version} · pilot-desktop (Tauri 2)"));
    lines.push(format!(
        "Config file: {}",
        PilotConfig::config_path().display()
    ));
    lines.push(format!("Data directory: {data_dir}"));
    lines.push(format!(
        "Language: {} · Theme: {} · Accent: {}",
        config.general.language, config.appearance.theme, config.appearance.accent
    ));

    let defaults = pilot_brain::BrainConfig::default();
    let url = resolve_opencode_url(&config.brain.opencode_url, &defaults.opencode_url);
    let password_file = resolve_opencode_password_file(
        &config.brain.opencode_password_file,
        &defaults.opencode_password_file,
    );
    let env_lookup = |name: &str| secret_or_env(secrets, name);
    let provider_line = match pilot_brain::preflight_provider_with(
        &config.brain.provider,
        &url,
        &password_file,
        &env_lookup,
    ) {
        Ok(message) => format!("Brain provider: OK — {message}"),
        Err(error) => format!("Brain provider: FAIL — {error}"),
    };
    lines.push(provider_line);
    lines.push(format!(
        "Speech recognition: {} (language {})",
        config.voice.engine, config.voice.language
    ));
    lines.push(match pilot_voice::parse_hotkey(&config.voice.push_to_talk_key) {
        Ok(_) => format!(
            "Push-to-talk shortcut: {} (valid)",
            config.voice.push_to_talk_key
        ),
        Err(_) => format!(
            "Push-to-talk shortcut: {} (not recognised)",
            config.voice.push_to_talk_key
        ),
    });
    lines.push(format!(
        "MCP server: {}",
        if config.mcp.enabled {
            format!("enabled on 127.0.0.1:{}", config.mcp.port)
        } else {
            "disabled".to_string()
        }
    ));
    lines.push(format!(
        "Windows desktop: {}",
        if cfg!(windows) {
            "available"
        } else {
            "not available on this platform"
        }
    ));

    let configured_keys: Vec<&str> = KNOWN_SECRET_KEYS
        .iter()
        .copied()
        .filter(|key| {
            secrets
                .get(key)
                .ok()
                .flatten()
                .is_some_and(|value| !value.is_empty())
        })
        .collect();
    lines.push(format!(
        "Secrets configured: {}",
        if configured_keys.is_empty() {
            "none".to_string()
        } else {
            configured_keys.join(", ")
        }
    ));
    lines.push(format!(
        "Update repository: {} (current {version})",
        update_repo()
    ));
    lines
}

/// Runs the diagnostics summary off the UI thread.
#[tauri::command]
pub async fn diagnostics(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let config = state.config();
    let secrets = state.secret_store_arc();
    let data_dir = data_dir_for(&app).display().to_string();
    tokio::task::spawn_blocking(move || build_diagnostics(&config, secrets.as_ref(), &data_dir))
        .await
        .map_err(|error| format!("Diagnostics task failed: {error}"))
}

/// Placeholder for the autonomy audit log; the executor will append entries
/// here once actions run on their own.
#[tauri::command]
pub fn get_audit_log() -> Vec<String> {
    state::read_audit_tail(80)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilot_settings::{MemorySecretStore, SecretStore};
    use std::sync::Arc;

    #[test]
    fn secret_key_validation_accepts_and_rejects() {
        assert!(validate_secret_key("mcp_token").is_ok());
        assert!(validate_secret_key("brain.openai-api_key").is_ok());
        assert!(validate_secret_key("").is_err());
        assert!(validate_secret_key(&"a".repeat(65)).is_err());
        assert!(validate_secret_key("UPPER").is_err());
        assert!(validate_secret_key("has space").is_err());
        assert!(validate_secret_key("semi;colon").is_err());
        assert!(validate_secret_key("path/slash").is_err());
    }

    #[test]
    fn url_validation_only_allows_http_and_https() {
        assert!(is_allowed_url("https://github.com/erikibolya/pilot/releases"));
        assert!(is_allowed_url("http://127.0.0.1:8765/v1/session"));
        assert!(!is_allowed_url("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_allowed_url("javascript:alert(1)"));
        assert!(!is_allowed_url("ms-msdt:/id"));
        assert!(!is_allowed_url("https://"));
        assert!(!is_allowed_url("https://example.com/has space"));
        assert!(!is_allowed_url(""));
    }

    #[test]
    fn update_status_maps_to_frontend_json() {
        let up_to_date = update_status_json(
            "0.2.0",
            UpdateStatus::UpToDate {
                current: "0.2.0".into(),
                latest: "0.2.0".into(),
            },
        );
        assert_eq!(up_to_date["status"], "up_to_date");
        assert_eq!(up_to_date["latest"], "0.2.0");

        let none = update_status_json("0.2.0", UpdateStatus::NoReleases);
        assert_eq!(none["status"], "no_releases");
        assert_eq!(none["current"], "0.2.0");

        let available = update_status_json(
            "0.2.0",
            UpdateStatus::Available {
                current: "0.2.0".into(),
                latest: "0.3.0".into(),
                release: pilot_update::ReleaseInfo {
                    tag: "v0.3.0".into(),
                    version: "0.3.0".into(),
                    name: "Pilot 0.3.0".into(),
                    notes: "- Faster STT".into(),
                    html_url: "https://github.com/erikibolya/pilot/releases/tag/v0.3.0".into(),
                    installer: Some(pilot_update::ReleaseAsset {
                        name: "Pilot-Setup-0.3.0.exe".into(),
                        url: "https://example.invalid/Pilot-Setup-0.3.0.exe".into(),
                        size: 10,
                    }),
                    checksum: None,
                    assets: Vec::new(),
                },
            },
        );
        assert_eq!(available["status"], "available");
        assert_eq!(available["release"]["version"], "0.3.0");
        assert_eq!(available["release"]["installer_name"], "Pilot-Setup-0.3.0.exe");
        assert_eq!(available["release"]["notes"], "- Faster STT");
    }

    #[test]
    fn opencode_password_file_expansion() {
        let default_path = PathBuf::from(r"C:\Users\tester\.config\opencode\service.json");
        assert_eq!(resolve_opencode_password_file("", &default_path), default_path);
        assert_eq!(
            resolve_opencode_password_file("   ", &default_path),
            default_path
        );
        assert_eq!(
            resolve_opencode_password_file(r"D:\custom\service.json", &default_path),
            PathBuf::from(r"D:\custom\service.json")
        );
        let expanded = resolve_opencode_password_file(
            r"%USERPROFILE%\.config\opencode\service.json",
            &default_path,
        );
        // Either expanded to the real home directory or fell back to the default.
        assert!(
            expanded == default_path
                || expanded.ends_with(".config\\opencode\\service.json")
                || expanded.ends_with(".config/opencode/service.json"),
            "unexpected expanded path: {}",
            expanded.display()
        );
        assert!(!expanded.to_string_lossy().contains("%USERPROFILE%"));
    }

    #[test]
    fn opencode_url_falls_back_when_empty() {
        assert_eq!(
            resolve_opencode_url("", "http://127.0.0.1:28894"),
            "http://127.0.0.1:28894"
        );
        assert_eq!(
            resolve_opencode_url(" http://127.0.0.1:4000 ", "http://127.0.0.1:28894"),
            "http://127.0.0.1:4000"
        );
    }

    #[test]
    fn diagnostics_report_config_without_secret_values() {
        let mut config = pilot_settings::default_config();
        config.general.language = "cs".into();
        config.appearance.theme = "light".into();
        config.brain.provider = "fake:demo".into();
        config.mcp.enabled = true;
        config.mcp.port = 8766;
        let secrets = MemorySecretStore::new();
        secrets.set("brain_openai_api_key", "sk-super-secret").unwrap();

        let lines = build_diagnostics(&config, &secrets, r"C:\data");
        let joined = lines.join("\n");
        assert!(joined.contains("pilot-desktop"));
        assert!(joined.contains("fake:demo"));
        assert!(joined.contains("MCP server: enabled on 127.0.0.1:8766"));
        assert!(joined.contains("brain_openai_api_key"));
        assert!(joined.contains("Update repository:"));
        assert!(!joined.contains("sk-super-secret"));
    }

    #[test]
    fn secret_or_env_prefers_env_and_falls_back_to_secret_store() {
        let secrets = MemorySecretStore::new();
        secrets.set("brain_deepseek_api_key", "ds-from-store").unwrap();
        assert_eq!(
            secret_or_env(&secrets, "DEEPSEEK_API_KEY").as_deref(),
            Some("ds-from-store")
        );
        assert_eq!(secret_or_env(&secrets, "UNRELATED_VARIABLE"), None);
        assert_eq!(secret_or_env(&secrets, "OPENAI_API_KEY"), None);
    }

    #[test]
    fn memory_secret_store_roundtrip_matches_command_contract() {
        let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        assert!(!store.get("mcp_token").unwrap().is_some_and(|v| !v.is_empty()));
        store.set("mcp_token", "pilot_abc").unwrap();
        assert!(store.get("mcp_token").unwrap().is_some_and(|v| !v.is_empty()));
        store.delete("mcp_token").unwrap();
        assert!(!store.get("mcp_token").unwrap().is_some_and(|v| !v.is_empty()));
    }

    #[test]
    fn default_push_to_talk_key_parses_with_voice_runtime() {
        let config = pilot_settings::default_config();
        assert!(pilot_voice::parse_hotkey(&config.voice.push_to_talk_key).is_ok());
    }

    #[test]
    fn update_repo_defaults_to_pilot_repository() {
        // Only assert the default when the environment override is not set.
        if std::env::var_os("PILOT_GITHUB_REPO").is_none() {
            assert_eq!(update_repo(), pilot_update::DEFAULT_REPO);
        }
    }
}
