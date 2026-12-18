//! Cloud speech-to-text over an OpenAI-compatible `/audio/transcriptions` endpoint.

use std::time::Duration;

use serde_json::Value;

use crate::{Transcript, VoiceError};

/// Default transcription model when `PILOT_STT_MODEL` is unset.
pub const DEFAULT_STT_MODEL: &str = "whisper-1";
/// Default transcription language when `PILOT_STT_LANGUAGE` is unset.
pub const DEFAULT_STT_LANGUAGE: &str = "cs";
/// Default HTTP timeout when `PILOT_STT_TIMEOUT_SECS` is unset.
pub const DEFAULT_STT_TIMEOUT_SECS: u64 = 60;

const MAX_ERROR_SNIPPET_CHARS: usize = 240;

/// Configuration of the OpenAI-compatible transcription service.
#[derive(Debug, Clone)]
pub struct SttConfig {
    /// Base URL including the API version, e.g. `https://api.openai.com/v1`.
    pub base_url: String,
    /// Optional API key sent as `Authorization: Bearer <key>`.
    pub api_key: Option<String>,
    /// Model name, e.g. `whisper-1`.
    pub model: String,
    /// Optional language hint (`None` lets the server auto-detect).
    pub language: Option<String>,
    /// Total HTTP request timeout.
    pub timeout: Duration,
}

impl SttConfig {
    /// Build the config from environment variables:
    ///
    /// - `PILOT_STT_BASE_URL` (required; trailing `/` are trimmed)
    /// - `PILOT_STT_API_KEY` (optional)
    /// - `PILOT_STT_MODEL` (default `whisper-1`)
    /// - `PILOT_STT_LANGUAGE` (default `cs`; empty or `auto` disables the hint)
    /// - `PILOT_STT_TIMEOUT_SECS` (default `60`, must be a positive integer)
    pub fn from_env() -> Result<Self, VoiceError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup<F>(lookup: F) -> Result<Self, VoiceError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let base_url = lookup("PILOT_STT_BASE_URL")
            .map(|value| value.trim().trim_end_matches('/').to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                VoiceError::SttConfig(
                    "chybí proměnná prostředí PILOT_STT_BASE_URL (např. https://api.openai.com/v1)"
                        .to_string(),
                )
            })?;
        validate_base_url(&base_url)?;

        let api_key = lookup("PILOT_STT_API_KEY")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        let model = lookup("PILOT_STT_MODEL")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_STT_MODEL.to_string());

        let language = match lookup("PILOT_STT_LANGUAGE") {
            None => Some(DEFAULT_STT_LANGUAGE.to_string()),
            Some(raw) => {
                let value = raw.trim();
                if value.is_empty() || value.eq_ignore_ascii_case("auto") {
                    None
                } else {
                    Some(value.to_string())
                }
            }
        };

        let timeout = match lookup("PILOT_STT_TIMEOUT_SECS") {
            None => Duration::from_secs(DEFAULT_STT_TIMEOUT_SECS),
            Some(raw) => {
                let trimmed = raw.trim();
                let secs: u64 = trimmed.parse().map_err(|_| {
                    VoiceError::SttConfig(format!(
                        "PILOT_STT_TIMEOUT_SECS musí být kladné celé číslo v sekundách, ne `{trimmed}`"
                    ))
                })?;
                if secs == 0 {
                    return Err(VoiceError::SttConfig(
                        "PILOT_STT_TIMEOUT_SECS musí být větší než 0".to_string(),
                    ));
                }
                Duration::from_secs(secs)
            }
        };

        Ok(Self {
            base_url,
            api_key,
            model,
            language,
            timeout,
        })
    }
}

pub(crate) fn validate_base_url(base_url: &str) -> Result<(), VoiceError> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(VoiceError::SttConfig(
            "chybí adresa STT serveru (PILOT_STT_BASE_URL), např. https://api.openai.com/v1"
                .to_string(),
        ));
    }
    match reqwest::Url::parse(base) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.host_str().is_some() => Ok(()),
        _ => Err(VoiceError::SttConfig(format!(
            "neplatná adresa STT serveru `{base}` – očekávám http:// nebo https:// URL"
        ))),
    }
}

fn endpoint_url(base_url: &str) -> Result<String, VoiceError> {
    validate_base_url(base_url)?;
    Ok(format!(
        "{}/audio/transcriptions",
        base_url.trim().trim_end_matches('/')
    ))
}

fn format_timeout(timeout: Duration) -> String {
    if timeout.as_secs() > 0 {
        format!("{} s", timeout.as_secs())
    } else {
        format!("{} ms", timeout.as_millis())
    }
}

fn body_snippet(body: &str) -> String {
    let collapsed = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut snippet: String = collapsed.chars().take(MAX_ERROR_SNIPPET_CHARS).collect();
    if collapsed.chars().count() > MAX_ERROR_SNIPPET_CHARS {
        snippet.push('…');
    }
    snippet
}

/// POST a WAV file to `{base_url}/audio/transcriptions` as `multipart/form-data`
/// (`file` = `audio.wav` / `audio/wav`, `model`, and `language` when configured)
/// and return the trimmed transcript text.
///
/// Empty or whitespace-only transcriptions are returned as `Transcript { text: "" }`.
pub async fn transcribe_wav(cfg: &SttConfig, wav: &[u8]) -> Result<Transcript, VoiceError> {
    let endpoint = endpoint_url(&cfg.base_url)?;
    let model = cfg.model.trim();
    if model.is_empty() {
        return Err(VoiceError::SttConfig(
            "model pro přepis řeči nesmí být prázdný (PILOT_STT_MODEL)".to_string(),
        ));
    }

    let audio_part = reqwest::multipart::Part::bytes(wav.to_vec())
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(|error| {
            VoiceError::SttConfig(format!(
                "nepodařilo se sestavit audio část požadavku: {error}"
            ))
        })?;
    let mut form = reqwest::multipart::Form::new()
        .text("model", model.to_string())
        .part("file", audio_part);
    if let Some(language) = cfg
        .language
        .as_deref()
        .map(str::trim)
        .filter(|language| !language.is_empty())
    {
        form = form.text("language", language.to_string());
    }

    let mut builder = reqwest::Client::builder();
    if !cfg.timeout.is_zero() {
        builder = builder.timeout(cfg.timeout);
    }
    let client = builder.build().map_err(|error| {
        VoiceError::SttConfig(format!(
            "nepodařilo se připravit HTTP klienta pro přepis řeči: {error}"
        ))
    })?;

    let mut request = client.post(&endpoint).multipart(form);
    if let Some(api_key) = cfg
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        request = request.bearer_auth(api_key);
    }

    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            VoiceError::SttHttp(format!(
                "přepis řeči vypršel – STT server neodpověděl včas (limit {})",
                format_timeout(cfg.timeout)
            ))
        } else if error.is_connect() {
            VoiceError::SttHttp(format!(
                "nepodařilo se připojit k STT serveru {}: {error}",
                cfg.base_url.trim().trim_end_matches('/')
            ))
        } else {
            VoiceError::SttHttp(format!(
                "chyba při komunikaci se STT serverem {}: {error}",
                cfg.base_url.trim().trim_end_matches('/')
            ))
        }
    })?;

    let status = response.status();
    let body = response.text().await.map_err(|error| {
        VoiceError::SttHttp(format!(
            "nepodařilo se přečíst odpověď STT serveru (HTTP {}): {error}",
            status.as_u16()
        ))
    })?;

    if !status.is_success() {
        let snippet = body_snippet(&body);
        let message = if snippet.is_empty() {
            format!(
                "STT server vrátil HTTP {} (prázdná odpověď)",
                status.as_u16()
            )
        } else {
            format!("STT server vrátil HTTP {}: {snippet}", status.as_u16())
        };
        return Err(VoiceError::SttHttp(message));
    }

    let value: Value = serde_json::from_str(&body).map_err(|error| {
        VoiceError::SttModel(format!("odpověď STT serveru není platný JSON: {error}"))
    })?;
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .get("data")
                .and_then(|data| data.get("text"))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| {
            VoiceError::SttModel("v odpovědi STT serveru chybí textové pole `text`".to_string())
        })?;

    Ok(Transcript {
        text: text.trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    async fn bounded<F: std::future::Future>(future: F) -> F::Output {
        tokio::time::timeout(TEST_TIMEOUT, future)
            .await
            .expect("test operation timed out")
    }

    fn test_config(base_url: String) -> SttConfig {
        SttConfig {
            base_url,
            api_key: Some("test-key".to_string()),
            model: "whisper-1".to_string(),
            language: Some("cs".to_string()),
            timeout: Duration::from_secs(5),
        }
    }

    fn lookup_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[derive(Debug)]
    struct CapturedRequest {
        request_line: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl CapturedRequest {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }

        fn body_text(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    async fn read_http_request(stream: &mut TcpStream) -> CapturedRequest {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let read = stream.read(&mut chunk).await.expect("read request");
            assert!(read > 0, "connection closed before request headers arrived");
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = find_bytes(&buffer, b"\r\n\r\n") {
                break position + 4;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
        let mut lines = head.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_string();
        let headers: Vec<(String, String)> = lines
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some((name.trim().to_string(), value.trim().to_string()))
            })
            .collect();
        let content_length = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map(|(_, value)| value.parse::<usize>().expect("valid Content-Length"))
            .expect("request must carry Content-Length");
        while buffer.len() < header_end + content_length {
            let read = stream.read(&mut chunk).await.expect("read body");
            assert!(
                read > 0,
                "connection closed before request body was complete"
            );
            buffer.extend_from_slice(&chunk[..read]);
        }
        let body = buffer[header_end..header_end + content_length].to_vec();
        CapturedRequest {
            request_line,
            headers,
            body,
        }
    }

    async fn spawn_mock_stt(
        status_line: &'static str,
        response_body: &'static str,
    ) -> (String, tokio::task::JoinHandle<CapturedRequest>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock STT server");
        let addr = listener.local_addr().expect("mock server address");
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept request");
            let request = read_http_request(&mut stream).await;
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            let _ = stream.flush().await;
            request
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn transcribe_posts_multipart_and_returns_trimmed_text() {
        let (base, server) = spawn_mock_stt("200 OK", r#"{"text":"  Ahoj světe \n"}"#).await;
        let wav = crate::encode_wav_pcm16_mono(&[0, 100, -100, 3200], crate::SAMPLE_RATE);
        // Trailing slash on base_url must not produce a double slash in the path.
        let cfg = test_config(format!("{base}/v1/"));

        let transcript = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect("transcription succeeds");
        assert_eq!(
            transcript,
            Transcript {
                text: "Ahoj světe".to_string()
            }
        );

        let request = bounded(server).await.expect("mock server task");
        assert!(
            request
                .request_line
                .starts_with("POST /v1/audio/transcriptions HTTP/1.1"),
            "unexpected request line: {}",
            request.request_line
        );
        assert_eq!(request.header("authorization"), Some("Bearer test-key"));
        let content_type = request.header("content-type").unwrap_or_default();
        assert!(
            content_type.starts_with("multipart/form-data; boundary="),
            "unexpected content-type: {content_type}"
        );

        let body = request.body_text();
        assert!(body.contains("name=\"file\""), "missing file part: {body}");
        assert!(
            body.contains("filename=\"audio.wav\""),
            "missing filename: {body}"
        );
        assert!(
            body.contains("Content-Type: audio/wav"),
            "missing wav mime: {body}"
        );
        assert!(
            body.contains("name=\"model\""),
            "missing model part: {body}"
        );
        assert!(body.contains("whisper-1"), "missing model value: {body}");
        assert!(
            body.contains("name=\"language\""),
            "missing language part: {body}"
        );
        assert!(
            body.contains("\r\n\r\ncs\r\n"),
            "missing language value: {body}"
        );
        assert!(
            find_bytes(&request.body, &wav).is_some(),
            "request body must contain the WAV bytes verbatim"
        );
    }

    #[tokio::test]
    async fn transcribe_omits_auth_and_language_when_unset_and_accepts_data_envelope() {
        let (base, server) = spawn_mock_stt("200 OK", r#"{"data":{"text":" Test 123 "}}"#).await;
        let wav = crate::encode_wav_pcm16_mono(&[1, 2, 3], crate::SAMPLE_RATE);
        let cfg = SttConfig {
            base_url: format!("{base}/v1"),
            api_key: None,
            model: "whisper-large-v3".to_string(),
            language: None,
            timeout: Duration::from_secs(5),
        };

        let transcript = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect("transcription succeeds");
        assert_eq!(transcript.text, "Test 123");

        let request = bounded(server).await.expect("mock server task");
        assert!(request
            .request_line
            .starts_with("POST /v1/audio/transcriptions HTTP/1.1"));
        assert_eq!(request.header("authorization"), None);
        let body = request.body_text();
        assert!(body.contains("name=\"model\""));
        assert!(body.contains("whisper-large-v3"));
        assert!(
            !body.contains("name=\"language\""),
            "language must be omitted: {body}"
        );
        assert!(body.contains("filename=\"audio.wav\""));
        assert!(find_bytes(&request.body, &wav).is_some());
    }

    #[tokio::test]
    async fn transcribe_whitespace_text_returns_empty_transcript() {
        let (base, server) = spawn_mock_stt("200 OK", r#"{"text":"   \n\t "}"#).await;
        let cfg = test_config(format!("{base}/v1"));
        let wav = crate::encode_wav_pcm16_mono(&[], crate::SAMPLE_RATE);

        let transcript = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect("empty transcript is not an error");
        assert_eq!(transcript.text, "");
        assert_eq!(
            transcript,
            Transcript {
                text: String::new()
            }
        );
        let _ = bounded(server).await.expect("mock server task");
    }

    #[tokio::test]
    async fn transcribe_non_2xx_is_stt_http_with_status_and_snippet() {
        let (base, server) = spawn_mock_stt(
            "401 Unauthorized",
            r#"{"error":{"message":"Incorrect API key provided"}}"#,
        )
        .await;
        let cfg = test_config(format!("{base}/v1"));
        let wav = crate::encode_wav_pcm16_mono(&[5], crate::SAMPLE_RATE);

        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("401 must fail");
        match &error {
            VoiceError::SttHttp(message) => {
                assert!(message.contains("401"), "message misses status: {message}");
                assert!(
                    message.contains("Incorrect API key provided"),
                    "message misses body snippet: {message}"
                );
            }
            other => panic!("expected SttHttp, got {other:?}"),
        }
        let request = bounded(server).await.expect("mock server task");
        assert_eq!(request.header("authorization"), Some("Bearer test-key"));
    }

    #[tokio::test]
    async fn transcribe_non_2xx_with_empty_body_still_reports_status() {
        let (base, server) = spawn_mock_stt("500 Internal Server Error", "").await;
        let cfg = test_config(format!("{base}/v1"));
        let wav = crate::encode_wav_pcm16_mono(&[], crate::SAMPLE_RATE);

        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("500 must fail");
        match &error {
            VoiceError::SttHttp(message) => {
                assert!(message.contains("500"), "message misses status: {message}");
            }
            other => panic!("expected SttHttp, got {other:?}"),
        }
        let _ = bounded(server).await.expect("mock server task");
    }

    #[tokio::test]
    async fn transcribe_invalid_json_and_missing_text_are_model_errors() {
        let (base, server) = spawn_mock_stt("200 OK", "<html>not json</html>").await;
        let cfg = test_config(format!("{base}/v1"));
        let wav = crate::encode_wav_pcm16_mono(&[], crate::SAMPLE_RATE);
        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("invalid JSON must fail");
        assert!(matches!(error, VoiceError::SttModel(_)), "got {error:?}");
        let _ = bounded(server).await.expect("mock server task");

        let (base, server) = spawn_mock_stt("200 OK", r#"{"foo":"bar"}"#).await;
        let cfg = test_config(format!("{base}/v1"));
        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("missing text must fail");
        match &error {
            VoiceError::SttModel(message) => {
                assert!(message.contains("text"), "message: {message}");
            }
            other => panic!("expected SttModel, got {other:?}"),
        }
        let _ = bounded(server).await.expect("mock server task");
    }

    #[tokio::test]
    async fn transcribe_rejects_empty_or_invalid_base_url_without_network() {
        let wav = crate::encode_wav_pcm16_mono(&[], crate::SAMPLE_RATE);
        for base_url in ["", "   ", "///"] {
            let mut cfg = test_config(base_url.to_string());
            cfg.timeout = Duration::from_millis(100);
            let error = bounded(transcribe_wav(&cfg, &wav))
                .await
                .expect_err("empty base_url must fail");
            assert!(
                matches!(error, VoiceError::SttConfig(_)),
                "base_url {base_url:?} gave {error:?}"
            );
        }
        let cfg = test_config("not a url".to_string());
        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("invalid base_url must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)), "got {error:?}");

        let mut cfg = test_config("http://127.0.0.1:1/v1".to_string());
        cfg.model = "   ".to_string();
        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("empty model must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)), "got {error:?}");
    }

    #[tokio::test]
    async fn transcribe_timeout_and_connection_refused_are_stt_http_errors() {
        // Server accepts the connection but never answers → client timeout.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind silent server");
        let addr = listener.local_addr().expect("address");
        let hang = tokio::spawn(async move {
            if let Ok((_stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
        let mut cfg = test_config(format!("http://{addr}/v1"));
        cfg.timeout = Duration::from_millis(150);
        let wav = crate::encode_wav_pcm16_mono(&[1, 2], crate::SAMPLE_RATE);
        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("timeout must fail");
        hang.abort();
        match &error {
            VoiceError::SttHttp(message) => {
                assert!(message.contains("vypršel"), "message: {message}");
            }
            other => panic!("expected SttHttp, got {other:?}"),
        }

        // Reserve a port, then close it so connecting is refused immediately.
        let closed_port = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind temp listener");
            listener.local_addr().expect("address").port()
        };
        let mut cfg = test_config(format!("http://127.0.0.1:{closed_port}/v1"));
        cfg.timeout = Duration::from_secs(3);
        let error = bounded(transcribe_wav(&cfg, &wav))
            .await
            .expect_err("refused connection must fail");
        match &error {
            VoiceError::SttHttp(message) => {
                assert!(message.contains("STT server"), "message: {message}");
            }
            other => panic!("expected SttHttp, got {other:?}"),
        }
    }

    #[test]
    fn config_from_lookup_uses_defaults() {
        let cfg = SttConfig::from_lookup(lookup_from(&[(
            "PILOT_STT_BASE_URL",
            "  https://api.openai.com/v1/  ",
        )]))
        .expect("defaults are valid");
        assert_eq!(cfg.base_url, "https://api.openai.com/v1");
        assert_eq!(cfg.api_key, None);
        assert_eq!(cfg.model, "whisper-1");
        assert_eq!(cfg.language.as_deref(), Some("cs"));
        assert_eq!(cfg.timeout, Duration::from_secs(60));
    }

    #[test]
    fn config_from_lookup_trims_and_overrides() {
        let cfg = SttConfig::from_lookup(lookup_from(&[
            ("PILOT_STT_BASE_URL", "http://127.0.0.1:8080/v1///"),
            ("PILOT_STT_API_KEY", "  sk-test  "),
            ("PILOT_STT_MODEL", " whisper-large-v3 "),
            ("PILOT_STT_LANGUAGE", " en "),
            ("PILOT_STT_TIMEOUT_SECS", " 15 "),
        ]))
        .expect("custom config is valid");
        assert_eq!(cfg.base_url, "http://127.0.0.1:8080/v1");
        assert_eq!(cfg.api_key.as_deref(), Some("sk-test"));
        assert_eq!(cfg.model, "whisper-large-v3");
        assert_eq!(cfg.language.as_deref(), Some("en"));
        assert_eq!(cfg.timeout, Duration::from_secs(15));

        // Blank optional values fall back to defaults / None.
        let cfg = SttConfig::from_lookup(lookup_from(&[
            ("PILOT_STT_BASE_URL", "https://stt.example.test/v1"),
            ("PILOT_STT_API_KEY", "   "),
            ("PILOT_STT_MODEL", "  "),
            ("PILOT_STT_LANGUAGE", "auto"),
        ]))
        .expect("blank optionals are fine");
        assert_eq!(cfg.api_key, None);
        assert_eq!(cfg.model, "whisper-1");
        assert_eq!(cfg.language, None);

        let cfg = SttConfig::from_lookup(lookup_from(&[
            ("PILOT_STT_BASE_URL", "https://stt.example.test/v1"),
            ("PILOT_STT_LANGUAGE", "   "),
        ]))
        .expect("blank language means auto");
        assert_eq!(cfg.language, None);
    }

    #[test]
    fn config_from_lookup_rejects_missing_or_bad_values() {
        let error = SttConfig::from_lookup(lookup_from(&[])).expect_err("base_url is required");
        match &error {
            VoiceError::SttConfig(message) => {
                assert!(message.contains("PILOT_STT_BASE_URL"), "message: {message}");
            }
            other => panic!("expected SttConfig, got {other:?}"),
        }

        for base in ["", "   ", "ftp://example.test/v1", "not a url"] {
            let error = SttConfig::from_lookup(lookup_from(&[("PILOT_STT_BASE_URL", base)]))
                .expect_err("bad base_url must fail");
            assert!(
                matches!(error, VoiceError::SttConfig(_)),
                "base {base:?} gave {error:?}"
            );
        }

        for bad_timeout in ["abc", "-5", "0"] {
            let error = SttConfig::from_lookup(lookup_from(&[
                ("PILOT_STT_BASE_URL", "https://stt.example.test/v1"),
                ("PILOT_STT_TIMEOUT_SECS", bad_timeout),
            ]))
            .expect_err("bad timeout must fail");
            assert!(
                matches!(error, VoiceError::SttConfig(_)),
                "timeout {bad_timeout:?} gave {error:?}"
            );
        }
    }
}
