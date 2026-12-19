//! Pilot voice input: push-to-talk hotkey, microphone capture (winmm), PCM16 helpers,
//! WAV encoding, cloud speech-to-text over an OpenAI-compatible transcription API and
//! local speech-to-text through a Python helper using `faster-whisper`.
//!
//! For new code prefer [`SttEngine`] (unified engine kinds: persistent local worker on GPU
//! or CPU, OpenAI-compatible cloud HTTP, Deepgram streaming via [`DeepgramSession`], and a
//! hybrid local-partials + cloud-final mode). [`Stt`] and [`transcribe_wav_local`] remain
//! available for existing callers.
//!
//! This crate is input-only: transcription text is returned as [`Transcript`] for the caller
//! to display. Text-to-speech is intentionally out of scope (answers go to the on-screen chip).

mod deepgram;
mod engine;
mod hotkey;
mod local;
mod mic;
mod presets;
mod stt;
mod wav;
mod worker;

pub use deepgram::{
    deepgram_listen_url, parse_deepgram_message, validate_deepgram_config, DeepgramLive,
    DeepgramSession, LiveEvent, PartialResult, DEEPGRAM_DEFAULT_MODEL,
};
pub use engine::{
    CloudStreamConfig, EngineConfig, EngineKind, SttEngine, NATIVE_ONNX_MESSAGE,
};
pub use hotkey::{
    parse_hotkey, Hotkey, HotkeyEvent, HotkeySpec, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    MOD_WIN,
};
pub use local::{find_local_python, transcribe_wav_local, LocalSttConfig};
pub use mic::MicRecorder;
pub use presets::{cloud_http_presets, CloudHttpPreset, DEEPSEEK_ASR_NOTE};
pub use stt::{
    transcribe_wav, SttConfig, DEFAULT_STT_LANGUAGE, DEFAULT_STT_MODEL, DEFAULT_STT_TIMEOUT_SECS,
};
pub use wav::{encode_wav_pcm16_mono, has_speech, rms_level, trim_silence, SAMPLE_RATE};
pub use worker::{LocalWorker, WORKER_REQUEST_TIMEOUT, WORKER_WARMUP_TIMEOUT};

/// Selected speech-to-text backend: clipboard-free cloud endpoint when
/// `PILOT_STT_BASE_URL` is set, otherwise local faster-whisper if available.
#[derive(Debug, Clone)]
pub enum Stt {
    Http(SttConfig),
    Local(LocalSttConfig),
}

impl Stt {
    pub fn from_env() -> Result<Self, VoiceError> {
        let has_base = std::env::var("PILOT_STT_BASE_URL")
            .ok()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        if has_base {
            Ok(Stt::Http(SttConfig::from_env()?))
        } else {
            Ok(Stt::Local(LocalSttConfig::from_env()?))
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Stt::Http(cfg) => format!("{} (model {})", cfg.base_url, cfg.model),
            Stt::Local(cfg) => cfg.describe(),
        }
    }

    pub async fn transcribe(&self, wav: &[u8]) -> Result<Transcript, VoiceError> {
        match self {
            Stt::Http(cfg) => transcribe_wav(cfg, wav).await,
            Stt::Local(cfg) => transcribe_wav_local(cfg, wav).await,
        }
    }
}

#[cfg(test)]
mod local_tests {
    use super::*;

    #[test]
    fn local_config_defaults_and_describe() {
        let cfg = LocalSttConfig {
            python: std::path::PathBuf::from("python.exe"),
            model: "small".into(),
            language: "cs".into(),
            device: "cuda".into(),
        };
        assert!(cfg.describe().contains("small"));
        assert!(cfg.describe().contains("cs"));
    }
}

/// Result of a speech-to-text transcription (already trimmed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub text: String,
}

/// Errors produced by the voice-input pipeline. Messages are user-facing Czech.
#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    /// No usable microphone (no device, missing driver, or unsupported platform).
    #[error("žádný mikrofon není dostupný (zkontrolujte připojení a oprávnění k mikrofonu)")]
    MicUnavailable,
    /// The microphone device could not be opened.
    #[error("mikrofon se nepodařilo otevřít: {0}")]
    MicStart(String),
    /// Failure while capturing or releasing the microphone.
    #[error("chyba při nahrávání z mikrofonu: {0}")]
    MicCapture(String),
    /// Invalid hotkey string, registration failure, or unsupported platform.
    #[error("chyba globální klávesové zkratky: {0}")]
    Hotkey(String),
    /// Invalid STT configuration (environment variables or fields).
    #[error("chybná konfigurace přepisu řeči: {0}")]
    SttConfig(String),
    /// HTTP/network failure talking to the STT server.
    #[error("chyba přepisu řeči: {0}")]
    SttHttp(String),
    /// The STT server replied with an unexpected or unparsable body.
    #[error("chybná odpověď přepisovacího modelu: {0}")]
    SttModel(String),
}
