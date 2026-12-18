//! Voice runtime for the tray app: microphone -> streaming STT -> embedded
//! brain -> Windows executor with overlays, GUI confirmation bar and autonomy.
//!
//! Runs on a dedicated OS thread with a small multi-thread Tokio runtime.
//! The runtime watches the persisted settings generation and rebuilds its STT
//! engine, embedded brain and hotkey when settings/secrets change.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pilot_brain::{start_brain, BrainConfig, BrainHandle};
use pilot_client::{run_text, ClientConfig, Confirmer, Presenter, TaskOutcome};
use pilot_protocol::{AutonomySettings, Mode, Platform, RiskLevel, SpeechKind, TaskStatus};
use pilot_settings::{PilotConfig, SttEngineKind};
use pilot_voice::{
    encode_wav_pcm16_mono, find_local_python, has_speech, trim_silence, CloudStreamConfig,
    DeepgramSession, EngineConfig, EngineKind, Hotkey, HotkeyEvent, LocalSttConfig, MicRecorder,
    SttConfig, SttEngine, SAMPLE_RATE,
};
use pilot_windows::{
    Chip, ConfirmBar, ConfirmDecision, ControlFrame, ControlFrameState, ListeningOverlay,
    StopWatcher, WindowsExecutor,
};
use tauri::{AppHandle, Emitter, Manager};

use crate::state::{self, AppState, STATUS_LISTENING, STATUS_THINKING, STATUS_TRANSCRIBING};

const POLL_INTERVAL: Duration = Duration::from_millis(60);
const PARTIAL_INTERVAL: Duration = Duration::from_millis(400);
const MAX_TURN: Duration = Duration::from_secs(20);
const CHIP_LINGER: Duration = Duration::from_millis(2200);

/// Starts the voice runtime on its own background thread.
pub fn start(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("pilot-voice-runtime".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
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
            runtime.block_on(voice_loop(app));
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
        if let Ok(Some(value)) = store.get(secret_key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                std::env::set_var(env_name, trimmed);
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
    let voice = &config.voice;
    let kind = match voice.engine {
        SttEngineKind::LocalGpu => EngineKind::LocalGpu,
        SttEngineKind::LocalCpu => EngineKind::LocalCpu,
        SttEngineKind::NativeOnnx => EngineKind::NativeOnnx,
        SttEngineKind::CloudHttp => EngineKind::CloudHttp,
        SttEngineKind::CloudStream => EngineKind::CloudStream,
        SttEngineKind::Hybrid => EngineKind::Hybrid,
    };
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
        language: if config.brain.language.trim().is_empty() {
            "cs".to_string()
        } else {
            config.brain.language.trim().to_string()
        },
        confirm_timeout: Duration::from_secs(config.brain.confirm_timeout_secs.clamp(5, 300)),
        opencode_url,
        opencode_password_file: password_file,
    };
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

struct RuntimePresenter {
    app: AppHandle,
    chip: Option<Chip>,
}

impl Presenter for RuntimePresenter {
    fn speech(&mut self, text: &str, kind: SpeechKind) {
        if let Some(chip) = &self.chip {
            chip.show_text(text);
        }
        let snapshot = {
            let state = self.app.state::<AppState>();
            state.set_reply(text)
        };
        state::emit_status(&self.app, &snapshot);
        let kind_name = format!("{kind:?}").to_lowercase();
        let _ = self.app.emit(
            state::EVENT_REPLY,
            serde_json::json!({ "text": text, "kind": kind_name }),
        );
    }

    fn log(&mut self, level: &str, message: &str) {
        if level == "warn" || level == "error" {
            let snapshot = {
                let state = self.app.state::<AppState>();
                state.set_detail(format!("{level}: {message}"))
            };
            state::emit_status(&self.app, &snapshot);
        }
    }

    fn state(&mut self, _state: &str) {}
}

struct GuiConfirmer {
    bar: Option<Arc<ConfirmBar>>,
    timeout: Duration,
}

impl Confirmer for GuiConfirmer {
    fn confirm(&self, summary: &str, risk: RiskLevel) -> bool {
        let Some(bar) = &self.bar else {
            return false;
        };
        let Ok(receiver) = bar.ask(summary, None, risk, self.timeout) else {
            return false;
        };
        let (tx, std_rx) = std::sync::mpsc::channel::<ConfirmDecision>();
        let bridge = tokio::spawn(async move {
            let decision = receiver.await.unwrap_or(ConfirmDecision::Deny);
            let _ = tx.send(decision);
        });
        let decision = std_rx
            .recv_timeout(self.timeout + Duration::from_secs(5))
            .unwrap_or(ConfirmDecision::Timeout);
        bridge.abort();
        matches!(decision, ConfirmDecision::Allow)
    }
}

enum TaskFinished {
    Outcome(Result<TaskOutcome, pilot_client::ClientError>),
    Stopped,
}

async fn voice_loop(app: AppHandle) {
    let listening_overlay = ListeningOverlay::spawn().ok();
    let control_frame = ControlFrame::spawn().ok();
    let confirm_bar = ConfirmBar::spawn().ok().map(Arc::new);
    let stop_watcher = StopWatcher::start().ok();

    let mut engine: Option<SttEngine> = None;
    let mut engine_generation: u64 = 0;
    let mut engine_retry_after = Instant::now();
    let mut brain: Option<BrainHandle> = None;
    let mut brain_generation: u64 = 0;

    // Start listening automatically when hands-free is enabled (default).
    {
        let state = app.state::<AppState>();
        if state.config().voice.hands_free && !state.is_listening() {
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
        let active = {
            let state = app.state::<AppState>();
            state.is_listening() && !state.is_exiting()
        };
        if !active {
            if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            if let Some(frame) = &control_frame {
                frame.hide();
            }
            tokio::time::sleep(Duration::from_millis(140)).await;
            continue;
        }

        // --- STT engine (rebuilt on settings/secrets changes) ----------------
        if engine.is_none() && engine_generation == generation && Instant::now() < engine_retry_after {
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }
        if engine_generation != generation || engine.is_none() {
            engine = None;
            set_listening_detail(&app, "Starting speech engine…");
            match build_engine(&app, &config) {
                Ok(built) => {
                    let describe = built.describe();
                    engine = Some(built);
                    engine_generation = generation;
                    set_listening_detail(&app, format!("Listening · {describe}"));
                }
                Err(error) => {
                    engine_generation = generation;
                    engine_retry_after = Instant::now() + Duration::from_secs(5);
                    set_listening_detail(&app, format!("Speech recognition error: {error}"));
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
            }
        }
        let Some(engine_ref) = engine.as_ref() else {
            continue;
        };

        // --- Embedded brain (rebuilt on settings/secrets changes) ------------
        if brain_generation != generation || brain.is_none() {
            if let Some(mut old) = brain.take() {
                old.shutdown();
            }
            match start_embedded_brain(&app, &config).await {
                Ok(handle) => {
                    brain = Some(handle);
                    brain_generation = generation;
                }
                Err(error) => {
                    brain_generation = generation;
                    set_listening_detail(&app, format!("Brain error: {error}"));
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            }
        }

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
                        if !state.is_listening() || state.generation() != generation {
                            break;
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
        }
        transition(
            &app,
            STATUS_LISTENING,
            format!("Listening · {}", engine_ref.describe()),
        );
        if config.voice.hands_free {
            // Transition already set status/listening flag above.
        }

        let threshold = config.voice.vad_threshold.clamp(0.001, 0.2);
        let silence_limit = Duration::from_millis(config.voice.silence_ms.clamp(200, 5000));
        let is_hands_free = config.voice.hands_free;
        let started = Instant::now();
        let mut speech_started = false;
        let mut last_voice = Instant::now();
        let mut last_partial = Instant::now() - PARTIAL_INTERVAL;
        let mut manual_stop = false;

        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            {
                let state = app.state::<AppState>();
                if state.is_exiting() || state.generation() != generation {
                    manual_stop = true;
                }
                if !state.is_listening() {
                    manual_stop = true;
                }
            }
            if let Some((_, receiver)) = ptt.as_mut() {
                while let Ok(event) = receiver.try_recv() {
                    if matches!(event, HotkeyEvent::Pressed) {
                        manual_stop = true;
                    }
                }
            }
            if manual_stop {
                break;
            }

            let snapshot = recorder.snapshot();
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

            // Live partial transcript while speaking (streaming UI).
            if speech_started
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
                    if let Ok(transcript) = engine_ref.transcribe_partial(&wav).await {
                        let text = transcript.text.trim().to_string();
                        if !text.is_empty() {
                            if let Some(overlay) = &listening_overlay {
                                overlay.set_partial(&text);
                            }
                            let _ = app.emit(
                                state::EVENT_TRANSCRIPT,
                                serde_json::json!({ "text": text, "final": false }),
                            );
                        }
                    }
                    last_partial = Instant::now();
                }
            }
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
            if let Some(overlay) = &listening_overlay {
                overlay.hide();
            }
            continue 'outer;
        }

        // --- Final transcription ---------------------------------------------
        if let Some(overlay) = &listening_overlay {
            overlay.show_transcribing();
        }
        transition(&app, STATUS_TRANSCRIBING, "Transcribing…");
        let trimmed = trim_silence(&samples, (threshold * 0.25).clamp(0.001, 0.05), 150);
        let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
        let result: Result<String, String> = if engine_ref.kind() == EngineKind::CloudStream {
            transcribe_cloud_stream(&app, &config, &trimmed).await
        } else {
            engine_ref
                .transcribe(&wav)
                .await
                .map(|transcript| transcript.text)
                .map_err(|error| error.to_string())
        };
        let text = match result {
            Ok(text) => text.trim().to_string(),
            Err(error) => {
                set_listening_detail(&app, format!("Transcription error: {error}"));
                if let Some(overlay) = &listening_overlay {
                    overlay.show_listening();
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue 'outer;
            }
        };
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
        if let Some(overlay) = &listening_overlay {
            overlay.show_thinking();
        }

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
            allow_send_without_confirm: config.autonomy.allow_send_without_confirm,
        });
        client_cfg.capture_screens = config.brain.vision;
        client_cfg.run_timeout = Duration::from_secs(120);

        let mut executor = match WindowsExecutor::new(active_mode, None) {
            Ok(executor) => executor,
            Err(error) => {
                set_listening_detail(&app, format!("Executor error: {error}"));
                continue 'outer;
            }
        };
        let mut presenter = RuntimePresenter {
            app: app.clone(),
            chip: Chip::spawn().ok(),
        };
        let confirmer = GuiConfirmer {
            bar: confirm_bar.clone(),
            timeout: Duration::from_secs(config.brain.confirm_timeout_secs.clamp(5, 300)),
        };
        if config.appearance.control_frame && active_mode != Mode::DryRun {
            if let Some(frame) = &control_frame {
                frame.show(ControlFrameState::Acting);
            }
        }
        if let Some(watcher) = &stop_watcher {
            watcher.reset();
        }

        let finished = {
            let mut task = Box::pin(run_text(
                &client_cfg,
                &text,
                &mut executor,
                &mut presenter,
                &confirmer,
            ));
            match &stop_watcher {
                Some(watcher) => loop {
                    tokio::select! {
                        result = &mut task => break TaskFinished::Outcome(result),
                        _ = tokio::time::sleep(Duration::from_millis(80)) => {
                            if watcher.stop_requested() {
                                break TaskFinished::Stopped;
                            }
                        }
                    }
                },
                None => TaskFinished::Outcome(task.await),
            }
        };

        match finished {
            TaskFinished::Stopped => {
                executor.release_all();
                presenter.speech("Stopped (Esc Esc)", SpeechKind::Info);
            }
            TaskFinished::Outcome(Ok(outcome)) => {
                if outcome.status == TaskStatus::Cancelled {
                    presenter.speech("Stopped", SpeechKind::Info);
                } else if outcome.status == TaskStatus::Done
                    && outcome.summary.trim().is_empty()
                    && outcome.summary.is_empty()
                {
                    // Replies are delivered via `speech`; nothing extra to add.
                }
            }
            TaskFinished::Outcome(Err(error)) => {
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
        tokio::time::sleep(CHIP_LINGER).await;
        drop(presenter);
    }
}
