//! Unified speech-to-text engine: persistent local faster-whisper worker, cloud HTTP,
//! Deepgram streaming and local-partials + cloud-final hybrid.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use crate::deepgram::{validate_deepgram_config, DEEPGRAM_DEFAULT_MODEL};
use crate::stt::{transcribe_wav, validate_base_url, SttConfig};
use crate::worker::LocalWorker;
use crate::{LocalSttConfig, Transcript, VoiceError};

/// Message used whenever the `native-onnx` variant is requested or invoked.
pub const NATIVE_ONNX_MESSAGE: &str =
    "Native ONNX engine se připravuje; použij local-gpu/local-cpu/cloud";

/// Engine backend kind. Kebab-case names are used by [`Display`](fmt::Display) /
/// [`FromStr`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    /// Local faster-whisper on CUDA (`device = "cuda"`, fails clearly if CUDA is unavailable).
    LocalGpu,
    /// Local faster-whisper on CPU (`device = "cpu"`).
    LocalCpu,
    /// Native ONNX runtime (not implemented yet – returns a clear error).
    NativeOnnx,
    /// OpenAI-compatible HTTP `/audio/transcriptions` (batch, no true partials).
    CloudHttp,
    /// Deepgram WebSocket streaming (partials via [`crate::DeepgramSession`]).
    CloudStream,
    /// Local worker partials + cloud HTTP final transcript (falls back to local final).
    Hybrid,
}

impl EngineKind {
    /// Kebab-case identifier (`local-gpu`, `local-cpu`, `native-onnx`, `cloud-http`,
    /// `cloud-stream`, `hybrid`).
    pub fn as_str(self) -> &'static str {
        match self {
            EngineKind::LocalGpu => "local-gpu",
            EngineKind::LocalCpu => "local-cpu",
            EngineKind::NativeOnnx => "native-onnx",
            EngineKind::CloudHttp => "cloud-http",
            EngineKind::CloudStream => "cloud-stream",
            EngineKind::Hybrid => "hybrid",
        }
    }
}

impl fmt::Display for EngineKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for EngineKind {
    type Err = VoiceError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "local-gpu" => Ok(EngineKind::LocalGpu),
            "local-cpu" => Ok(EngineKind::LocalCpu),
            "native-onnx" => Ok(EngineKind::NativeOnnx),
            "cloud-http" => Ok(EngineKind::CloudHttp),
            "cloud-stream" => Ok(EngineKind::CloudStream),
            "hybrid" => Ok(EngineKind::Hybrid),
            other => Err(VoiceError::SttConfig(format!(
                "neznámý typ STT enginu `{other}` (podporuji local-gpu, local-cpu, native-onnx, \
                 cloud-http, cloud-stream, hybrid)"
            ))),
        }
    }
}

/// Deepgram streaming configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudStreamConfig {
    /// Streaming provider; only `"deepgram"` is supported.
    pub provider: String,
    /// Provider API key (sent as `Authorization: Token <key>`).
    pub api_key: String,
    /// Model name; empty means `nova-3`.
    pub model: String,
    /// Language (`"cs"`, `"auto"`, …); empty defaults to `cs`.
    pub language: String,
}

/// Configuration of [`SttEngine`].
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Backend kind to construct.
    pub kind: EngineKind,
    /// Primary spoken language (`"cs"` or `"auto"`); used for local workers and as fallback
    /// for cloud-stream language.
    pub language: String,
    /// Local Python/model/device config (used by `LocalGpu`, `LocalCpu`, `Hybrid`).
    pub local: LocalSttConfig,
    /// OpenAI-compatible HTTP endpoint (used by `CloudHttp` and `Hybrid` final).
    pub cloud_http: Option<SttConfig>,
    /// Deepgram streaming config (used by `CloudStream`).
    pub cloud_stream: Option<CloudStreamConfig>,
}

#[derive(Clone)]
pub struct SttEngine {
    inner: Arc<EngineInner>,
}

struct EngineInner {
    kind: EngineKind,
    language: String,
    local: LocalSttConfig,
    cloud_http: Option<SttConfig>,
    cloud_stream: Option<CloudStreamConfig>,
    worker: Option<Arc<LocalWorker>>,
}

impl fmt::Debug for SttEngine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SttEngine")
            .field("kind", &self.inner.kind)
            .field("describe", &self.describe())
            .finish()
    }
}

impl SttEngine {
    /// Build the engine and eagerly start/warm up the local worker where needed.
    ///
    /// - `LocalGpu`: spawns the worker with `device = "cuda"`; if faster-whisper falls back
    ///   to CPU (CUDA/cuBLAS/cuDNN unavailable), construction fails with a clear error and
    ///   the caller can fall back to [`EngineKind::LocalCpu`].
    /// - `LocalCpu`: spawns the worker with `device = "cpu"`.
    /// - `Hybrid`: spawns the local worker using `local.device` (`auto`/`cuda`/`cpu`).
    /// - `CloudHttp` / `CloudStream`: validate config only (no network at construction).
    /// - `NativeOnnx`: returns a clear "not implemented yet" configuration error.
    pub fn from_config(cfg: EngineConfig) -> Result<Self, VoiceError> {
        let language = normalized_language(&cfg.language, &cfg.local.language);
        match cfg.kind {
            EngineKind::NativeOnnx => Err(VoiceError::SttConfig(NATIVE_ONNX_MESSAGE.to_string())),
            EngineKind::LocalGpu => {
                let mut local = cfg.local.clone();
                local.language = language.clone();
                local.device = "cuda".to_string();
                let worker = LocalWorker::spawn(&local)?;
                if worker.device() != "cuda" {
                    return Err(VoiceError::SttModel(format!(
                        "engine local-gpu vyžaduje CUDA, ale faster-whisper se spustil na `{}` \
                         (zkontroluj nvidia-cublas-cu12 a nvidia-cudnn-cu12 v .venv); použij \
                         local-cpu",
                        worker.device()
                    )));
                }
                Ok(Self::with_worker(cfg, language, local, Arc::new(worker)))
            }
            EngineKind::LocalCpu => {
                let mut local = cfg.local.clone();
                local.language = language.clone();
                local.device = "cpu".to_string();
                let worker = LocalWorker::spawn(&local)?;
                Ok(Self::with_worker(cfg, language, local, Arc::new(worker)))
            }
            EngineKind::CloudHttp => {
                let cloud_http = cfg.cloud_http.clone().ok_or_else(|| {
                    VoiceError::SttConfig(
                        "engine cloud-http vyžaduje cloud_http konfiguraci (PILOT_STT_BASE_URL)"
                            .to_string(),
                    )
                })?;
                validate_http_config(&cloud_http)?;
                Ok(Self {
                    inner: Arc::new(EngineInner {
                        kind: cfg.kind,
                        language,
                        local: cfg.local,
                        cloud_http: Some(cloud_http),
                        cloud_stream: None,
                        worker: None,
                    }),
                })
            }
            EngineKind::CloudStream => {
                let mut cloud_stream = cfg.cloud_stream.clone().ok_or_else(|| {
                    VoiceError::SttConfig(
                        "engine cloud-stream vyžaduje cloud_stream konfiguraci (Deepgram)"
                            .to_string(),
                    )
                })?;
                if cloud_stream.language.trim().is_empty() {
                    cloud_stream.language = language.clone();
                }
                validate_deepgram_config(&cloud_stream)?;
                Ok(Self {
                    inner: Arc::new(EngineInner {
                        kind: cfg.kind,
                        language,
                        local: cfg.local,
                        cloud_http: None,
                        cloud_stream: Some(cloud_stream),
                        worker: None,
                    }),
                })
            }
            EngineKind::Hybrid => {
                let mut local = cfg.local.clone();
                local.language = language.clone();
                if let Some(cloud_http) = &cfg.cloud_http {
                    validate_http_config(cloud_http)?;
                }
                let worker = LocalWorker::spawn(&local)?;
                Ok(Self::with_worker(cfg, language, local, Arc::new(worker)))
            }
        }
    }

    fn with_worker(
        cfg: EngineConfig,
        language: String,
        local: LocalSttConfig,
        worker: Arc<LocalWorker>,
    ) -> Self {
        Self {
            inner: Arc::new(EngineInner {
                kind: cfg.kind,
                language,
                local,
                cloud_http: cfg.cloud_http,
                cloud_stream: cfg.cloud_stream,
                worker: Some(worker),
            }),
        }
    }

    /// Backend kind selected at construction.
    pub fn kind(&self) -> EngineKind {
        self.inner.kind
    }

    /// Human-readable Czech description for UI/status lines.
    pub fn describe(&self) -> String {
        let inner = &self.inner;
        match inner.kind {
            EngineKind::LocalGpu => format!(
                "local-gpu: lokální faster-whisper ({}, {}, device={})",
                inner.local.model,
                inner.language,
                inner
                    .worker
                    .as_ref()
                    .map(|worker| worker.device())
                    .unwrap_or("cuda")
            ),
            EngineKind::LocalCpu => format!(
                "local-cpu: lokální faster-whisper ({}, {}, device=cpu)",
                inner.local.model, inner.language
            ),
            EngineKind::NativeOnnx => format!("native-onnx: {NATIVE_ONNX_MESSAGE}"),
            EngineKind::CloudHttp => match &inner.cloud_http {
                Some(cfg) => format!("cloud-http: {} (model {})", cfg.base_url, cfg.model),
                None => "cloud-http: není nastaveno".to_string(),
            },
            EngineKind::CloudStream => match &inner.cloud_stream {
                Some(cfg) => {
                    let model = if cfg.model.trim().is_empty() {
                        DEEPGRAM_DEFAULT_MODEL
                    } else {
                        cfg.model.trim()
                    };
                    format!(
                        "cloud-stream: {} ({}, model {}, language {})",
                        cfg.provider,
                        "partials přes DeepgramSession",
                        model,
                        cfg.language
                    )
                }
                None => "cloud-stream: není nastaveno".to_string(),
            },
            EngineKind::Hybrid => {
                let local = format!(
                    "lokální partials ({}, {}, device={})",
                    inner.local.model,
                    inner.language,
                    inner
                        .worker
                        .as_ref()
                        .map(|worker| worker.device())
                        .unwrap_or(&inner.local.device)
                );
                match &inner.cloud_http {
                    Some(cfg) => format!(
                        "hybrid: {local} + finální cloud {} (model {})",
                        cfg.base_url, cfg.model
                    ),
                    None => format!("hybrid: {local} + finální lokálně (cloud HTTP není nastaven)"),
                }
            }
        }
    }

    /// True if the engine can produce fast partial transcripts.
    ///
    /// - `LocalGpu`, `LocalCpu`, `Hybrid`: true (local worker partials; callers should
    ///   throttle and skip a partial while the worker is busy with a final request).
    /// - `CloudStream`: true (interim results via [`crate::DeepgramSession`]; the
    ///   engine-level [`Self::transcribe_partial`] needs a live session and returns a clear
    ///   error).
    /// - `CloudHttp`: false (`transcribe_partial` falls back to a full HTTP request).
    /// - `NativeOnnx`: false.
    pub fn supports_partials(&self) -> bool {
        matches!(
            self.inner.kind,
            EngineKind::LocalGpu
                | EngineKind::LocalCpu
                | EngineKind::Hybrid
                | EngineKind::CloudStream
        )
    }

    /// Final transcript of a complete utterance (WAV mono 16 kHz PCM16).
    ///
    /// - Local engines use the persistent worker (serialized behind its mutex).
    /// - `CloudHttp` posts to the OpenAI-compatible endpoint.
    /// - `Hybrid` tries `cloud_http` first and silently falls back to the local worker on
    ///   any cloud error (or when `cloud_http` is `None`).
    /// - `CloudStream` returns a clear error: use [`crate::DeepgramSession`] for streaming.
    pub async fn transcribe(&self, wav: &[u8]) -> Result<Transcript, VoiceError> {
        match self.inner.kind {
            EngineKind::LocalGpu | EngineKind::LocalCpu => {
                transcribe_local(&self.worker()?, wav).await
            }
            EngineKind::CloudHttp => {
                let cfg = self.cloud_http()?;
                transcribe_wav(cfg, wav).await
            }
            EngineKind::Hybrid => {
                if let Some(cfg) = &self.inner.cloud_http {
                    if let Ok(transcript) = transcribe_wav(cfg, wav).await {
                        return Ok(transcript);
                    }
                }
                transcribe_local(&self.worker()?, wav).await
            }
            EngineKind::CloudStream => Err(VoiceError::SttConfig(
                "cloud-stream vyžaduje streamovací session (DeepgramSession); \
                 SttEngine::transcribe neumí dávkový přepis"
                    .to_string(),
            )),
            EngineKind::NativeOnnx => Err(VoiceError::SttConfig(NATIVE_ONNX_MESSAGE.to_string())),
        }
    }

    /// Fast partial transcript for streaming UI (sliding buffer).
    ///
    /// - Local engines and `Hybrid` run the local worker (serialized; skip if busy).
    /// - `CloudHttp` falls back to a full HTTP request (slow – callers should throttle).
    /// - `CloudStream` requires a [`crate::DeepgramSession`] and returns a clear error here.
    pub async fn transcribe_partial(&self, wav: &[u8]) -> Result<Transcript, VoiceError> {
        match self.inner.kind {
            EngineKind::LocalGpu | EngineKind::LocalCpu | EngineKind::Hybrid => {
                transcribe_local(&self.worker()?, wav).await
            }
            EngineKind::CloudHttp => {
                let cfg = self.cloud_http()?;
                transcribe_wav(cfg, wav).await
            }
            EngineKind::CloudStream => Err(VoiceError::SttConfig(
                "cloud-stream vyžaduje streamovací session (DeepgramSession)".to_string(),
            )),
            EngineKind::NativeOnnx => Err(VoiceError::SttConfig(NATIVE_ONNX_MESSAGE.to_string())),
        }
    }

    fn worker(&self) -> Result<Arc<LocalWorker>, VoiceError> {
        self.inner.worker.as_ref().map(Arc::clone).ok_or_else(|| {
            VoiceError::SttConfig(format!(
                "engine {} nemá spuštěný lokální worker",
                self.inner.kind
            ))
        })
    }

    fn cloud_http(&self) -> Result<&SttConfig, VoiceError> {
        self.inner.cloud_http.as_ref().ok_or_else(|| {
            VoiceError::SttConfig(format!(
                "engine {} nemá nastavenou cloud_http konfiguraci",
                self.inner.kind
            ))
        })
    }
}

async fn transcribe_local(worker: &Arc<LocalWorker>, wav: &[u8]) -> Result<Transcript, VoiceError> {
    LocalWorker::transcribe_wav_async(worker, wav.to_vec()).await
}

fn normalized_language(primary: &str, fallback: &str) -> String {
    let primary = primary.trim();
    if !primary.is_empty() {
        return primary.to_string();
    }
    let fallback = fallback.trim();
    if !fallback.is_empty() {
        return fallback.to_string();
    }
    "auto".to_string()
}

fn validate_http_config(cfg: &SttConfig) -> Result<(), VoiceError> {
    validate_base_url(&cfg.base_url)?;
    if cfg.model.trim().is_empty() {
        return Err(VoiceError::SttConfig(
            "model pro přepis řeči nesmí být prázdný".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn dummy_local() -> LocalSttConfig {
        LocalSttConfig {
            python: std::path::PathBuf::from(r"Z:\neexistujici\python.exe"),
            model: "small".to_string(),
            language: "cs".to_string(),
            device: "cpu".to_string(),
        }
    }

    fn http_config(base_url: String) -> SttConfig {
        SttConfig {
            base_url,
            api_key: Some("test-key".to_string()),
            model: "whisper-1".to_string(),
            language: Some("cs".to_string()),
            timeout: Duration::from_secs(5),
        }
    }

    fn stream_config() -> CloudStreamConfig {
        CloudStreamConfig {
            provider: "deepgram".to_string(),
            api_key: "test-key".to_string(),
            model: "nova-3".to_string(),
            language: "cs".to_string(),
        }
    }

    fn base_config(kind: EngineKind) -> EngineConfig {
        EngineConfig {
            kind,
            language: "cs".to_string(),
            local: dummy_local(),
            cloud_http: None,
            cloud_stream: None,
        }
    }

    async fn bounded<F: std::future::Future>(future: F) -> F::Output {
        tokio::time::timeout(Duration::from_secs(5), future)
            .await
            .expect("test operation timed out")
    }

    async fn spawn_mock_stt(
        response_text: &'static str,
        requests: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock STT server");
        let addr = listener.local_addr().expect("mock server address");
        let handle = tokio::spawn(async move {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().await.expect("accept request");
                let mut buffer = Vec::new();
                let mut temp = [0u8; 4096];
                let header_end;
                loop {
                    let read = stream.read(&mut temp).await.expect("read headers");
                    assert!(read > 0, "connection closed before headers");
                    buffer.extend_from_slice(&temp[..read]);
                    if let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        header_end = pos + 4;
                        break;
                    }
                }
                let headers = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
                let content_length: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse().ok())
                    .unwrap_or(0);
                while buffer.len() < header_end + content_length {
                    let read = stream.read(&mut temp).await.expect("read body");
                    assert!(read > 0, "connection closed before body");
                    buffer.extend_from_slice(&temp[..read]);
                }
                let body = format!(r#"{{"text":"{response_text}"}}"#);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write response");
                let _ = stream.flush().await;
            }
        });
        (format!("http://{addr}/v1"), handle)
    }

    #[test]
    fn engine_kind_kebab_roundtrip() {
        let pairs = [
            (EngineKind::LocalGpu, "local-gpu"),
            (EngineKind::LocalCpu, "local-cpu"),
            (EngineKind::NativeOnnx, "native-onnx"),
            (EngineKind::CloudHttp, "cloud-http"),
            (EngineKind::CloudStream, "cloud-stream"),
            (EngineKind::Hybrid, "hybrid"),
        ];
        for (kind, name) in pairs {
            assert_eq!(kind.as_str(), name);
            assert_eq!(kind.to_string(), name);
            assert_eq!(name.parse::<EngineKind>().unwrap(), kind);
            assert_eq!(format!(" {name} ").parse::<EngineKind>().unwrap(), kind);
            assert_eq!(name.to_uppercase().parse::<EngineKind>().unwrap(), kind);
        }
    }

    #[test]
    fn engine_kind_invalid_parse_is_config_error() {
        let error = "cloud-gpu".parse::<EngineKind>().expect_err("must fail");
        match &error {
            VoiceError::SttConfig(message) => {
                assert!(message.contains("cloud-gpu"), "message: {message}");
                assert!(message.contains("local-gpu"), "message: {message}");
            }
            other => panic!("expected SttConfig, got {other:?}"),
        }
        assert!("".parse::<EngineKind>().is_err());
    }

    #[test]
    fn native_onnx_returns_clear_error() {
        let error = SttEngine::from_config(base_config(EngineKind::NativeOnnx))
            .err()
            .expect("native-onnx must fail");
        match &error {
            VoiceError::SttConfig(message) => {
                assert!(
                    message.contains("Native ONNX engine se připravuje"),
                    "message: {message}"
                );
                assert!(message.contains("local-gpu"), "message: {message}");
            }
            other => panic!("expected SttConfig, got {other:?}"),
        }
    }

    #[test]
    fn cloud_http_requires_valid_config() {
        let error = SttEngine::from_config(base_config(EngineKind::CloudHttp))
            .err()
            .expect("missing cloud_http must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));

        let mut cfg = base_config(EngineKind::CloudHttp);
        cfg.cloud_http = Some(http_config("not a url".to_string()));
        let error = SttEngine::from_config(cfg)
            .err()
            .expect("bad base url must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));

        let mut cfg = base_config(EngineKind::CloudHttp);
        let mut http = http_config("http://127.0.0.1:8178/v1".to_string());
        http.model = "  ".to_string();
        cfg.cloud_http = Some(http);
        let error = SttEngine::from_config(cfg)
            .err()
            .expect("empty model must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));
    }

    #[test]
    fn cloud_stream_validates_config_without_network() {
        let error = SttEngine::from_config(base_config(EngineKind::CloudStream))
            .err()
            .expect("missing cloud_stream must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));

        let mut cfg = base_config(EngineKind::CloudStream);
        let mut stream = stream_config();
        stream.provider = "other".to_string();
        cfg.cloud_stream = Some(stream);
        let error = SttEngine::from_config(cfg)
            .err()
            .expect("bad provider must fail");
        match &error {
            VoiceError::SttConfig(message) => assert!(message.contains("deepgram")),
            other => panic!("expected SttConfig, got {other:?}"),
        }

        let mut cfg = base_config(EngineKind::CloudStream);
        let mut stream = stream_config();
        stream.api_key = "  ".to_string();
        cfg.cloud_stream = Some(stream);
        let error = SttEngine::from_config(cfg)
            .err()
            .expect("missing api key must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));
    }

    #[tokio::test]
    async fn cloud_stream_engine_requires_session_for_transcribe_and_partial() {
        let mut cfg = base_config(EngineKind::CloudStream);
        cfg.cloud_stream = Some(stream_config());
        let engine = SttEngine::from_config(cfg).expect("cloud-stream config is valid");
        assert_eq!(engine.kind(), EngineKind::CloudStream);
        assert!(engine.supports_partials());
        assert!(engine.describe().contains("deepgram"));
        assert!(engine.describe().contains("nova-3"));

        let wav = crate::encode_wav_pcm16_mono(&[0, 10], crate::SAMPLE_RATE);
        let error = bounded(engine.transcribe(&wav))
            .await
            .expect_err("batch transcribe must fail clearly");
        match &error {
            VoiceError::SttConfig(message) => {
                assert!(message.contains("streamovací session"), "message: {message}");
            }
            other => panic!("expected SttConfig, got {other:?}"),
        }
        let error = bounded(engine.transcribe_partial(&wav))
            .await
            .expect_err("partial without session must fail clearly");
        match &error {
            VoiceError::SttConfig(message) => {
                assert!(
                    message.contains("cloud-stream vyžaduje streamovací session"),
                    "message: {message}"
                );
            }
            other => panic!("expected SttConfig, got {other:?}"),
        }
    }

    #[test]
    fn cloud_stream_fills_language_from_engine_config() {
        let mut cfg = base_config(EngineKind::CloudStream);
        cfg.language = "auto".to_string();
        let mut stream = stream_config();
        stream.language.clear();
        cfg.cloud_stream = Some(stream);
        let engine = SttEngine::from_config(cfg).expect("valid config");
        assert!(engine.describe().contains("language auto"));
    }

    #[tokio::test]
    async fn cloud_http_engine_transcribes_and_partial_uses_http() {
        let (base, server) = spawn_mock_stt("Ahoj", 2).await;
        let mut cfg = base_config(EngineKind::CloudHttp);
        cfg.cloud_http = Some(http_config(base.clone()));
        let engine = SttEngine::from_config(cfg).expect("engine");
        assert_eq!(engine.kind(), EngineKind::CloudHttp);
        assert!(!engine.supports_partials());
        let description = engine.describe();
        assert!(description.contains("cloud-http"), "description: {description}");
        assert!(description.contains(&base), "description: {description}");
        assert!(description.contains("whisper-1"), "description: {description}");

        let wav = crate::encode_wav_pcm16_mono(&[0, 100, -100], crate::SAMPLE_RATE);
        let transcript = bounded(engine.transcribe(&wav))
            .await
            .expect("transcribe succeeds");
        assert_eq!(transcript, Transcript { text: "Ahoj".to_string() });
        let partial = bounded(engine.transcribe_partial(&wav))
            .await
            .expect("partial via HTTP succeeds");
        assert_eq!(partial, Transcript { text: "Ahoj".to_string() });
        bounded(server).await.expect("mock server task");
    }

    #[test]
    fn local_engines_without_python_fail_with_config_error() {
        for kind in [EngineKind::LocalGpu, EngineKind::LocalCpu, EngineKind::Hybrid] {
            let error = SttEngine::from_config(base_config(kind))
                .err()
                .expect("missing python must fail");
            assert!(
                matches!(error, VoiceError::SttConfig(_)),
                "{kind:?} gave {error:?}"
            );
        }
    }

    #[test]
    fn hybrid_with_valid_http_still_requires_local_python() {
        let mut cfg = base_config(EngineKind::Hybrid);
        cfg.cloud_http = Some(http_config("http://127.0.0.1:8178/v1".to_string()));
        let error = SttEngine::from_config(cfg)
            .err()
            .expect("missing python must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));
    }

    #[test]
    fn hybrid_rejects_invalid_http_config_early() {
        let mut cfg = base_config(EngineKind::Hybrid);
        cfg.cloud_http = Some(http_config("not a url".to_string()));
        let error = SttEngine::from_config(cfg)
            .err()
            .expect("bad http config must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));
    }

    #[test]
    fn engine_is_send_sync_and_clone() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SttEngine>();
        fn assert_clone<T: Clone>() {}
        assert_clone::<SttEngine>();
    }
}
