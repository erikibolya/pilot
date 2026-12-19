//! Pilot MCP server: exposes Pilot tasks to MCP clients over stdio or HTTP.
//!
//! Stdio transport: newline-delimited JSON-RPC 2.0 on stdin/stdout — one JSON
//! object per line, no `Content-Length` framing. stdout carries protocol
//! messages only; diagnostics never go to stdout.
//!
//! HTTP transport ([`serve_http`], [`serve_http_with_ready`]): authenticated
//! JSON-RPC 2.0 over HTTP. `GET /health` reports liveness without auth and
//! `POST /mcp` requires `Authorization: Bearer <token>`. Requests are single
//! JSON-RPC objects; notifications return `202 Accepted` with an empty body and
//! requests return a plain `application/json` response (also valid for MCP
//! Streamable HTTP clients that accept `application/json, text/event-stream`).
//!
//! Tools: `pilot_run_task`, `pilot_task_status`, `pilot_tasks`, `pilot_stop`,
//! `pilot_health`, `pilot_knowledge_search`, `pilot_knowledge_add`,
//! `pilot_knowledge_delete` and `pilot_knowledge_categories`. The knowledge
//! tools expose Pilot's local structured SQLite/FTS5 knowledge database to MCP
//! clients. `pilot_run_task` runs one Pilot task through
//! [`pilot_client::run_text`] using a fresh client session. Because MCP tool
//! calls are non-interactive, risky confirmation requests from the brain are
//! always denied ([`pilot_client::DenyConfirmer`]). `Drive` mode is refused
//! unless [`McpConfig::allow_drive`] is set.
//!
//! Both transports share the same session state and JSON-RPC handling. While a
//! task runs, other requests (`pilot_stop`, `pilot_task_status`, `pilot_tasks`,
//! `pilot_health`, `ping`) stay responsive, and `pilot_stop` aborts the spawned
//! task (dropping the WebSocket session), marks the task cancelled and answers
//! the pending `pilot_run_task` request with a cancelled outcome.

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use pilot_brain::knowledge::KnowledgeStore;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use pilot_client::{
    run_text, ClientConfig, ClientError, DenyConfirmer, Executor, FakeExecutor, Presenter,
    TaskOutcome,
};
use pilot_protocol::{Mode, Platform, SpeechKind, TaskStatus};
use pilot_windows::WindowsExecutor;
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinHandle;

/// Protocol version used when the client does not request one in `initialize`.
const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
/// Name reported in `serverInfo`.
const SERVER_NAME: &str = "pilot";
/// Message returned when `pilot_run_task` asks for Drive without permission.
const DRIVE_REFUSED: &str = "Drive režim není v MCP povolen (spusť pilot mcp s --allow-drive).";

/// Configuration of the Pilot MCP server.
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// Full brain WebSocket URL, e.g. `ws://127.0.0.1:8765/v1/session`.
    pub brain_url: String,
    /// Default mode for `pilot_run_task` when the tool call omits `mode`.
    pub mode: Mode,
    /// Use the fake executor (never touches the desktop) for every task.
    pub fake: bool,
    /// When false, `pilot_run_task` refuses `mode = "drive"`.
    pub allow_drive: bool,
    /// Spoken/response language hint sent to the brain, e.g. `cs`.
    pub language: String,
    /// Per-task timeout.
    pub run_timeout: Duration,
    /// Local knowledge SQLite database; `None` keeps it in memory (tests).
    pub knowledge_db_path: Option<PathBuf>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            brain_url: "ws://127.0.0.1:8765/v1/session".to_string(),
            mode: Mode::DryRun,
            fake: false,
            allow_drive: false,
            language: "cs".to_string(),
            run_timeout: Duration::from_secs(120),
            knowledge_db_path: None,
        }
    }
}

/// Configuration of the HTTP MCP server.
#[derive(Debug, Clone)]
pub struct HttpMcpConfig {
    /// Address to bind, e.g. `127.0.0.1:8766`. Port 0 lets the OS pick a port.
    pub bind: SocketAddr,
    /// Bearer token required by `POST /mcp`. Must not be empty.
    pub token: String,
    /// Shared Pilot MCP configuration (brain URL, mode, fake, flags, timeouts).
    pub mcp: McpConfig,
}

/// Run the MCP server on the process stdin/stdout until stdin reaches EOF.
pub async fn serve_stdio(config: McpConfig) -> Result<(), String> {
    let reader = tokio::io::BufReader::new(tokio::io::stdin());
    serve_io(config, reader, tokio::io::stdout()).await
}

/// Runs an authenticated JSON-RPC 2.0 MCP endpoint over HTTP until `shutdown`
/// resolves.
pub async fn serve_http<F>(config: HttpMcpConfig, shutdown: F) -> Result<(), String>
where
    F: Future<Output = ()> + Send + 'static,
{
    serve_http_inner(config, None, shutdown).await
}

/// Same as [`serve_http`], but reports the actual bound address through
/// `ready` once the listener is bound (useful with port 0 in tests).
pub async fn serve_http_with_ready<F>(
    config: HttpMcpConfig,
    ready: oneshot::Sender<SocketAddr>,
    shutdown: F,
) -> Result<(), String>
where
    F: Future<Output = ()> + Send + 'static,
{
    serve_http_inner(config, Some(ready), shutdown).await
}

async fn serve_http_inner<F>(
    config: HttpMcpConfig,
    ready: Option<oneshot::Sender<SocketAddr>>,
    shutdown: F,
) -> Result<(), String>
where
    F: Future<Output = ()> + Send + 'static,
{
    let HttpMcpConfig { bind, token, mcp } = config;
    if token.trim().is_empty() {
        return Err("MCP HTTP token must not be empty".to_string());
    }

    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|err| format!("nelze navázat MCP HTTP server na {bind}: {err}"))?;
    let addr = listener
        .local_addr()
        .map_err(|err| format!("nelze zjistit adresu MCP HTTP serveru: {err}"))?;
    if let Some(ready) = ready {
        let _ = ready.send(addr);
    }

    let session = Arc::new(StdMutex::new(Session::new(mcp)));
    let state = HttpState {
        session: session.clone(),
        token: Arc::new(token),
    };
    let app = Router::new()
        .route("/health", get(health_handler))
        .route("/mcp", post(mcp_handler))
        .with_state(state);

    let shutdown_session = session.clone();
    let shutdown_signal = async move {
        shutdown.await;
        // Cancel a task that is still running so a pending HTTP run_task
        // request resolves and graceful shutdown does not wait for its timeout.
        let _ = stop_running(&shutdown_session).await;
    };

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal)
        .await
        .map_err(|err| format!("chyba MCP HTTP serveru: {err}"))?;

    // Cover a task that was started while shutdown was in progress.
    let _ = stop_running(&session).await;
    Ok(())
}

#[derive(Clone)]
struct HttpState {
    session: Arc<StdMutex<Session>>,
    token: Arc<String>,
}

async fn health_handler() -> Json<Value> {
    Json(json!({
        "ok": true,
        "name": "pilot-mcp",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

async fn mcp_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorized(&headers, state.token.as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "unauthorized",
                "message": "Missing or invalid Authorization: Bearer token",
            })),
        )
            .into_response();
    }

    let body = match std::str::from_utf8(&body) {
        Ok(body) => body,
        Err(err) => {
            return json_response(rpc_error(
                &Value::Null,
                -32700,
                &format!("Parse error: vstup není platné UTF-8: {err}"),
            ));
        }
    };

    match parse_rpc_message(body) {
        ParsedMessage::ParseError(detail) => json_response(rpc_error(
            &Value::Null,
            -32700,
            &format!("Parse error: {detail}"),
        )),
        ParsedMessage::InvalidRequest { id, message } => {
            json_response(rpc_error(&id, -32600, &message))
        }
        // JSON-RPC notifications are accepted with an empty 202 response.
        ParsedMessage::Notification => StatusCode::ACCEPTED.into_response(),
        ParsedMessage::Request {
            id,
            method,
            params,
        } => match dispatch_request(&state.session, id.clone(), &method, &params) {
            RpcDispatch::Response(value) => json_response(value),
            RpcDispatch::Stop { id } => {
                let stopped = stop_running(&state.session).await;
                json_response(rpc_result(
                    &id,
                    tool_text_value(&pretty(&json!({ "stopped": stopped })), false),
                ))
            }
            RpcDispatch::PendingRun { completion } => {
                let reply = completion.wait().await;
                json_response(rpc_result(
                    &id,
                    tool_text_value(&reply.text, reply.is_error),
                ))
            }
        },
    }
}

fn json_response(value: Value) -> Response {
    (StatusCode::OK, Json(value)).into_response()
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let expected = format!("Bearer {token}");
    constant_time_eq(value.as_bytes(), expected.as_bytes())
}

/// Length check plus byte-wise XOR accumulation; avoids early exit on content
/// mismatch so the comparison time does not depend on the token prefix.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Testable core: handles the stdio loop over any buffered reader / writer.
///
/// Reads newline-delimited JSON-RPC 2.0 messages from `reader` and writes
/// newline-delimited JSON-RPC responses to `writer`. Returns `Ok(())` when
/// `reader` hits EOF (after cancelling any running task).
pub async fn serve_io<R, W>(config: McpConfig, reader: R, writer: W) -> Result<(), String>
where
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    let mut reader = reader;
    let mut writer = writer;
    let session = Arc::new(StdMutex::new(Session::new(config)));
    let mut pending_run: Option<PendingStdioRun> = None;
    // Persistent buffer for the cancel-safe `read_until`: when the select
    // branch for task completion wins while a line is partially read, the
    // bytes stay here and the next `read_until` call continues appending.
    let mut pending: Vec<u8> = Vec::new();

    loop {
        // Flush a completed run response before waiting for more input.
        let ready = pending_run
            .as_ref()
            .and_then(|run| run.completion.try_get());
        if let Some(reply) = ready {
            let run = pending_run.take().expect("pending run checked above");
            send_tool_text(&mut writer, &run.request_id, &reply.text, reply.is_error).await?;
            continue;
        }

        let event = if let Some(run) = pending_run.as_ref() {
            let completion = run.completion.clone();
            tokio::select! {
                reply = completion.wait() => StdioEvent::Completed(reply),
                read = reader.read_until(b'\n', &mut pending) => StdioEvent::Line(read),
            }
        } else {
            StdioEvent::Line(reader.read_until(b'\n', &mut pending).await)
        };

        match event {
            StdioEvent::Completed(reply) => {
                let run = pending_run.take().expect("pending run checked above");
                send_tool_text(&mut writer, &run.request_id, &reply.text, reply.is_error).await?;
            }
            StdioEvent::Line(Ok(0)) => {
                cancel_running_on_eof(&session).await;
                break;
            }
            StdioEvent::Line(Ok(_)) => {
                let raw_bytes = std::mem::take(&mut pending);
                match String::from_utf8(raw_bytes) {
                    Ok(line) => {
                        let raw = line.trim_end_matches(['\r', '\n']);
                        if !raw.trim().is_empty() {
                            handle_stdio_line(&session, &mut writer, &mut pending_run, raw)
                                .await?;
                        }
                    }
                    Err(err) => {
                        send_error(
                            &mut writer,
                            &Value::Null,
                            -32700,
                            &format!("Parse error: vstup není platné UTF-8: {err}"),
                        )
                        .await?;
                    }
                }
            }
            StdioEvent::Line(Err(err)) => {
                cancel_running_on_eof(&session).await;
                return Err(format!("chyba čtení vstupu: {err}"));
            }
        }
    }

    Ok(())
}

enum StdioEvent {
    Completed(ToolReply),
    Line(std::io::Result<usize>),
}

struct PendingStdioRun {
    request_id: Value,
    completion: Arc<CompletionSlot>,
}

async fn handle_stdio_line<W: AsyncWrite + Unpin + Send>(
    session: &Arc<StdMutex<Session>>,
    writer: &mut W,
    pending_run: &mut Option<PendingStdioRun>,
    line: &str,
) -> Result<(), String> {
    match parse_rpc_message(line) {
        ParsedMessage::ParseError(detail) => {
            send_error(
                writer,
                &Value::Null,
                -32700,
                &format!("Parse error: {detail}"),
            )
            .await
        }
        ParsedMessage::InvalidRequest { id, message } => {
            send_error(writer, &id, -32600, &message).await
        }
        // JSON-RPC notification (e.g. `notifications/initialized`): never
        // answered, even if the method is unknown.
        ParsedMessage::Notification => Ok(()),
        ParsedMessage::Request {
            id,
            method,
            params,
        } => match dispatch_request(session, id.clone(), &method, &params) {
            RpcDispatch::Response(value) => send_value(writer, &value).await,
            RpcDispatch::PendingRun { completion } => {
                // A previous run may have finalized between the notification
                // check and this request; flush it so its response is not lost.
                if let Some(old) = pending_run.take() {
                    let reply = old.completion.wait().await;
                    send_tool_text(writer, &old.request_id, &reply.text, reply.is_error).await?;
                }
                *pending_run = Some(PendingStdioRun {
                    request_id: id,
                    completion,
                });
                Ok(())
            }
            RpcDispatch::Stop { id } => {
                let stopped = stop_running(session).await;
                // The pending pilot_run_task request is answered before
                // pilot_stop, matching the historical stdio ordering.
                if pending_run.is_some() {
                    let run = pending_run.take().expect("pending run checked above");
                    let reply = run.completion.wait().await;
                    send_tool_text(writer, &run.request_id, &reply.text, reply.is_error).await?;
                }
                send_tool_text(
                    writer,
                    &id,
                    &pretty(&json!({ "stopped": stopped })),
                    false,
                )
                .await
            }
        },
    }
}

async fn send_value<W: AsyncWrite + Unpin>(
    writer: &mut W,
    message: &Value,
) -> Result<(), String> {
    let mut line = serde_json::to_string(message)
        .map_err(|err| format!("nelze serializovat odpověď: {err}"))?;
    line.push('\n');
    // One request/response line per write, flushed immediately; only the
    // stdio loop writes, so responses can never interleave.
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|err| format!("chyba zápisu odpovědi: {err}"))?;
    writer
        .flush()
        .await
        .map_err(|err| format!("chyba zápisu odpovědi: {err}"))?;
    Ok(())
}

async fn send_error<W: AsyncWrite + Unpin>(
    writer: &mut W,
    id: &Value,
    code: i64,
    message: &str,
) -> Result<(), String> {
    send_value(writer, &rpc_error(id, code, message)).await
}

async fn send_tool_text<W: AsyncWrite + Unpin>(
    writer: &mut W,
    id: &Value,
    text: &str,
    is_error: bool,
) -> Result<(), String> {
    send_value(writer, &rpc_result(id, tool_text_value(text, is_error))).await
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message},
    })
}

fn tool_text_value(text: &str, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": text}],
        "isError": is_error,
    })
}

fn tool_text_dispatch(id: &Value, text: &str, is_error: bool) -> RpcDispatch {
    RpcDispatch::Response(rpc_result(id, tool_text_value(text, is_error)))
}

enum ParsedMessage {
    ParseError(String),
    InvalidRequest {
        id: Value,
        message: String,
    },
    Notification,
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

fn parse_rpc_message(body: &str) -> ParsedMessage {
    let value: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(err) => return ParsedMessage::ParseError(err.to_string()),
    };
    let Some(obj) = value.as_object() else {
        return ParsedMessage::InvalidRequest {
            id: Value::Null,
            message: "Invalid Request: expected a JSON object".to_string(),
        };
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return ParsedMessage::InvalidRequest {
            id: id.unwrap_or(Value::Null),
            message: "Invalid Request: missing method".to_string(),
        };
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    match id {
        // JSON-RPC notification (e.g. `notifications/initialized`).
        None => ParsedMessage::Notification,
        Some(id) => ParsedMessage::Request {
            id,
            method,
            params,
        },
    }
}

enum RpcDispatch {
    /// Complete JSON-RPC response value.
    Response(Value),
    /// `pilot_stop` must abort/await the running task outside the lock.
    Stop { id: Value },
    /// `pilot_run_task` started; the response resolves via the completion slot.
    PendingRun { completion: Arc<CompletionSlot> },
}

fn dispatch_request(
    session: &Arc<StdMutex<Session>>,
    id: Value,
    method: &str,
    params: &Value,
) -> RpcDispatch {
    let mut state = lock_session(session.as_ref());
    match method {
        "initialize" => {
            let protocol_version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let result = json!({
                "protocolVersion": protocol_version,
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": env!("CARGO_PKG_VERSION"),
                },
            });
            RpcDispatch::Response(rpc_result(&id, result))
        }
        // Only reached when a client sends it with an id; normally it is a
        // notification and was already ignored above.
        "notifications/initialized" => RpcDispatch::Response(rpc_result(&id, json!({}))),
        "ping" => RpcDispatch::Response(rpc_result(&id, json!({}))),
        "tools/list" => RpcDispatch::Response(rpc_result(
            &id,
            json!({"tools": tool_definitions()}),
        )),
        "tools/call" => dispatch_tools_call(session, &mut state, &id, params),
        _ => RpcDispatch::Response(rpc_error(
            &id,
            -32601,
            &format!("Method not found: {method}"),
        )),
    }
}

fn dispatch_tools_call(
    session: &Arc<StdMutex<Session>>,
    state: &mut Session,
    id: &Value,
    params: &Value,
) -> RpcDispatch {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return RpcDispatch::Response(rpc_error(id, -32602, "Invalid params: missing tool name"));
    };
    let empty = json!({});
    let args = match params.get("arguments") {
        Some(value) if !value.is_null() => value,
        _ => &empty,
    };
    match name {
        "pilot_run_task" => state.tool_run_task(session, id, args),
        "pilot_task_status" => {
            let text = state.task_status_text();
            tool_text_dispatch(id, &text, false)
        }
        "pilot_tasks" => {
            let text = state.tasks_text();
            tool_text_dispatch(id, &text, false)
        }
        "pilot_stop" => RpcDispatch::Stop { id: id.clone() },
        "pilot_health" => {
            let text = state.health_text();
            tool_text_dispatch(id, &text, false)
        }
        "pilot_knowledge_search" => state.tool_knowledge_search(id, args),
        "pilot_knowledge_add" => state.tool_knowledge_add(id, args),
        "pilot_knowledge_delete" => state.tool_knowledge_delete(id, args),
        "pilot_knowledge_categories" => state.tool_knowledge_categories(id),
        other => {
            let message = format!("Neznámý nástroj: {other}");
            tool_text_dispatch(id, &message, true)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskState {
    Running,
    Done,
    Cancelled,
    Failed,
}

impl TaskState {
    fn as_str(self) -> &'static str {
        match self {
            TaskState::Running => "running",
            TaskState::Done => "done",
            TaskState::Cancelled => "cancelled",
            TaskState::Failed => "failed",
        }
    }
}

/// Everything the presenter collected during one task run.
#[derive(Debug, Default, Clone)]
struct Recorded {
    /// `(kind, text)` pairs as delivered to [`Presenter::speech`].
    speech: Vec<(String, String)>,
    /// `(level, message)` pairs as delivered to [`Presenter::log`].
    logs: Vec<(String, String)>,
    /// States as delivered to [`Presenter::state`].
    states: Vec<String>,
}

/// Presenter that records output into shared vectors (clonable so the server
/// can inspect partial output even if the task is aborted).
#[derive(Debug, Default, Clone)]
struct RecordingPresenter {
    inner: Arc<StdMutex<Recorded>>,
}

impl RecordingPresenter {
    fn snapshot(&self) -> Recorded {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Presenter for RecordingPresenter {
    fn speech(&mut self, text: &str, kind: SpeechKind) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .speech
            .push((speech_kind_name(kind).to_string(), text.to_string()));
    }

    fn log(&mut self, level: &str, message: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .logs
            .push((level.to_string(), message.to_string()));
    }

    fn state(&mut self, state: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .states
            .push(state.to_string());
    }
}

fn speech_kind_name(kind: SpeechKind) -> &'static str {
    match kind {
        SpeechKind::Say => "say",
        SpeechKind::Done => "done",
        SpeechKind::Reply => "reply",
        SpeechKind::Answer => "answer",
        SpeechKind::Info => "info",
    }
}

#[derive(Debug, Clone)]
struct TaskRecord {
    id: String,
    text: String,
    mode: Mode,
    status: TaskState,
    summary: String,
    speech: Vec<String>,
    logs: Vec<String>,
    states: Vec<String>,
    error: Option<String>,
    brain_task_id: Option<String>,
}

impl TaskRecord {
    fn apply_recorded(&mut self, recorded: Recorded) {
        let Recorded {
            speech,
            logs,
            states,
        } = recorded;
        self.speech = speech.into_iter().map(|(_kind, text)| text).collect();
        self.logs = logs
            .into_iter()
            .map(|(level, message)| format!("[{level}] {message}"))
            .collect();
        self.states = states;
    }

    /// Outcome JSON returned by `pilot_run_task` and `pilot_task_status`.
    fn outcome_json(&self) -> Value {
        let mut obj = json!({
            "ok": self.status == TaskState::Done,
            "status": self.status.as_str(),
            "summary": self.summary,
            "speech": self.speech,
            "logs": self.logs,
            "states": self.states,
        });
        if let Some(error) = &self.error {
            obj["error"] = json!(error);
        }
        if let Some(brain_task_id) = &self.brain_task_id {
            obj["brain_task_id"] = json!(brain_task_id);
        }
        obj
    }
}

enum Completion {
    Result(Result<TaskOutcome, ClientError>),
    /// The spawned task ended without a result (e.g. it panicked or aborted).
    Lost,
}

/// Tool result payload (`content` + `isError`) delivered to whoever awaits a
/// run (the stdio loop or the HTTP request handler).
#[derive(Debug, Clone)]
struct ToolReply {
    text: String,
    is_error: bool,
}

/// One-shot async slot for a finished task's tool reply.
#[derive(Default)]
struct CompletionSlot {
    value: StdMutex<Option<ToolReply>>,
    notify: Notify,
}

impl CompletionSlot {
    fn set(&self, reply: ToolReply) {
        let mut guard = self
            .value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_none() {
            *guard = Some(reply);
        }
        drop(guard);
        self.notify.notify_waiters();
    }

    fn try_get(&self) -> Option<ToolReply> {
        self.value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    async fn wait(&self) -> ToolReply {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(reply) = self.try_get() {
                return reply;
            }
            notified.await;
        }
    }
}

struct RunningTask {
    task_index: usize,
    handle: JoinHandle<()>,
    presenter: RecordingPresenter,
    completion: Arc<CompletionSlot>,
}

struct Session {
    config: McpConfig,
    tasks: Vec<TaskRecord>,
    next_task_id: u64,
    running: Option<RunningTask>,
    knowledge: KnowledgeStore,
}

fn lock_session(session: &StdMutex<Session>) -> std::sync::MutexGuard<'_, Session> {
    session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Session {
    fn new(config: McpConfig) -> Self {
        let knowledge = KnowledgeStore::open(config.knowledge_db_path.clone());
        Self {
            config,
            tasks: Vec::new(),
            next_task_id: 0,
            running: None,
            knowledge,
        }
    }

    fn tool_knowledge_search(&mut self, id: &Value, args: &Value) -> RpcDispatch {
        let Some(obj) = args.as_object() else {
            return tool_text_dispatch(
                id,
                "Parametry nástroje pilot_knowledge_search musí být JSON objekt.",
                true,
            );
        };
        let query = match obj.get("query") {
            None | Some(Value::Null) => "",
            Some(Value::String(query)) => query.as_str(),
            Some(_) => {
                return tool_text_dispatch(id, "Parametr query musí být řetězec.", true)
            }
        };
        let category = match obj.get("category") {
            None | Some(Value::Null) => None,
            Some(Value::String(category)) if category.trim().is_empty() => None,
            Some(Value::String(category)) => Some(category.as_str()),
            Some(_) => {
                return tool_text_dispatch(id, "Parametr category musí být řetězec.", true)
            }
        };
        let limit = match obj.get("limit") {
            None | Some(Value::Null) => 10u64,
            Some(Value::Number(number)) => number
                .as_u64()
                .filter(|value| (1..=50).contains(value))
                .unwrap_or(0),
            _ => 0,
        };
        if limit == 0 {
            return tool_text_dispatch(id, "Parametr limit musí být celé číslo 1–50.", true);
        }
        match self.knowledge.search(query, category, limit as usize) {
            Ok(entries) => tool_text_dispatch(
                id,
                &pretty(&json!({
                    "query": query,
                    "category": category,
                    "count": entries.len(),
                    "entries": entries,
                })),
                false,
            ),
            Err(error) => tool_text_dispatch(id, &format!("Chyba znalostí: {error}"), true),
        }
    }

    fn tool_knowledge_add(&mut self, id: &Value, args: &Value) -> RpcDispatch {
        let Some(obj) = args.as_object() else {
            return tool_text_dispatch(
                id,
                "Parametry nástroje pilot_knowledge_add musí být JSON objekt.",
                true,
            );
        };
        let text = match obj.get("text") {
            Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
            Some(Value::String(_)) => {
                return tool_text_dispatch(id, "Parametr text nesmí být prázdný.", true)
            }
            Some(_) => {
                return tool_text_dispatch(id, "Parametr text musí být řetězec.", true)
            }
            None => return tool_text_dispatch(id, "Chybí povinný parametr text.", true),
        };
        let category = match obj.get("category") {
            None | Some(Value::Null) => "",
            Some(Value::String(category)) => category.as_str(),
            Some(_) => {
                return tool_text_dispatch(id, "Parametr category musí být řetězec.", true)
            }
        };
        let title = match obj.get("title") {
            None | Some(Value::Null) => "",
            Some(Value::String(title)) => title.as_str(),
            Some(_) => {
                return tool_text_dispatch(id, "Parametr title musí být řetězec.", true)
            }
        };
        let tags: Vec<String> = match obj.get("tags") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::String(raw)) => raw
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(str::to_string)
                .collect(),
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                for item in items {
                    let Some(tag) = item.as_str() else {
                        return tool_text_dispatch(
                            id,
                            "Parametr tags musí být pole řetězců (nebo čárkou oddělený řetězec).",
                            true,
                        );
                    };
                    out.push(tag.to_string());
                }
                out
            }
            Some(_) => {
                return tool_text_dispatch(
                    id,
                    "Parametr tags musí být pole řetězců (nebo čárkou oddělený řetězec).",
                    true,
                )
            }
        };
        match self.knowledge.add(category, title, &text, &tags) {
            Ok(entry) => tool_text_dispatch(id, &pretty(&json!({ "entry": entry })), false),
            Err(error) => tool_text_dispatch(id, &format!("Znalost nelze uložit: {error}"), true),
        }
    }

    fn tool_knowledge_delete(&mut self, id: &Value, args: &Value) -> RpcDispatch {
        let Some(obj) = args.as_object() else {
            return tool_text_dispatch(
                id,
                "Parametry nástroje pilot_knowledge_delete musí být JSON objekt.",
                true,
            );
        };
        let entry_id = match obj.get("id") {
            Some(Value::Number(number)) => number
                .as_u64()
                .filter(|value| *value > 0 && *value <= u32::MAX as u64),
            _ => None,
        };
        let Some(entry_id) = entry_id else {
            return tool_text_dispatch(id, "Parametr id musí být kladné celé číslo.", true);
        };
        match self.knowledge.forget(entry_id as u32) {
            Ok(entry) => tool_text_dispatch(
                id,
                &pretty(&json!({ "deleted": entry })),
                false,
            ),
            Err(error) => tool_text_dispatch(id, &error, true),
        }
    }

    fn tool_knowledge_categories(&self, id: &Value) -> RpcDispatch {
        match (self.knowledge.categories(), self.knowledge.count()) {
            (Ok(categories), Ok(total)) => tool_text_dispatch(
                id,
                &pretty(&json!({
                    "total": total,
                    "categories": categories,
                    "path": self.knowledge.path().map(|path| path.display().to_string()),
                })),
                false,
            ),
            (Err(error), _) | (_, Err(error)) => {
                tool_text_dispatch(id, &format!("Chyba znalostí: {error}"), true)
            }
        }
    }

    fn tool_run_task(
        &mut self,
        session: &Arc<StdMutex<Session>>,
        id: &Value,
        args: &Value,
    ) -> RpcDispatch {
        let Some(obj) = args.as_object() else {
            return tool_text_dispatch(
                id,
                "Parametry nástroje pilot_run_task musí být JSON objekt.",
                true,
            );
        };

        let text = match obj.get("text") {
            Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
            Some(Value::String(_)) => {
                return tool_text_dispatch(id, "Parametr text nesmí být prázdný.", true)
            }
            Some(_) => {
                return tool_text_dispatch(id, "Parametr text musí být řetězec.", true)
            }
            None => return tool_text_dispatch(id, "Chybí povinný parametr text.", true),
        };

        let mode = match obj.get("mode") {
            None | Some(Value::Null) => self.config.mode,
            Some(Value::String(value)) => match Mode::parse(value) {
                Some(mode) => mode,
                None => {
                    let message = format!(
                        "Neplatný režim \"{value}\". Povolené hodnoty: dry-run, background, guide, drive."
                    );
                    return tool_text_dispatch(id, &message, true);
                }
            },
            Some(_) => return tool_text_dispatch(id, "Parametr mode musí být řetězec.", true),
        };

        let fake_arg = match obj.get("fake") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return tool_text_dispatch(id, "Parametr fake musí být boolean.", true),
        };
        let fake = fake_arg || self.config.fake;

        if mode == Mode::Drive && !self.config.allow_drive {
            return tool_text_dispatch(id, DRIVE_REFUSED, true);
        }

        if let Some(run) = &self.running {
            let running_id = &self.tasks[run.task_index].id;
            let message =
                format!("Úloha {running_id} už běží. Nejdřív ji zastav nástrojem pilot_stop.");
            return tool_text_dispatch(id, &message, true);
        }

        // Build the executor before spawning so setup errors are ordinary tool
        // errors for this call. Fake never touches the desktop; otherwise the
        // Windows executor reports a clear error on non-Windows targets.
        let executor: Box<dyn Executor> = if fake {
            Box::new(FakeExecutor::new(mode))
        } else {
            match WindowsExecutor::new(mode, None) {
                Ok(executor) => Box::new(executor),
                Err(err) => {
                    let message = format!("Windows executor není dostupný: {err}");
                    return tool_text_dispatch(id, &message, true);
                }
            }
        };

        let platform = if fake {
            Platform::Fake
        } else {
            Platform::Windows
        };
        let mut client_cfg = ClientConfig::new(&self.config.brain_url, platform, mode);
        client_cfg.language = Some(self.config.language.clone());
        client_cfg.run_timeout = self.config.run_timeout;
        client_cfg.private_app = None;

        self.next_task_id += 1;
        let task_id = format!("task-{}", self.next_task_id);
        let task_index = self.tasks.len();
        self.tasks.push(TaskRecord {
            id: task_id,
            text: text.clone(),
            mode,
            status: TaskState::Running,
            summary: String::new(),
            speech: Vec::new(),
            logs: Vec::new(),
            states: Vec::new(),
            error: None,
            brain_task_id: None,
        });

        let presenter = RecordingPresenter::default();
        let mut presenter_in_task = presenter.clone();
        let presenter_for_task = presenter.clone();
        let completion = Arc::new(CompletionSlot::default());
        let session_for_task = session.clone();
        let completion_for_task = completion.clone();
        let task_text = text;

        let handle = tokio::spawn(async move {
            let mut guard = RunGuard {
                session: session_for_task,
                task_index,
                presenter: presenter_for_task,
                completion: completion_for_task,
                armed: true,
            };
            let mut executor = executor;
            // Risky actions can never be confirmed through a non-interactive
            // MCP tool call, so the safe default is to deny them.
            let result = run_text(
                &client_cfg,
                &task_text,
                executor.as_mut(),
                &mut presenter_in_task,
                &DenyConfirmer,
            )
            .await;
            guard.complete(Completion::Result(result));
        });

        self.running = Some(RunningTask {
            task_index,
            handle,
            presenter,
            completion: completion.clone(),
        });
        RpcDispatch::PendingRun { completion }
    }

    fn task_status_text(&self) -> String {
        match self.tasks.last() {
            None => pretty(&json!({"status": "none"})),
            Some(record) => pretty(&record.outcome_json()),
        }
    }

    fn tasks_text(&self) -> String {
        let tasks: Vec<Value> = self
            .tasks
            .iter()
            .map(|record| {
                json!({
                    "id": record.id,
                    "status": record.status.as_str(),
                    "summary": record.summary,
                    "text": record.text,
                    "mode": record.mode.as_str(),
                })
            })
            .collect();
        pretty(&json!({"tasks": tasks}))
    }

    fn health_text(&self) -> String {
        pretty(&json!({
            "ok": true,
            "brain_url": self.config.brain_url,
            "fake": self.config.fake,
            "mode": self.config.mode.as_str(),
            "allow_drive": self.config.allow_drive,
            "windows": pilot_windows::windows_available(),
            "version": env!("CARGO_PKG_VERSION"),
        }))
    }
}

/// Finalizes the running task record if `task_index` is still the active run.
fn finalize_run(
    session: &StdMutex<Session>,
    task_index: usize,
    presenter: &RecordingPresenter,
    completion: Completion,
) -> Option<ToolReply> {
    let mut state = lock_session(session);
    if state.running.as_ref().map(|run| run.task_index) != Some(task_index) {
        return None;
    }
    state.running = None;
    let recorded = presenter.snapshot();
    let (outcome, is_error) = {
        let record = &mut state.tasks[task_index];
        record.apply_recorded(recorded);
        match completion {
            Completion::Result(Ok(outcome)) => {
                record.brain_task_id = Some(outcome.task_id);
                record.summary = outcome.summary;
                match outcome.status {
                    TaskStatus::Done => {
                        record.status = TaskState::Done;
                        record.error = None;
                    }
                    TaskStatus::Cancelled => {
                        record.status = TaskState::Cancelled;
                        record.error = None;
                    }
                    other => {
                        record.status = TaskState::Failed;
                        record.error = Some(format!("neočekávaný stav úlohy: {other:?}"));
                    }
                }
            }
            Completion::Result(Err(err)) => {
                record.status = TaskState::Failed;
                if let ClientError::TaskFailed(summary) = &err {
                    record.summary = summary.clone();
                }
                record.error = Some(err.to_string());
            }
            Completion::Lost => {
                record.status = TaskState::Failed;
                record.error = Some("úloha byla neočekávaně ukončena".to_string());
            }
        }
        let is_error = record.status == TaskState::Failed;
        (record.outcome_json(), is_error)
    };
    Some(ToolReply {
        text: pretty(&outcome),
        is_error,
    })
}

/// Owns the spawned task's completion path: normal completion finalizes the
/// record explicitly; panic or unexpected drop finalizes as `Lost` unless the
/// task was already taken over by `pilot_stop`/shutdown.
struct RunGuard {
    session: Arc<StdMutex<Session>>,
    task_index: usize,
    presenter: RecordingPresenter,
    completion: Arc<CompletionSlot>,
    armed: bool,
}

impl RunGuard {
    fn complete(&mut self, completion: Completion) {
        self.armed = false;
        if let Some(reply) = finalize_run(
            self.session.as_ref(),
            self.task_index,
            &self.presenter,
            completion,
        ) {
            self.completion.set(reply);
        }
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if self.armed {
            if let Some(reply) = finalize_run(
                self.session.as_ref(),
                self.task_index,
                &self.presenter,
                Completion::Lost,
            ) {
                self.completion.set(reply);
            }
        }
    }
}

/// Aborts the running task (if any), records it as cancelled and resolves its
/// pending request with a cancelled outcome. Returns whether a task was
/// running/stopped.
async fn stop_running(session: &Arc<StdMutex<Session>>) -> bool {
    let (task_index, mut handle, presenter, completion) = {
        let mut state = lock_session(session.as_ref());
        let Some(run) = state.running.take() else {
            return false;
        };
        let RunningTask {
            task_index,
            handle,
            presenter,
            completion,
        } = run;
        let record = &mut state.tasks[task_index];
        record.status = TaskState::Cancelled;
        record.summary = "Zastaveno".to_string();
        record.error = None;
        (task_index, handle, presenter, completion)
    };

    handle.abort();
    // Aborting drops the client session future (and with it the WebSocket to
    // the brain). Give cancellation a brief moment so the presenter has
    // settled, then record and answer the pending run_task request.
    let _ = tokio::time::timeout(Duration::from_millis(500), &mut handle).await;
    let recorded = presenter.snapshot();
    let reply = {
        let mut state = lock_session(session.as_ref());
        let record = &mut state.tasks[task_index];
        record.apply_recorded(recorded);
        record.status = TaskState::Cancelled;
        record.summary = "Zastaveno".to_string();
        record.error = None;
        ToolReply {
            text: pretty(&record.outcome_json()),
            is_error: false,
        }
    };
    completion.set(reply);
    true
}

async fn cancel_running_on_eof(session: &Arc<StdMutex<Session>>) {
    let (task_index, mut handle, presenter) = {
        let mut state = lock_session(session.as_ref());
        let Some(run) = state.running.take() else {
            return;
        };
        let record = &mut state.tasks[run.task_index];
        record.status = TaskState::Cancelled;
        record.summary = "Zastaveno".to_string();
        record.error = None;
        (run.task_index, run.handle, run.presenter)
    };

    handle.abort();
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut handle).await;
    let recorded = presenter.snapshot();
    let mut state = lock_session(session.as_ref());
    let record = &mut state.tasks[task_index];
    record.apply_recorded(recorded);
    record.status = TaskState::Cancelled;
    record.summary = "Zastaveno".to_string();
    record.error = None;
}
fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "pilot_run_task",
            "description": "Run one task with Pilot on the user's computer. Pilot plans the task through the brain and executes or explains it according to the mode. Risky confirmation requests are always denied in non-interactive MCP mode. Returns JSON with ok, status (done|cancelled|failed), summary, speech, logs and states; failed tasks also carry an error message.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "minLength": 1,
                        "description": "What Pilot should do, in natural language (Czech or English)."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["dry-run", "background", "guide", "drive"],
                        "description": "Session mode for this task. Defaults to the MCP server mode. drive requires the server to run with --allow-drive."
                    },
                    "fake": {
                        "type": "boolean",
                        "description": "Use the offline fake executor and Fake platform; never touches the desktop."
                    }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_task_status",
            "description": "Return the outcome JSON of the most recent Pilot task run in this MCP server, or {\"status\":\"none\"} when no task has run yet.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_tasks",
            "description": "List all Pilot tasks run in this MCP server process (id, status, summary, text, mode).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_stop",
            "description": "Stop the currently running Pilot task by aborting its client session. Returns {\"stopped\": true|false}.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_health",
            "description": "Return Pilot MCP server configuration and platform availability (no network call).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_knowledge_search",
            "description": "Search Pilot's local structured knowledge database (SQLite FTS5 full-text search, diacritics-insensitive prefix matching, BM25 ranking). Returns JSON with entries (id, category, title, text, tags). Empty query lists newest entries; optional category narrows the search.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query (keywords; empty lists newest entries)."
                    },
                    "category": {
                        "type": "string",
                        "description": "Optional category filter, e.g. apps/messenger, user, computer, workflow."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Maximum entries to return (default 10)."
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_knowledge_add",
            "description": "Add or update a structured entry in Pilot's local knowledge database. A non-empty title updates an existing entry with the same category+title. Use categories such as user, computer, apps/<name>, workflow, preferences or general. Never store passwords, PINs, tokens or payment details.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "Category slug (e.g. apps/messenger). Defaults to general."
                    },
                    "title": {
                        "type": "string",
                        "description": "Optional short title; same category+title updates the existing entry."
                    },
                    "text": {
                        "type": "string",
                        "minLength": 1,
                        "description": "The knowledge fact or workflow description."
                    },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional searchable tags."
                    }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_knowledge_delete",
            "description": "Delete one entry from Pilot's local knowledge database by its numeric id. Returns the deleted entry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Knowledge entry id."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pilot_knowledge_categories",
            "description": "Return the total number of knowledge entries and category counts from Pilot's local knowledge database.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use pilot_brain::{start_brain, BrainConfig, BrainHandle};
    use tokio::io::{
        duplex, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf,
    };
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    const TEST_TIMEOUT: Duration = Duration::from_secs(8);

    /// Client side of an in-memory MCP connection plus the server task.
    struct Harness {
        writer: WriteHalf<DuplexStream>,
        reader: BufReader<ReadHalf<DuplexStream>>,
        server: JoinHandle<Result<(), String>>,
    }

    impl Harness {
        fn start(config: McpConfig) -> Self {
            let (client, server_side) = duplex(64 * 1024);
            let (server_read, server_write) = tokio::io::split(server_side);
            let server = tokio::spawn(serve_io(config, BufReader::new(server_read), server_write));
            let (client_read, client_write) = tokio::io::split(client);
            Self {
                writer: client_write,
                reader: BufReader::new(client_read),
                server,
            }
        }

        async fn send_raw(&mut self, line: &str) {
            let payload = format!("{line}\n");
            tokio::time::timeout(TEST_TIMEOUT, async {
                self.writer.write_all(payload.as_bytes()).await.unwrap();
                self.writer.flush().await.unwrap();
            })
            .await
            .expect("timed out writing to server");
        }

        async fn send(&mut self, message: &Value) {
            self.send_raw(&serde_json::to_string(message).unwrap())
                .await;
        }

        async fn recv(&mut self) -> Value {
            let mut line = String::new();
            let n = tokio::time::timeout(TEST_TIMEOUT, self.reader.read_line(&mut line))
                .await
                .expect("timed out waiting for server response")
                .expect("read failed");
            assert!(n > 0, "server closed stdout before replying");
            serde_json::from_str(&line).unwrap_or_else(|err| {
                panic!("server wrote invalid JSON ({err}): {line}");
            })
        }

        async fn call_tool(&mut self, id: i64, name: &str, arguments: Value) -> Value {
            self.send(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments},
            }))
            .await;
            let response = self.recv().await;
            assert_eq!(response["id"], json!(id), "unexpected response: {response}");
            assert_eq!(response["jsonrpc"], "2.0");
            response
        }

        /// Drop the client end (EOF on stdin) and wait for `serve_io` to end.
        async fn finish(self) -> Result<(), String> {
            let Harness {
                writer,
                reader,
                server,
            } = self;
            drop(writer);
            drop(reader);
            tokio::time::timeout(TEST_TIMEOUT, server)
                .await
                .expect("serve_io did not finish after EOF")
                .expect("serve_io task panicked")
        }
    }

    fn tool_text(response: &Value) -> &str {
        assert_eq!(response["result"]["content"][0]["type"], "text");
        response["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("missing text content: {response}"))
    }

    fn tool_json(response: &Value) -> Value {
        assert_eq!(
            response["result"]["isError"], false,
            "unexpected tool error: {response}"
        );
        let text = tool_text(response);
        serde_json::from_str(text)
            .unwrap_or_else(|err| panic!("tool text is not JSON ({err}): {text}"))
    }

    async fn fake_brain() -> BrainHandle {
        tokio::time::timeout(
            TEST_TIMEOUT,
            start_brain(BrainConfig {
                port: 0,
                provider: "fake:demo".into(),
                language: "cs".into(),
                ..Default::default()
            }),
        )
        .await
        .expect("start_brain timed out")
        .expect("start_brain failed")
    }

    #[test]
    fn default_config_matches_spec() {
        let config = McpConfig::default();
        assert_eq!(config.brain_url, "ws://127.0.0.1:8765/v1/session");
        assert_eq!(config.mode, Mode::DryRun);
        assert!(!config.fake);
        assert!(!config.allow_drive);
        assert_eq!(config.language, "cs");
        assert_eq!(config.run_timeout, Duration::from_secs(120));
    }

    #[test]
    fn serve_io_future_is_send() {
        fn assert_send<T: Send>(_: T) {}
        let (side, _other) = duplex(64);
        let (read, write) = tokio::io::split(side);
        assert_send(serve_io(McpConfig::default(), BufReader::new(read), write));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn initialize_tools_list_and_health() {
        let mut h = Harness::start(McpConfig {
            brain_url: "ws://127.0.0.1:9999/v1/session".into(),
            mode: Mode::Guide,
            fake: true,
            allow_drive: true,
            language: "cs".into(),
            run_timeout: Duration::from_secs(5),
            knowledge_db_path: None,
        });

        // initialize echoes the client's requested protocol version.
        h.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"}
            }
        }))
        .await;
        let resp = h.recv().await;
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(resp["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(resp["result"]["serverInfo"]["name"], "pilot");
        assert_eq!(
            resp["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );

        // Without a requested version the server advertises its default.
        h.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {}}))
            .await;
        let resp = h.recv().await;
        assert_eq!(resp["id"], 2);
        assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");

        // notifications/initialized produces no response; ping is next.
        h.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        h.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}))
            .await;
        let resp = h.recv().await;
        assert_eq!(resp["id"], 3);
        assert_eq!(resp["result"], json!({}));

        // tools/list exposes the pilot task and knowledge tools with JSON Schemas.
        h.send(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}))
            .await;
        let resp = h.recv().await;
        assert_eq!(resp["id"], 4);
        let tools = resp["result"]["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(
            names,
            vec![
                "pilot_run_task",
                "pilot_task_status",
                "pilot_tasks",
                "pilot_stop",
                "pilot_health",
                "pilot_knowledge_search",
                "pilot_knowledge_add",
                "pilot_knowledge_delete",
                "pilot_knowledge_categories"
            ]
        );
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
            assert!(
                !tool["description"].as_str().unwrap_or("").is_empty(),
                "{}",
                tool["name"]
            );
        }
        let run_tool = tools
            .iter()
            .find(|tool| tool["name"] == "pilot_run_task")
            .unwrap();
        assert_eq!(run_tool["inputSchema"]["required"], json!(["text"]));
        assert_eq!(
            run_tool["inputSchema"]["properties"]["text"]["type"],
            "string"
        );
        assert_eq!(
            run_tool["inputSchema"]["properties"]["mode"]["enum"],
            json!(["dry-run", "background", "guide", "drive"])
        );
        assert_eq!(
            run_tool["inputSchema"]["properties"]["fake"]["type"],
            "boolean"
        );

        // pilot_health reports configuration without any network call.
        let resp = h.call_tool(5, "pilot_health", json!({})).await;
        let health = tool_json(&resp);
        assert_eq!(health["ok"], true);
        assert_eq!(health["brain_url"], "ws://127.0.0.1:9999/v1/session");
        assert_eq!(health["fake"], true);
        assert_eq!(health["mode"], "guide");
        assert_eq!(health["allow_drive"], true);
        assert_eq!(health["windows"], cfg!(windows));
        assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

        // No task has run yet.
        let resp = h.call_tool(6, "pilot_task_status", json!({})).await;
        assert_eq!(tool_json(&resp), json!({"status": "none"}));

        let resp = h.call_tool(7, "pilot_tasks", json!({})).await;
        assert_eq!(tool_json(&resp), json!({"tasks": []}));

        let resp = h.call_tool(8, "pilot_stop", json!({})).await;
        assert_eq!(tool_json(&resp), json!({"stopped": false}));

        h.finish().await.expect("serve_io failed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn knowledge_mcp_tools_add_search_categories_and_delete() {
        let mut h = Harness::start(McpConfig::default());

        let resp = h
            .call_tool(
                1,
                "pilot_knowledge_add",
                json!({
                    "category": "Apps/Messenger",
                    "title": "Existující tab",
                    "text": "Používej facebook.com/messages, messenger.com chce PIN.",
                    "tags": ["messenger", "chat"]
                }),
            )
            .await;
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        let added = tool_json(&resp);
        let entry = &added["entry"];
        assert_eq!(entry["id"], 1);
        assert_eq!(entry["category"], "apps/messenger");
        assert_eq!(entry["title"], "Existující tab");
        assert_eq!(entry["tags"], json!(["messenger", "chat"]));

        let resp = h
            .call_tool(
                2,
                "pilot_knowledge_add",
                json!({
                    "category": "computer",
                    "text": "Počítač má tři monitory, primární je 1920x1080.",
                    "tags": "monitor, hardware"
                }),
            )
            .await;
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        let added_computer = tool_json(&resp);
        assert_eq!(added_computer["entry"]["category"], "computer");

        // Full-text search is prefix + diacritics-insensitive.
        let resp = h
            .call_tool(3, "pilot_knowledge_search", json!({"query": "pocitac"}))
            .await;
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        let search = tool_json(&resp);
        assert_eq!(search["count"], 1);
        assert_eq!(search["entries"][0]["category"], "computer");

        // Tag search + category filter + limit validation.
        let resp = h
            .call_tool(4, "pilot_knowledge_search", json!({"query": "messenger"}))
            .await;
        let search = tool_json(&resp);
        assert_eq!(search["count"], 1);
        assert_eq!(search["entries"][0]["id"], 1);
        let resp = h
            .call_tool(
                5,
                "pilot_knowledge_search",
                json!({"category": "computer"}),
            )
            .await;
        assert_eq!(tool_json(&resp)["count"], 1);
        let resp = h
            .call_tool(6, "pilot_knowledge_search", json!({"limit": 0}))
            .await;
        assert_eq!(resp["result"]["isError"], true);

        // Categories summary.
        let resp = h.call_tool(7, "pilot_knowledge_categories", json!({})).await;
        let categories = tool_json(&resp);
        assert_eq!(categories["total"], 2);
        assert_eq!(
            categories["categories"],
            json!([
                {"name": "apps/messenger", "count": 1},
                {"name": "computer", "count": 1}
            ])
        );

        // Delete and verify it is gone; missing ID is an error.
        let resp = h
            .call_tool(8, "pilot_knowledge_delete", json!({"id": 1}))
            .await;
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        assert_eq!(tool_json(&resp)["deleted"]["title"], "Existující tab");
        let resp = h
            .call_tool(9, "pilot_knowledge_delete", json!({"id": 999}))
            .await;
        assert_eq!(resp["result"]["isError"], true);
        let resp = h
            .call_tool(10, "pilot_knowledge_search", json!({"query": "messenger"}))
            .await;
        assert_eq!(tool_json(&resp)["count"], 0);

        let resp = h
            .call_tool(11, "pilot_knowledge_add", json!({"text": "   "}))
            .await;
        assert_eq!(resp["result"]["isError"], true);

        h.finish().await.expect("serve_io failed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_task_end_to_end_with_fake_brain() {
        let mut brain = fake_brain().await;

        let mut h = Harness::start(McpConfig {
            brain_url: brain.url(),
            fake: true,
            run_timeout: Duration::from_secs(10),
            ..Default::default()
        });

        let text = "plan: say \"Ahoj\"\ndone \"Hotovo\"";
        let resp = h
            .call_tool(1, "pilot_run_task", json!({"text": text}))
            .await;
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        let outcome = tool_json(&resp);
        assert_eq!(outcome["ok"], true);
        assert_eq!(outcome["status"], "done");
        assert_eq!(outcome["summary"], "Hotovo");
        let speech: Vec<&str> = outcome["speech"]
            .as_array()
            .expect("speech array")
            .iter()
            .map(|item| item.as_str().unwrap())
            .collect();
        assert!(speech.contains(&"Ahoj"), "speech: {speech:?}");
        let logs = outcome["logs"].as_array().expect("logs array");
        assert!(!logs.is_empty());
        assert!(
            logs.iter()
                .any(|log| log.as_str().unwrap().contains("fake:demo")),
            "logs: {logs:?}"
        );

        // pilot_task_status returns the same outcome JSON.
        let resp = h.call_tool(2, "pilot_task_status", json!({})).await;
        let status = tool_json(&resp);
        assert_eq!(status["ok"], true);
        assert_eq!(status["status"], "done");
        assert_eq!(status["summary"], "Hotovo");
        assert_eq!(status["speech"], outcome["speech"]);

        // pilot_tasks lists the task run in this process.
        let resp = h.call_tool(3, "pilot_tasks", json!({})).await;
        let list = tool_json(&resp);
        let tasks = list["tasks"].as_array().expect("tasks array");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["id"], "task-1");
        assert_eq!(tasks[0]["status"], "done");
        assert_eq!(tasks[0]["summary"], "Hotovo");
        assert_eq!(tasks[0]["text"], text);

        h.finish().await.expect("serve_io failed");
        brain.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn drive_mode_runs_when_allowed_with_fake_executor() {
        let mut brain = fake_brain().await;

        let mut h = Harness::start(McpConfig {
            brain_url: brain.url(),
            fake: true,
            allow_drive: true,
            run_timeout: Duration::from_secs(10),
            ..Default::default()
        });

        let resp = h
            .call_tool(
                1,
                "pilot_run_task",
                json!({"text": "plan: click 10 20\ndone \"Kliknuto\"", "mode": "drive"}),
            )
            .await;
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        let outcome = tool_json(&resp);
        assert_eq!(outcome["ok"], true);
        assert_eq!(outcome["status"], "done");
        assert_eq!(outcome["summary"], "Kliknuto");
        let logs = outcome["logs"].as_array().expect("logs array");
        assert!(
            logs.iter()
                .any(|log| log.as_str().unwrap().contains("[fake] click 10 20")),
            "logs: {logs:?}"
        );

        // The shared record remembers the mode-specific fake run.
        let resp = h.call_tool(2, "pilot_tasks", json!({})).await;
        let list = tool_json(&resp);
        assert_eq!(list["tasks"][0]["status"], "done");
        assert_eq!(list["tasks"][0]["id"], "task-1");

        h.finish().await.expect("serve_io failed");
        brain.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn protocol_errors_validation_and_drive_refusal() {
        let mut h = Harness::start(McpConfig {
            brain_url: "ws://127.0.0.1:1/v1/session".into(),
            run_timeout: Duration::from_secs(2),
            ..Default::default()
        });

        // Invalid JSON -> -32700 with id null.
        h.send_raw("{not json").await;
        let resp = h.recv().await;
        assert_eq!(resp["jsonrpc"], "2.0");
        assert!(resp["id"].is_null(), "{resp}");
        assert_eq!(resp["error"]["code"], -32700);

        // Unknown method -> -32601 with the request id.
        h.send(&json!({"jsonrpc": "2.0", "id": 10, "method": "nope/nope"}))
            .await;
        let resp = h.recv().await;
        assert_eq!(resp["id"], 10);
        assert_eq!(resp["error"]["code"], -32601);

        // Unknown tool -> tool result with isError true.
        let resp = h.call_tool(11, "pilot_does_not_exist", json!({})).await;
        assert_eq!(resp["result"]["isError"], true);
        assert!(tool_text(&resp).contains("pilot_does_not_exist"));

        // Missing / empty / wrong-typed text.
        let resp = h.call_tool(12, "pilot_run_task", json!({})).await;
        assert_eq!(resp["result"]["isError"], true);
        let resp = h
            .call_tool(13, "pilot_run_task", json!({"text": "   "}))
            .await;
        assert_eq!(resp["result"]["isError"], true);
        let resp = h.call_tool(14, "pilot_run_task", json!({"text": 42})).await;
        assert_eq!(resp["result"]["isError"], true);

        // Unknown mode / wrong-typed fake.
        let resp = h
            .call_tool(
                15,
                "pilot_run_task",
                json!({"text": "ahoj", "mode": "turbo"}),
            )
            .await;
        assert_eq!(resp["result"]["isError"], true);
        let resp = h
            .call_tool(16, "pilot_run_task", json!({"text": "ahoj", "fake": "yes"}))
            .await;
        assert_eq!(resp["result"]["isError"], true);

        // Drive requires allow_drive.
        let resp = h
            .call_tool(
                17,
                "pilot_run_task",
                json!({"text": "ahoj", "mode": "drive", "fake": true}),
            )
            .await;
        assert_eq!(resp["result"]["isError"], true);
        assert_eq!(tool_text(&resp), DRIVE_REFUSED);

        // Default mode = drive without allow_drive is refused as well.
        let mut h2 = Harness::start(McpConfig {
            mode: Mode::Drive,
            fake: true,
            ..Default::default()
        });
        let resp = h2
            .call_tool(1, "pilot_run_task", json!({"text": "ahoj"}))
            .await;
        assert_eq!(resp["result"]["isError"], true);
        assert_eq!(tool_text(&resp), DRIVE_REFUSED);
        h2.finish().await.expect("serve_io failed");

        // None of the rejected calls created a task.
        let resp = h.call_tool(18, "pilot_task_status", json!({})).await;
        assert_eq!(tool_json(&resp), json!({"status": "none"}));
        let resp = h.call_tool(19, "pilot_tasks", json!({})).await;
        assert_eq!(tool_json(&resp), json!({"tasks": []}));

        // A real (non-fake) run fails cleanly: on Windows the brain is
        // unreachable, elsewhere the Windows executor is unavailable.
        let resp = h
            .call_tool(20, "pilot_run_task", json!({"text": "ahoj"}))
            .await;
        assert_eq!(resp["result"]["isError"], true, "{resp}");
        let text = tool_text(&resp);
        let failed: Value = serde_json::from_str(text).unwrap_or_else(|_| json!({"error": text}));
        assert_eq!(failed["ok"], false);
        assert_eq!(failed["status"], "failed");
        assert!(
            failed["error"]
                .as_str()
                .map(|e| !e.is_empty())
                .unwrap_or(false),
            "failed outcome should carry an error: {failed}"
        );

        // The failure is stored as the last task outcome.
        let resp = h.call_tool(21, "pilot_task_status", json!({})).await;
        let status = tool_json(&resp);
        assert_eq!(status["status"], "failed");
        assert_eq!(status["ok"], false);
        let resp = h.call_tool(22, "pilot_tasks", json!({})).await;
        let list = tool_json(&resp);
        assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(list["tasks"][0]["status"], "failed");

        h.finish().await.expect("serve_io failed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_aborts_running_task_and_answers_pending_request() {
        // Accept TCP connections but never answer the WebSocket handshake, so
        // the client task stays pending until it is aborted.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
            }
        });

        let mut h = Harness::start(McpConfig {
            brain_url: format!("ws://{addr}/v1/session"),
            fake: true,
            run_timeout: Duration::from_secs(60),
            ..Default::default()
        });

        let first_text = "plan: say \"Nikdy\"\ndone \"Nikdy\"";
        h.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "pilot_run_task", "arguments": {"text": first_text}},
        }))
        .await;

        // A second task while the first is running is rejected as busy.
        let busy = h
            .call_tool(2, "pilot_run_task", json!({"text": "druhá"}))
            .await;
        assert_eq!(busy["result"]["isError"], true);
        assert!(tool_text(&busy).contains("běží"), "{busy}");

        let resp = h.call_tool(3, "pilot_tasks", json!({})).await;
        let list = tool_json(&resp);
        assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(list["tasks"][0]["id"], "task-1");
        assert_eq!(list["tasks"][0]["status"], "running");
        assert_eq!(list["tasks"][0]["text"], first_text);

        let resp = h.call_tool(4, "pilot_task_status", json!({})).await;
        let status = tool_json(&resp);
        assert_eq!(status["status"], "running");
        assert_eq!(status["ok"], false);

        // pilot_stop: first the pending run_task request is answered with a
        // cancelled outcome, then pilot_stop returns {"stopped": true}.
        h.send(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {"name": "pilot_stop", "arguments": {}},
        }))
        .await;
        let first = h.recv().await;
        let second = h.recv().await;
        assert_eq!(first["id"], 1, "first={first} second={second}");
        assert_eq!(first["result"]["isError"], false, "{first}");
        let outcome: Value = serde_json::from_str(tool_text(&first)).unwrap();
        assert_eq!(outcome["ok"], false);
        assert_eq!(outcome["status"], "cancelled");
        assert_eq!(outcome["summary"], "Zastaveno");
        assert_eq!(second["id"], 5);
        let stopped = tool_json(&second);
        assert_eq!(stopped, json!({"stopped": true}));

        // Stopping again reports that nothing was running.
        let resp = h.call_tool(6, "pilot_stop", json!({})).await;
        assert_eq!(tool_json(&resp), json!({"stopped": false}));

        // State now shows the task as cancelled.
        let resp = h.call_tool(7, "pilot_task_status", json!({})).await;
        let status = tool_json(&resp);
        assert_eq!(status["status"], "cancelled");
        assert_eq!(status["ok"], false);
        let resp = h.call_tool(8, "pilot_tasks", json!({})).await;
        let list = tool_json(&resp);
        assert_eq!(list["tasks"][0]["status"], "cancelled");

        h.finish().await.expect("serve_io failed");
        acceptor.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn partial_input_line_survives_task_completion() {
        use futures_util::{SinkExt, StreamExt};
        use pilot_protocol::{
            BrainToClient, ClientToBrain, SessionCreated, TaskStatus, PROTOCOL_VERSION,
        };
        use tokio::sync::oneshot;
        use tokio_tungstenite::tungstenite::Message;

        // A scripted brain that reports when the task is waiting for its
        // answer and only finishes when the test says so.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (ready_tx, ready_rx) = oneshot::channel::<()>();
        let (finish_tx, finish_rx) = oneshot::channel::<()>();
        let brain = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

            let message = ws.next().await.unwrap().unwrap();
            let Message::Text(text) = message else {
                panic!("expected SessionCreate text frame");
            };
            let parsed: ClientToBrain = serde_json::from_str(text.as_str()).unwrap();
            assert!(matches!(parsed, ClientToBrain::SessionCreate(_)));

            let created = BrainToClient::SessionCreated(SessionCreated {
                session: "s1".into(),
                protocol: PROTOCOL_VERSION,
                brain: "pilot-brain/test".into(),
                provider: Some("mock".into()),
                hosted_services: vec![],
            });
            ws.send(Message::text(serde_json::to_string(&created).unwrap()))
                .await
                .unwrap();

            let mut got_text = false;
            while !got_text {
                let message = ws.next().await.unwrap().unwrap();
                let Message::Text(text) = message else {
                    continue;
                };
                match serde_json::from_str::<ClientToBrain>(text.as_str()).unwrap() {
                    ClientToBrain::Elements { .. } => {}
                    ClientToBrain::UserText { .. } => got_text = true,
                    other => panic!("unexpected client message: {other:?}"),
                }
            }
            let _ = ready_tx.send(());
            let _ = finish_rx.await;

            let done = BrainToClient::TaskUpdate {
                session: "s1".into(),
                task_id: "t1".into(),
                status: TaskStatus::Done,
                summary: "Hotovo".into(),
            };
            ws.send(Message::text(serde_json::to_string(&done).unwrap()))
                .await
                .unwrap();
            // Keep the socket open until the client closes it.
            while let Some(Ok(message)) = ws.next().await {
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
        });

        let mut h = Harness::start(McpConfig {
            brain_url: format!("ws://{addr}/v1/session"),
            fake: true,
            run_timeout: Duration::from_secs(10),
            ..Default::default()
        });

        h.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "pilot_run_task", "arguments": {"text": "ahoj"}},
        }))
        .await;
        tokio::time::timeout(TEST_TIMEOUT, ready_rx)
            .await
            .expect("mock brain was not reached in time")
            .expect("mock brain dropped");

        // Write only the first half of a second request line (no newline).
        tokio::time::timeout(TEST_TIMEOUT, async {
            h.writer
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"pi")
                .await
                .unwrap();
            h.writer.flush().await.unwrap();
        })
        .await
        .expect("write timed out");
        // Let the server loop pick up the partial line and block on it.
        tokio::time::sleep(Duration::from_millis(100)).await;

        // Complete the task while the partial line is pending.
        finish_tx.send(()).unwrap();
        let resp = h.recv().await;
        assert_eq!(resp["id"], 1);
        let outcome = tool_json(&resp);
        assert_eq!(outcome["status"], "done");
        assert_eq!(outcome["summary"], "Hotovo");

        // Finish the partial line; its bytes must not have been lost when the
        // task completion cancelled the pending read.
        tokio::time::timeout(TEST_TIMEOUT, async {
            h.writer.write_all(b"ng\"}\n").await.unwrap();
            h.writer.flush().await.unwrap();
        })
        .await
        .expect("write timed out");
        let resp = h.recv().await;
        assert_eq!(resp["id"], 2, "partial input line was lost: {resp}");
        assert_eq!(resp["result"], json!({}));

        h.finish().await.expect("serve_io failed");
        tokio::time::timeout(TEST_TIMEOUT, brain)
            .await
            .expect("mock brain did not finish")
            .expect("mock brain panicked");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn eof_cancels_running_task_and_ends_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
            }
        });

        let mut h = Harness::start(McpConfig {
            brain_url: format!("ws://{addr}/v1/session"),
            fake: true,
            run_timeout: Duration::from_secs(60),
            ..Default::default()
        });

        h.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "pilot_run_task", "arguments": {"text": "plan: done \"\""}},
        }))
        .await;
        // Make sure the request was read and the task was spawned before EOF.
        let resp = h.call_tool(2, "pilot_tasks", json!({})).await;
        let list = tool_json(&resp);
        assert_eq!(list["tasks"][0]["status"], "running");

        h.finish().await.expect("serve_io failed");
        acceptor.abort();
    }
}
