//! Deepgram streaming speech-to-text over a WebSocket (`wss://api.deepgram.com/v1/listen`).
//!
//! [`DeepgramSession`] accepts 16 kHz mono PCM16 chunks via [`DeepgramSession::send_pcm`],
//! yields interim/final results via [`DeepgramSession::next_partial`] and produces the final
//! transcript via [`DeepgramSession::finish`]. Pure URL/JSON helpers are unit-tested without
//! touching the network.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{Sink, SinkExt, StreamExt};
use reqwest::Url;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::engine::CloudStreamConfig;
use crate::{Transcript, VoiceError};

/// Deepgram model used when [`CloudStreamConfig::model`] is empty.
pub const DEEPGRAM_DEFAULT_MODEL: &str = "nova-3";
const DEEPGRAM_LISTEN_URL: &str = "wss://api.deepgram.com/v1/listen";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const WS_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const FINISH_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time [`DeepgramLive::finish`] waits for Deepgram to flush finals after CloseStream.
const LIVE_FINISH_TIMEOUT: Duration = Duration::from_secs(4);
/// Maximum time [`DeepgramLive::finish`] waits for the writer task to send its close frame.
const LIVE_WRITER_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const LIVE_EVENT_CAPACITY: usize = 128;
const LIVE_AUDIO_QUEUE_CAPACITY: usize = 1024;
const CLOSE_STREAM_MESSAGE: &str = r#"{"type":"CloseStream"}"#;

/// One streaming partial (or final segment) returned by Deepgram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialResult {
    /// Trimmed transcript text of the segment.
    pub text: String,
    /// True when Deepgram marked the segment as final (`is_final` or `speech_final`).
    pub is_final: bool,
}

/// Validate the cloud-stream config and build the Deepgram listen URL.
///
/// Query parameters follow the Deepgram streaming API:
/// `model={model|nova-3}&language={cs}&interim_results=true&smart_format=true&encoding=linear16&sample_rate=16000&channels=1`.
/// An empty language defaults to `cs`; `auto` omits `language` and sets `detect_language=true`.
pub fn deepgram_listen_url(cfg: &CloudStreamConfig) -> Result<String, VoiceError> {
    let provider = cfg.provider.trim();
    if !provider.eq_ignore_ascii_case("deepgram") {
        return Err(VoiceError::SttConfig(format!(
            "nepodporovaný cloud-stream provider `{}` (podporuji jen `deepgram`)",
            if provider.is_empty() {
                "(prázdný)"
            } else {
                provider
            }
        )));
    }
    let model = cfg.model.trim();
    let model = if model.is_empty() {
        DEEPGRAM_DEFAULT_MODEL
    } else {
        model
    };
    let mut url = Url::parse(DEEPGRAM_LISTEN_URL)
        .map_err(|error| VoiceError::SttConfig(format!("neplatná Deepgram URL: {error}")))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("model", model);
        let language = cfg.language.trim();
        if language.is_empty() {
            query.append_pair("language", "cs");
        } else if language.eq_ignore_ascii_case("auto") {
            query.append_pair("detect_language", "true");
        } else {
            query.append_pair("language", language);
        }
        query.append_pair("interim_results", "true");
        query.append_pair("smart_format", "true");
        query.append_pair("encoding", "linear16");
        query.append_pair("sample_rate", "16000");
        query.append_pair("channels", "1");
    }
    Ok(url.to_string())
}

/// Validate provider/api key and URL for Deepgram without connecting.
pub fn validate_deepgram_config(cfg: &CloudStreamConfig) -> Result<(), VoiceError> {
    let _ = deepgram_listen_url(cfg)?;
    if cfg.api_key.trim().is_empty() {
        return Err(VoiceError::SttConfig(
            "cloud-stream (deepgram) vyžaduje API klíč".to_string(),
        ));
    }
    Ok(())
}

/// Parse one Deepgram JSON text message.
///
/// Returns `Ok(None)` for messages without a non-empty transcript (metadata, keepalive, empty
/// results). Errors are returned for invalid JSON and Deepgram error payloads.
pub fn parse_deepgram_message(message: &str) -> Result<Option<PartialResult>, VoiceError> {
    let value: Value = serde_json::from_str(message)
        .map_err(|error| VoiceError::SttModel(format!("Deepgram poslal neplatný JSON: {error}")))?;
    let object = value.as_object().ok_or_else(|| {
        VoiceError::SttModel("Deepgram zpráva není JSON objekt".to_string())
    })?;

    let is_error_type = object
        .get("type")
        .and_then(Value::as_str)
        .map(|kind| kind.eq_ignore_ascii_case("error"))
        .unwrap_or(false);
    if is_error_type || object.contains_key("error") {
        let detail = object
            .get("err_msg")
            .or_else(|| object.get("message"))
            .or_else(|| object.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("neznámá chyba");
        return Err(VoiceError::SttHttp(format!(
            "Deepgram vrátil chybu: {detail}"
        )));
    }

    let transcript = object
        .get("channel")
        .and_then(|channel| channel.get("alternatives"))
        .and_then(Value::as_array)
        .and_then(|alternatives| alternatives.first())
        .and_then(|alternative| alternative.get("transcript"))
        .and_then(Value::as_str);
    let Some(transcript) = transcript else {
        return Ok(None);
    };
    let text = transcript.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let is_final = object
        .get("is_final")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || object
            .get("speech_final")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    Ok(Some(PartialResult {
        text: text.to_string(),
        is_final,
    }))
}

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn pcm16_le_bytes(samples: &[i16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// Build the WebSocket upgrade request with `Authorization: Token <api_key>`.
fn build_deepgram_request(url: &str, api_key: &str) -> Result<Request, VoiceError> {
    let mut request = url.into_client_request().map_err(|error| {
        VoiceError::SttConfig(format!(
            "nepodařilo se sestavit WebSocket požadavek pro Deepgram: {error}"
        ))
    })?;
    let header_value = HeaderValue::from_str(&format!("Token {api_key}")).map_err(|error| {
        VoiceError::SttConfig(format!(
            "neplatný Deepgram API klíč pro HTTP hlavičku: {error}"
        ))
    })?;
    request
        .headers_mut()
        .insert("Authorization", header_value);
    Ok(request)
}

/// Open the Deepgram WebSocket with a bounded connect timeout.
async fn open_deepgram_ws(url: &str, api_key: &str) -> Result<WsStream, VoiceError> {
    let request = build_deepgram_request(url, api_key)?;
    let connect = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request))
        .await
        .map_err(|_| {
            VoiceError::SttHttp(format!(
                "připojení k Deepgram WebSocket vypršelo ({} s)",
                CONNECT_TIMEOUT.as_secs()
            ))
        })?;
    let (stream, _response) = connect.map_err(|error| {
        VoiceError::SttHttp(format!(
            "nepodařilo se připojit k Deepgram WebSocket: {error}"
        ))
    })?;
    Ok(stream)
}

/// Send one WebSocket message with [`WS_SEND_TIMEOUT`] so a stalled socket never hangs.
async fn send_ws_message<S>(sink: &mut S, message: Message) -> Result<(), String>
where
    S: Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    match tokio::time::timeout(WS_SEND_TIMEOUT, sink.send(message)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!(
            "odeslání zprávy do Deepgram vypršelo ({} s)",
            WS_SEND_TIMEOUT.as_secs()
        )),
    }
}

/// Live Deepgram WebSocket session for streaming 16 kHz mono PCM16 audio.
///
/// Usage in async code:
/// 1. `DeepgramSession::connect(&cfg).await`
/// 2. Feed microphone chunks with `send_pcm(&samples).await`
/// 3. Poll `next_partial().await` for interim/final segments (call in a select/loop)
/// 4. Call `finish().await` to flush `CloseStream` and get the complete finalized transcript.
///
/// Finalized segments returned by `next_partial` are accumulated internally so `finish()`
/// always returns the complete utterance text.
pub struct DeepgramSession {
    stream: WsStream,
    accumulated: String,
    finished: bool,
    final_transcript: Option<Transcript>,
}

impl DeepgramSession {
    /// Connect to Deepgram with `Authorization: Token <api_key>`.
    pub async fn connect(cfg: &CloudStreamConfig) -> Result<Self, VoiceError> {
        validate_deepgram_config(cfg)?;
        let url = deepgram_listen_url(cfg)?;
        let stream = open_deepgram_ws(&url, cfg.api_key.trim()).await?;
        Ok(Self {
            stream,
            accumulated: String::new(),
            finished: false,
            final_transcript: None,
        })
    }

    /// Send a chunk of 16 kHz mono PCM16 samples as a binary WebSocket frame.
    ///
    /// The send is bounded by `WS_SEND_TIMEOUT` so a stalled socket cannot hang the caller.
    pub async fn send_pcm(&mut self, samples: &[i16]) -> Result<(), VoiceError> {
        if samples.is_empty() {
            return Ok(());
        }
        let bytes = pcm16_le_bytes(samples);
        send_ws_message(&mut self.stream, Message::Binary(bytes.into()))
            .await
            .map_err(|error| {
                VoiceError::SttHttp(format!(
                    "nepodařilo se odeslat audio do Deepgram: {error}"
                ))
            })
    }

    /// Wait for the next non-empty Deepgram transcript segment.
    ///
    /// Returns `Ok(None)` when the stream closes. Intermediate empty/metadata messages are
    /// skipped. Final segments are appended to the session transcript.
    pub async fn next_partial(&mut self) -> Result<Option<PartialResult>, VoiceError> {
        loop {
            let message = match self.stream.next().await {
                Some(Ok(message)) => message,
                Some(Err(error)) => {
                    return Err(VoiceError::SttHttp(format!(
                        "chyba Deepgram streamu: {error}"
                    )));
                }
                None => return Ok(None),
            };
            match message {
                Message::Text(text) => match parse_deepgram_message(text.as_str())? {
                    Some(result) => {
                        if result.is_final && !result.text.is_empty() {
                            append_final_segment(&mut self.accumulated, &result.text);
                        }
                        return Ok(Some(result));
                    }
                    None => continue,
                },
                Message::Ping(payload) => {
                    // Queue/send a pong so the connection stays alive while we wait.
                    let _ = send_ws_message(&mut self.stream, Message::Pong(payload)).await;
                }
                Message::Close(_) => return Ok(None),
                _ => {}
            }
        }
    }

    /// Flush the stream (`{"type":"CloseStream"}`), collect remaining final segments and
    /// return the complete finalized transcript. Safe to call more than once.
    pub async fn finish(&mut self) -> Result<Transcript, VoiceError> {
        if let Some(transcript) = &self.final_transcript {
            return Ok(transcript.clone());
        }
        if !self.finished {
            self.finished = true;
            let send_result =
                send_ws_message(&mut self.stream, Message::Text(CLOSE_STREAM_MESSAGE.into()))
                    .await;
            if let Err(error) = send_result {
                if self.accumulated.trim().is_empty() {
                    return Err(VoiceError::SttHttp(format!(
                        "nepodařilo se ukončit Deepgram stream: {error}"
                    )));
                }
            } else {
                let collect = async {
                    loop {
                        match self.next_partial().await {
                            Ok(Some(_)) => continue,
                            Ok(None) => break,
                            Err(error) => return Err(error),
                        }
                    }
                    Ok::<(), VoiceError>(())
                };
                // Some servers close right after CloseStream; if they do not, or the
                // collection errors/times out, keep whatever finalized segments we already
                // accumulated instead of losing the transcript.
                let _ = tokio::time::timeout(FINISH_TIMEOUT, collect).await;
            }
            // Close handshake is best-effort and bounded so finish() cannot hang.
            let _ = tokio::time::timeout(WS_SEND_TIMEOUT, self.stream.close(None)).await;
        }
        let transcript = Transcript {
            text: self.accumulated.trim().to_string(),
        };
        self.final_transcript = Some(transcript.clone());
        Ok(transcript)
    }
}

/// Event emitted by a live [`DeepgramLive`] stream, polled with [`DeepgramLive::try_recv`].
///
/// - `Partial { is_final: false }` carries the current interim segment text.
/// - `Partial { is_final: true }` carries the accumulated finalized transcript so far after
///   each finalized Deepgram segment (`is_final` / `speech_final`).
/// - `Final` carries the complete accumulated transcript when Deepgram closes the stream.
/// - `Error` reports a server/parse/transport error; the accumulated transcript is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEvent {
    /// Interim text of the current segment, or the accumulated finalized transcript.
    Partial { text: String, is_final: bool },
    /// Complete finalized transcript emitted when the server closes the stream.
    Final { text: String },
    /// Error reported by the server, in parsing, or on the WebSocket transport.
    Error { message: String },
}

/// Commands sent from the session handle / reader task to the writer task.
enum WriterCommand {
    CloseStream,
    Close,
}

#[derive(Default)]
struct LiveState {
    accumulated: Mutex<String>,
    last_error: Mutex<Option<String>>,
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl LiveState {
    fn accumulated(&self) -> String {
        lock_or_recover(&self.accumulated).clone()
    }

    fn append_final(&self, segment: &str) -> String {
        let mut accumulated = lock_or_recover(&self.accumulated);
        append_final_segment(&mut accumulated, segment);
        accumulated.clone()
    }

    fn record_error(&self, message: String) {
        let mut slot = lock_or_recover(&self.last_error);
        if slot.is_none() {
            *slot = Some(message);
        }
    }

    fn last_error(&self) -> Option<String> {
        lock_or_recover(&self.last_error).clone()
    }
}

fn emit_event(event_tx: &mpsc::Sender<LiveEvent>, event: LiveEvent) {
    // Never block the reader/writer tasks on a slow consumer; the accumulated transcript lives
    // in LiveState so finish() is unaffected by dropped intermediate events.
    let _ = event_tx.try_send(event);
}

fn fail_live_writer(state: &LiveState, event_tx: &mpsc::Sender<LiveEvent>, message: String) {
    state.record_error(message.clone());
    emit_event(event_tx, LiveEvent::Error { message });
}

async fn live_reader_task(
    mut read: SplitStream<WsStream>,
    state: Arc<LiveState>,
    event_tx: mpsc::Sender<LiveEvent>,
    control_tx: mpsc::UnboundedSender<WriterCommand>,
    mut writer_shutdown: watch::Receiver<bool>,
) {
    let mut clean_close = false;
    loop {
        if *writer_shutdown.borrow() {
            break;
        }
        let next = tokio::select! {
            biased;
            changed = writer_shutdown.changed() => {
                if changed.is_err() || *writer_shutdown.borrow() {
                    break;
                }
                continue;
            }
            next = read.next() => next,
        };
        let message = match next {
            Some(Ok(message)) => message,
            Some(Err(error)) => {
                let message = format!("chyba Deepgram streamu: {error}");
                state.record_error(message.clone());
                emit_event(&event_tx, LiveEvent::Error { message });
                break;
            }
            None => {
                clean_close = true;
                break;
            }
        };
        match message {
            Message::Text(text) => match parse_deepgram_message(text.as_str()) {
                Ok(Some(result)) => {
                    if result.is_final {
                        let accumulated = state.append_final(&result.text);
                        emit_event(
                            &event_tx,
                            LiveEvent::Partial {
                                text: accumulated,
                                is_final: true,
                            },
                        );
                    } else {
                        emit_event(
                            &event_tx,
                            LiveEvent::Partial {
                                text: result.text,
                                is_final: false,
                            },
                        );
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    let message = error.to_string();
                    state.record_error(message.clone());
                    emit_event(&event_tx, LiveEvent::Error { message });
                }
            },
            // tungstenite answers Ping frames with a Pong automatically and flushes it on the
            // next read/flush, so no manual Pong is queued here (that would send it twice).
            Message::Ping(_) => {}
            Message::Pong(_) => {}
            Message::Close(_) => {
                clean_close = true;
                break;
            }
            _ => {}
        }
    }
    if clean_close && state.last_error().is_none() {
        emit_event(
            &event_tx,
            LiveEvent::Final {
                text: state.accumulated(),
            },
        );
    }
    // Ask the writer to send a close frame and stop (best-effort if it already exited).
    let _ = control_tx.send(WriterCommand::Close);
}

async fn live_writer_task(
    mut write: SplitSink<WsStream, Message>,
    mut audio_rx: mpsc::Receiver<Vec<u8>>,
    mut control_rx: mpsc::UnboundedReceiver<WriterCommand>,
    state: Arc<LiveState>,
    event_tx: mpsc::Sender<LiveEvent>,
    writer_shutdown: watch::Sender<bool>,
) {
    let mut failed = false;
    'outer: loop {
        tokio::select! {
            biased;
            control = control_rx.recv() => match control {
                Some(WriterCommand::CloseStream) => {
                    // FIFO: flush audio queued before finish() before asking Deepgram to finalize.
                    let mut audio_failed = false;
                    while let Ok(bytes) = audio_rx.try_recv() {
                        if let Err(error) = send_ws_message(
                            &mut write,
                            Message::Binary(bytes.into()),
                        )
                        .await
                        {
                            fail_live_writer(
                                &state,
                                &event_tx,
                                format!("nepodařilo se odeslat audio do Deepgram: {error}"),
                            );
                            audio_failed = true;
                            break;
                        }
                    }
                    if audio_failed {
                        failed = true;
                        break 'outer;
                    }
                    if let Err(error) = send_ws_message(
                        &mut write,
                        Message::Text(CLOSE_STREAM_MESSAGE.into()),
                    )
                    .await
                    {
                        fail_live_writer(
                            &state,
                            &event_tx,
                            format!("nepodařilo se ukončit Deepgram stream: {error}"),
                        );
                        failed = true;
                        break 'outer;
                    }
                }
                Some(WriterCommand::Close) => {
                    // Best-effort close frame; bounded so the writer cannot hang on shutdown.
                    let _ = send_ws_message(&mut write, Message::Close(None)).await;
                    let _ = tokio::time::timeout(LIVE_WRITER_CLOSE_TIMEOUT, write.flush()).await;
                    break 'outer;
                }
                None => break 'outer,
            },
            audio = audio_rx.recv() => match audio {
                Some(bytes) => {
                    if let Err(error) =
                        send_ws_message(&mut write, Message::Binary(bytes.into())).await
                    {
                        fail_live_writer(
                            &state,
                            &event_tx,
                            format!("nepodařilo se odeslat audio do Deepgram: {error}"),
                        );
                        failed = true;
                        break 'outer;
                    }
                }
                None => break 'outer,
            },
        }
    }
    if failed {
        // Stop the reader even if the socket never delivers a close/error frame.
        let _ = writer_shutdown.send(true);
    }
}

/// Live, non-blocking Deepgram session intended for a tokio voice loop / VAD loop.
///
/// Unlike [`DeepgramSession`], which exposes async `send_pcm` / `next_partial`, this handle
/// spawns internal reader and writer tasks:
/// - [`DeepgramLive::send_samples`] only queues PCM16 into a bounded channel (never awaits).
/// - [`DeepgramLive::try_recv`] polls events without blocking (call it from the VAD loop).
/// - [`DeepgramLive::finish`] flushes audio, sends `CloseStream`, waits at most
///   `LIVE_FINISH_TIMEOUT` for final segments and returns the accumulated transcript, or an
///   error when no final transcript was produced (e.g. server error/close or empty stream).
/// - [`DeepgramLive::abort`] (and `Drop`) immediately aborts the background tasks.
pub struct DeepgramLive {
    audio_tx: mpsc::Sender<Vec<u8>>,
    control_tx: mpsc::UnboundedSender<WriterCommand>,
    event_rx: mpsc::Receiver<LiveEvent>,
    state: Arc<LiveState>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
}

impl DeepgramLive {
    /// Connect to Deepgram (same URL/auth as [`DeepgramSession::connect`]) and spawn the
    /// internal reader/writer tasks.
    pub async fn connect(cfg: &CloudStreamConfig) -> Result<Self, VoiceError> {
        validate_deepgram_config(cfg)?;
        let url = deepgram_listen_url(cfg)?;
        let stream = open_deepgram_ws(&url, cfg.api_key.trim()).await?;
        Ok(Self::start(stream))
    }

    /// Connect to an explicit WebSocket URL (tests, mock servers or proxies) with the same
    /// provider/API-key validation and `Authorization: Token <api_key>` header.
    pub async fn connect_with_url(
        cfg: &CloudStreamConfig,
        url: &str,
    ) -> Result<Self, VoiceError> {
        validate_deepgram_config(cfg)?;
        let stream = open_deepgram_ws(url, cfg.api_key.trim()).await?;
        Ok(Self::start(stream))
    }

    fn start(stream: WsStream) -> Self {
        let (write, read) = stream.split();
        let (audio_tx, audio_rx) = mpsc::channel::<Vec<u8>>(LIVE_AUDIO_QUEUE_CAPACITY);
        let (control_tx, control_rx) = mpsc::unbounded_channel::<WriterCommand>();
        let (event_tx, event_rx) = mpsc::channel::<LiveEvent>(LIVE_EVENT_CAPACITY);
        let (writer_shutdown_tx, writer_shutdown_rx) = watch::channel(false);
        let state = Arc::new(LiveState::default());
        let reader = tokio::spawn(live_reader_task(
            read,
            Arc::clone(&state),
            event_tx.clone(),
            control_tx.clone(),
            writer_shutdown_rx,
        ));
        let writer = tokio::spawn(live_writer_task(
            write,
            audio_rx,
            control_rx,
            Arc::clone(&state),
            event_tx,
            writer_shutdown_tx,
        ));
        Self {
            audio_tx,
            control_tx,
            event_rx,
            state,
            reader: Some(reader),
            writer: Some(writer),
        }
    }

    /// Queue PCM16 samples for sending without awaiting.
    ///
    /// Returns an error when the stream is closed or the bounded audio queue is full.
    pub fn send_samples(&self, samples: &[i16]) -> Result<(), VoiceError> {
        if samples.is_empty() {
            return Ok(());
        }
        let bytes = pcm16_le_bytes(samples);
        self.audio_tx.try_send(bytes).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => VoiceError::SttHttp(
                "fronta zvuku pro Deepgram je plná, vzorek nebyl odeslán".to_string(),
            ),
            mpsc::error::TrySendError::Closed(_) => {
                VoiceError::SttHttp("Deepgram stream již není aktivní".to_string())
            }
        })
    }

    /// Non-blocking poll of the next event from the server.
    pub fn try_recv(&mut self) -> Option<LiveEvent> {
        self.event_rx.try_recv().ok()
    }

    /// Close the stream, wait (bounded) for final segments and return the full transcript.
    ///
    /// - Sends any queued audio, then `{"type":"CloseStream"}`.
    /// - Waits up to `LIVE_FINISH_TIMEOUT` for the reader to finish (server Close/error).
    /// - Returns the accumulated final segments if non-empty, even when a timeout/error
    ///   happened after they arrived.
    /// - Returns `VoiceError::SttHttp` when no final transcript was accumulated.
    pub async fn finish(mut self) -> Result<Transcript, VoiceError> {
        let _ = self.control_tx.send(WriterCommand::CloseStream);

        if let Some(reader) = self.reader.as_mut() {
            if tokio::time::timeout(LIVE_FINISH_TIMEOUT, &mut *reader)
                .await
                .is_err()
            {
                reader.abort();
            }
        }
        self.reader.take();

        // Make sure the writer flushes/sends its close frame and exits; never hang on it.
        let _ = self.control_tx.send(WriterCommand::Close);
        if let Some(mut writer) = self.writer.take() {
            if tokio::time::timeout(LIVE_WRITER_CLOSE_TIMEOUT, &mut writer)
                .await
                .is_err()
            {
                writer.abort();
            }
        }

        let accumulated = self.state.accumulated();
        let text = accumulated.trim().to_string();
        if !text.is_empty() {
            return Ok(Transcript { text });
        }
        let message = match self.state.last_error() {
            Some(error) => format!("Deepgram stream selhal bez přepisu: {error}"),
            None => "Deepgram stream se ukončil bez přepisu".to_string(),
        };
        Err(VoiceError::SttHttp(message))
    }

    /// Abort the background tasks immediately.
    pub fn abort(mut self) {
        self.abort_tasks();
    }

    fn abort_tasks(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
        if let Some(writer) = self.writer.take() {
            writer.abort();
        }
    }
}

impl Drop for DeepgramLive {
    fn drop(&mut self) {
        self.abort_tasks();
    }
}

fn append_final_segment(accumulated: &mut String, segment: &str) {
    let segment = segment.trim();
    if segment.is_empty() {
        return;
    }
    if !accumulated.is_empty() {
        accumulated.push(' ');
    }
    accumulated.push_str(segment);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(provider: &str, model: &str, language: &str) -> CloudStreamConfig {
        CloudStreamConfig {
            provider: provider.to_string(),
            api_key: "test-key".to_string(),
            model: model.to_string(),
            language: language.to_string(),
        }
    }

    #[test]
    fn listen_url_uses_default_model_and_all_streaming_params() {
        let url = deepgram_listen_url(&cfg("deepgram", "", "cs")).expect("valid url");
        assert_eq!(
            url,
            "wss://api.deepgram.com/v1/listen?model=nova-3&language=cs&interim_results=true&smart_format=true&encoding=linear16&sample_rate=16000&channels=1"
        );
    }

    #[test]
    fn listen_url_honors_custom_model_and_language() {
        let url = deepgram_listen_url(&cfg("DeepGram", "nova-2", "en-US")).expect("valid url");
        assert!(url.starts_with("wss://api.deepgram.com/v1/listen?model=nova-2&language=en-US&"));
        assert!(url.contains("interim_results=true"));
        assert!(url.contains("smart_format=true"));
        assert!(url.contains("encoding=linear16"));
        assert!(url.contains("sample_rate=16000"));
        assert!(url.contains("channels=1"));
    }

    #[test]
    fn listen_url_auto_language_uses_detect_language() {
        let url = deepgram_listen_url(&cfg("deepgram", "nova-3", "auto")).expect("valid url");
        assert!(url.contains("model=nova-3"));
        assert!(url.contains("detect_language=true"));
        assert!(!url.contains("language=auto"));
        assert!(!url.contains("&language="));
    }

    #[test]
    fn listen_url_rejects_unknown_provider() {
        let error = deepgram_listen_url(&cfg("", "nova-3", "cs")).expect_err("must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));
        let error =
            deepgram_listen_url(&cfg("whisper", "nova-3", "cs")).expect_err("must fail");
        match &error {
            VoiceError::SttConfig(message) => assert!(message.contains("deepgram")),
            other => panic!("expected SttConfig, got {other:?}"),
        }
    }

    #[test]
    fn validate_requires_api_key() {
        let mut config = cfg("deepgram", "nova-3", "cs");
        config.api_key = "   ".to_string();
        let error = validate_deepgram_config(&config).expect_err("must fail");
        match &error {
            VoiceError::SttConfig(message) => assert!(message.contains("API klíč")),
            other => panic!("expected SttConfig, got {other:?}"),
        }
        assert!(validate_deepgram_config(&cfg("deepgram", "", "cs")).is_ok());
    }

    #[test]
    fn parse_interim_and_final_results() {
        let interim = parse_deepgram_message(
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":" ahoj "}]},"is_final":false,"speech_final":false}"#,
        )
        .unwrap();
        assert_eq!(
            interim,
            Some(PartialResult {
                text: "ahoj".to_string(),
                is_final: false,
            })
        );

        let final_msg = parse_deepgram_message(
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":"Ahoj světe"}]},"is_final":true,"speech_final":false}"#,
        )
        .unwrap();
        assert_eq!(
            final_msg,
            Some(PartialResult {
                text: "Ahoj světe".to_string(),
                is_final: true,
            })
        );

        let speech_final = parse_deepgram_message(
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":"Konec."}]},"is_final":false,"speech_final":true}"#,
        )
        .unwrap();
        assert_eq!(
            speech_final,
            Some(PartialResult {
                text: "Konec.".to_string(),
                is_final: true,
            })
        );
    }

    #[test]
    fn parse_skips_empty_metadata_and_missing_channel() {
        for message in [
            r#"{"type":"Metadata","request_id":"x"}"#,
            r#"{"type":"SpeechStarted","timestamp":0.1}"#,
            r#"{"type":"UtteranceEnd"}"#,
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":"   "}]},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[]},"is_final":true}"#,
        ] {
            assert_eq!(parse_deepgram_message(message).unwrap(), None, "{message}");
        }
    }

    #[test]
    fn parse_reports_invalid_json_and_error_payloads() {
        let error = parse_deepgram_message("not json").expect_err("must fail");
        assert!(matches!(error, VoiceError::SttModel(_)));

        let error = parse_deepgram_message(
            r#"{"type":"Error","err_code":"BAD_REQUEST","err_msg":"Invalid language"}"#,
        )
        .expect_err("must fail");
        match &error {
            VoiceError::SttHttp(message) => {
                assert!(message.contains("Invalid language"), "message: {message}");
            }
            other => panic!("expected SttHttp, got {other:?}"),
        }

        let error = parse_deepgram_message(r#"{"error":"unauthorized"}"#).expect_err("must fail");
        match &error {
            VoiceError::SttHttp(message) => assert!(message.contains("unauthorized")),
            other => panic!("expected SttHttp, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn connect_rejects_bad_provider_and_missing_key_without_network() {
        let error = DeepgramSession::connect(&cfg("other", "nova-3", "cs"))
            .await
            .err()
            .expect("bad provider must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));

        let mut missing_key = cfg("deepgram", "nova-3", "cs");
        missing_key.api_key = String::new();
        let error = DeepgramSession::connect(&missing_key)
            .await
            .err()
            .expect("missing key must fail");
        assert!(matches!(error, VoiceError::SttConfig(_)));
    }

    #[test]
    fn append_final_segment_joins_with_single_space() {
        let mut text = String::new();
        append_final_segment(&mut text, " Ahoj ");
        append_final_segment(&mut text, "  ");
        append_final_segment(&mut text, "světe");
        assert_eq!(text, "Ahoj světe");
    }

    #[test]
    fn pcm16_le_bytes_encodes_little_endian_samples() {
        assert!(pcm16_le_bytes(&[]).is_empty());
        assert_eq!(
            pcm16_le_bytes(&[1, -2, 0x1234, i16::MIN]),
            vec![0x01, 0x00, 0xfe, 0xff, 0x34, 0x12, 0x00, 0x80]
        );
    }

    #[test]
    fn build_deepgram_request_sets_authorization_token_header() {
        let request =
            build_deepgram_request("ws://127.0.0.1:9000/v1/listen", "secret").expect("request");
        assert_eq!(
            request
                .headers()
                .get("Authorization")
                .expect("auth header"),
            "Token secret"
        );
        assert_eq!(request.uri().to_string(), "ws://127.0.0.1:9000/v1/listen");

        let error = build_deepgram_request("not a url", "secret").expect_err("invalid url");
        assert!(matches!(error, VoiceError::SttConfig(_)));
        let error = build_deepgram_request("ws://127.0.0.1:9000/", "bad\nkey")
            .expect_err("invalid header value");
        assert!(matches!(error, VoiceError::SttConfig(_)));
    }

    #[test]
    fn live_state_accumulates_finals_and_keeps_first_error() {
        let state = LiveState::default();
        assert_eq!(state.append_final(" Ahoj "), "Ahoj");
        assert_eq!(state.append_final("  "), "Ahoj");
        assert_eq!(state.append_final("světe"), "Ahoj světe");
        assert_eq!(state.accumulated(), "Ahoj světe");
        assert_eq!(state.last_error(), None);

        state.record_error("first".to_string());
        state.record_error("second".to_string());
        assert_eq!(state.last_error().as_deref(), Some("first"));
    }

    #[test]
    fn live_event_is_cloneable_and_comparable() {
        let partial = LiveEvent::Partial {
            text: "ahoj".to_string(),
            is_final: false,
        };
        assert_eq!(partial.clone(), partial);
        assert_ne!(
            partial,
            LiveEvent::Partial {
                text: "ahoj".to_string(),
                is_final: true,
            }
        );
        assert_eq!(
            LiveEvent::Final {
                text: "ahoj".to_string()
            },
            LiveEvent::Final {
                text: "ahoj".to_string()
            }
        );
        assert_eq!(
            LiveEvent::Error {
                message: "boom".to_string()
            },
            LiveEvent::Error {
                message: "boom".to_string()
            }
        );
    }
}
