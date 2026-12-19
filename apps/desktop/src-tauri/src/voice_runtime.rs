//! Voice runtime for the tray app: microphone -> streaming STT -> embedded
//! brain -> Windows executor with overlays, GUI confirmation bar and autonomy.
//!
//! Runs on a dedicated OS thread with a small multi-thread Tokio runtime.
//! The runtime watches the persisted settings generation and rebuilds its STT
//! engine, embedded brain and hotkey when settings/secrets change.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pilot_brain::{start_brain, BrainConfig, BrainHandle};
use pilot_client::{
    ClientConfig, ClientSession, Confirmer, Executor, MonitorMode, Presenter, TaskOutcome,
};
use pilot_mcp::HttpMcpConfig;
use pilot_protocol::{
    AppNoteEntry, AutonomySettings, Mode, Platform, RiskLevel, SpeechKind, TaskStatus,
};
use pilot_settings::{
    AppearanceConfig, ControlFrameStyleConfig, OverlayElementStyleConfig, PilotConfig,
    SttEngineKind,
};
use pilot_voice::{
    encode_wav_pcm16_mono, find_local_python, has_speech, trim_silence, CloudStreamConfig,
    DeepgramLive, DeepgramSession, EngineConfig, EngineKind, Hotkey, HotkeyEvent, LiveEvent,
    LocalSttConfig, MicRecorder, SttConfig, SttEngine, SAMPLE_RATE,
};
use pilot_lines::{
    Command as PilotCommand, OverlayAction as PilotOverlayAction,
    OverlayTargetName as PilotOverlayTarget,
};
use pilot_windows::{
    default_answer_style, default_chip_style, default_confirm_style, default_listening_style,
    AnswerPanel, Chip, ChoicePanel, ConfirmBar, ConfirmDecision, ControlFrame, ControlFrameState,
    ControlFrameStyle, ListeningAction, ListeningOverlay, OverlayDrag, OverlayDragSender,
    OverlayStyle, OverlayTarget, StopWatcher, TaskPanel, WindowsExecutor,
};
use tauri::{AppHandle, Emitter, Manager};

use crate::state::{self, AppState, STATUS_LISTENING, STATUS_THINKING, STATUS_TRANSCRIBING};

const POLL_INTERVAL: Duration = Duration::from_millis(60);
const PARTIAL_INTERVAL: Duration = Duration::from_millis(400);
const MAX_TURN: Duration = Duration::from_secs(32);
const MAX_STT_TEST: Duration = Duration::from_secs(20);

/// Starts the voice runtime on its own background thread.
pub fn start(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("pilot-voice-runtime".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("[pilot-desktop] voice runtime start failed: {error}");
                    set_listening_detail(&app, format!("Voice runtime error: {error}"));
                    return;
                }
            };
            // A panic inside one task must never silently kill the whole voice
            // runtime (tray would stay alive with no microphone/overlay). Log
            // it to the audit log and restart the loop after a short backoff.
            loop {
                let loop_app = app.clone();
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    runtime.block_on(voice_loop(loop_app));
                }));
                match run {
                    Ok(()) => break,
                    Err(_) => {
                        state::append_audit(
                            "[panic] voice runtime crashed; restarting in 2 s",
                        );
                        eprintln!(
                            "[pilot-desktop] voice runtime panicked; restarting in 2 s"
                        );
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("[pilot-desktop] voice runtime thread failed: {error}");
    }
}

fn set_listening_detail(app: &AppHandle, detail: impl Into<String>) {
    let snapshot = {
        let state = app.state::<AppState>();
        state.transition(STATUS_LISTENING, detail)
    };
    state::emit_status(app, &snapshot);
}

fn transition(app: &AppHandle, status: &str, detail: impl Into<String>) {
    let snapshot = {
        let state = app.state::<AppState>();
        state.transition(status, detail)
    };
    state::emit_status(app, &snapshot);
}

/// User toggled listening from the tray or Settings.
fn set_listening_external(app: &AppHandle, enabled: bool) {
    let snapshot = {
        let state = app.state::<AppState>();
        state.apply_listening(enabled)
    };
    crate::tray::update_tray_toggle(app, enabled);
    state::emit_status(app, &snapshot);
    state::emit_toggle_listening(app, enabled);
}

fn original_env_backup() -> &'static Mutex<HashMap<&'static str, Option<std::ffi::OsString>>> {
    static BACKUP: OnceLock<Mutex<HashMap<&'static str, Option<std::ffi::OsString>>>> =
        OnceLock::new();
    BACKUP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn apply_brain_secrets(app: &AppHandle) {
    let store = app.state::<AppState>().secret_store_arc();
    for (secret_key, env_name) in [
        ("brain_openai_api_key", "OPENAI_API_KEY"),
        ("brain_openrouter_api_key", "OPENROUTER_API_KEY"),
        ("brain_deepseek_api_key", "DEEPSEEK_API_KEY"),
        (
            "brain_openai_compatible_api_key",
            "PILOT_OPENAI_API_KEY",
        ),
    ] {
        {
            let mut backup = original_env_backup()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backup
                .entry(env_name)
                .or_insert_with(|| std::env::var_os(env_name));
        }
        match store.get(secret_key) {
            Ok(Some(value)) if !value.trim().is_empty() => {
                std::env::set_var(env_name, value.trim());
            }
            // Deleted secret: restore the environment the user started with
            // (never delete their pre-existing OS env key).
            Ok(_) | Err(_) => {
                let original = original_env_backup()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(env_name)
                    .cloned()
                    .flatten();
                match original {
                    Some(value) => std::env::set_var(env_name, value),
                    None => std::env::remove_var(env_name),
                }
            }
        }
    }
}

fn cloud_stream_config(app: &AppHandle, config: &PilotConfig) -> CloudStreamConfig {
    let store = app.state::<AppState>().secret_store_arc();
    let api_key = store
        .get("stt_cloud_stream_api_key")
        .ok()
        .flatten()
        .unwrap_or_default();
    let model = config.voice.cloud_stream_model.trim();
    CloudStreamConfig {
        provider: if config.voice.cloud_stream_provider.trim().is_empty() {
            "deepgram".to_string()
        } else {
            config.voice.cloud_stream_provider.trim().to_string()
        },
        api_key,
        model: if model.is_empty() {
            "nova-3".to_string()
        } else {
            model.to_string()
        },
        language: config.voice.language.clone(),
    }
}

fn build_engine(app: &AppHandle, config: &PilotConfig) -> Result<SttEngine, String> {
    let kind = map_engine_kind(config.voice.engine);
    match build_engine_kind(app, config, kind) {
        Ok(engine) => Ok(engine),
        Err(primary_error) if kind == EngineKind::LocalGpu => {
            // CUDA libraries can be missing or broken: fall back to the CPU
            // worker instead of leaving the app permanently stuck on an error.
            build_engine_kind(app, config, EngineKind::LocalCpu).map_err(|cpu_error| {
                format!("local-gpu: {primary_error}; local-cpu: {cpu_error}")
            })
        }
        Err(error) => Err(error),
    }
}

fn map_engine_kind(kind: SttEngineKind) -> EngineKind {
    match kind {
        SttEngineKind::LocalGpu => EngineKind::LocalGpu,
        SttEngineKind::LocalCpu => EngineKind::LocalCpu,
        SttEngineKind::NativeOnnx => EngineKind::NativeOnnx,
        SttEngineKind::CloudHttp => EngineKind::CloudHttp,
        SttEngineKind::CloudStream => EngineKind::CloudStream,
        SttEngineKind::Hybrid => EngineKind::Hybrid,
    }
}

fn build_engine_kind(
    app: &AppHandle,
    config: &PilotConfig,
    kind: EngineKind,
) -> Result<SttEngine, String> {
    let voice = &config.voice;
    let python = find_local_python(std::env::var("PILOT_STT_PYTHON").ok().as_deref())
        .unwrap_or_else(|| PathBuf::from("python.exe"));
    let device = match kind {
        EngineKind::LocalGpu => "cuda",
        EngineKind::LocalCpu => "cpu",
        _ => match voice.local_device.as_str() {
            "cuda" => "cuda",
            "cpu" => "cpu",
            _ => "auto",
        },
    };
    let local = LocalSttConfig {
        python,
        model: voice.local_model.clone(),
        language: voice.language.clone(),
        device: device.to_string(),
    };
    let store = app.state::<AppState>().secret_store_arc();
    let http_key = store
        .get("stt_cloud_http_api_key")
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty());
    let cloud_http = if voice.cloud_http_base_url.trim().is_empty() {
        None
    } else {
        Some(SttConfig {
            base_url: voice
                .cloud_http_base_url
                .trim()
                .trim_end_matches('/')
                .to_string(),
            api_key: http_key,
            model: if voice.cloud_http_model.trim().is_empty() {
                "whisper-large-v3-turbo".to_string()
            } else {
                voice.cloud_http_model.trim().to_string()
            },
            language: if voice.language.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(voice.language.clone())
            },
            timeout: Duration::from_secs(60),
        })
    };
    let cloud_stream = Some(cloud_stream_config(app, config));
    SttEngine::from_config(EngineConfig {
        kind,
        language: voice.language.clone(),
        local,
        cloud_http,
        cloud_stream,
    })
    .map_err(|error| error.to_string())
}

/// Fingerprints for the expensive resources: STT engine and embedded brain.
/// Includes relevant secret values so key changes in Settings rebuild them,
/// while appearance/language/autonomy edits do not restart the worker.
fn runtime_keys(app: &AppHandle, config: &PilotConfig) -> (String, String) {
    let store = app.state::<AppState>().secret_store_arc();
    let secret = |key: &str| store.get(key).ok().flatten().unwrap_or_default();
    let engine_key = format!(
        "{}|{}|{}",
        serde_json::to_string(&config.voice).unwrap_or_default(),
        secret("stt_cloud_http_api_key"),
        secret("stt_cloud_stream_api_key")
    );
    let brain_key = format!(
        "{}|{}|{}|{}|{}|{}",
        serde_json::to_string(&config.brain).unwrap_or_default(),
        secret("brain_openai_api_key"),
        secret("brain_openrouter_api_key"),
        secret("brain_deepseek_api_key"),
        secret("brain_openai_compatible_api_key"),
        u8::from(config.debug.enabled)
    );
    (engine_key, brain_key)
}

async fn start_embedded_brain(
    app: &AppHandle,
    config: &PilotConfig,
) -> Result<BrainHandle, String> {
    apply_brain_secrets(app);
    let defaults = BrainConfig::default();
    let password_file = crate::commands::resolve_opencode_password_file(
        &config.brain.opencode_password_file,
        &defaults.opencode_password_file,
    );
    let opencode_url = if config.brain.opencode_url.trim().is_empty() {
        defaults.opencode_url.clone()
    } else {
        config
            .brain
            .opencode_url
            .trim()
            .trim_end_matches('/')
            .to_string()
    };
    let provider = if config.brain.provider.trim().is_empty() {
        "auto".to_string()
    } else {
        config.brain.provider.trim().to_string()
    };
    let brain_config = BrainConfig {
        port: 0,
        provider,
        fast_provider: config.brain.fast_model.trim().to_string(),
        adaptive_effort: config.brain.adaptive_effort,
        language: if config.brain.language.trim().is_empty() {
            "cs".to_string()
        } else {
            config.brain.language.trim().to_string()
        },
        confirm_timeout: Duration::from_secs(config.brain.confirm_timeout_secs.clamp(5, 300)),
        opencode_url,
        opencode_password_file: password_file,
        debug_trace: config.debug.enabled,
        knowledge_path: Some(pilot_brain::knowledge::default_knowledge_path()),
        automations_path: Some(pilot_brain::automations::default_automations_path()),
    };
    // Optional base URLs from Settings override the environment, with the
    // same backup/restore behaviour as API keys.
    for (value, env_name) in [
        (
            config.brain.openai_compatible_base_url.trim(),
            "PILOT_OPENAI_BASE_URL",
        ),
        (config.brain.ollama_url.trim(), "OLLAMA_BASE_URL"),
    ] {
        {
            let mut backup = original_env_backup()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backup
                .entry(env_name)
                .or_insert_with(|| std::env::var_os(env_name));
        }
        if !value.is_empty() {
            std::env::set_var(env_name, value.trim_end_matches('/'));
        } else {
            let original = original_env_backup()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(env_name)
                .cloned()
                .flatten();
            match original {
                Some(value) => std::env::set_var(env_name, value),
                None => std::env::remove_var(env_name),
            }
        }
    }
    start_brain(brain_config).await.map_err(|error| error.to_string())
}

async fn transcribe_cloud_stream(
    app: &AppHandle,
    config: &PilotConfig,
    samples: &[i16],
) -> Result<String, String> {
    let cfg = cloud_stream_config(app, config);
    let mut session = DeepgramSession::connect(&cfg)
        .await
        .map_err(|error| error.to_string())?;
    for chunk in samples.chunks(3200) {
        session
            .send_pcm(chunk)
            .await
            .map_err(|error| error.to_string())?;
    }
    tokio::time::sleep(Duration::from_millis(250)).await;
    let transcript = session.finish().await.map_err(|error| error.to_string())?;
    Ok(transcript.text)
}

#[derive(Clone)]
struct OverlayController {
    app: AppHandle,
    chip: Option<Arc<Chip>>,
    answer: Option<Arc<AnswerPanel>>,
    confirm_bar: Option<Arc<ConfirmBar>>,
    choice_panel: Option<Arc<ChoicePanel>>,
    control_frame: Option<Arc<ControlFrame>>,
}

fn normalize_overlay_color(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || matches!(
            lower.as_str(),
            "default" | "reset" | "auto" | "vychozi" | "výchozí" | "theme"
        )
    {
        return Ok(String::new());
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(format!("#{}", hex.to_ascii_lowercase()))
    } else {
        Err(format!(
            "neplatná barva {raw:?}; použij #rrggbb nebo default"
        ))
    }
}

fn apply_overlay_element_action(
    element: &mut OverlayElementStyleConfig,
    action: &PilotOverlayAction,
) -> Result<(), String> {
    match action {
        PilotOverlayAction::Scale(factor) => element.scale = *factor,
        PilotOverlayAction::ScaleBy(factor) => element.scale *= *factor,
        PilotOverlayAction::Move(x, y) => {
            element.x = *x;
            element.y = *y;
        }
        PilotOverlayAction::Nudge(dx, dy) => {
            element.x += *dx;
            element.y += *dy;
        }
        PilotOverlayAction::Color(color) => {
            element.color = normalize_overlay_color(color)?;
        }
        PilotOverlayAction::Opacity(opacity) => element.opacity = *opacity,
        PilotOverlayAction::Show
        | PilotOverlayAction::Hide
        | PilotOverlayAction::Reset => {}
    }
    Ok(())
}

impl OverlayController {
    fn linger(&self, appearance: &AppearanceConfig) -> Option<Duration> {
        if appearance.response_linger_secs == 0 {
            None
        } else {
            Some(Duration::from_secs(appearance.response_linger_secs))
        }
    }

    fn show_pilot_text(&self, text: &str, kind: SpeechKind) {
        let appearance = self.app.state::<AppState>().config().appearance;
        let linger = self.linger(&appearance);
        if matches!(kind, SpeechKind::Info) {
            if let Some(chip) = &self.chip {
                chip.show_text(text);
            }
            return;
        }
        let long = matches!(kind, SpeechKind::Answer)
            || text.chars().count() > 180
            || text.contains('\n');
        if long {
            if let Some(chip) = &self.chip {
                chip.hide();
            }
            if let Some(answer) = &self.answer {
                answer.show_text(text, linger);
            }
        } else {
            if let Some(answer) = &self.answer {
                answer.hide();
            }
            if let Some(chip) = &self.chip {
                chip.show_text_linger(text, linger);
            }
        }
    }

    fn apply_styles(&self, appearance: &AppearanceConfig) {
        if let Some(chip) = &self.chip {
            chip.set_style(overlay_style_from_config(
                &appearance.overlays.chip,
                default_chip_style(),
            ));
        }
        if let Some(answer) = &self.answer {
            answer.set_style(overlay_style_from_config(
                &appearance.overlays.answer,
                default_answer_style(),
            ));
        }
        let confirm_style = overlay_style_from_config(
            &appearance.overlays.confirm,
            default_confirm_style(),
        );
        if let Some(bar) = &self.confirm_bar {
            bar.set_style(confirm_style);
        }
        if let Some(panel) = &self.choice_panel {
            panel.set_style(confirm_style);
        }
        if let Some(frame) = &self.control_frame {
            frame.set_style(control_frame_style_from_config(
                &appearance.overlays.control_frame,
            ));
            frame.set_opacity(appearance.control_frame_opacity);
        }
    }

    fn hide_target(&self, target: PilotOverlayTarget) {
        match target {
            PilotOverlayTarget::Chip => {
                if let Some(chip) = &self.chip {
                    chip.hide();
                }
            }
            PilotOverlayTarget::Answer => {
                if let Some(answer) = &self.answer {
                    answer.hide();
                }
            }
            PilotOverlayTarget::Confirm => {
                if let Some(bar) = &self.confirm_bar {
                    bar.cancel();
                }
            }
            PilotOverlayTarget::Listening => {}
            PilotOverlayTarget::All => {
                if let Some(chip) = &self.chip {
                    chip.hide();
                }
                if let Some(answer) = &self.answer {
                    answer.hide();
                }
                if let Some(bar) = &self.confirm_bar {
                    bar.cancel();
                }
            }
        }
    }

    fn show_target(&self, target: PilotOverlayTarget, appearance: &AppearanceConfig) {
        let last = self.app.state::<AppState>().status().last_reply;
        let text = last.trim();
        if text.is_empty() {
            return;
        }
        let linger = self.linger(appearance);
        let long = text.chars().count() > 180 || text.contains('\n');
        match target {
            PilotOverlayTarget::Answer => {
                if let Some(answer) = &self.answer {
                    answer.show_text(text, linger);
                }
            }
            PilotOverlayTarget::Chip => {
                if let Some(chip) = &self.chip {
                    chip.show_text_linger(text, linger);
                }
            }
            PilotOverlayTarget::All => {
                if long {
                    if let Some(answer) = &self.answer {
                        answer.show_text(text, linger);
                    }
                } else if let Some(chip) = &self.chip {
                    chip.show_text_linger(text, linger);
                }
            }
            PilotOverlayTarget::Listening | PilotOverlayTarget::Confirm => {}
        }
    }

    fn apply(&self, command: &PilotCommand) -> Result<String, String> {
        let PilotCommand::Overlay { target, action } = command else {
            return Err("není overlay příkaz".to_string());
        };
        let state = self.app.state::<AppState>();
        let mut config = state.config();
        let defaults = pilot_settings::default_config();
        let targets: Vec<PilotOverlayTarget> = if *target == PilotOverlayTarget::All {
            vec![
                PilotOverlayTarget::Answer,
                PilotOverlayTarget::Chip,
                PilotOverlayTarget::Listening,
                PilotOverlayTarget::Confirm,
            ]
        } else {
            vec![*target]
        };
        let mut style_changed = false;
        for target in targets {
            match action {
                PilotOverlayAction::Hide => self.hide_target(target),
                PilotOverlayAction::Show => self.show_target(target, &config.appearance),
                PilotOverlayAction::Reset => {
                    style_changed = true;
                    match target {
                        PilotOverlayTarget::Chip => {
                            config.appearance.overlays.chip =
                                defaults.appearance.overlays.chip.clone();
                        }
                        PilotOverlayTarget::Answer => {
                            config.appearance.overlays.answer =
                                defaults.appearance.overlays.answer.clone();
                        }
                        PilotOverlayTarget::Listening => {
                            config.appearance.overlays.listening =
                                defaults.appearance.overlays.listening.clone();
                        }
                        PilotOverlayTarget::Confirm => {
                            config.appearance.overlays.confirm =
                                defaults.appearance.overlays.confirm.clone();
                        }
                        PilotOverlayTarget::All => {}
                    }
                }
                _ => {
                    style_changed = true;
                    let element = match target {
                        PilotOverlayTarget::Chip => &mut config.appearance.overlays.chip,
                        PilotOverlayTarget::Answer => &mut config.appearance.overlays.answer,
                        PilotOverlayTarget::Listening => &mut config.appearance.overlays.listening,
                        PilotOverlayTarget::Confirm => &mut config.appearance.overlays.confirm,
                        PilotOverlayTarget::All => continue,
                    };
                    apply_overlay_element_action(element, action)?;
                }
            }
        }
        if style_changed {
            config.validate();
            if let Err(error) = config.save() {
                state::append_audit(&format!("[overlay] style save failed: {error}"));
            }
            let stored = state.set_config(config);
            self.apply_styles(&stored.appearance);
            state::emit_overlay_layout(&self.app, &stored.appearance.overlays);
            Ok(format!("Overlay {} upraven.", target.as_str()))
        } else if matches!(action, PilotOverlayAction::Hide) {
            Ok(format!("Overlay {} skryt.", target.as_str()))
        } else {
            Ok(format!("Overlay {} zobrazen.", target.as_str()))
        }
    }
}

fn speech_is_long_answer(text: &str, kind: SpeechKind) -> bool {
    matches!(kind, SpeechKind::Answer) || text.chars().count() > 180 || text.contains('\n')
}

/// A short `done` summary after a long answer panel must not replace that
/// answer with the small quick chip. Long done summaries still go to the panel.
fn suppress_done_after_answer(text: &str, kind: SpeechKind, answer_shown: bool) -> bool {
    matches!(kind, SpeechKind::Done) && answer_shown && !speech_is_long_answer(text, kind)
}

struct RuntimePresenter {
    app: AppHandle,
    overlays: OverlayController,
    tracer: Arc<crate::trace::DebugTracer>,
    /// True once this task showed the long answer panel; a following short
    /// `done` summary must not replace the structured answer with a quick chip.
    answer_shown: bool,
}

impl Presenter for RuntimePresenter {
    fn speech(&mut self, text: &str, kind: SpeechKind) {
        let long = speech_is_long_answer(text, kind);
        if suppress_done_after_answer(text, kind, self.answer_shown) {
            // Keep the long answer visible; still record the event in the trace.
            self.tracer.event(
                "speech",
                serde_json::json!({ "text": text, "kind": "done", "suppressed": true }),
            );
            return;
        }
        if long && !matches!(kind, SpeechKind::Info) {
            self.answer_shown = true;
        }
        self.overlays.show_pilot_text(text, kind);
        let snapshot = {
            let state = self.app.state::<AppState>();
            state.set_reply(text)
        };
        state::emit_status(&self.app, &snapshot);
        let kind_name = format!("{kind:?}").to_lowercase();
        self.tracer.event(
            "speech",
            serde_json::json!({ "text": text, "kind": kind_name }),
        );
        let _ = self.app.emit(
            state::EVENT_REPLY,
            serde_json::json!({ "text": text, "kind": kind_name }),
        );
    }

    fn log(&mut self, level: &str, message: &str) {
        if level == "trace" {
            // Structured debug trace forwarded by the brain (only emitted when
            // config.debug.enabled is on).
            match serde_json::from_str::<serde_json::Value>(message) {
                Ok(value) => {
                    let event = value
                        .get("event")
                        .and_then(|value| value.as_str())
                        .unwrap_or("trace")
                        .to_string();
                    let data = value.get("data").cloned().unwrap_or(value);
                    self.tracer.event(&format!("brain.{event}"), data);
                }
                Err(_) => {
                    self.tracer.event("brain.trace", serde_json::json!({ "raw": message }));
                }
            }
            return;
        }
        self.tracer.log(level, message);
        let noisy = message.starts_with("Připojeno k mozku")
            || message.starts_with("Snímek obrazovky")
            || message.starts_with("Služby, které");
        if !noisy {
            state::append_audit(&format!("[{level}] {message}"));
        }
        if level == "warn" || level == "error" {
            let snapshot = {
                let state = self.app.state::<AppState>();
                state.set_detail(format!("{level}: {message}"))
            };
            state::emit_status(&self.app, &snapshot);
        }
    }

    fn state(&mut self, state: &str) {
        self.tracer.event("state", serde_json::json!({ "state": state }));
    }

    fn control_overlay(&mut self, command: &PilotCommand) -> Result<String, String> {
        self.overlays.apply(command)
    }

    fn control_mcp(&mut self, command: &PilotCommand) -> Result<String, String> {
        let PilotCommand::Mcp { action, id } = command else {
            return Err("není MCP příkaz".to_string());
        };
        match action.as_str() {
            "list" => {
                let view = crate::mcp_registry::list_integrations_blocking(&self.app)?;
                Ok(format!(
                    "MCP integrace (id – název – cíl – stav):\n{}",
                    crate::mcp_registry::catalog_summary(&view)
                ))
            }
            "install" => {
                let id = id.as_deref().ok_or_else(|| "chybí ID integrace".to_string())?;
                let view = crate::mcp_registry::install_blocking(&self.app, id)?;
                let status = view
                    .entries
                    .iter()
                    .find(|entry| entry.id == id)
                    .map(|entry| {
                        if let Some(error) = &entry.error {
                            format!("{} ({error})", entry.status)
                        } else {
                            entry.status.clone()
                        }
                    })
                    .unwrap_or_else(|| "zcela neznámý".to_string());
                Ok(format!(
                    "MCP integrace {id} nainstalována do OpenCode (stav: {status}). Její nástroje budou dostupné v dalších kolech."
                ))
            }
            "remove" => {
                let id = id.as_deref().ok_or_else(|| "chybí ID integrace".to_string())?;
                crate::mcp_registry::remove_blocking(&self.app, id)?;
                Ok(format!("MCP integrace {id} odebrána."))
            }
            other => Err(format!("neznámá MCP akce {other:?}")),
        }
    }

    fn trace(&mut self, category: &str, data: serde_json::Value) {
        self.tracer.event(category, data);
    }

    fn save_debug_screenshot(
        &mut self,
        label: &str,
        jpeg: &[u8],
        width: u32,
        height: u32,
        monitor: u32,
    ) -> Option<String> {
        self.tracer
            .save_screenshot(label, jpeg, width, height, monitor)
    }
}

/// Starts a trace for one voice task and guarantees it is closed even when the
/// task path exits early.
struct TraceGuard {
    tracer: Arc<crate::trace::DebugTracer>,
    active: bool,
}

impl TraceGuard {
    fn start(app: &AppHandle, instruction: &str, meta: serde_json::Value) -> Self {
        let tracer = app.state::<AppState>().tracer();
        let active = tracer.begin_task(instruction, meta).is_some();
        Self { tracer, active }
    }

    fn finish(mut self, outcome: &str, summary: &str) {
        if self.active {
            self.active = false;
            self.tracer.end_task(outcome, summary);
        }
    }
}

impl Drop for TraceGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.tracer
                .end_task("aborted", "task ended before reaching a terminal state");
        }
    }
}

struct GuiConfirmer {
    bar: Option<Arc<ConfirmBar>>,
    choice_panel: Option<Arc<ChoicePanel>>,
    control_frame: Option<Arc<ControlFrame>>,
    timeout: Duration,
}

impl Confirmer for GuiConfirmer {
    fn confirm(&self, _summary: &str, _risk: RiskLevel) -> bool {
        // The voice runtime always uses `confirm_async` (non-blocking).
        false
    }

    fn confirm_async<'a>(
        &'a self,
        summary: &'a str,
        risk: RiskLevel,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            let Some(bar) = &self.bar else {
                return false;
            };
            if let Some(frame) = &self.control_frame {
                frame.show(ControlFrameState::WaitingConfirmation);
            }
            let Ok(receiver) = bar.ask(summary, None, risk, self.timeout) else {
                return false;
            };
            let decision = receiver.await.unwrap_or(ConfirmDecision::Deny);
            if let Some(frame) = &self.control_frame {
                frame.show(ControlFrameState::Acting);
            }
            matches!(decision, ConfirmDecision::Allow)
        })
    }

    fn ask_async<'a>(
        &'a self,
        question: &'a str,
        options: &'a [String],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        let panel = self.choice_panel.clone();
        let question = question.to_string();
        let options = options.to_vec();
        Box::pin(async move {
            let panel = panel?;
            let receiver = panel.ask(&question, &options).ok()?;
            struct CancelGuard(Arc<ChoicePanel>);
            impl Drop for CancelGuard {
                fn drop(&mut self) {
                    self.0.cancel_current();
                }
            }
            let _guard = CancelGuard(panel);
            receiver.await.ok()
        })
    }
}

enum TaskFinished {
    Outcome(Result<TaskOutcome, pilot_client::ClientError>),
    Stopped,
    Paused,
}

#[derive(Clone, Debug)]
struct PausedWork {
    /// Text shown in the paused task bubble (the last task being worked on).
    label: String,
    /// Prompt sent when the user presses Play to resume.
    resume_text: String,
}

fn resume_prompt(label: &str) -> String {
    format!(
        "Pokračuj v přerušeném úkolu. Původní zadání: {label}\nNejdřív zkontroluj aktuální stav obrazovky a pak dokonči zbývající kroky."
    )
}

/// Shows the paused pill (Play + Stop, Pause disabled in plain listening) and,
/// when a task was paused, the paused-task panel (bottom-right, same card style
/// as Allow/Deny) naming the last task. With `work == None` the pause only
/// stops listening (Play just resumes listening) and the task panel is hidden.
fn show_paused_overlay(
    app: &AppHandle,
    listening_overlay: &Option<ListeningOverlay>,
    task_panel: &Option<TaskPanel>,
    work: Option<&PausedWork>,
) {
    match work {
        Some(work) => {
            if let Some(panel) = task_panel {
                panel.show(&work.label);
            }
        }
        None => {
            if let Some(panel) = task_panel {
                panel.hide();
            }
        }
    }
    if let Some(overlay) = listening_overlay {
        overlay.set_muted(app.state::<AppState>().is_muted());
        overlay.show_paused();
        match work {
            Some(work) if task_panel.is_none() => {
                // Fallback label when the separate panel window is unavailable.
                overlay.set_partial(&format!("Last task: {}", work.label));
            }
            _ => overlay.set_partial(""),
        }
    }
    let snapshot = {
        let state = app.state::<AppState>();
        match work {
            Some(work) => state.set_detail(format!("Paused — last task: {}", work.label)),
            None => state.set_detail("Paused — listening is off"),
        }
    };
    state::emit_status(app, &snapshot);
}

/// Hides the paused-task panel (if present) when leaving the paused state.
fn hide_task_panel(task_panel: &Option<TaskPanel>) {
    if let Some(panel) = task_panel {
        panel.hide();
    }
}

/// What the Stop control does depending on Pilot's current phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopBehavior {
    /// Idle/listening: Stop turns Pilot fully off immediately (no paused step).
    TurnOff,
    /// Paused: Stop turns Pilot fully off until restarted from the tray.
    TurnOffFromPaused,
    /// Working: Stop is disabled (pause first); actions are ignored.
    Ignored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayPhase {
    Listening,
    Working,
    Paused,
}

fn stop_behavior(phase: OverlayPhase) -> StopBehavior {
    match phase {
        OverlayPhase::Listening => StopBehavior::TurnOff,
        OverlayPhase::Paused => StopBehavior::TurnOffFromPaused,
        OverlayPhase::Working => StopBehavior::Ignored,
    }
}

/// Fully turns Pilot off from the overlay: stops listening, hides the pill,
/// control frame and paused-task card, cancels a pending confirmation and
/// updates the status so the tray shows "Resume Listening". Scheduled
/// automations stay suspended (`stopped` in the voice loop) until restarted.
#[allow(clippy::too_many_arguments)]
fn turn_pilot_off(
    app: &AppHandle,
    listening_overlay: &Option<ListeningOverlay>,
    task_panel: &Option<TaskPanel>,
    control_frame: &Option<Arc<ControlFrame>>,
    confirm_bar: &Option<Arc<ConfirmBar>>,
) {
    hide_task_panel(task_panel);
    set_listening_external(app, false);
    if let Some(overlay) = listening_overlay {
        overlay.hide();
    }
    if let Some(frame) = control_frame {
        frame.hide();
    }
    if let Some(bar) = confirm_bar {
        bar.cancel();
    }
    let snapshot = {
        let state = app.state::<AppState>();
        state.set_detail("Stopped — start Pilot again from the tray")
    };
    state::emit_status(app, &snapshot);
}

struct McpRuntime {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    handle: tokio::task::JoinHandle<()>,
    key: String,
}

fn stt_test_update(
    app: &AppHandle,
    update: impl FnOnce(&mut state::SttTestSnapshot),
) -> state::SttTestSnapshot {
    let snapshot = app.state::<AppState>().update_stt_test(update);
    state::emit_stt_test(app, &snapshot);
    snapshot
}

fn stt_test_finish(
    app: &AppHandle,
    update: impl FnOnce(&mut state::SttTestSnapshot),
) -> state::SttTestSnapshot {
    let snapshot = app.state::<AppState>().finish_stt_test(update);
    state::emit_stt_test(app, &snapshot);
    snapshot
}

fn stt_test_cancel_code(app: &AppHandle, was_listening: bool) -> &'static str {
    let state = app.state::<AppState>();
    if state.stt_test_stop_requested() {
        "cancelled"
    } else if !state.is_exiting() && state.is_listening() != was_listening {
        "listening_changed"
    } else {
        "cancelled"
    }
}

fn finish_stt_test_cancelled(app: &AppHandle, was_listening: bool, record_ms: u64) {
    let code = stt_test_cancel_code(app, was_listening);
    stt_test_finish(app, |s| {
        s.state = "cancelled".to_string();
        s.reason = code.to_string();
        s.detail.clear();
        s.record_ms = record_ms;
        s.elapsed_ms = record_ms;
    });
}

/// Waits until the user stops/cancels the STT test, toggles listening or exits.
async fn wait_stt_test_cancel(app: &AppHandle, was_listening: bool) {
    loop {
        {
            let state = app.state::<AppState>();
            if state.stt_test_stop_requested()
                || state.is_exiting()
                || state.is_listening() != was_listening
            {
                return;
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Keeps the authenticated local HTTP MCP server in sync with settings.
fn ensure_mcp_runtime(
    app: &AppHandle,
    config: &PilotConfig,
    brain_url: &str,
    mcp_runtime: &mut Option<McpRuntime>,
) {
    let token = {
        let store = app.state::<AppState>().secret_store_arc();
        store
            .get("mcp_token")
            .ok()
            .flatten()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let desired_key = if config.mcp.enabled && !token.is_empty() {
        format!(
            "{}|{}|{}|{}|{}",
            config.mcp.port, config.mcp.allow_drive, config.brain.language, brain_url, token
        )
    } else {
        String::new()
    };
    let current_key = mcp_runtime
        .as_ref()
        .map(|runtime| runtime.key.clone())
        .unwrap_or_default();
    if desired_key == current_key {
        return;
    }
    if let Some(mut runtime) = mcp_runtime.take() {
        if let Some(shutdown) = runtime.shutdown.take() {
            let _ = shutdown.send(());
        }
        runtime.handle.abort();
    }
    if desired_key.is_empty() {
        return;
    }
    if let Ok(bind) = format!("127.0.0.1:{}", config.mcp.port).parse() {
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let http_config = HttpMcpConfig {
            bind,
            token,
            mcp: pilot_mcp::McpConfig {
                brain_url: brain_url.to_string(),
                mode: Mode::DryRun,
                fake: false,
                allow_drive: config.mcp.allow_drive,
                language: config.brain.language.clone(),
                run_timeout: Duration::from_secs(120),
                knowledge_db_path: Some(pilot_brain::knowledge::default_knowledge_path()),
            },
        };
        let task_handle = tokio::spawn(async move {
            let shutdown = async move {
                let _ = shutdown_rx.await;
            };
            if let Err(error) = pilot_mcp::serve_http(http_config, shutdown).await {
                eprintln!("[pilot-desktop] MCP HTTP server stopped: {error}");
            }
        });
        *mcp_runtime = Some(McpRuntime {
            shutdown: Some(shutdown_tx),
            handle: task_handle,
            key: desired_key,
        });
        state::append_audit(&format!("[mcp] HTTP server on http://{bind}/mcp"));
    } else {
        state::append_audit("[mcp] invalid MCP port in settings");
    }
}

/// Settings → Voice live test: records one utterance straight into the
/// selected STT engine, emits live partials/final text and timing, and never
/// contacts the brain or executes any actions. Regular listening is suspended
/// while this runs; the caller restores the previous listening state.
async fn run_stt_test(
    app: &AppHandle,
    config: &PilotConfig,
    engine: &SttEngine,
    was_listening: bool,
) {
    let engine_kind = engine.kind();
    let partials_enabled = engine_kind == EngineKind::CloudStream
        || (config.voice.streaming_partials && engine.supports_partials());
    let engine_desc = engine.describe();

    {
        let state = app.state::<AppState>();
        let changed_while_preparing = !state.is_exiting() && state.is_listening() != was_listening;
        if state.stt_test_stop_requested() || state.is_exiting() || changed_while_preparing {
            finish_stt_test_cancelled(app, was_listening, 0);
            return;
        }
    }

    stt_test_update(app, |s| {
        s.active = true;
        s.state = "preparing".to_string();
        s.engine = engine_kind.as_str().to_string();
        s.partial.clear();
        s.final_text.clear();
        s.detail = engine_desc.clone();
        s.reason.clear();
        s.elapsed_ms = 0;
        s.record_ms = 0;
        s.latency_ms = None;
        s.partials = partials_enabled;
    });

    // Connect the live Deepgram session before opening the microphone so the
    // first words are not lost; cancel still works while connecting.
    let mut live_stream: Option<DeepgramLive> = None;
    if engine_kind == EngineKind::CloudStream {
        let stream_cfg = cloud_stream_config(app, config);
        tokio::select! {
            result = DeepgramLive::connect(&stream_cfg) => {
                match result {
                    Ok(live) => live_stream = Some(live),
                    Err(error) => {
                        let message = format!("Deepgram stream error: {error}");
                        stt_test_finish(app, |s| {
                            s.state = "error".to_string();
                            s.detail = message;
                            s.reason.clear();
                        });
                        return;
                    }
                }
            }
            _ = wait_stt_test_cancel(app, was_listening) => {
                finish_stt_test_cancelled(app, was_listening, 0);
                return;
            }
        }
        {
            let state = app.state::<AppState>();
            let changed = !state.is_exiting() && state.is_listening() != was_listening;
            if state.stt_test_stop_requested() || state.is_exiting() || changed {
                if let Some(live) = live_stream.take() {
                    live.abort();
                }
                finish_stt_test_cancelled(app, was_listening, 0);
                return;
            }
        }
    }

    let recorder = match MicRecorder::start() {
        Ok(recorder) => recorder,
        Err(error) => {
            let message = format!("Microphone error: {error}");
            stt_test_finish(app, |s| {
                s.state = "error".to_string();
                s.detail = message;
                s.reason.clear();
            });
            return;
        }
    };
    let started = Instant::now();
    stt_test_update(app, |s| {
        s.active = true;
        s.state = "listening".to_string();
        s.partial.clear();
        s.final_text.clear();
        s.reason.clear();
        s.elapsed_ms = 0;
        s.record_ms = 0;
        s.latency_ms = None;
    });

    let threshold = config.voice.vad_threshold.clamp(0.001, 0.2);
    let silence_limit = Duration::from_millis(config.voice.silence_ms.clamp(200, 5000));
    let mut speech_started = false;
    let mut last_voice = Instant::now();
    let mut last_partial = Instant::now() - PARTIAL_INTERVAL;
    let mut partial_task: Option<tokio::task::JoinHandle<Result<String, String>>> = None;
    let mut live_sent_samples: usize = 0;
    let mut last_emitted_partial = String::new();
    let mut last_tick_emit = Instant::now();
    let mut live_failure: Option<String> = None;
    let mut cancelled = false;
    let mut stop_clicked = false;

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        if partial_task.as_ref().is_some_and(|task| task.is_finished()) {
            if let Some(task) = partial_task.take() {
                if let Ok(Ok(text)) = task.await {
                    let text = text.trim().to_string();
                    if !text.is_empty() && text != last_emitted_partial {
                        last_emitted_partial = text.clone();
                        let elapsed = started.elapsed().as_millis() as u64;
                        stt_test_update(app, |s| {
                            s.state = "listening".to_string();
                            s.partial = text;
                            s.elapsed_ms = elapsed;
                        });
                    }
                }
            }
        }

        {
            let state = app.state::<AppState>();
            if state.is_exiting() || state.is_listening() != was_listening {
                cancelled = true;
                break;
            }
            if state.stt_test_stop_requested() {
                stop_clicked = true;
                break;
            }
        }

        let snapshot = recorder.snapshot();
        if let Some(live) = live_stream.as_mut() {
            if snapshot.len() > live_sent_samples {
                let _ = live.send_samples(&snapshot[live_sent_samples..]);
                live_sent_samples = snapshot.len();
            }
            while let Some(event) = live.try_recv() {
                match event {
                    LiveEvent::Partial { text, .. } | LiveEvent::Final { text } => {
                        let text = text.trim().to_string();
                        if !text.is_empty() && text != last_emitted_partial {
                            last_emitted_partial = text.clone();
                            speech_started = true;
                            last_voice = Instant::now();
                            let elapsed = started.elapsed().as_millis() as u64;
                            stt_test_update(app, |s| {
                                s.state = "listening".to_string();
                                s.partial = text;
                                s.elapsed_ms = elapsed;
                            });
                        }
                    }
                    LiveEvent::Error { message } => {
                        live_failure = Some(message);
                        break;
                    }
                }
            }
            if live_failure.is_some() {
                break;
            }
        }

        let tail_len = (SAMPLE_RATE as usize * 700 / 1000).min(snapshot.len());
        let tail = if tail_len == 0 {
            &[][..]
        } else {
            &snapshot[snapshot.len() - tail_len..]
        };
        if has_speech(tail, threshold) {
            speech_started = true;
            last_voice = Instant::now();
        }
        if speech_started && last_voice.elapsed() >= silence_limit {
            break;
        }
        if started.elapsed() >= MAX_STT_TEST {
            break;
        }

        // Keep the elapsed timer moving even before partials exist (e.g. cloud-http).
        if last_tick_emit.elapsed() >= Duration::from_millis(250) {
            last_tick_emit = Instant::now();
            let elapsed = started.elapsed().as_millis() as u64;
            stt_test_update(app, |s| {
                s.elapsed_ms = elapsed;
            });
        }

        if partial_task.is_none()
            && speech_started
            && partials_enabled
            && engine_kind != EngineKind::CloudStream
            && last_partial.elapsed() >= PARTIAL_INTERVAL
            && snapshot.len() > SAMPLE_RATE as usize / 2
        {
            let window_start = snapshot.len().saturating_sub(SAMPLE_RATE as usize * 12);
            let slice = &snapshot[window_start..];
            let trimmed = trim_silence(slice, (threshold * 0.25).clamp(0.001, 0.05), 120);
            last_partial = Instant::now();
            if trimmed.len() > SAMPLE_RATE as usize / 2 {
                let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
                let engine_for_partial = engine.clone();
                partial_task = Some(tokio::spawn(async move {
                    engine_for_partial
                        .transcribe_partial(&wav)
                        .await
                        .map(|transcript| transcript.text)
                        .map_err(|error| error.to_string())
                }));
            }
        }
    }
    let stop_at = Instant::now();
    let record_ms = stop_at.duration_since(started).as_millis() as u64;
    if let Some(task) = partial_task.take() {
        task.abort();
    }

    if cancelled {
        if let Some(live) = live_stream.take() {
            live.abort();
        }
        finish_stt_test_cancelled(app, was_listening, record_ms);
        return;
    }

    let samples = match recorder.stop() {
        Ok(samples) => samples,
        Err(error) => {
            if let Some(live) = live_stream.take() {
                live.abort();
            }
            let message = format!("Recording error: {error}");
            stt_test_finish(app, |s| {
                s.state = "error".to_string();
                s.detail = message;
                s.reason.clear();
                s.record_ms = record_ms;
                s.elapsed_ms = record_ms;
            });
            return;
        }
    };

    if let Some(error) = live_failure {
        if let Some(live) = live_stream.take() {
            live.abort();
        }
        stt_test_finish(app, |s| {
            s.state = "error".to_string();
            s.detail = format!("Deepgram stream error: {error}");
            s.reason.clear();
            s.record_ms = record_ms;
            s.elapsed_ms = record_ms;
        });
        return;
    }

    if !speech_started || samples.len() < SAMPLE_RATE as usize / 4 {
        if let Some(live) = live_stream.take() {
            live.abort();
        }
        if stop_clicked && !speech_started {
            stt_test_finish(app, |s| {
                s.state = "cancelled".to_string();
                s.reason = "before_speech".to_string();
                s.detail.clear();
                s.record_ms = record_ms;
                s.elapsed_ms = record_ms;
            });
        } else {
            stt_test_finish(app, |s| {
                s.state = "error".to_string();
                s.reason = "no_speech".to_string();
                s.detail.clear();
                s.record_ms = record_ms;
                s.elapsed_ms = record_ms;
            });
        }
        return;
    }

    stt_test_update(app, |s| {
        s.state = "transcribing".to_string();
        s.record_ms = record_ms;
        s.elapsed_ms = record_ms;
    });

    let trimmed = trim_silence(&samples, (threshold * 0.25).clamp(0.001, 0.05), 150);
    let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
    let result: Result<String, String> = if let Some(live) = live_stream.take() {
        live.finish()
            .await
            .map(|transcript| transcript.text)
            .map_err(|error| error.to_string())
    } else {
        engine
            .transcribe(&wav)
            .await
            .map(|transcript| transcript.text)
            .map_err(|error| error.to_string())
    };
    let latency_ms = stop_at.elapsed().as_millis() as u64;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    match result {
        Ok(text) => {
            let text = text.trim().to_string();
            if text.is_empty() {
                stt_test_finish(app, |s| {
                    s.state = "error".to_string();
                    s.reason = "no_speech".to_string();
                    s.detail.clear();
                    s.record_ms = record_ms;
                    s.latency_ms = Some(latency_ms);
                    s.elapsed_ms = elapsed_ms;
                });
            } else {
                stt_test_finish(app, |s| {
                    s.state = "done".to_string();
                    s.final_text = text;
                    s.reason.clear();
                    s.record_ms = record_ms;
                    s.latency_ms = Some(latency_ms);
                    s.elapsed_ms = elapsed_ms;
                });
            }
        }
        Err(error) => {
            stt_test_finish(app, |s| {
                s.state = "error".to_string();
                s.reason.clear();
                s.detail = format!("Transcription error: {error}");
                s.record_ms = record_ms;
                s.latency_ms = Some(latency_ms);
                s.elapsed_ms = elapsed_ms;
            });
        }
    }
}

fn parse_hex_color(value: &str) -> Option<[u8; 3]> {
    let trimmed = value.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let component = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    Some([component(0..2)?, component(2..4)?, component(4..6)?])
}

fn overlay_style_from_config(style: &OverlayElementStyleConfig, default: OverlayStyle) -> OverlayStyle {
    OverlayStyle {
        x: if style.x.is_finite() { style.x } else { default.x },
        y: if style.y.is_finite() { style.y } else { default.y },
        scale: if style.scale.is_finite() { style.scale } else { default.scale },
        opacity: if style.opacity.is_finite() { style.opacity } else { default.opacity },
        accent: parse_hex_color(&style.color),
    }
}

fn control_frame_style_from_config(style: &ControlFrameStyleConfig) -> ControlFrameStyle {
    ControlFrameStyle {
        color: parse_hex_color(&style.color),
        thickness: style.thickness,
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_overlay_appearance(
    chip: &Option<Arc<Chip>>,
    answer_panel: &Option<Arc<AnswerPanel>>,
    listening_overlay: &Option<ListeningOverlay>,
    confirm_bar: &Option<Arc<ConfirmBar>>,
    choice_panel: &Option<Arc<ChoicePanel>>,
    control_frame: &Option<Arc<ControlFrame>>,
    appearance: &AppearanceConfig,
) {
    if let Some(chip) = chip {
        chip.set_style(overlay_style_from_config(
            &appearance.overlays.chip,
            default_chip_style(),
        ));
    }
    if let Some(answer) = answer_panel {
        answer.set_style(overlay_style_from_config(
            &appearance.overlays.answer,
            default_answer_style(),
        ));
    }
    if let Some(overlay) = listening_overlay {
        overlay.set_style(overlay_style_from_config(
            &appearance.overlays.listening,
            default_listening_style(),
        ));
    }
    let confirm_style = overlay_style_from_config(
        &appearance.overlays.confirm,
        default_confirm_style(),
    );
    if let Some(bar) = confirm_bar {
        bar.set_style(confirm_style);
    }
    if let Some(panel) = choice_panel {
        panel.set_style(confirm_style);
    }
    if let Some(frame) = control_frame {
        frame.set_style(control_frame_style_from_config(
            &appearance.overlays.control_frame,
        ));
        frame.set_opacity(appearance.control_frame_opacity);
    }
}

fn overlay_sample_texts(
    language: &str,
) -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    if language.eq_ignore_ascii_case("cs") {
        (
            "Shrnu jsem včerejší faktury a uložil report do Dokumentů.",
            "Včera přišlo 14 faktur v celkové výši 38 420 Kč. Tři z nich čekají na tvoje schválení, ostatní jsou zaplacené.\n\nReport jsem uložil do Dokumentů jako faktury-2026-12-18.pdf. Pokud chceš, můžu ti przygotovat přehled po jednotlivých dodavatelích nebo je rovnou odeslat účetní.",
            "Tohle je živý přepis řeči…",
            "Odeslat připravený e-mail klientovi?",
            "Pilot klikne na Odeslat ve vaší e-mailové aplikaci.",
        )
    } else {
        (
            "I've summarised yesterday's invoices and saved the report to Documents.",
            "Yesterday brought 14 invoices totalling 38,420 CZK. Three of them are waiting for your approval and the rest are paid.\n\nI saved the report to Documents as invoices-2026-12-18.pdf. If you like, I can prepare a summary by vendor or send it straight to your accountant.",
            "This is a live transcript preview…",
            "Send the prepared email to the client?",
            "Pilot will click Send in your mail app.",
        )
    }
}

/// Live on-screen overlay editor: shows all overlay elements on the real
/// desktop for direct dragging and updates them from the Appearance preview
/// override while the user moves sliders or picks colours.
#[allow(clippy::too_many_arguments)]
async fn run_overlay_editor(
    app: &AppHandle,
    config: &PilotConfig,
    listening_overlay: &Option<ListeningOverlay>,
    control_frame: &Option<Arc<ControlFrame>>,
    confirm_bar: &Option<Arc<ConfirmBar>>,
    chip: &Option<Arc<Chip>>,
    answer_panel: &Option<Arc<AnswerPanel>>,
    choice_panel: &Option<Arc<ChoicePanel>>,
    drag_tx: &OverlayDragSender,
    drag_rx: &mut tokio::sync::mpsc::UnboundedReceiver<OverlayDrag>,
) {
    while drag_rx.try_recv().is_ok() {}

    if let Some(handle) = chip {
        handle.set_editor(Some(drag_tx.clone()));
    }
    if let Some(panel) = answer_panel {
        panel.set_editor(Some(drag_tx.clone()));
    }
    if let Some(overlay) = listening_overlay {
        overlay.set_editor(Some(drag_tx.clone()));
    }
    if let Some(bar) = confirm_bar {
        bar.set_editor(Some(drag_tx.clone()));
    }

    let state = app.state::<AppState>();
    let initial_appearance = state
        .overlay_preview_appearance()
        .unwrap_or_else(|| config.appearance.clone());
    apply_overlay_appearance(
        chip,
        answer_panel,
        listening_overlay,
        confirm_bar,
        choice_panel,
        control_frame,
        &initial_appearance,
    );
    let mut last_applied = Some(initial_appearance);

    let mut sample_language = config.general.language.clone();
    let (
        mut chip_text,
        mut answer_text,
        mut partial_text,
        mut confirm_summary,
        mut confirm_detail,
    ) = overlay_sample_texts(&sample_language);

    if let Some(overlay) = listening_overlay {
        overlay.set_partial(partial_text);
        overlay.show_listening();
    }
    if let Some(handle) = chip {
        handle.show_preview(chip_text);
    }
    if let Some(panel) = answer_panel {
        panel.show_preview(answer_text);
    }
    if let Some(bar) = confirm_bar {
        bar.show_preview(
            confirm_summary,
            Some(confirm_detail),
            RiskLevel::Medium,
        );
    }
    if let Some(frame) = control_frame {
        frame.show(ControlFrameState::Acting);
    }

    let mut drag_dirty = false;
    let mut last_drag = Instant::now();

    loop {
        tokio::time::sleep(Duration::from_millis(40)).await;
        let state = app.state::<AppState>();
        if !state.overlay_editor_active() || state.is_exiting() {
            break;
        }

        let base_config = state.config();
        if base_config.general.language != sample_language {
            sample_language = base_config.general.language.clone();
            let texts = overlay_sample_texts(&sample_language);
            chip_text = texts.0;
            answer_text = texts.1;
            partial_text = texts.2;
            confirm_summary = texts.3;
            confirm_detail = texts.4;
            if let Some(overlay) = listening_overlay {
                overlay.set_partial(partial_text);
            }
            if let Some(handle) = chip {
                handle.show_preview(chip_text);
            }
            if let Some(panel) = answer_panel {
                panel.show_preview(answer_text);
            }
            if let Some(bar) = confirm_bar {
                bar.show_preview(
                    confirm_summary,
                    Some(confirm_detail),
                    RiskLevel::Medium,
                );
            }
        }

        let mut effective = state
            .overlay_preview_appearance()
            .unwrap_or_else(|| base_config.appearance.clone());
        let mut layout_changed = false;
        let mut drag_finished = false;
        while let Ok(drag) = drag_rx.try_recv() {
            let style = match drag.target {
                OverlayTarget::Chip => Some(&mut effective.overlays.chip),
                OverlayTarget::Answer => Some(&mut effective.overlays.answer),
                OverlayTarget::Listening => Some(&mut effective.overlays.listening),
                OverlayTarget::Confirm => Some(&mut effective.overlays.confirm),
            };
            if let Some(style) = style {
                let x = if drag.x.is_finite() {
                    drag.x.clamp(0.0, 1.0)
                } else {
                    style.x
                };
                let y = if drag.y.is_finite() {
                    drag.y.clamp(0.0, 1.0)
                } else {
                    style.y
                };
                if (style.x - x).abs() > f32::EPSILON || (style.y - y).abs() > f32::EPSILON {
                    style.x = x;
                    style.y = y;
                    layout_changed = true;
                }
            }
            if drag.done {
                drag_finished = true;
            }
            last_drag = Instant::now();
            drag_dirty = true;
        }
        if layout_changed {
            let mut updated = state.config();
            updated.appearance.overlays = effective.overlays.clone();
            let stored = state.set_config(updated);
            let mut preview = state
                .overlay_preview_appearance()
                .unwrap_or_else(|| stored.appearance.clone());
            preview.overlays = stored.appearance.overlays.clone();
            state.set_overlay_preview(Some(preview.clone()));
            effective = preview;
            state::emit_overlay_layout(app, &stored.appearance.overlays);
            drag_dirty = true;
        }

        if drag_dirty && (drag_finished || last_drag.elapsed() >= Duration::from_millis(350)) {
            let snapshot = state.config();
            if let Err(error) = snapshot.save() {
                state::append_audit(&format!(
                    "[overlay-editor] could not save layout: {error}"
                ));
            }
            drag_dirty = false;
        }

        if last_applied.as_ref() != Some(&effective) {
            apply_overlay_appearance(
                chip,
                answer_panel,
                listening_overlay,
                confirm_bar,
                choice_panel,
                control_frame,
                &effective,
            );
            last_applied = Some(effective);
        }
    }

    if drag_dirty {
        let snapshot = app.state::<AppState>().config();
        let _ = snapshot.save();
    }

    if let Some(handle) = chip {
        handle.set_editor(None);
        handle.hide();
    }
    if let Some(panel) = answer_panel {
        panel.set_editor(None);
        panel.hide();
    }
    if let Some(overlay) = listening_overlay {
        overlay.set_editor(None);
        overlay.hide();
    }
    if let Some(bar) = confirm_bar {
        bar.set_editor(None);
        bar.cancel();
    }
    if let Some(frame) = control_frame {
        frame.hide();
    }
    app.state::<AppState>().set_overlay_preview(None);
    while drag_rx.try_recv().is_ok() {}
}

/// Events emitted by the continuous microphone listener while a task runs.
enum FollowUpEvent {
    Partial(String),
    Final(String),
    Error(String),
}

/// Background listener active only while a task is running: records and
/// transcribes whatever the user says, respecting the global mute flag. When
/// muted it closes/releases the microphone and waits until unmuted.
async fn continuous_listener(
    app: AppHandle,
    config: PilotConfig,
    engine: SttEngine,
    events: tokio::sync::mpsc::UnboundedSender<FollowUpEvent>,
) {
    let threshold = config.voice.vad_threshold.clamp(0.001, 0.2);
    let silence_limit = Duration::from_millis(config.voice.silence_ms.clamp(200, 5000));
    let engine_kind = engine.kind();
    let partials_enabled = config.voice.streaming_partials
        && engine.supports_partials()
        && engine_kind != EngineKind::CloudStream;
    let mut reported_error = false;

    loop {
        // While muted the microphone is not opened at all.
        loop {
            let state = app.state::<AppState>();
            if state.is_exiting() {
                return;
            }
            if !state.is_muted() {
                break;
            }
            drop(state);
            tokio::time::sleep(Duration::from_millis(80)).await;
        }

        let recorder = match MicRecorder::start() {
            Ok(recorder) => recorder,
            Err(error) => {
                if !reported_error {
                    reported_error = true;
                    let _ = events.send(FollowUpEvent::Error(format!(
                        "microphone error: {error}"
                    )));
                }
                tokio::time::sleep(Duration::from_millis(800)).await;
                continue;
            }
        };
        if reported_error {
            reported_error = false;
        }

        let started = Instant::now();
        let mut speech_started = false;
        let mut last_voice = Instant::now();
        let mut last_partial = Instant::now() - PARTIAL_INTERVAL;
        let mut partial_task: Option<tokio::task::JoinHandle<Result<String, String>>> = None;
        let mut live_stream: Option<DeepgramLive> = None;
        let mut live_sent_samples = 0usize;
        let mut last_emitted_partial = String::new();
        let mut muted_now = false;
        let mut exiting = false;

        if engine_kind == EngineKind::CloudStream {
            let stream_cfg = cloud_stream_config(&app, &config);
            match DeepgramLive::connect(&stream_cfg).await {
                Ok(live) => live_stream = Some(live),
                Err(error) => {
                    if !reported_error {
                        reported_error = true;
                        let _ =
                            events.send(FollowUpEvent::Error(format!("Deepgram stream: {error}")));
                    }
                    drop(recorder);
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    continue;
                }
            }
        }

        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            {
                let state = app.state::<AppState>();
                if state.is_exiting() {
                    exiting = true;
                    break;
                }
                if state.is_muted() {
                    muted_now = true;
                    break;
                }
            }
            if partial_task.as_ref().is_some_and(|task| task.is_finished()) {
                if let Some(task) = partial_task.take() {
                    if let Ok(Ok(text)) = task.await {
                        let text = text.trim().to_string();
                        if !text.is_empty() && text != last_emitted_partial {
                            last_emitted_partial = text.clone();
                            let _ = events.send(FollowUpEvent::Partial(text));
                        }
                    }
                }
            }
            let snapshot = recorder.snapshot();
            if let Some(live) = live_stream.as_mut() {
                if snapshot.len() > live_sent_samples {
                    let _ = live.send_samples(&snapshot[live_sent_samples..]);
                    live_sent_samples = snapshot.len();
                }
                while let Some(event) = live.try_recv() {
                    match event {
                        LiveEvent::Partial { text, .. } | LiveEvent::Final { text } => {
                            let text = text.trim().to_string();
                            if !text.is_empty() && text != last_emitted_partial {
                                last_emitted_partial = text.clone();
                                speech_started = true;
                                last_voice = Instant::now();
                                let _ = events.send(FollowUpEvent::Partial(text));
                            }
                        }
                        LiveEvent::Error { message } => {
                            if !reported_error {
                                reported_error = true;
                                let _ = events.send(FollowUpEvent::Error(format!(
                                    "Deepgram stream: {message}"
                                )));
                            }
                        }
                    }
                }
            }
            let tail_len = (SAMPLE_RATE as usize * 700 / 1000).min(snapshot.len());
            let tail = if tail_len == 0 {
                &[][..]
            } else {
                &snapshot[snapshot.len() - tail_len..]
            };
            if has_speech(tail, threshold) {
                speech_started = true;
                last_voice = Instant::now();
            }
            if speech_started && last_voice.elapsed() >= silence_limit {
                break;
            }
            if started.elapsed() >= Duration::from_secs(20) {
                break;
            }
            if partial_task.is_none()
                && speech_started
                && partials_enabled
                && last_partial.elapsed() >= PARTIAL_INTERVAL
                && snapshot.len() > SAMPLE_RATE as usize / 2
            {
                let window_start = snapshot
                    .len()
                    .saturating_sub(SAMPLE_RATE as usize * 12);
                let slice = &snapshot[window_start..];
                let trimmed = trim_silence(slice, (threshold * 0.25).clamp(0.001, 0.05), 120);
                last_partial = Instant::now();
                if trimmed.len() > SAMPLE_RATE as usize / 2 {
                    let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
                    let engine_for_partial = engine.clone();
                    partial_task = Some(tokio::spawn(async move {
                        engine_for_partial
                            .transcribe_partial(&wav)
                            .await
                            .map(|transcript| transcript.text)
                            .map_err(|error| error.to_string())
                    }));
                }
            }
        }

        if let Some(task) = partial_task.take() {
            task.abort();
        }
        if exiting {
            if let Some(live) = live_stream.take() {
                live.abort();
            }
            drop(recorder);
            return;
        }
        if muted_now {
            if let Some(live) = live_stream.take() {
                live.abort();
            }
            drop(recorder);
            continue;
        }
        let samples = match recorder.stop() {
            Ok(samples) => samples,
            Err(error) => {
                if let Some(live) = live_stream.take() {
                    live.abort();
                }
                if !reported_error {
                    reported_error = true;
                    let _ = events.send(FollowUpEvent::Error(format!("recording error: {error}")));
                }
                continue;
            }
        };
        if !speech_started || samples.len() < SAMPLE_RATE as usize / 4 {
            if let Some(live) = live_stream.take() {
                live.abort();
            }
            continue;
        }
        let trimmed = trim_silence(&samples, (threshold * 0.25).clamp(0.001, 0.05), 150);
        let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
        let result: Result<String, String> = if let Some(live) = live_stream.take() {
            live.finish()
                .await
                .map(|transcript| transcript.text)
                .map_err(|error| error.to_string())
        } else {
            engine
                .transcribe(&wav)
                .await
                .map(|transcript| transcript.text)
                .map_err(|error| error.to_string())
        };
        match result {
            Ok(text) => {
                let text = text.trim().to_string();
                if !text.is_empty() {
                    let _ = events.send(FollowUpEvent::Final(text));
                }
            }
            Err(error) => {
                if !reported_error {
                    reported_error = true;
                    let _ =
                        events.send(FollowUpEvent::Error(format!("transcription error: {error}")));
                }
            }
        }
    }
}

fn scheduled_client_config(brain_url: &str, config: &PilotConfig) -> ClientConfig {
    let active_mode = if config.autonomy.level == 0 {
        Mode::DryRun
    } else {
        Mode::Drive
    };
    let mut client_cfg = ClientConfig::new(brain_url, Platform::Windows, active_mode);
    client_cfg.language = Some(if config.brain.language.trim().is_empty() {
        "cs".to_string()
    } else {
        config.brain.language.clone()
    });
    client_cfg.autonomy = Some(AutonomySettings {
        level: config.autonomy.level,
        allow_passwords: config.autonomy.allow_passwords,
        allow_payments: config.autonomy.allow_payments,
        allow_terminal: config.autonomy.allow_terminal,
        allow_send_without_confirm: config.autonomy.allow_send_without_confirm,
    });
    client_cfg.app_notes = config
        .autonomy
        .per_app_notes
        .iter()
        .map(|note| AppNoteEntry {
            app: note.app.clone(),
            note: note.note.clone(),
        })
        .collect();
    client_cfg.active_app = pilot_windows::foreground_app_name();
    client_cfg.capture_screens = config.brain.vision;
    client_cfg.monitor_mode = if config
        .general
        .monitor_mode
        .eq_ignore_ascii_case("primary")
    {
        MonitorMode::Primary
    } else {
        MonitorMode::Active
    };
    client_cfg.run_timeout = Duration::from_secs(120);
    client_cfg
}

/// Runs one due automation as a normal Pilot task (no microphone), shows the
/// overlay, lets the user stop it with the overlay Stop button / Esc Esc, and
/// records the outcome back into the automation database.
#[allow(clippy::too_many_arguments)]
async fn run_scheduled_automation(
    app: &AppHandle,
    config: &PilotConfig,
    brain_handle: &BrainHandle,
    client_session: &mut Option<ClientSession>,
    listening_overlay: &Option<ListeningOverlay>,
    overlay_actions: &mut Option<tokio::sync::mpsc::UnboundedReceiver<ListeningAction>>,
    control_frame: &Option<Arc<ControlFrame>>,
    confirm_bar: &Option<Arc<ConfirmBar>>,
    overlays: &OverlayController,
    stop_watcher: &Option<StopWatcher>,
    automation: &pilot_brain::automations::Automation,
) -> AutomationRunOutcome {
    let active_mode = if config.autonomy.level == 0 {
        Mode::DryRun
    } else {
        Mode::Drive
    };
    let client_cfg = scheduled_client_config(&brain_handle.url(), config);
    let trace = TraceGuard::start(
        app,
        &format!("[automatizace #{}] {}", automation.id, automation.instruction),
        serde_json::json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "automation_id": automation.id,
            "automation_schedule": pilot_brain::automations::schedule_label(automation),
            "provider": &brain_handle.provider,
            "brain_url": brain_handle.url(),
            "mode": format!("{active_mode:?}"),
            "autonomy_level": config.autonomy.level,
            "language": &client_cfg.language,
            "active_app": &client_cfg.active_app,
            "vision": client_cfg.capture_screens,
            "monitor_mode": client_cfg.monitor_mode.as_str(),
            "debug": {
                "enabled": config.debug.enabled,
                "save_screenshots": config.debug.save_screenshots,
            },
        }),
    );
    let mut executor = match WindowsExecutor::new(active_mode, None) {
        Ok(executor) => executor,
        Err(error) => {
            trace.finish("error", &format!("Executor error: {error}"));
            record_automation_result(app, automation.id, "failed", &format!("Executor error: {error}"));
            if let Some(overlay) = listening_overlay {
                overlay.hide();
            }
            return AutomationRunOutcome::Finished;
        }
    };
    let mut presenter = RuntimePresenter {
        app: app.clone(),
        overlays: overlays.clone(),
        tracer: app.state::<AppState>().tracer(),
        answer_shown: false,
    };
    let confirmer = GuiConfirmer {
        bar: confirm_bar.clone(),
        choice_panel: overlays.choice_panel.clone(),
        control_frame: control_frame.clone(),
        timeout: Duration::from_secs(config.brain.confirm_timeout_secs.clamp(5, 300)),
    };
    if client_session.is_none() {
        match ClientSession::connect(&client_cfg, &mut executor, &mut presenter, &confirmer).await {
            Ok(session) => *client_session = Some(session),
            Err(error) => {
                trace.finish("error", &format!("Brain connection error: {error}"));
                let message = format!("Brain connection error: {error}");
                presenter.speech(&format!("Error: {error}"), SpeechKind::Info);
                record_automation_result(app, automation.id, "failed", &message);
                if let Some(overlay) = listening_overlay {
                    overlay.hide();
                }
                drop(presenter);
                return AutomationRunOutcome::Finished;
            }
        }
    }
    if config.appearance.control_frame && active_mode != Mode::DryRun {
        if let Some(frame) = control_frame {
            frame.show(ControlFrameState::Acting);
        }
    }
    if let Some(watcher) = stop_watcher {
        watcher.reset();
    }
    if config.appearance.listening_animation {
        if let Some(overlay) = listening_overlay {
            overlay.set_muted(app.state::<AppState>().is_muted());
            overlay.set_partial("");
            overlay.show_thinking();
        }
    }
    state::append_audit(&format!(
        "[automation] start #{} ({}): {}",
        automation.id,
        pilot_brain::automations::schedule_label(automation),
        automation.instruction
    ));

    enum AutoFinished {
        Stopped,
        Paused,
        Outcome(Result<TaskOutcome, pilot_client::ClientError>),
    }
    let started_listening = app.state::<AppState>().is_listening();
    let finished = if let Some(session) = client_session.as_mut() {
        let mut task = Box::pin(session.run_text_with_followups(
            &automation.instruction,
            &client_cfg,
            &mut executor,
            &mut presenter,
            &confirmer,
            None,
        ));
        loop {
            tokio::select! {
                result = &mut task => break AutoFinished::Outcome(result),
                _ = tokio::time::sleep(Duration::from_millis(80)) => {
                    let mut stop_now = stop_watcher
                        .as_ref()
                        .is_some_and(|watcher| watcher.stop_requested());
                    let mut pause_now = false;
                    {
                        let state = app.state::<AppState>();
                        if state.is_exiting()
                            || state.stt_test_requested()
                            || state.overlay_editor_active()
                        {
                            stop_now = true;
                        } else if started_listening && !state.is_listening() {
                            // Paused from the tray while the automation ran.
                            pause_now = true;
                        }
                    }
                    if let Some(receiver) = overlay_actions.as_mut() {
                        while let Ok(action) = receiver.try_recv() {
                            match action {
                                // Stop is disabled while working; ignore it.
                                ListeningAction::Stop => {}
                                ListeningAction::TogglePause => {
                                    pause_now = true;
                                }
                                ListeningAction::ToggleMute => {
                                    let muted = app.state::<AppState>().toggle_muted();
                                    if let Some(overlay) = listening_overlay {
                                        overlay.set_muted(muted);
                                    }
                                }
                            }
                        }
                    }
                    if stop_now {
                        break AutoFinished::Stopped;
                    }
                    if pause_now {
                        break AutoFinished::Paused;
                    }
                }
            }
        }
    } else {
        AutoFinished::Stopped
    };

    let (status, summary) = match finished {
        AutoFinished::Stopped => {
            trace.finish("stopped", "Stopped");
            *client_session = None;
            if let Some(bar) = confirm_bar {
                bar.cancel();
            }
            executor.release_all();
            presenter.speech("Stopped", SpeechKind::Info);
            ("cancelled".to_string(), format!("Automatizace #{} zastavena.", automation.id))
        }
        AutoFinished::Paused => {
            trace.finish("paused", "Paused");
            *client_session = None;
            if let Some(bar) = confirm_bar {
                bar.cancel();
            }
            executor.release_all();
            if let Some(frame) = control_frame {
                frame.hide();
            }
            let summary = format!("Automatizace #{} pozastavena.", automation.id);
            record_automation_result(app, automation.id, "paused", &summary);
            drop(presenter);
            return AutomationRunOutcome::Paused(PausedWork {
                label: format!("Automatizace #{}: {}", automation.id, automation.instruction),
                resume_text: resume_prompt(&automation.instruction),
            });
        }
        AutoFinished::Outcome(Ok(outcome)) => {
            let status_label = format!("{:?}", outcome.status).to_lowercase();
            trace.finish(&status_label, &outcome.summary);
            if outcome.status == TaskStatus::Cancelled {
                *client_session = None;
                presenter.speech("Stopped", SpeechKind::Info);
            }
            let status = match outcome.status {
                TaskStatus::Done => "ok",
                TaskStatus::Cancelled => "cancelled",
                TaskStatus::Failed => "failed",
                _ => "ok",
            }
            .to_string();
            (status, outcome.summary)
        }
        AutoFinished::Outcome(Err(error)) => {
            trace.finish("error", &error.to_string());
            *client_session = None;
            presenter.speech(&format!("Error: {error}"), SpeechKind::Info);
            ("failed".to_string(), format!("Error: {error}"))
        }
    };
    if let Some(frame) = control_frame {
        frame.hide();
    }
    if let Some(bar) = confirm_bar {
        bar.cancel();
    }
    if let Some(overlay) = listening_overlay {
        overlay.hide();
    }
    record_automation_result(app, automation.id, &status, &summary);
    drop(presenter);
    AutomationRunOutcome::Finished
}

enum AutomationRunOutcome {
    Finished,
    Paused(PausedWork),
}

fn record_automation_result(app: &AppHandle, id: u32, status: &str, summary: &str) {
    let path = pilot_brain::automations::default_automations_path();
    if let Ok(mut store) = pilot_brain::automations::AutomationStore::load_strict(&path) {
        match store.mark_run(id, pilot_brain::automations::now_epoch(), status, summary) {
            Ok(updated) => state::append_audit(&format!(
                "[automation] #{} done status={} next_run_at={} summary={}",
                updated.id, status, updated.next_run_at, summary
            )),
            Err(error) => state::append_audit(&format!(
                "[automation] #{id} result could not be saved: {error}"
            )),
        }
    }
    let _ = app;
}

/// Execute early instant commands triggered from a partial transcript. Only
/// conservative `open` and `overlay` lines are emitted by
/// `early_instant_commands`; everything else still awaits the final text.
fn execute_early_lines(
    app: &AppHandle,
    config: &PilotConfig,
    overlays: &OverlayController,
    lines: &[String],
) {
    let active_mode = if config.autonomy.level == 0 {
        Mode::DryRun
    } else {
        Mode::Drive
    };
    let mut executor = match WindowsExecutor::new(active_mode, None) {
        Ok(executor) => Some(executor),
        Err(error) => {
            state::append_audit(&format!("[early] executor unavailable: {error}"));
            None
        }
    };
    for line in lines {
        let parsed = match pilot_lines::parse_line(line) {
            Ok(command) => command,
            Err(error) => {
                state::append_audit(&format!("[early] bad command {line}: {error}"));
                continue;
            }
        };
        match &parsed {
            PilotCommand::Overlay { .. } => match overlays.apply(&parsed) {
                Ok(outcome) => state::append_audit(&format!("[early] {line} -> {outcome}")),
                Err(error) => state::append_audit(&format!("[early] {line} failed: {error}")),
            },
            PilotCommand::Open { .. } => {
                if let Some(executor) = executor.as_mut() {
                    match executor.execute(&parsed, line) {
                        Ok(outcome) => {
                            state::append_audit(&format!("[early] {line} -> {outcome}"));
                        }
                        Err(error) => {
                            state::append_audit(&format!("[early] {line} failed: {error}"));
                        }
                    }
                }
            }
            _ => {
                state::append_audit(&format!("[early] ignoring non-open command {line}"));
            }
        }
    }
    if let Some(executor) = executor.as_mut() {
        executor.release_all();
    }
    let _ = app;
}

fn maybe_early_instant(
    app: &AppHandle,
    config: &PilotConfig,
    overlays: &OverlayController,
    partial: &str,
    already: &mut Vec<String>,
) {
    let Some(lines) = pilot_core::instant::early_instant_commands(partial) else {
        return;
    };
    let fresh: Vec<String> = lines
        .into_iter()
        .filter(|line| !already.contains(line))
        .collect();
    if fresh.is_empty() {
        return;
    }
    for line in &fresh {
        already.push(line.clone());
    }
    app.state::<AppState>().tracer().event(
        "early_instant",
        serde_json::json!({
            "partial": partial,
            "lines": &fresh,
        }),
    );
    execute_early_lines(app, config, overlays, &fresh);
}

async fn voice_loop(app: AppHandle) {
    pilot_windows::ensure_dpi_awareness();
    let listening_overlay = ListeningOverlay::spawn().ok();
    let task_panel = TaskPanel::spawn().ok();
    let answer_panel = AnswerPanel::spawn().ok().map(Arc::new);
    let choice_panel = ChoicePanel::spawn().ok().map(Arc::new);
    let mut overlay_actions = listening_overlay
        .as_ref()
        .and_then(|overlay| overlay.take_action_receiver());
    let mut paused_overlay = false;
    let mut paused_work: Option<PausedWork> = None;
    let mut pending_resume: Option<PausedWork> = None;
    // Set by the paused overlay's Stop: the voice runtime stays completely off
    // (listening, overlay and scheduled automations) until restarted from the
    // tray ("Resume Listening").
    let mut stopped = false;
    let control_frame = ControlFrame::spawn().ok().map(Arc::new);
    let confirm_bar = ConfirmBar::spawn().ok().map(Arc::new);
    let chip = Chip::spawn().ok().map(Arc::new);
    let overlays = OverlayController {
        app: app.clone(),
        chip: chip.clone(),
        answer: answer_panel.clone(),
        confirm_bar: confirm_bar.clone(),
        choice_panel: choice_panel.clone(),
        control_frame: control_frame.clone(),
    };
    let stop_watcher = StopWatcher::start().ok();
    if let Some(overlay) = &listening_overlay {
        overlay.set_muted(app.state::<AppState>().is_muted());
    }

    let mut engine: Option<SttEngine> = None;
    let mut engine_key = String::new();
    let mut engine_retry_after = Instant::now();
    let mut brain: Option<BrainHandle> = None;
    let mut brain_key = String::new();
    let mut brain_retry_after = Instant::now();
    let mut client_session: Option<ClientSession> = None;
    let mut mcp_runtime: Option<McpRuntime> = None;
    let mut observed_generation: u64;
    let mut keys_generation: u64 = u64::MAX;
    let mut next_engine_key = String::new();
    let mut next_brain_key = String::new();
    let (overlay_drag_tx, mut overlay_drag_rx) =
        tokio::sync::mpsc::unbounded_channel::<OverlayDrag>();
    let mut last_overlay_appearance: Option<AppearanceConfig> = None;
    let mut next_automation_check = Instant::now();
    let mut last_mcp_sync = Instant::now() - Duration::from_secs(60);

    // Arm the voice loop on startup only after consent was given (both
    // hands-free and push-to-talk; PTT waits for its hotkey in the active branch).
    {
        let state = app.state::<AppState>();
        let initial = state.config();
        if initial.general.consent_given && !state.is_listening() {
            let snapshot = state.apply_listening(true);
            crate::tray::update_tray_toggle(&app, true);
            state::emit_status(&app, &snapshot);
        }
    }

    'outer: loop {
        let (generation, config) = {
            let state = app.state::<AppState>();
            (state.generation(), state.config())
        };
        observed_generation = generation;
        let active = {
            let state = app.state::<AppState>();
            state.is_listening() && !state.is_exiting()
        };
        if active {
            // Restarted from the tray or resumed from the paused overlay:
            // clear any stale stopped/paused-listening state. `pending_resume`
            // (a paused task replayed with Play) is deliberately preserved.
            stopped = false;
            if paused_overlay {
                paused_overlay = false;
                paused_work = None;
                hide_task_panel(&task_panel);
            }
        }

        // Overlay appearance settings (applied whenever appearance changes).
        if last_overlay_appearance.as_ref() != Some(&config.appearance) {
            apply_overlay_appearance(
                &chip,
                &answer_panel,
                &listening_overlay,
                &confirm_bar,
                &choice_panel,
                &control_frame,
                &config.appearance,
            );
            last_overlay_appearance = Some(config.appearance.clone());
        }

        // --- Consent gate: nothing leaves the machine before consent ---------
        if !config.general.consent_given {
            {
                let state = app.state::<AppState>();
                if state.overlay_editor_active() {
                    state.set_overlay_editor(false);
                }
                if state.stt_test_requested() {
                    let snapshot = state.finish_stt_test(|s| {
                        s.state = "cancelled".to_string();
                        s.reason = "consent".to_string();
                        s.detail.clear();
                    });
                    state::emit_stt_test(&app, &snapshot);
                }
            }
            if let Some(receiver) = overlay_actions.as_mut() {
                while receiver.try_recv().is_ok() {}
            }
            paused_overlay = false;
            paused_work = None;
            hide_task_panel(&task_panel);
            if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            if let Some(frame) = &control_frame {
                frame.hide();
            }
            if let Some(bar) = &confirm_bar {
                bar.cancel();
            }
            let snapshot = {
                let state = app.state::<AppState>();
                let was_listening = state.is_listening();
                if was_listening {
                    let snapshot = state.apply_listening(false);
                    crate::tray::update_tray_toggle(&app, false);
                    state::emit_toggle_listening(&app, false);
                    snapshot
                } else if state.status().detail != "Consent required — open Pilot Settings" {
                    if state.status().status == "idle" {
                        state.transition("idle", "Consent required — open Pilot Settings")
                    } else {
                        state.apply_listening(false)
                    }
                } else {
                    state.status()
                }
            };
            state::emit_status(&app, &snapshot);
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }

        if keys_generation != generation {
            let (ek, bk) = runtime_keys(&app, &config);
            next_engine_key = ek;
            next_brain_key = bk;
            keys_generation = generation;
        }

        let test_requested = app.state::<AppState>().stt_test_requested();
        let editor_active = app.state::<AppState>().overlay_editor_active();
        let background_busy = test_requested || editor_active;

        // --- Embedded brain (starts even while listening is paused) ----------
        // Skipped while a live STT test or overlay editor owns the overlays.
        if !background_busy && brain_key != next_brain_key {
            if let Some(mut old) = brain.take() {
                old.shutdown();
            }
            client_session = None;
            if let Some(mut runtime) = mcp_runtime.take() {
                if let Some(shutdown) = runtime.shutdown.take() {
                    let _ = shutdown.send(());
                }
                runtime.handle.abort();
            }
            brain_retry_after = Instant::now();
        }
        if !background_busy && brain.is_none() && Instant::now() >= brain_retry_after {
            match start_embedded_brain(&app, &config).await {
                Ok(handle) => {
                    let resolved_provider = handle.provider.clone();
                    brain = Some(handle);
                    brain_key = next_brain_key.clone();
                    brain_retry_after = Instant::now();
                    let snapshot = {
                        let state = app.state::<AppState>();
                        state.set_provider(&resolved_provider)
                    };
                    state::emit_status(&app, &snapshot);
                }
                Err(error) => {
                    brain_key = next_brain_key.clone();
                    brain_retry_after = Instant::now() + Duration::from_secs(2);
                    let snapshot = {
                        let state = app.state::<AppState>();
                        if active {
                            state.transition(STATUS_LISTENING, format!("Brain error: {error}"))
                        } else {
                            state.transition("idle", format!("Brain error: {error}"))
                        }
                    };
                    state::emit_status(&app, &snapshot);
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
            }
        }
        if !background_busy {
            let Some(brain_handle) = brain.as_ref() else {
                tokio::time::sleep(Duration::from_millis(150)).await;
                continue;
            };
            // --- Authenticated HTTP MCP server (enabled + token saved) --------
            ensure_mcp_runtime(&app, &config, &brain_handle.url(), &mut mcp_runtime);

            // --- Re-register one-click app-integration MCP servers ------------
            if !config.mcp.installed.is_empty()
                && last_mcp_sync.elapsed() >= Duration::from_secs(15)
            {
                last_mcp_sync = Instant::now();
                crate::mcp_registry::sync_installed(&app, &config).await;
            }

            // --- Scheduled / recurring automations ----------------------------
            // Stop switches Pilot fully off, so due automations wait until the
            // user restarts it from the tray.
            if !stopped && Instant::now() >= next_automation_check {
                next_automation_check = Instant::now() + Duration::from_secs(1);
                let path = pilot_brain::automations::default_automations_path();
                let now = pilot_brain::automations::now_epoch();
                if let Some(automation) =
                    pilot_brain::automations::next_due_automation(&path, now)
                {
                    // Keep the paused-task card out of the way while the
                    // automation uses the confirmation bar / listening pill.
                    hide_task_panel(&task_panel);
                    let outcome = run_scheduled_automation(
                        &app,
                        &config,
                        brain_handle,
                        &mut client_session,
                        &listening_overlay,
                        &mut overlay_actions,
                        &control_frame,
                        &confirm_bar,
                        &overlays,
                        &stop_watcher,
                        &automation,
                    )
                    .await;
                    match outcome {
                        AutomationRunOutcome::Paused(work) => {
                            set_listening_external(&app, false);
                            paused_overlay = true;
                            paused_work = Some(work.clone());
                            show_paused_overlay(&app, &listening_overlay, &task_panel, Some(&work));
                        }
                        AutomationRunOutcome::Finished => {
                            // An automation may have run while the user had a
                            // task (or plain listening) paused; restore that
                            // paused overlay when it finishes.
                            if paused_overlay && !app.state::<AppState>().is_listening() {
                                let work = paused_work.clone();
                                show_paused_overlay(&app, &listening_overlay, &task_panel, work.as_ref());
                            }
                        }
                    }
                    next_automation_check = Instant::now();
                    continue 'outer;
                }
            }
        }

        // --- Settings → Appearance live overlay editor -------------------------
        if editor_active {
            {
                let state = app.state::<AppState>();
                if state.stt_test_requested() {
                    let snapshot = state.finish_stt_test(|s| {
                        s.state = "cancelled".to_string();
                        s.reason = "cancelled".to_string();
                        s.detail.clear();
                    });
                    state::emit_stt_test(&app, &snapshot);
                }
            }
            if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            if let Some(frame) = &control_frame {
                frame.hide();
            }
            if let Some(bar) = &confirm_bar {
                bar.cancel();
            }
            if let Some(handle) = &chip {
                handle.hide();
            }
            if let Some(panel) = &answer_panel {
                panel.hide();
            }
            if let Some(panel) = &choice_panel {
                panel.cancel_current();
            }
            hide_task_panel(&task_panel);
            run_overlay_editor(
                &app,
                &config,
                &listening_overlay,
                &control_frame,
                &confirm_bar,
                &chip,
                &answer_panel,
                &choice_panel,
                &overlay_drag_tx,
                &mut overlay_drag_rx,
            )
            .await;
            if paused_overlay {
                let work = paused_work.clone();
                show_paused_overlay(&app, &listening_overlay, &task_panel, work.as_ref());
            }
            last_overlay_appearance = None;
            continue 'outer;
        }

        if !active && !test_requested {
            // Controls on the paused overlay stay alive even when we are not
            // listening: Play resumes the paused task (or listening when there
            // is none), Stop turns Pilot fully off until restarted from the
            // tray, Mute keeps toggling the microphone.
            let mut resume_work: Option<PausedWork> = None;
            if let Some(receiver) = overlay_actions.as_mut() {
                while let Ok(action) = receiver.try_recv() {
                    match action {
                        ListeningAction::TogglePause if !stopped => {
                            if let Some(work) = paused_work.take() {
                                resume_work = Some(work);
                            } else {
                                set_listening_external(&app, true);
                                paused_overlay = false;
                                hide_task_panel(&task_panel);
                                if let Some(overlay) = &listening_overlay {
                                    overlay.hide();
                                }
                            }
                        }
                        ListeningAction::Stop
                            if !stopped
                                && stop_behavior(OverlayPhase::Paused)
                                    == StopBehavior::TurnOffFromPaused =>
                        {
                            stopped = true;
                            paused_overlay = false;
                            paused_work = None;
                            pending_resume = None;
                            turn_pilot_off(
                                &app,
                                &listening_overlay,
                                &task_panel,
                                &control_frame,
                                &confirm_bar,
                            );
                        }
                        ListeningAction::ToggleMute => {
                            let muted = app.state::<AppState>().toggle_muted();
                            if let Some(overlay) = &listening_overlay {
                                overlay.set_muted(muted);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let Some(work) = resume_work {
                set_listening_external(&app, true);
                paused_overlay = false;
                pending_resume = Some(work);
                hide_task_panel(&task_panel);
                if let Some(overlay) = &listening_overlay {
                    overlay.hide();
                }
                continue 'outer;
            }
            if !paused_overlay {
                if let Some(overlay) = &listening_overlay {
                    overlay.hide();
                }
            }
            if let Some(frame) = &control_frame {
                frame.hide();
            }
            tokio::time::sleep(Duration::from_millis(140)).await;
            continue;
        }
        if !test_requested {
            paused_overlay = false;
        }

        // --- STT engine (rebuilt only when voice settings/secrets change) ----
        if engine.is_none()
            && engine_key == next_engine_key
            && Instant::now() < engine_retry_after
            && !test_requested
        {
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }
        if engine_key != next_engine_key || engine.is_none() {
            engine = None;
            if !test_requested {
                set_listening_detail(&app, "Starting speech engine…");
            }
            let build_app = app.clone();
            let build_config = config.clone();
            let build_result = tokio::task::spawn_blocking(move || {
                build_engine(&build_app, &build_config)
            })
            .await;
            match build_result {
                Ok(Ok(built)) => {
                    let describe = built.describe();
                    engine = Some(built);
                    engine_key = next_engine_key.clone();
                    engine_retry_after = Instant::now();
                    if !test_requested {
                        set_listening_detail(&app, format!("Listening · {describe}"));
                    }
                }
                Ok(Err(error)) => {
                    engine_key = next_engine_key.clone();
                    engine_retry_after = Instant::now() + Duration::from_secs(5);
                    if test_requested {
                        stt_test_finish(&app, |s| {
                            s.state = "error".to_string();
                            s.reason.clear();
                            s.detail = format!("Speech recognition error: {error}");
                        });
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue 'outer;
                    }
                    set_listening_detail(&app, format!("Speech recognition error: {error}"));
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
                Err(join_error) => {
                    engine_key = next_engine_key.clone();
                    engine_retry_after = Instant::now() + Duration::from_secs(5);
                    if test_requested {
                        stt_test_finish(&app, |s| {
                            s.state = "error".to_string();
                            s.reason.clear();
                            s.detail =
                                format!("Speech recognition error: builder failed ({join_error})");
                        });
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue 'outer;
                    }
                    set_listening_detail(
                        &app,
                        format!("Speech recognition error: builder failed ({join_error})"),
                    );
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
            }
        }
        let Some(engine_ref) = engine.as_ref() else {
            continue;
        };

        // --- Settings → Voice live test (no brain, no actions) ----------------
        if test_requested {
            if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            if let Some(frame) = &control_frame {
                frame.hide();
            }
            hide_task_panel(&task_panel);
            run_stt_test(&app, &config, engine_ref, active).await;
            if paused_overlay {
                let work = paused_work.clone();
                show_paused_overlay(&app, &listening_overlay, &task_panel, work.as_ref());
            }
            continue 'outer;
        }

        // --- Resume the task paused from the overlay (Play) -------------------
        let resumed = pending_resume.take().map(|work| {
            transition(&app, STATUS_THINKING, format!("TY: {}", work.label));
            if config.appearance.listening_animation {
                if let Some(overlay) = &listening_overlay {
                    overlay.set_partial("");
                    overlay.show_thinking();
                }
            }
            (work.resume_text, work.label)
        });

        let mut resumed_label: Option<String> = None;
        let text = if let Some((resume_text, label)) = resumed {
            resumed_label = Some(label);
            resume_text
        } else {
        // --- Muted: keep the overlay (mic button) visible but do not capture --
        if app.state::<AppState>().is_muted() {
            paused_overlay = false;
            if config.appearance.listening_animation {
                if let Some(overlay) = &listening_overlay {
                    overlay.set_muted(true);
                    overlay.show_listening();
                    overlay.set_partial("Muted");
                }
            } else if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            transition(&app, STATUS_LISTENING, "Microphone muted");
            let mut last_auto_probe = Instant::now();
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let state = app.state::<AppState>();
                if state.is_exiting()
                    || !state.is_listening()
                    || state.stt_test_requested()
                    || state.overlay_editor_active()
                    || state.generation() != generation
                {
                    break;
                }
                if last_auto_probe.elapsed() >= Duration::from_secs(1) {
                    last_auto_probe = Instant::now();
                    let path = pilot_brain::automations::default_automations_path();
                    let now = pilot_brain::automations::now_epoch();
                    if pilot_brain::automations::next_due_automation(&path, now).is_some() {
                        next_automation_check = Instant::now();
                        break;
                    }
                }
                let mut pause_here = false;
                if let Some(receiver) = overlay_actions.as_mut() {
                    while let Ok(action) = receiver.try_recv() {
                        match action {
                            ListeningAction::ToggleMute => {
                                let muted = app.state::<AppState>().toggle_muted();
                                if let Some(overlay) = &listening_overlay {
                                    overlay.set_muted(muted);
                                    if !muted {
                                        overlay.set_partial("");
                                    }
                                }
                            }
                            ListeningAction::Stop
                                if stop_behavior(OverlayPhase::Listening)
                                    == StopBehavior::TurnOff =>
                            {
                                // Idle Stop turns Pilot fully off immediately;
                                // restart happens from the tray icon.
                                stopped = true;
                                paused_overlay = false;
                                paused_work = None;
                                pending_resume = None;
                                turn_pilot_off(
                                    &app,
                                    &listening_overlay,
                                    &task_panel,
                                    &control_frame,
                                    &confirm_bar,
                                );
                                pause_here = true;
                            }
                            _ => {}
                        }
                    }
                }
                if pause_here || !app.state::<AppState>().is_muted() {
                    break;
                }
            }
            if !paused_overlay {
                let state = app.state::<AppState>();
                if !stopped
                    && !state.is_listening()
                    && !state.is_exiting()
                    && !state.stt_test_requested()
                    && !state.overlay_editor_active()
                    && state.generation() == generation
                {
                    // Paused from the tray while muted.
                    show_paused_overlay(&app, &listening_overlay, &task_panel, None);
                    paused_overlay = true;
                }
            }
            continue 'outer;
        }
        paused_overlay = false;

        // --- Optional push-to-talk (toggle) when hands-free is off -----------
        let mut ptt: Option<(Hotkey, tokio::sync::mpsc::UnboundedReceiver<HotkeyEvent>)> = None;
        if !config.voice.hands_free {
            if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            let (hotkey, mut receiver) = match Hotkey::start(&config.voice.push_to_talk_key) {
                Ok(pair) => pair,
                Err(error) => {
                    set_listening_detail(&app, format!("Push-to-talk error: {error}"));
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            };
            let mut pressed = false;
            let mut last_auto_probe = Instant::now();
            while !pressed {
                tokio::select! {
                    event = receiver.recv() => {
                        if event.is_some() {
                            pressed = true;
                        } else {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(150)) => {
                        let state = app.state::<AppState>();
                        if !state.is_listening()
                            || state.generation() != generation
                            || state.stt_test_requested()
                            || state.overlay_editor_active()
                        {
                            break;
                        }
                        if last_auto_probe.elapsed() >= Duration::from_secs(1) {
                            last_auto_probe = Instant::now();
                            let path = pilot_brain::automations::default_automations_path();
                            let now = pilot_brain::automations::now_epoch();
                            if pilot_brain::automations::next_due_automation(&path, now).is_some() {
                                next_automation_check = Instant::now();
                                break;
                            }
                        }
                    }
                }
            }
            if !pressed {
                continue 'outer;
            }
            ptt = Some((hotkey, receiver));
        }

        // --- Record -----------------------------------------------------------
        let recorder = match MicRecorder::start() {
            Ok(recorder) => recorder,
            Err(error) => {
                set_listening_detail(&app, format!("Microphone error: {error}"));
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        if config.appearance.listening_animation {
            if let Some(overlay) = &listening_overlay {
                overlay.show_listening();
            }
        } else if let Some(overlay) = &listening_overlay {
            overlay.hide();
        }
        transition(
            &app,
            STATUS_LISTENING,
            format!("Listening · {}", engine_ref.describe()),
        );

        let threshold = config.voice.vad_threshold.clamp(0.001, 0.2);
        let silence_limit = Duration::from_millis(config.voice.silence_ms.clamp(200, 5000));
        let is_hands_free = config.voice.hands_free;
        let started = Instant::now();
        let mut speech_started = false;
        let mut last_voice = Instant::now();
        let mut last_partial = Instant::now() - PARTIAL_INTERVAL;
        let mut partial_task: Option<
            tokio::task::JoinHandle<Result<String, String>>,
        > = None;
        let mut manual_stop = false;
        let mut paused_via_overlay = false;
        // Early instant commands already executed from partial transcripts of
        // this utterance (deduplicated so growing partials don't repeat them).
        let mut early_executed: Vec<String> = Vec::new();
        // True live Deepgram session for cloud-stream: audio is streamed
        // while the user speaks and partial transcripts come back live.
        let mut live_stream: Option<DeepgramLive> = None;
        let mut live_sent_samples: usize = 0;
        let mut last_auto_probe = Instant::now();
        if engine_ref.kind() == EngineKind::CloudStream {
            let stream_cfg = cloud_stream_config(&app, &config);
            match DeepgramLive::connect(&stream_cfg).await {
                Ok(live) => live_stream = Some(live),
                Err(error) => {
                    state::append_audit(&format!(
                        "[stt] live Deepgram stream unavailable, using batch fallback: {error}"
                    ));
                }
            }
        }

        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            if partial_task.as_ref().is_some_and(|task| task.is_finished()) {
                if let Some(task) = partial_task.take() {
                    if let Ok(Ok(text)) = task.await {
                        let text = text.trim().to_string();
                        if !text.is_empty() {
                            if config.appearance.listening_animation {
                                if let Some(overlay) = &listening_overlay {
                                    overlay.set_partial(&text);
                                }
                            }
                            let _ = app.emit(
                                state::EVENT_TRANSCRIPT,
                                serde_json::json!({ "text": text, "final": false }),
                            );
                            maybe_early_instant(
                                &app,
                                &config,
                                &overlays,
                                &text,
                                &mut early_executed,
                            );
                        }
                    }
                }
            }
            let mut pause_requested = false;
            {
                let state = app.state::<AppState>();
                if state.is_exiting() {
                    manual_stop = true;
                }
                let current_generation = state.generation();
                if current_generation != observed_generation {
                    let current_config = state.config();
                    let (ek, bk) = runtime_keys(&app, &current_config);
                    observed_generation = current_generation;
                    // Only voice/brain changes interrupt an utterance; theme,
                    // language or autonomy edits are applied next turn.
                    if ek != engine_key || bk != brain_key {
                        manual_stop = true;
                    }
                }
                if state.stt_test_requested() || state.overlay_editor_active() {
                    manual_stop = true;
                } else if !state.is_listening() {
                    // Paused from the tray while listening.
                    pause_requested = true;
                }
            }
            if let Some((_, receiver)) = ptt.as_mut() {
                while let Ok(event) = receiver.try_recv() {
                    if matches!(event, HotkeyEvent::Pressed) {
                        manual_stop = true;
                    }
                }
            }
            if let Some(receiver) = overlay_actions.as_mut() {
                while let Ok(action) = receiver.try_recv() {
                    match action {
                        // Pause is disabled while idle/listening.
                        ListeningAction::TogglePause => {}
                        ListeningAction::Stop
                            if stop_behavior(OverlayPhase::Listening)
                                == StopBehavior::TurnOff =>
                        {
                            // Idle Stop turns Pilot fully off immediately;
                            // restart happens from the tray icon.
                            stopped = true;
                            paused_overlay = false;
                            paused_work = None;
                            pending_resume = None;
                            turn_pilot_off(
                                &app,
                                &listening_overlay,
                                &task_panel,
                                &control_frame,
                                &confirm_bar,
                            );
                            manual_stop = true;
                        }
                        // Stop is never ignored in idle/listening; the guarded
                        // arm above always matches. Keep this for exhaustiveness.
                        ListeningAction::Stop => {}
                        ListeningAction::ToggleMute => {
                            let muted = app.state::<AppState>().toggle_muted();
                            if let Some(overlay) = &listening_overlay {
                                overlay.set_muted(muted);
                                if muted {
                                    overlay.set_partial("");
                                }
                            }
                            if muted {
                                // Discard the current recording; outer loop waits muted.
                                manual_stop = true;
                            }
                        }
                    }
                }
            }
            if pause_requested && !paused_via_overlay && !manual_stop {
                set_listening_external(&app, false);
                show_paused_overlay(&app, &listening_overlay, &task_panel, None);
                paused_overlay = true;
                paused_via_overlay = true;
                manual_stop = true;
            }
            if manual_stop {
                break;
            }

            // Scheduled automations must not wait behind a 32 s silent listen
            // loop; when nobody is speaking, wake the outer loop to run them.
            if !speech_started && last_auto_probe.elapsed() >= Duration::from_secs(1) {
                last_auto_probe = Instant::now();
                let path = pilot_brain::automations::default_automations_path();
                let now = pilot_brain::automations::now_epoch();
                if pilot_brain::automations::next_due_automation(&path, now).is_some() {
                    next_automation_check = Instant::now();
                    manual_stop = true;
                    break;
                }
            }

            let snapshot = recorder.snapshot();
            if let Some(live) = live_stream.as_mut() {
                if snapshot.len() > live_sent_samples {
                    let _ = live.send_samples(&snapshot[live_sent_samples..]);
                    live_sent_samples = snapshot.len();
                }
                while let Some(event) = live.try_recv() {
                    match event {
                        LiveEvent::Partial { text, .. } => {
                            let text = text.trim().to_string();
                            if !text.is_empty() {
                                if config.appearance.listening_animation {
                                    if let Some(overlay) = &listening_overlay {
                                        overlay.set_partial(&text);
                                    }
                                }
                                let _ = app.emit(
                                    state::EVENT_TRANSCRIPT,
                                    serde_json::json!({ "text": text, "final": false }),
                                );
                                maybe_early_instant(
                                    &app,
                                    &config,
                                    &overlays,
                                    &text,
                                    &mut early_executed,
                                );
                            }
                        }
                        LiveEvent::Final { text } => {
                            let text = text.trim().to_string();
                            if !text.is_empty() {
                                let _ = app.emit(
                                    state::EVENT_TRANSCRIPT,
                                    serde_json::json!({ "text": text, "final": false }),
                                );
                            }
                        }
                        LiveEvent::Error { message } => {
                            state::append_audit(&format!("[stt] Deepgram stream: {message}"));
                        }
                    }
                }
            }
            let tail_len = (SAMPLE_RATE as usize * 700 / 1000).min(snapshot.len());
            let tail = if tail_len == 0 {
                &[][..]
            } else {
                &snapshot[snapshot.len() - tail_len..]
            };
            if has_speech(tail, threshold) {
                speech_started = true;
                last_voice = Instant::now();
            }
            if is_hands_free && speech_started && last_voice.elapsed() >= silence_limit {
                break;
            }
            if started.elapsed() >= MAX_TURN {
                break;
            }

            // Live partial transcript while speaking (streaming UI). Run in a
            // background task so a slow CPU pass never delays VAD/Stop polling.
            if partial_task.is_none()
                && speech_started
                && config.voice.streaming_partials
                && engine_ref.supports_partials()
                && engine_ref.kind() != EngineKind::CloudStream
                && last_partial.elapsed() >= PARTIAL_INTERVAL
                && snapshot.len() > SAMPLE_RATE as usize / 2
            {
                let window_start = snapshot
                    .len()
                    .saturating_sub(SAMPLE_RATE as usize * 12);
                let slice = &snapshot[window_start..];
                let trimmed = trim_silence(slice, (threshold * 0.25).clamp(0.001, 0.05), 120);
                last_partial = Instant::now();
                if trimmed.len() > SAMPLE_RATE as usize / 2 {
                    let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
                    let engine_for_partial = engine_ref.clone();
                    partial_task = Some(tokio::spawn(async move {
                        engine_for_partial
                            .transcribe_partial(&wav)
                            .await
                            .map(|transcript| transcript.text)
                            .map_err(|error| error.to_string())
                    }));
                }
            }
        }
        if let Some(task) = partial_task.take() {
            task.abort();
        }

        let samples = match recorder.stop() {
            Ok(samples) => samples,
            Err(error) => {
                set_listening_detail(&app, format!("Recording error: {error}"));
                continue;
            }
        };
        drop(ptt);
        if manual_stop || !speech_started || samples.len() < SAMPLE_RATE as usize / 4 {
            if !paused_via_overlay {
                if let Some(overlay) = &listening_overlay {
                    overlay.hide();
                }
            }
            continue 'outer;
        }

        // --- Final transcription ---------------------------------------------
        if config.appearance.listening_animation {
            if let Some(overlay) = &listening_overlay {
                overlay.show_transcribing();
            }
        }
        transition(&app, STATUS_TRANSCRIBING, "Transcribing…");
        let trimmed = trim_silence(&samples, (threshold * 0.25).clamp(0.001, 0.05), 150);
        let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
        let transcribe_future = async {
            if let Some(live) = live_stream.take() {
                live.finish()
                    .await
                    .map(|transcript| transcript.text)
                    .map_err(|error| error.to_string())
            } else if engine_ref.kind() == EngineKind::CloudStream {
                transcribe_cloud_stream(&app, &config, &trimmed).await
            } else {
                engine_ref
                    .transcribe(&wav)
                    .await
                    .map(|transcript| transcript.text)
                    .map_err(|error| error.to_string())
            }
        };
        let mut transcribe_future = Box::pin(transcribe_future);
        let mut stop_transcribe = false;
        let mut pause_transcribe = false;
        let mut result: Option<Result<String, String>> = None;
        loop {
            tokio::select! {
                res = &mut transcribe_future => {
                    result = Some(res);
                    break;
                }
                _ = tokio::time::sleep(Duration::from_millis(80)) => {
                    {
                        let state = app.state::<AppState>();
                        if state.is_exiting()
                            || state.stt_test_requested()
                            || state.overlay_editor_active()
                        {
                            stop_transcribe = true;
                        } else if !state.is_listening() {
                            pause_transcribe = true;
                        }
                    }
                    if let Some(receiver) = overlay_actions.as_mut() {
                        while let Ok(action) = receiver.try_recv() {
                            match action {
                                ListeningAction::ToggleMute => {
                                    let muted = app.state::<AppState>().toggle_muted();
                                    if let Some(overlay) = &listening_overlay {
                                        overlay.set_muted(muted);
                                        if muted {
                                            overlay.set_partial("");
                                        }
                                    }
                                    app.state::<AppState>().tracer().event(
                                        "microphone_mute",
                                        serde_json::json!({ "muted": muted, "phase": "transcribing" }),
                                    );
                                }
                                // Stop is disabled while working.
                                ListeningAction::Stop => {}
                                ListeningAction::TogglePause => {
                                    pause_transcribe = true;
                                }
                            }
                        }
                    }
                    if stop_transcribe || pause_transcribe {
                        break;
                    }
                }
            }
        }
        drop(transcribe_future);
        if stop_transcribe {
            app.state::<AppState>().tracer().event(
                "task_stop",
                serde_json::json!({ "phase": "transcribing" }),
            );
            if config.appearance.listening_animation {
                if let Some(overlay) = &listening_overlay {
                    overlay.show_listening();
                }
            }
            continue 'outer;
        }
        if pause_transcribe {
            app.state::<AppState>().tracer().event(
                "task_pause",
                serde_json::json!({ "phase": "transcribing" }),
            );
            set_listening_external(&app, false);
            paused_overlay = true;
            paused_work = None;
            show_paused_overlay(&app, &listening_overlay, &task_panel, None);
            continue 'outer;
        }
        let text = match result.unwrap_or_else(|| Err("stopped".to_string())) {
            Ok(text) => text.trim().to_string(),
            Err(error) => {
                // A dead local worker must be rebuilt on the next cycle.
                engine = None;
                engine_key.clear();
                engine_retry_after = Instant::now() + Duration::from_secs(1);
                set_listening_detail(&app, format!("Transcription error: {error}"));
                if config.appearance.listening_animation {
                    if let Some(overlay) = &listening_overlay {
                        overlay.show_listening();
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue 'outer;
            }
        };
        text
        };
        if resumed_label.is_none() {
            if text.is_empty() {
                set_listening_detail(&app, "No speech recognized");
                continue 'outer;
            }
            let _ = app.emit(
                state::EVENT_TRANSCRIPT,
                serde_json::json!({ "text": text, "final": true }),
            );
            {
                let state = app.state::<AppState>();
                let _ = state.set_transcript(&text);
            }
            transition(&app, STATUS_THINKING, format!("TY: {text}"));
            if config.appearance.listening_animation {
                if let Some(overlay) = &listening_overlay {
                    // Do not leave the recognized instruction caption above the
                    // pill while the task runs; follow-ups will show their own text.
                    overlay.set_partial("");
                    overlay.show_thinking();
                }
            }
        }
        let task_label = resumed_label.unwrap_or_else(|| text.clone());

        // --- Run the task ------------------------------------------------------
        let Some(brain_handle) = brain.as_ref() else {
            continue;
        };
        let active_mode = if config.autonomy.level == 0 {
            Mode::DryRun
        } else {
            Mode::Drive
        };
        let mut client_cfg = ClientConfig::new(brain_handle.url(), Platform::Windows, active_mode);
        client_cfg.language = Some(if config.brain.language.trim().is_empty() {
            "cs".to_string()
        } else {
            config.brain.language.clone()
        });
        client_cfg.autonomy = Some(AutonomySettings {
            level: config.autonomy.level,
            allow_passwords: config.autonomy.allow_passwords,
            allow_payments: config.autonomy.allow_payments,
            allow_terminal: config.autonomy.allow_terminal,
            allow_send_without_confirm: config.autonomy.allow_send_without_confirm,
        });
        client_cfg.app_notes = config
            .autonomy
            .per_app_notes
            .iter()
            .map(|note| AppNoteEntry {
                app: note.app.clone(),
                note: note.note.clone(),
            })
            .collect();
        client_cfg.active_app = pilot_windows::foreground_app_name();
        client_cfg.capture_screens = config.brain.vision;
        client_cfg.monitor_mode = if config
            .general
            .monitor_mode
            .eq_ignore_ascii_case("primary")
        {
            MonitorMode::Primary
        } else {
            MonitorMode::Active
        };
        client_cfg.run_timeout = Duration::from_secs(120);

        let trace = TraceGuard::start(
            &app,
            &text,
            serde_json::json!({
                "app_version": env!("CARGO_PKG_VERSION"),
                "provider": &brain_handle.provider,
                "brain_url": brain_handle.url(),
                "mode": format!("{active_mode:?}"),
                "autonomy_level": config.autonomy.level,
                "language": &client_cfg.language,
                "active_app": &client_cfg.active_app,
                "app_notes": &client_cfg.app_notes,
                "vision": client_cfg.capture_screens,
                "monitor_mode": client_cfg.monitor_mode.as_str(),
                "stt_engine": engine_ref.describe(),
                "debug": {
                    "enabled": config.debug.enabled,
                    "save_screenshots": config.debug.save_screenshots,
                },
            }),
        );

        let mut executor = match WindowsExecutor::new(active_mode, None) {
            Ok(executor) => executor,
            Err(error) => {
                trace.finish("error", &format!("Executor error: {error}"));
                set_listening_detail(&app, format!("Executor error: {error}"));
                continue 'outer;
            }
        };
        let mut presenter = RuntimePresenter {
            app: app.clone(),
            overlays: overlays.clone(),
            tracer: app.state::<AppState>().tracer(),
            answer_shown: false,
        };
        let confirmer = GuiConfirmer {
            bar: confirm_bar.clone(),
            choice_panel: choice_panel.clone(),
            control_frame: control_frame.clone(),
            timeout: Duration::from_secs(config.brain.confirm_timeout_secs.clamp(5, 300)),
        };
        if client_session.is_none() {
            match ClientSession::connect(&client_cfg, &mut executor, &mut presenter, &confirmer).await
            {
                Ok(session) => client_session = Some(session),
                Err(error) => {
                    trace.finish("error", &format!("Brain connection error: {error}"));
                    let snapshot = {
                        let state = app.state::<AppState>();
                        state.set_detail(format!("Brain connection error: {error}"))
                    };
                    state::emit_status(&app, &snapshot);
                    presenter.speech(&format!("Error: {error}"), SpeechKind::Info);
                    continue 'outer;
                }
            }
        }
        if config.appearance.control_frame && active_mode != Mode::DryRun {
            if let Some(frame) = &control_frame {
                frame.show(ControlFrameState::Acting);
            }
        }
        if let Some(watcher) = &stop_watcher {
            watcher.reset();
        }

        // Keep listening (and transcribing) while the task runs so the user can
        // add information or interrupt with a new instruction; the brain
        // decides per utterance whether to incorporate it or switch goals.
        let (followup_tx, mut followup_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (voice_event_tx, mut voice_event_rx) =
            tokio::sync::mpsc::unbounded_channel::<FollowUpEvent>();
        let listener_handle = tokio::spawn(continuous_listener(
            app.clone(),
            config.clone(),
            engine_ref.clone(),
            voice_event_tx,
        ));
        let finished = {
            let Some(session) = client_session.as_mut() else {
                listener_handle.abort();
                let _ =
                    tokio::time::timeout(Duration::from_millis(500), listener_handle).await;
                continue 'outer;
            };
            let mut task = Box::pin(session.run_text_with_followups(
                &text,
                &client_cfg,
                &mut executor,
                &mut presenter,
                &confirmer,
                Some(&mut followup_rx),
            ));
            loop {
                tokio::select! {
                    result = &mut task => break TaskFinished::Outcome(result),
                    maybe_event = voice_event_rx.recv(), if !voice_event_rx.is_closed() => {
                        if let Some(event) = maybe_event {
                            match event {
                                FollowUpEvent::Partial(text) => {
                                    if let Some(overlay) = &listening_overlay {
                                        overlay.set_partial(&text);
                                    }
                                    let _ = app.emit(
                                        state::EVENT_TRANSCRIPT,
                                        serde_json::json!({ "text": text, "final": false }),
                                    );
                                }
                                FollowUpEvent::Final(text) => {
                                    if let Some(panel) =
                                        choice_panel.as_ref().filter(|panel| panel.is_active())
                                    {
                                        // A structured question is waiting: the
                                        // dictated answer resolves the card instead
                                        // of becoming a generic follow-up.
                                        if let Some(overlay) = &listening_overlay {
                                            overlay.set_partial("");
                                        }
                                        let _ = app.emit(
                                            state::EVENT_TRANSCRIPT,
                                            serde_json::json!({ "text": text, "final": true, "answer": true }),
                                        );
                                        app.state::<AppState>().tracer().event(
                                            "user_answer",
                                            serde_json::json!({ "text": text }),
                                        );
                                        panel.submit_answer(&text);
                                    } else {
                                        if let Some(overlay) = &listening_overlay {
                                            overlay.set_partial(&text);
                                        }
                                        let _ = app.emit(
                                            state::EVENT_TRANSCRIPT,
                                            serde_json::json!({ "text": text, "final": true, "followup": true }),
                                        );
                                        app.state::<AppState>().tracer().event(
                                            "user_followup",
                                            serde_json::json!({ "text": text }),
                                        );
                                        let _ = followup_tx.send(text);
                                    }
                                }
                                FollowUpEvent::Error(message) => {
                                    app.state::<AppState>().tracer().event(
                                        "followup_listener_error",
                                        serde_json::json!({ "message": message }),
                                    );
                                }
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(80)) => {
                        let mut stop_now = stop_watcher
                            .as_ref()
                            .is_some_and(|watcher| watcher.stop_requested());
                        let mut pause_now = false;
                        {
                            let state = app.state::<AppState>();
                            if state.is_exiting()
                                || state.stt_test_requested()
                                || state.overlay_editor_active()
                            {
                                stop_now = true;
                            } else if !state.is_listening() {
                                // Paused from the tray while the task ran.
                                pause_now = true;
                            }
                        }
                        if let Some(receiver) = overlay_actions.as_mut() {
                            while let Ok(action) = receiver.try_recv() {
                                match action {
                                    // Stop is disabled while working (pause first).
                                    ListeningAction::Stop
                                        if stop_behavior(OverlayPhase::Working)
                                            == StopBehavior::Ignored => {}
                                    ListeningAction::Stop => {}
                                    ListeningAction::TogglePause => {
                                        pause_now = true;
                                    }
                                    ListeningAction::ToggleMute => {
                                        let muted = app.state::<AppState>().toggle_muted();
                                        if let Some(overlay) = &listening_overlay {
                                            overlay.set_muted(muted);
                                            if muted {
                                                overlay.set_partial("Muted");
                                            } else {
                                                overlay.set_partial("");
                                            }
                                        }
                                        app.state::<AppState>().tracer().event(
                                            "microphone_mute",
                                            serde_json::json!({ "muted": muted, "phase": "task" }),
                                        );
                                    }
                                }
                            }
                        }
                        if stop_now {
                            break TaskFinished::Stopped;
                        }
                        if pause_now {
                            break TaskFinished::Paused;
                        }
                    }
                }
            }
        };
        // Stop listening before the next utterance opens the microphone again.
        listener_handle.abort();
        let _ = tokio::time::timeout(Duration::from_millis(500), listener_handle).await;

        match finished {
            TaskFinished::Stopped => {
                trace.finish("stopped", "Stopped");
                // Drop the session so the brain cancels the unfinished task on
                // disconnect; the next task starts a fresh session.
                client_session = None;
                if let Some(bar) = &confirm_bar {
                    bar.cancel();
                }
                executor.release_all();
                presenter.speech("Stopped", SpeechKind::Info);
            }
            TaskFinished::Paused => {
                trace.finish("paused", "Paused");
                // Drop the session so the brain cancels the unfinished task on
                // disconnect; Play resumes from scratch with a continuation
                // prompt that first inspects the current screen state.
                client_session = None;
                if let Some(bar) = &confirm_bar {
                    bar.cancel();
                }
                executor.release_all();
                if let Some(frame) = &control_frame {
                    frame.hide();
                }
                set_listening_external(&app, false);
                let work = PausedWork {
                    label: task_label.clone(),
                    resume_text: resume_prompt(&task_label),
                };
                paused_overlay = true;
                paused_work = Some(work.clone());
                show_paused_overlay(&app, &listening_overlay, &task_panel, Some(&work));
                drop(presenter);
                continue 'outer;
            }
            TaskFinished::Outcome(Ok(outcome)) => {
                let status_label = format!("{:?}", outcome.status).to_lowercase();
                trace.finish(&status_label, &outcome.summary);
                if outcome.status == TaskStatus::Cancelled {
                    client_session = None;
                    presenter.speech("Stopped", SpeechKind::Info);
                }
            }
            TaskFinished::Outcome(Err(error)) => {
                trace.finish("error", &error.to_string());
                client_session = None;
                let snapshot = {
                    let state = app.state::<AppState>();
                    state.set_detail(format!("Error: {error}"))
                };
                state::emit_status(&app, &snapshot);
                presenter.speech(&format!("Error: {error}"), SpeechKind::Info);
            }
        }
        if let Some(frame) = &control_frame {
            frame.hide();
        }
        if let Some(overlay) = &listening_overlay {
            overlay.hide();
        }
        drop(presenter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_hex_colors_parse_and_reject_invalid_values() {
        assert_eq!(parse_hex_color("#ffb020"), Some([255, 176, 32]));
        assert_eq!(parse_hex_color("6366F1"), Some([99, 102, 241]));
        assert_eq!(parse_hex_color(" #000000 "), Some([0, 0, 0]));
        assert_eq!(parse_hex_color(""), None);
        assert_eq!(parse_hex_color("#fff"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
        assert_eq!(parse_hex_color("red"), None);
    }

    #[test]
    fn stop_is_full_shutdown_in_idle_and_paused_and_ignored_while_working() {
        // Regression: idle Stop used to enter the paused overlay ("pause");
        // it must turn Pilot fully off immediately, exactly like paused Stop.
        assert_eq!(
            stop_behavior(OverlayPhase::Listening),
            StopBehavior::TurnOff
        );
        assert_eq!(
            stop_behavior(OverlayPhase::Paused),
            StopBehavior::TurnOffFromPaused
        );
        assert_eq!(stop_behavior(OverlayPhase::Working), StopBehavior::Ignored);
    }

    #[test]
    fn done_summary_does_not_replace_long_answer_panel() {
        assert!(speech_is_long_answer(
            "Odstavec jedna.\n\nOdstavec dva.",
            SpeechKind::Say
        ));
        assert!(speech_is_long_answer("x", SpeechKind::Answer));
        assert!(suppress_done_after_answer(
            "Vysvětleno.",
            SpeechKind::Done,
            true
        ));
        assert!(!suppress_done_after_answer(
            "Vysvětleno.",
            SpeechKind::Done,
            false
        ));
        assert!(!suppress_done_after_answer(
            "Dlouhé shrnutí.\n\nDruhý odstavec.",
            SpeechKind::Done,
            true
        ));
    }

    #[test]
    fn resume_prompt_keeps_original_task_and_rechecks_screen() {
        let prompt = resume_prompt("Objednej jízdenku do Brna");
        assert!(prompt.contains("Objednej jízdenku do Brna"));
        assert!(prompt.contains("zkontroluj aktuální stav obrazovky"));
        assert!(prompt.contains("dokonči zbývající kroky"));
    }

    #[test]
    fn overlay_sample_texts_switch_with_language() {
        let cs = overlay_sample_texts("cs");
        assert!(cs.0.contains("faktury"));
        assert!(cs.1.contains("faktury") && cs.1.contains("\n\n"));
        assert!(cs.2.contains("přepis"));
        assert!(cs.3.contains("e-mail"));
        let en = overlay_sample_texts("en");
        assert!(en.0.contains("invoices"));
        assert!(en.1.contains("invoices") && en.1.contains("\n\n"));
        assert!(en.2.contains("transcript"));
        assert!(en.3.contains("email"));
        // Unknown language falls back to English samples.
        assert_eq!(overlay_sample_texts("de"), en);
    }
}
