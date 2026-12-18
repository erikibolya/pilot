//! Hands-free voice loop for the Pilot window (Windows).
//!
//! Records from the default microphone, detects speech and a pause with a
//! simple RMS gate, transcribes locally (faster-whisper) or through the
//! configured OpenAI-compatible STT endpoint, then runs the task through an
//! embedded brain in `drive` mode (risky actions are denied because there is
//! no terminal to confirm them; normal clicks/typing/scrolling work, vision is
//! attached, and answers go to the chip overlay and the window).

use std::sync::Arc;
use std::time::{Duration, Instant};

use pilot_brain::{start_brain, BrainConfig};
use pilot_client::{run_text, ClientConfig, DenyConfirmer, Presenter, TaskOutcome};
use pilot_protocol::{Mode, Platform, SpeechKind, TaskStatus};
use pilot_voice::{encode_wav_pcm16_mono, has_speech, trim_silence, MicRecorder, Stt, SAMPLE_RATE};
use pilot_windows::{Chip, StopWatcher, WindowsExecutor};

const SPEECH_THRESHOLD: f32 = 0.012;
const TRIM_THRESHOLD: f32 = 0.004;
const SILENCE_AFTER_SPEECH: Duration = Duration::from_millis(900);
const MAX_TURN: Duration = Duration::from_secs(20);
const MIN_SPEECH_SAMPLES: usize = (SAMPLE_RATE as usize) / 3;
const POLL: Duration = Duration::from_millis(70);

struct VoicePresenter {
    emit: Arc<dyn Fn(String) + Send + Sync>,
    heard: String,
    /// On-screen text chip (answers replace spoken TTS).
    chip: Option<Chip>,
}

impl Presenter for VoicePresenter {
    fn speech(&mut self, text: &str, _kind: SpeechKind) {
        (self.emit)(format!("{}\nPilot: {}", self.heard, text));
        if let Some(chip) = &self.chip {
            chip.show_text(text);
        }
    }

    fn log(&mut self, level: &str, message: &str) {
        if level == "warn" || level == "error" {
            (self.emit)(format!("{}\n[{level}] {message}", self.heard));
        }
    }

    fn state(&mut self, _state: &str) {}
}

fn app_mode() -> Mode {
    std::env::var("PILOT_MODE")
        .ok()
        .and_then(|value| Mode::parse(value.trim()))
        .unwrap_or(Mode::Drive)
}

/// Runs forever on the voice worker thread. `emit` updates the window status.
pub fn run_loop(emit: impl Fn(String) + Send + Sync + 'static) {
    let emit: Arc<dyn Fn(String) + Send + Sync> = Arc::new(emit);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            emit(format!("Nepodařilo se spustit runtime: {error}"));
            return;
        }
    };

    let mode = app_mode();
    let provider = std::env::var("PILOT_PROVIDER")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    let brain_cfg = BrainConfig {
        port: 0,
        provider,
        language: "cs".to_string(),
        ..Default::default()
    };
    let mut handle = match runtime.block_on(start_brain(brain_cfg)) {
        Ok(handle) => handle,
        Err(error) => {
            emit(format!("Mozek se nepodařilo spustit: {error}"));
            return;
        }
    };

    let stt = match Stt::from_env() {
        Ok(stt) => stt,
        Err(error) => {
            emit(format!(
                "Přepis řeči není nastavený: {error}\n\
                 Nastav PILOT_STT_BASE_URL (OpenAI-compatible endpoint) nebo lokální Python \
                 s faster-whisper (PILOT_STT_PYTHON)."
            ));
            handle.shutdown();
            return;
        }
    };
    let stop = StopWatcher::start().ok();
    let confirmer = DenyConfirmer;
    let mut failures = 0u32;

    loop {
        let recorder = match MicRecorder::start() {
            Ok(recorder) => recorder,
            Err(error) => {
                emit(format!(
                    "Mikrofon se nepodařilo otevřít: {error}\n\
                     Zkontroluj mikrofon a oprávnění k mikrofonu ve Windows."
                ));
                runtime.block_on(tokio::time::sleep(Duration::from_secs(4)));
                continue;
            }
        };
        emit(format!(
            "Poslouchám… (režim {}, {})",
            mode.as_str(),
            stt.describe()
        ));

        let started = Instant::now();
        let mut speech_started = false;
        let mut last_voice = Instant::now();
        loop {
            std::thread::sleep(POLL);
            let snapshot = recorder.snapshot();
            let tail_len = (SAMPLE_RATE as usize * 700 / 1000).min(snapshot.len());
            let tail = if tail_len == 0 {
                &[][..]
            } else {
                &snapshot[snapshot.len() - tail_len..]
            };
            if has_speech(tail, SPEECH_THRESHOLD) {
                speech_started = true;
                last_voice = Instant::now();
            }
            if speech_started && last_voice.elapsed() >= SILENCE_AFTER_SPEECH {
                break;
            }
            if started.elapsed() >= MAX_TURN {
                break;
            }
        }

        let samples = match recorder.stop() {
            Ok(samples) => samples,
            Err(error) => {
                emit(format!("Nahrávání selhalo: {error}"));
                continue;
            }
        };
        if !speech_started {
            continue;
        }
        let trimmed = trim_silence(&samples, TRIM_THRESHOLD, 150);
        if trimmed.len() < MIN_SPEECH_SAMPLES {
            continue;
        }

        emit("Přepisuji…".to_string());
        let wav = encode_wav_pcm16_mono(&trimmed, SAMPLE_RATE);
        let text = match runtime.block_on(stt.transcribe(&wav)) {
            Ok(transcript) => transcript.text.trim().to_string(),
            Err(error) => {
                failures += 1;
                emit(format!(
                    "Přepis selhal: {error}\n{}",
                    if failures >= 2 {
                        "Zkusím to znovu po pár sekundách…"
                    } else {
                        "Zkus to prosím ještě jednou."
                    }
                ));
                continue;
            }
        };
        failures = 0;
        if text.is_empty() {
            emit("Nerozpoznal jsem řeč – zkus to prosím ještě jednou.".to_string());
            continue;
        }
        emit(format!("TY: {text}\nPřemýšlím…"));

        let mut cfg = ClientConfig::new(handle.url(), Platform::Windows, mode);
        cfg.language = Some("cs".to_string());
        cfg.run_timeout = Duration::from_secs(120);
        cfg.capture_screens = true;
        let mut executor = match WindowsExecutor::new(mode, None) {
            Ok(executor) => executor,
            Err(error) => {
                emit(format!("{text}\n{error}"));
                continue;
            }
        };
        if let Some(watcher) = &stop {
            watcher.reset();
        }
        let mut presenter = VoicePresenter {
            emit: Arc::clone(&emit),
            heard: text.clone(),
            chip: Chip::spawn().ok(),
        };

        enum Finished {
            Outcome(Result<TaskOutcome, pilot_client::ClientError>),
            Stopped,
        }
        let finished = runtime.block_on(async {
            if let Some(watcher) = &stop {
                let mut task = Box::pin(run_text(
                    &cfg,
                    &text,
                    &mut executor,
                    &mut presenter,
                    &confirmer,
                ));
                loop {
                    tokio::select! {
                        result = &mut task => break Finished::Outcome(result),
                        _ = tokio::time::sleep(Duration::from_millis(80)) => {
                            if watcher.stop_requested() {
                                break Finished::Stopped;
                            }
                        }
                    }
                }
            } else {
                Finished::Outcome(
                    run_text(&cfg, &text, &mut executor, &mut presenter, &confirmer).await,
                )
            }
        });

        match finished {
            Finished::Stopped => {
                executor.release_all();
                emit(format!("TY: {text}\nZastaveno dvojitým Esc."));
            }
            Finished::Outcome(Ok(outcome)) => {
                if outcome.status == TaskStatus::Done && outcome.summary.trim().is_empty() {
                    // `say`/`done` speech already went through the presenter.
                }
                if outcome.status == TaskStatus::Cancelled {
                    emit(format!("TY: {text}\nZastaveno."));
                }
            }
            Finished::Outcome(Err(error)) => {
                emit(format!("TY: {text}\nChyba: {error}"));
            }
        }
        // Keep the response chip readable for a moment before it closes.
        runtime.block_on(tokio::time::sleep(Duration::from_millis(2200)));
        drop(presenter);
    }
}
