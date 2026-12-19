//! Local speech-to-text through a Python helper using `faster-whisper`.
//!
//! Used when no OpenAI-compatible STT endpoint (`PILOT_STT_BASE_URL`) is
//! configured but a Python environment with `faster-whisper` exists on the
//! machine (for example the legacy voice-pilot `.venv`). The helper script is
//! embedded in this crate (`stt_helper.py`), so only the Python interpreter
//! and its site-packages are needed.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::{Transcript, VoiceError};

const HELPER_SCRIPT: &str = include_str!("../stt_helper.py");
const DEFAULT_LOCAL_MODEL: &str = "small";
const DEFAULT_LOCAL_LANGUAGE: &str = "cs";
/// CPU is the safe default (about 3-4 s for a short sentence with the small
/// model, model load included). Set `PILOT_STT_DEVICE=cuda` once cuBLAS/cuDNN
/// are installed in the Python environment.
const DEFAULT_LOCAL_DEVICE: &str = "cpu";
const LOCAL_TIMEOUT: Duration = Duration::from_secs(300);
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct LocalSttConfig {
    /// Python interpreter that has `faster-whisper` installed.
    pub python: PathBuf,
    /// faster-whisper model name ("small", "medium", "large-v3", …).
    pub model: String,
    /// Spoken language ("cs" or "auto").
    pub language: String,
    /// "cuda" (falls back to CPU in the helper) or "cpu".
    pub device: String,
}

impl LocalSttConfig {
    /// Build local config from environment:
    /// - `PILOT_STT_PYTHON` (optional; otherwise auto-detected `.venv`)
    /// - `PILOT_STT_MODEL` (default `small`)
    /// - `PILOT_STT_LANGUAGE` (default `cs`; `auto` lets Whisper detect)
    /// - `PILOT_STT_DEVICE` (default `cpu`; `cuda` needs cuBLAS/cuDNN)
    pub fn from_env() -> Result<Self, VoiceError> {
        let explicit = std::env::var("PILOT_STT_PYTHON").ok();
        let python = find_local_python(explicit.as_deref()).ok_or_else(|| {
            VoiceError::SttConfig(
                "chybí STT endpoint (PILOT_STT_BASE_URL) a nenašel jsem lokální Python s \
                 faster-whisper (nastav PILOT_STT_PYTHON nebo nainstaluj faster-whisper do \
                 .venv v repu)"
                    .to_string(),
            )
        })?;
        let model = env_or("PILOT_STT_MODEL", DEFAULT_LOCAL_MODEL);
        let language = env_or("PILOT_STT_LANGUAGE", DEFAULT_LOCAL_LANGUAGE);
        let device = env_or("PILOT_STT_DEVICE", DEFAULT_LOCAL_DEVICE);
        Ok(Self {
            python,
            model,
            language,
            device,
        })
    }

    pub fn describe(&self) -> String {
        format!(
            "lokální faster-whisper ({}, {}, {})",
            self.model,
            if self.language.eq_ignore_ascii_case("auto") {
                "auto".to_string()
            } else {
                self.language.clone()
            },
            self.device
        )
    }
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Find a Python interpreter with `faster-whisper`: explicit env value first,
/// then `.venv\Scripts\python.exe` in this checkout / common repo locations.
pub fn find_local_python(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(6) {
            candidates.push(ancestor.join(".venv").join("Scripts").join("python.exe"));
            candidates.push(
                ancestor
                    .join("voice-pilot")
                    .join(".venv")
                    .join("Scripts")
                    .join("python.exe"),
            );
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(6) {
            candidates.push(ancestor.join(".venv").join("Scripts").join("python.exe"));
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home = PathBuf::from(home);
        candidates.push(
            home.join("dev")
                .join("pilot")
                .join(".venv")
                .join("Scripts")
                .join("python.exe"),
        );
    }
    // Common development location on this machine (repo is D:\dev\pilot).
    candidates.push(PathBuf::from(r"D:\dev\pilot\.venv\Scripts\python.exe"));
    candidates.into_iter().find(|path| path.is_file())
}

/// Transcribe a WAV (mono 16-bit PCM, 16 kHz) with the local Python helper.
pub async fn transcribe_wav_local(
    cfg: &LocalSttConfig,
    wav: &[u8],
) -> Result<Transcript, VoiceError> {
    if !cfg.python.is_file() {
        return Err(VoiceError::SttConfig(format!(
            "lokální Python pro přepis neexistuje: {}",
            cfg.python.display()
        )));
    }
    let python = cfg.python.clone();
    let model = cfg.model.clone();
    let language = cfg.language.clone();
    let device = cfg.device.clone();
    let wav_owned = wav.to_vec();

    let task = tokio::task::spawn_blocking(move || -> Result<String, VoiceError> {
        let dir = std::env::temp_dir();
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let script_path = dir.join(format!("pilot-stt-helper-{}.py", std::process::id()));
        let wav_path = dir.join(format!("pilot-stt-{}-{id}.wav", std::process::id()));
        std::fs::write(&script_path, HELPER_SCRIPT).map_err(|error| {
            VoiceError::SttConfig(format!("nepodařilo se zapsat pomocný STT skript: {error}"))
        })?;
        std::fs::write(&wav_path, &wav_owned).map_err(|error| {
            VoiceError::SttConfig(format!("nepodařilo se zapsat WAV pro přepis: {error}"))
        })?;
        let mut command = Command::new(&python);
        command
            .arg(&script_path)
            .arg(&wav_path)
            .arg(&model)
            .arg(&language)
            .arg(&device)
            .stdin(std::process::Stdio::null());
        // Never flash a console window when the GUI app spawns the helper.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = command.output();
        let _ = std::fs::remove_file(&wav_path);
        let _ = std::fs::remove_file(&script_path);
        let output = output.map_err(|error| {
            VoiceError::SttModel(format!(
                "nepodařilo se spustit lokální Python {}: {error}",
                python.display()
            ))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr
                .trim()
                .lines()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
                .join(" | ");
            return Err(VoiceError::SttModel(format!(
                "lokální Whisper selhal ({}): {}",
                output.status,
                if detail.is_empty() {
                    "bez podrobností".to_string()
                } else {
                    detail
                }
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    });

    let text = tokio::time::timeout(LOCAL_TIMEOUT, task)
        .await
        .map_err(|_| {
            VoiceError::SttModel(format!(
                "lokální Whisper neodpověděl do {} s",
                LOCAL_TIMEOUT.as_secs()
            ))
        })?
        .map_err(|error| VoiceError::SttModel(format!("vlákno přepisu selhalo: {error}")))??;
    Ok(Transcript { text })
}
