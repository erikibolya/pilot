//! Pilot voice input: push-to-talk hotkey, microphone capture (winmm), PCM16 helpers,
//! WAV encoding and cloud speech-to-text over an OpenAI-compatible transcription API.
//!
//! This crate is input-only: transcription text is returned as [`Transcript`] for the caller
//! to display. Text-to-speech and local Whisper inference are intentionally out of scope.

mod hotkey;
mod mic;
mod stt;
mod wav;

pub use hotkey::{
    parse_hotkey, Hotkey, HotkeyEvent, HotkeySpec, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    MOD_WIN,
};
pub use mic::MicRecorder;
pub use stt::{
    transcribe_wav, SttConfig, DEFAULT_STT_LANGUAGE, DEFAULT_STT_MODEL, DEFAULT_STT_TIMEOUT_SECS,
};
pub use wav::{encode_wav_pcm16_mono, has_speech, rms_level, trim_silence, SAMPLE_RATE};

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
