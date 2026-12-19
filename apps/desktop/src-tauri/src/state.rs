//! Shared state for the Pilot desktop shell.
//!
//! `AppState` owns the validated [`PilotConfig`], the current runtime status
//! snapshot (shown in the Settings sidebar and driven by the future voice
//! runtime) and the explicit-exit flag used by the tray/close handlers.
//!
//! Event names reserved for the shell and the upcoming voice runtime:
//! - `pilot://status` — [`StatusSnapshot`] whenever the runtime state changes
//! - `pilot://transcript` — live/final transcript updates (future voice loop)
//! - `pilot://reply` — assistant reply chunks shown in the CHIP (future brain loop)
//! - `pilot://update` — update progress notifications (future)
//! - `pilot://toggle-listening` — `{ "enabled": bool }` emitted when listening is toggled
//! - `pilot://check-updates` — asks the Settings window to run an update check
//! - `pilot://stt-test` — [`SttTestSnapshot`] live updates for Settings → Voice test
//! - `pilot://overlay-layout` — [`OverlayLayoutConfig`] updates while dragging overlays

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use pilot_settings::{AppearanceConfig, OverlayLayoutConfig, PilotConfig, SecretStore};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::trace::{default_trace_root, DebugTracer};

pub const EVENT_STATUS: &str = "pilot://status";
pub const EVENT_TRANSCRIPT: &str = "pilot://transcript";
pub const EVENT_REPLY: &str = "pilot://reply";
pub const EVENT_UPDATE: &str = "pilot://update";
pub const EVENT_TOGGLE_LISTENING: &str = "pilot://toggle-listening";
pub const EVENT_CHECK_UPDATES: &str = "pilot://check-updates";
pub const EVENT_STT_TEST: &str = "pilot://stt-test";
pub const EVENT_OVERLAY_LAYOUT: &str = "pilot://overlay-layout";

pub const STATUS_IDLE: &str = "idle";
pub const STATUS_LISTENING: &str = "listening";
pub const STATUS_TRANSCRIBING: &str = "transcribing";
pub const STATUS_THINKING: &str = "thinking";
pub const STATUS_ACTING: &str = "acting";
pub const STATUS_ERROR: &str = "error";

/// Milliseconds since the Unix epoch (0 if the clock is earlier than 1970).
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Snapshot of the Pilot runtime state shown in the sidebar and on the tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSnapshot {
    /// One of `idle`, `listening`, `transcribing`, `thinking`, `acting`, `error`.
    pub status: String,
    /// Short human-readable detail (e.g. "Listening for speech").
    pub detail: String,
    /// Active brain provider spec (mirrors `config.brain.provider`).
    pub provider: String,
    /// Most recent final transcript (empty until the voice loop is wired).
    pub last_transcript: String,
    /// Most recent assistant reply (empty until the brain loop is wired).
    pub last_reply: String,
    /// Unix timestamp in milliseconds of the last change.
    pub updated_at: u64,
}

impl StatusSnapshot {
    /// Fresh `idle` snapshot for the given provider spec.
    pub fn idle(provider: impl Into<String>) -> Self {
        Self {
            status: STATUS_IDLE.to_string(),
            detail: "Ready".to_string(),
            provider: provider.into(),
            last_transcript: String::new(),
            last_reply: String::new(),
            updated_at: now_millis(),
        }
    }

    /// True while Pilot is actively listening (microphone open).
    pub fn is_listening(&self) -> bool {
        self.status == STATUS_LISTENING
    }
}

/// Snapshot of the Settings → Voice live speech-recognition test.
///
/// States: `idle`, `preparing`, `listening`, `transcribing`, `done`, `error`,
/// `cancelled`. `reason` carries a small machine-readable code for localized
/// UI messages (`no_speech`, `before_speech`, `listening_changed`, `consent`,
/// `cancelled`); `detail` carries raw error text from the engine or microphone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SttTestSnapshot {
    pub active: bool,
    pub state: String,
    pub engine: String,
    pub partial: String,
    pub final_text: String,
    pub detail: String,
    pub reason: String,
    pub elapsed_ms: u64,
    pub record_ms: u64,
    pub latency_ms: Option<u64>,
    pub partials: bool,
}

impl Default for SttTestSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            state: "idle".to_string(),
            engine: String::new(),
            partial: String::new(),
            final_text: String::new(),
            detail: String::new(),
            reason: String::new(),
            elapsed_ms: 0,
            record_ms: 0,
            latency_ms: None,
            partials: false,
        }
    }
}

/// Application-managed state shared by tray handlers and Tauri commands.
pub struct AppState {
    config: Mutex<PilotConfig>,
    status: Mutex<StatusSnapshot>,
    listening: AtomicBool,
    exiting: AtomicBool,
    generation: AtomicU64,
    secrets: Arc<dyn SecretStore>,
    stt_test: Mutex<SttTestSnapshot>,
    stt_test_requested: AtomicBool,
    stt_test_stop: AtomicBool,
    overlay_editor_active: AtomicBool,
    overlay_preview: Mutex<Option<AppearanceConfig>>,
    muted: AtomicBool,
    tracer: Arc<DebugTracer>,
}

impl AppState {
    /// Loads the persisted configuration (falling back to defaults on error),
    /// validates it and prepares the platform secret store.
    ///
    /// Returns `(state, first_run)` where `first_run` is true when no config
    /// file existed at startup (the shell then opens Settings automatically).
    pub fn load() -> (Self, bool) {
        let path = PilotConfig::config_path();
        let existed = path.exists();
        let mut config = match PilotConfig::load() {
            Ok(config) => config,
            Err(error) => {
                eprintln!("[pilot-desktop] could not load config ({error}); using defaults");
                pilot_settings::default_config()
            }
        };
        config.validate();
        let provider = config.brain.provider.clone();
        let tracer = Arc::new(DebugTracer::new(
            default_trace_root(),
            config.debug.enabled,
            config.debug.save_screenshots,
            config.debug.max_traces,
        ));
        let state = Self {
            config: Mutex::new(config),
            status: Mutex::new(StatusSnapshot::idle(provider)),
            listening: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            generation: AtomicU64::new(1),
            secrets: pilot_settings::secret_store(),
            stt_test: Mutex::new(SttTestSnapshot::default()),
            stt_test_requested: AtomicBool::new(false),
            stt_test_stop: AtomicBool::new(false),
            overlay_editor_active: AtomicBool::new(false),
            overlay_preview: Mutex::new(None),
            muted: AtomicBool::new(false),
            tracer,
        };
        (state, !existed)
    }

    fn config_guard(&self) -> std::sync::MutexGuard<'_, PilotConfig> {
        self.config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn status_guard(&self) -> std::sync::MutexGuard<'_, StatusSnapshot> {
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Clone of the current validated configuration.
    pub fn config(&self) -> PilotConfig {
        self.config_guard().clone()
    }

    /// Replaces the stored configuration with an already validated config and
    /// keeps the status snapshot's provider in sync.
    pub fn set_config(&self, mut config: PilotConfig) -> PilotConfig {
        config.validate();
        self.tracer.configure(
            config.debug.enabled,
            config.debug.save_screenshots,
            config.debug.max_traces,
        );
        {
            let mut guard = self.config_guard();
            *guard = config.clone();
        }
        {
            let mut status = self.status_guard();
            status.provider = config.brain.provider.clone();
            status.updated_at = now_millis();
        }
        config
    }

    /// Platform secret store (Windows Credential Manager on Windows).
    pub fn secret_store(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    /// Shared debug trace recorder (Settings → Debug & Logs).
    pub fn tracer(&self) -> Arc<DebugTracer> {
        Arc::clone(&self.tracer)
    }

    /// Clone of the shared secret store handle for blocking tasks.
    pub fn secret_store_arc(&self) -> Arc<dyn SecretStore> {
        Arc::clone(&self.secrets)
    }

    /// Current runtime status snapshot.
    pub fn status(&self) -> StatusSnapshot {
        self.status_guard().clone()
    }

    /// True while listening is active.
    pub fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    /// Updates status + listening flag for a pause/resume request.
    pub fn apply_listening(&self, enabled: bool) -> StatusSnapshot {
        self.listening.store(enabled, Ordering::SeqCst);
        let mut status = self.status_guard();
        status.status = if enabled { STATUS_LISTENING } else { STATUS_IDLE }.to_string();
        status.detail = if enabled {
            "Listening for speech".to_string()
        } else {
            "Ready".to_string()
        };
        status.updated_at = now_millis();
        status.clone()
    }

    /// Applies a status transition from the runtime (used by the future voice
    /// and brain loops) and returns the stored snapshot.
    pub fn transition(&self, next_status: &str, detail: impl Into<String>) -> StatusSnapshot {
        if next_status == STATUS_IDLE || next_status == STATUS_ERROR {
            self.listening.store(false, Ordering::SeqCst);
        } else if next_status == STATUS_LISTENING {
            self.listening.store(true, Ordering::SeqCst);
        }
        let mut status = self.status_guard();
        status.status = next_status.to_string();
        status.detail = detail.into();
        status.updated_at = now_millis();
        status.clone()
    }

    /// Monotonic configuration/secret generation; bumped whenever settings or
    /// secrets change so the voice runtime can rebuild its engines/brain.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Marks config or secret changes.
    pub fn bump_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Updates the last final transcript without changing the coarse status.
    pub fn set_transcript(&self, text: &str) -> StatusSnapshot {
        let mut status = self.status_guard();
        status.last_transcript = text.to_string();
        status.updated_at = now_millis();
        status.clone()
    }

    /// Updates the resolved provider spec shown in the status snapshot.
    pub fn set_provider(&self, provider: &str) -> StatusSnapshot {
        let mut status = self.status_guard();
        status.provider = provider.to_string();
        status.updated_at = now_millis();
        status.clone()
    }

    /// Updates the last assistant reply without changing the coarse status.
    pub fn set_reply(&self, text: &str) -> StatusSnapshot {
        let mut status = self.status_guard();
        status.last_reply = text.to_string();
        status.updated_at = now_millis();
        status.clone()
    }

    fn stt_test_guard(&self) -> std::sync::MutexGuard<'_, SttTestSnapshot> {
        self.stt_test
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Current live speech-recognition test snapshot.
    pub fn stt_test_snapshot(&self) -> SttTestSnapshot {
        self.stt_test_guard().clone()
    }

    /// Starts a one-utterance STT test. Returns the current snapshot unchanged
    /// when a test is already running.
    pub fn request_stt_test(&self, engine: &str) -> SttTestSnapshot {
        let mut guard = self.stt_test_guard();
        if guard.active {
            return guard.clone();
        }
        *guard = SttTestSnapshot {
            active: true,
            state: "preparing".to_string(),
            engine: engine.to_string(),
            ..SttTestSnapshot::default()
        };
        let snapshot = guard.clone();
        drop(guard);
        self.stt_test_stop.store(false, Ordering::SeqCst);
        self.stt_test_requested.store(true, Ordering::SeqCst);
        snapshot
    }

    /// Requests the runtime to stop an active STT test. The runtime still
    /// finalizes an in-progress utterance (or reports cancellation) and emits
    /// the terminal snapshot.
    pub fn stop_stt_test(&self) -> SttTestSnapshot {
        let snapshot = self.stt_test_guard().clone();
        if snapshot.active {
            self.stt_test_stop.store(true, Ordering::SeqCst);
        } else {
            self.stt_test_requested.store(false, Ordering::SeqCst);
            self.stt_test_stop.store(false, Ordering::SeqCst);
        }
        snapshot
    }

    /// Runtime-side progress update for the STT test snapshot.
    pub fn update_stt_test(
        &self,
        update: impl FnOnce(&mut SttTestSnapshot),
    ) -> SttTestSnapshot {
        let mut guard = self.stt_test_guard();
        update(&mut guard);
        guard.clone()
    }

    /// Finishes an STT test: applies the terminal state, clears the request
    /// and stop flags, and returns the final snapshot.
    pub fn finish_stt_test(
        &self,
        update: impl FnOnce(&mut SttTestSnapshot),
    ) -> SttTestSnapshot {
        let mut guard = self.stt_test_guard();
        update(&mut guard);
        guard.active = false;
        let snapshot = guard.clone();
        drop(guard);
        self.stt_test_requested.store(false, Ordering::SeqCst);
        self.stt_test_stop.store(false, Ordering::SeqCst);
        snapshot
    }

    /// True while the runtime should own the microphone for a test.
    pub fn stt_test_requested(&self) -> bool {
        self.stt_test_requested.load(Ordering::SeqCst)
    }

    /// True once the user asked to stop the active test.
    pub fn stt_test_stop_requested(&self) -> bool {
        self.stt_test_stop.load(Ordering::SeqCst)
    }

    /// True while the microphone is muted via the overlay mic button.
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }

    /// Sets the runtime microphone mute flag and returns the new value.
    pub fn set_muted(&self, muted: bool) -> bool {
        self.muted.store(muted, Ordering::SeqCst);
        muted
    }

    /// Toggles the runtime microphone mute flag and returns the new value.
    pub fn toggle_muted(&self) -> bool {
        let next = !self.is_muted();
        self.set_muted(next)
    }

    /// True while Settings → Appearance has the on-screen overlay editor open.
    pub fn overlay_editor_active(&self) -> bool {
        self.overlay_editor_active.load(Ordering::SeqCst)
    }

    /// Enables/disables the live overlay editor; clearing also drops the
    /// unsaved preview appearance override.
    pub fn set_overlay_editor(&self, active: bool) {
        self.overlay_editor_active.store(active, Ordering::SeqCst);
        if !active {
            *self
                .overlay_preview
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        }
    }

    /// Latest appearance sent by the Appearance editor for instant preview
    /// (bypasses the 200 ms autosave debounce).
    pub fn overlay_preview_appearance(&self) -> Option<AppearanceConfig> {
        self.overlay_preview
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Stores or clears the live preview appearance override.
    pub fn set_overlay_preview(&self, appearance: Option<AppearanceConfig>) {
        *self
            .overlay_preview
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = appearance;
    }

    /// Updates only the detail line (keeps status and listening intent).
    pub fn set_detail(&self, detail: impl Into<String>) -> StatusSnapshot {
        let mut status = self.status_guard();
        status.detail = detail.into();
        status.updated_at = now_millis();
        status.clone()
    }

    /// Marks an explicit user exit (tray Quit, updater) so close handlers and
    /// `ExitRequested` allow the process to terminate.
    pub fn request_exit(&self) {
        self.exiting.store(true, Ordering::SeqCst);
    }

    /// Returns true once an explicit exit was requested.
    pub fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::SeqCst)
    }
}

/// Local audit log path (next to `config.json`).
pub fn audit_log_path() -> std::path::PathBuf {
    let mut path = PilotConfig::config_path();
    path.set_file_name("audit.log");
    path
}

/// Redacts the text of `type "..."` commands so the audit log never stores
/// dictated secrets or private messages. Builds the result from slices of the
/// original string so replacements that shrink the text never invalidate the
/// scan position (an earlier in-place `replace_range` could panic on entries
/// ending right after the closing quote, e.g. `type "Velim"`).
fn redact_audit_entry(entry: &str) -> String {
    let mut out = String::with_capacity(entry.len());
    let mut rest = entry;
    while let Some(pos) = rest.find("type ") {
        out.push_str(&rest[..pos + 5]);
        rest = &rest[pos + 5..];
        let Some(open_rel) = rest.find('"') else {
            out.push_str(rest);
            rest = "";
            break;
        };
        out.push_str(&rest[..=open_rel]);
        let after_open = &rest[open_rel + 1..];
        let Some(close_rel) = after_open.find('"') else {
            out.push_str(after_open);
            rest = "";
            break;
        };
        out.push_str("***\"");
        rest = &after_open[close_rel + 1..];
    }
    out.push_str(rest);
    const MAX_ENTRY_CHARS: usize = 400;
    let mut cleaned: String = out
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    if cleaned.chars().count() > MAX_ENTRY_CHARS {
        cleaned = cleaned.chars().take(MAX_ENTRY_CHARS).collect();
        cleaned.push('…');
    }
    cleaned
}

/// Appends one line to the local audit log (best effort, never logs secrets;
/// typed text is redacted and the file is capped at ~256 KB).
pub fn append_audit(entry: &str) {
    let cleaned = redact_audit_entry(entry);
    let line = format!("{} {}\n", now_millis(), cleaned.trim());
    let path = audit_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(metadata) = std::fs::metadata(&path) {
        if metadata.len() > 256 * 1024 {
            let lines = read_audit_tail(200);
            let mut rotated = lines.join("\n");
            rotated.push('\n');
            let _ = std::fs::write(&path, rotated);
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Returns up to `max_lines` most recent non-empty audit entries (oldest first).
pub fn read_audit_tail(max_lines: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(audit_log_path()) else {
        return Vec::new();
    };
    let lines: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].to_vec()
}

/// Emits `pilot://status` with the given snapshot.
pub fn emit_status(app: &AppHandle, snapshot: &StatusSnapshot) {
    let _ = app.emit(EVENT_STATUS, snapshot);
}

/// Emits `pilot://toggle-listening` with `{ "enabled": bool }`.
pub fn emit_toggle_listening(app: &AppHandle, enabled: bool) {
    let _ = app.emit(EVENT_TOGGLE_LISTENING, serde_json::json!({ "enabled": enabled }));
}

/// Emits `pilot://check-updates` so the Settings window runs an update check.
pub fn emit_check_updates(app: &AppHandle) {
    let _ = app.emit(EVENT_CHECK_UPDATES, ());
}

/// Emits `pilot://stt-test` with the current [SttTestSnapshot].
pub fn emit_stt_test(app: &AppHandle, snapshot: &SttTestSnapshot) {
    let _ = app.emit(EVENT_STT_TEST, snapshot);
}

/// Emits `pilot://overlay-layout` after a direct on-screen drag update.
pub fn emit_overlay_layout(app: &AppHandle, layout: &OverlayLayoutConfig) {
    let _ = app.emit(EVENT_OVERLAY_LAYOUT, layout);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_snapshot_defaults() {
        let snapshot = StatusSnapshot::idle("auto");
        assert_eq!(snapshot.status, STATUS_IDLE);
        assert_eq!(snapshot.provider, "auto");
        assert!(!snapshot.is_listening());
        assert!(snapshot.last_transcript.is_empty());
        assert!(snapshot.updated_at > 0);
    }

    #[test]
    fn apply_listening_toggles_status_and_flag() {
        let (state, first_run) = AppState::load();
        let _ = first_run;
        assert!(!state.is_listening());
        let listening = state.apply_listening(true);
        assert_eq!(listening.status, STATUS_LISTENING);
        assert!(state.is_listening());
        let paused = state.apply_listening(false);
        assert_eq!(paused.status, STATUS_IDLE);
        assert!(!state.is_listening());
    }

    #[test]
    fn transition_updates_detail_and_flag() {
        let (state, _) = AppState::load();
        let thinking = state.transition(STATUS_THINKING, "Planning");
        assert_eq!(thinking.status, STATUS_THINKING);
        assert_eq!(thinking.detail, "Planning");
        assert!(!state.is_listening());
        let error = state.transition(STATUS_ERROR, "Microphone missing");
        assert_eq!(error.status, STATUS_ERROR);
        assert!(!state.is_listening());
    }

    #[test]
    fn transcript_reply_provider_and_generation_helpers() {
        let (state, _) = AppState::load();
        let start = state.generation();
        assert!(state.bump_generation() > start);
        let snap = state.set_transcript("hello");
        assert_eq!(snap.last_transcript, "hello");
        let snap = state.set_reply("world");
        assert_eq!(snap.last_reply, "world");
        let snap = state.set_provider("opencode:deepseek/deepseek-flash");
        assert_eq!(snap.provider, "opencode:deepseek/deepseek-flash");
    }

    #[test]
    fn set_config_validates_and_syncs_provider() {
        let (state, _) = AppState::load();
        let mut next = pilot_settings::default_config();
        next.brain.provider = "  openai:gpt-4o-mini  ".to_string();
        let stored = state.set_config(next);
        assert_eq!(stored.brain.provider, "openai:gpt-4o-mini");
        assert_eq!(state.status().provider, "openai:gpt-4o-mini");
    }

    #[test]
    fn exit_flag_starts_false_and_sticks() {
        let (state, _) = AppState::load();
        assert!(!state.is_exiting());
        state.request_exit();
        assert!(state.is_exiting());
    }

    #[test]
    fn stt_test_request_stop_and_finish_flow() {
        let (state, _) = AppState::load();
        let idle = state.stt_test_snapshot();
        assert_eq!(idle.state, "idle");
        assert!(!idle.active);
        assert!(!state.stt_test_requested());
        assert!(!state.stt_test_stop_requested());

        let snap = state.request_stt_test("local-gpu");
        assert!(snap.active);
        assert_eq!(snap.state, "preparing");
        assert_eq!(snap.engine, "local-gpu");
        assert!(state.stt_test_requested());
        assert!(!state.stt_test_stop_requested());

        // A second request while active keeps the running test intact.
        let second = state.request_stt_test("cloud-http");
        assert_eq!(second.engine, "local-gpu");
        assert_eq!(second.state, "preparing");

        let listening = state.update_stt_test(|s| {
            s.state = "listening".to_string();
            s.partial = "ahoj".to_string();
            s.elapsed_ms = 700;
        });
        assert!(listening.active);
        assert_eq!(listening.partial, "ahoj");

        let stopped = state.stop_stt_test();
        assert!(stopped.active);
        assert_eq!(stopped.state, "listening");
        assert!(state.stt_test_stop_requested());

        let finished = state.finish_stt_test(|s| {
            s.state = "done".to_string();
            s.final_text = "Ahoj.".to_string();
            s.latency_ms = Some(123);
            s.elapsed_ms = 1700;
        });
        assert!(!finished.active);
        assert_eq!(finished.state, "done");
        assert_eq!(finished.final_text, "Ahoj.");
        assert_eq!(finished.latency_ms, Some(123));
        assert!(!state.stt_test_requested());
        assert!(!state.stt_test_stop_requested());
        assert!(!state.stt_test_snapshot().active);

        // Stopping while idle is a harmless no-op.
        let idle_again = state.stop_stt_test();
        assert!(!idle_again.active);
        assert!(!state.stt_test_stop_requested());
    }

    #[test]
    fn audit_redaction_handles_type_commands_without_panicking() {
        // Regression: `type "Velim"` at the end of the entry used to panic
        // because the in-place replacement shrank the string and the scan
        // index moved past the new length, killing the voice runtime thread.
        assert_eq!(
            redact_audit_entry("[info] [drive] type \"Velim\""),
            "[info] [drive] type \"***\""
        );
        assert_eq!(
            redact_audit_entry("type \"tajne\" a type \"dalsi\" konec"),
            "type \"***\" a type \"***\" konec"
        );
        assert_eq!(
            redact_audit_entry("[error] type \"heslo\": selhalo"),
            "[error] type \"***\": selhalo"
        );
        // Unicode and unclosed / quote-less inputs stay safe.
        assert_eq!(
            redact_audit_entry("type \"příliš žluťoučký kůň\" hotovo"),
            "type \"***\" hotovo"
        );
        assert_eq!(
            redact_audit_entry("type \"neuzavrene"),
            "type \"neuzavrene"
        );
        assert_eq!(redact_audit_entry("type bez uvodzovek"), "type bez uvodzovek");
        // Long entries are still truncated with an ellipsis.
        let long = format!("type \"{}\" {}", "a".repeat(500), "k".repeat(500));
        let redacted = redact_audit_entry(&long);
        assert!(redacted.ends_with('…'));
        assert!(redacted.chars().count() <= 401);
        assert!(!redacted.contains(&"a".repeat(10)));
    }

    #[test]
    fn mute_flag_toggles_and_starts_unmuted() {
        let (state, _) = AppState::load();
        assert!(!state.is_muted());
        assert!(state.toggle_muted());
        assert!(state.is_muted());
        assert!(!state.toggle_muted());
        assert!(!state.is_muted());
        assert!(state.set_muted(true));
        assert!(state.is_muted());
        assert!(!state.set_muted(false));
    }

    #[test]
    fn overlay_editor_state_and_preview_override_lifecycle() {
        let (state, _) = AppState::load();
        assert!(!state.overlay_editor_active());
        assert!(state.overlay_preview_appearance().is_none());

        state.set_overlay_editor(true);
        assert!(state.overlay_editor_active());
        let mut appearance = state.config().appearance;
        appearance.overlays.chip.x = 0.25;
        appearance.overlays.chip.y = 0.35;
        state.set_overlay_preview(Some(appearance.clone()));
        assert_eq!(state.overlay_preview_appearance(), Some(appearance));

        // Closing the editor clears the preview override and the flag.
        state.set_overlay_editor(false);
        assert!(!state.overlay_editor_active());
        assert!(state.overlay_preview_appearance().is_none());
    }

    #[test]
    fn stt_test_snapshot_serializes_expected_fields() {
        let default = SttTestSnapshot::default();
        let value = serde_json::to_value(&default).expect("snapshot serializes");
        assert_eq!(value["active"], false);
        assert_eq!(value["state"], "idle");
        assert_eq!(value["partial"], "");
        assert_eq!(value["final_text"], "");
        assert!(value["latency_ms"].is_null());
        let restored: SttTestSnapshot =
            serde_json::from_value(value).expect("snapshot roundtrips");
        assert_eq!(restored, default);
    }
}
