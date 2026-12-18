//! Pilot MCP server: exposes Pilot tasks to MCP clients over stdio.
//!
//! Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout — one JSON object
//! per line, no `Content-Length` framing. stdout carries protocol messages
//! only; diagnostics never go to stdout.
//!
//! Tools: `pilot_run_task`, `pilot_task_status`, `pilot_tasks`, `pilot_stop`
//! and `pilot_health`. `pilot_run_task` runs one Pilot task through
//! [`pilot_client::run_text`] using a fresh client session. Because MCP tool
//! calls are non-interactive, risky confirmation requests from the brain are
//! always denied ([`pilot_client::DenyConfirmer`]). `Drive` mode is refused
//! unless [`McpConfig::allow_drive`] is set.
//!
//! While a task runs, the stdio loop keeps reading requests and selects
//! between the task finishing and the next input line, so `pilot_stop`,
//! `pilot_task_status`, `pilot_tasks`, `pilot_health` and `ping` stay
//! responsive. `pilot_stop` aborts the spawned task (dropping the WebSocket
//! session), marks the task cancelled and answers the pending
//! `pilot_run_task` request with a cancelled outcome.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use pilot_client::{
    run_text, ClientConfig, ClientError, DenyConfirmer, Executor, FakeExecutor, Presenter,
    TaskOutcome,
};
use pilot_protocol::{Mode, Platform, SpeechKind, TaskStatus};
use pilot_windows::WindowsExecutor;
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::oneshot;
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
        }
    }
}

/// Run the MCP server on the process stdin/stdout until stdin reaches EOF.
pub async fn serve_stdio(config: McpConfig) -> Result<(), String> {
    let reader = tokio::io::BufReader::new(tokio::io::stdin());
    serve_io(config, reader, tokio::io::stdout()).await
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
    let mut server = Server::new(config, writer);
    // Persistent buffer for the cancel-safe `read_until`: when the select
    // branch for task completion wins while a line is partially read, the
    // bytes stay here and the next `read_until` call continues appending.
    let mut pending: Vec<u8> = Vec::new();

    loop {
        let event = if let Some(run) = server.running.as_mut() {
            tokio::select! {
                res = &mut run.rx => LoopEvent::Completed(res),
                read = reader.read_until(b'\n', &mut pending) => LoopEvent::Line(read),
            }
        } else {
            LoopEvent::Line(reader.read_until(b'\n', &mut pending).await)
        };

        match event {
            LoopEvent::Completed(res) => server.on_completed(res).await?,
            LoopEvent::Line(Ok(0)) => {
                server.on_eof().await;
                break;
            }
            LoopEvent::Line(Ok(_)) => {
                let raw_bytes = std::mem::take(&mut pending);
                match String::from_utf8(raw_bytes) {
                    Ok(line) => {
                        let raw = line.trim_end_matches(['\r', '\n']);
                        if !raw.trim().is_empty() {
                            server.handle_line(raw).await?;
                        }
                    }
                    Err(err) => {
                        server
                            .send_error(
                                &Value::Null,
                                -32700,
                                &format!("Parse error: vstup není platné UTF-8: {err}"),
                            )
                            .await?;
                    }
                }
            }
            LoopEvent::Line(Err(err)) => {
                server.on_eof().await;
                return Err(format!("chyba čtení vstupu: {err}"));
            }
        }
    }

    Ok(())
}

enum LoopEvent {
    Completed(Result<Result<TaskOutcome, ClientError>, oneshot::error::RecvError>),
    Line(std::io::Result<usize>),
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

struct RunningTask {
    task_index: usize,
    request_id: Value,
    handle: JoinHandle<()>,
    rx: oneshot::Receiver<Result<TaskOutcome, ClientError>>,
    presenter: RecordingPresenter,
}

enum Completion {
    Result(Result<TaskOutcome, ClientError>),
    /// The spawned task ended without sending a result (e.g. it panicked).
    Lost,
}

struct Server<W> {
    config: McpConfig,
    writer: W,
    tasks: Vec<TaskRecord>,
    next_task_id: u64,
    running: Option<RunningTask>,
}

impl<W: AsyncWrite + Unpin + Send> Server<W> {
    fn new(config: McpConfig, writer: W) -> Self {
        Self {
            config,
            writer,
            tasks: Vec::new(),
            next_task_id: 0,
            running: None,
        }
    }

    async fn send(&mut self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(message)
            .map_err(|err| format!("nelze serializovat odpověď: {err}"))?;
        line.push('\n');
        // One request/response line per write, flushed immediately; only the
        // stdio loop writes, so responses can never interleave.
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(|err| format!("chyba zápisu odpovědi: {err}"))?;
        self.writer
            .flush()
            .await
            .map_err(|err| format!("chyba zápisu odpovědi: {err}"))?;
        Ok(())
    }

    async fn send_result(&mut self, id: &Value, result: Value) -> Result<(), String> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
        .await
    }

    async fn send_error(&mut self, id: &Value, code: i64, message: &str) -> Result<(), String> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        }))
        .await
    }

    async fn send_tool_text(
        &mut self,
        id: &Value,
        text: &str,
        is_error: bool,
    ) -> Result<(), String> {
        self.send_result(
            id,
            json!({
                "content": [{"type": "text", "text": text}],
                "isError": is_error,
            }),
        )
        .await
    }

    async fn handle_line(&mut self, line: &str) -> Result<(), String> {
        let value: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(err) => {
                return self
                    .send_error(&Value::Null, -32700, &format!("Parse error: {err}"))
                    .await;
            }
        };
        let Some(obj) = value.as_object() else {
            return self
                .send_error(
                    &Value::Null,
                    -32600,
                    "Invalid Request: expected a JSON object",
                )
                .await;
        };
        let id = obj.get("id").cloned();
        let Some(method) = obj
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            let id = id.unwrap_or(Value::Null);
            return self
                .send_error(&id, -32600, "Invalid Request: missing method")
                .await;
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);
        match id {
            // JSON-RPC notification (e.g. `notifications/initialized`): never
            // answered, even if the method is unknown.
            None => Ok(()),
            Some(id) => self.handle_request(id, &method, &params).await,
        }
    }

    async fn handle_request(
        &mut self,
        id: Value,
        method: &str,
        params: &Value,
    ) -> Result<(), String> {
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
                self.send_result(&id, result).await
            }
            // Only reached when a client sends it with an id; normally it is a
            // notification and was already ignored above.
            "notifications/initialized" => self.send_result(&id, json!({})).await,
            "ping" => self.send_result(&id, json!({})).await,
            "tools/list" => {
                self.send_result(&id, json!({"tools": tool_definitions()}))
                    .await
            }
            "tools/call" => self.handle_tools_call(&id, params).await,
            _ => {
                self.send_error(&id, -32601, &format!("Method not found: {method}"))
                    .await
            }
        }
    }

    async fn handle_tools_call(&mut self, id: &Value, params: &Value) -> Result<(), String> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return self
                .send_error(id, -32602, "Invalid params: missing tool name")
                .await;
        };
        let empty = json!({});
        let args = match params.get("arguments") {
            Some(value) if !value.is_null() => value,
            _ => &empty,
        };
        match name {
            "pilot_run_task" => self.tool_run_task(id, args).await,
            "pilot_task_status" => {
                let text = self.task_status_text();
                self.send_tool_text(id, &text, false).await
            }
            "pilot_tasks" => {
                let text = self.tasks_text();
                self.send_tool_text(id, &text, false).await
            }
            "pilot_stop" => self.tool_stop(id).await,
            "pilot_health" => {
                let text = self.health_text();
                self.send_tool_text(id, &text, false).await
            }
            other => {
                let message = format!("Neznámý nástroj: {other}");
                self.send_tool_text(id, &message, true).await
            }
        }
    }

    async fn tool_run_task(&mut self, id: &Value, args: &Value) -> Result<(), String> {
        let Some(obj) = args.as_object() else {
            return self
                .send_tool_text(
                    id,
                    "Parametry nástroje pilot_run_task musí být JSON objekt.",
                    true,
                )
                .await;
        };

        let text = match obj.get("text") {
            Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
            Some(Value::String(_)) => {
                return self
                    .send_tool_text(id, "Parametr text nesmí být prázdný.", true)
                    .await
            }
            Some(_) => {
                return self
                    .send_tool_text(id, "Parametr text musí být řetězec.", true)
                    .await
            }
            None => {
                return self
                    .send_tool_text(id, "Chybí povinný parametr text.", true)
                    .await
            }
        };

        let mode = match obj.get("mode") {
            None | Some(Value::Null) => self.config.mode,
            Some(Value::String(value)) => match Mode::parse(value) {
                Some(mode) => mode,
                None => {
                    let message = format!(
                        "Neplatný režim \"{value}\". Povolené hodnoty: dry-run, background, guide, drive."
                    );
                    return self.send_tool_text(id, &message, true).await;
                }
            },
            Some(_) => {
                return self
                    .send_tool_text(id, "Parametr mode musí být řetězec.", true)
                    .await
            }
        };

        let fake_arg = match obj.get("fake") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return self
                    .send_tool_text(id, "Parametr fake musí být boolean.", true)
                    .await
            }
        };
        let fake = fake_arg || self.config.fake;

        if mode == Mode::Drive && !self.config.allow_drive {
            return self.send_tool_text(id, DRIVE_REFUSED, true).await;
        }

        if let Some(run) = &self.running {
            let running_id = &self.tasks[run.task_index].id;
            let message =
                format!("Úloha {running_id} už běží. Nejdřív ji zastav nástrojem pilot_stop.");
            return self.send_tool_text(id, &message, true).await;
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
                    return self.send_tool_text(id, &message, true).await;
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
        let task_text = text;
        let (tx, rx) = oneshot::channel();
        let handle = tokio::spawn(async move {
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
            let _ = tx.send(result);
        });

        self.running = Some(RunningTask {
            task_index,
            request_id: id.clone(),
            handle,
            rx,
            presenter,
        });
        Ok(())
    }

    async fn on_completed(
        &mut self,
        res: Result<Result<TaskOutcome, ClientError>, oneshot::error::RecvError>,
    ) -> Result<(), String> {
        let completion = match res {
            Ok(result) => Completion::Result(result),
            Err(_) => Completion::Lost,
        };
        self.finish_running(completion).await
    }

    async fn finish_running(&mut self, completion: Completion) -> Result<(), String> {
        let Some(run) = self.running.take() else {
            return Ok(());
        };
        let recorded = run.presenter.snapshot();
        let (outcome, is_error) = {
            let record = &mut self.tasks[run.task_index];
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
        self.send_tool_text(&run.request_id, &pretty(&outcome), is_error)
            .await
    }

    async fn tool_stop(&mut self, id: &Value) -> Result<(), String> {
        if self.running.is_none() {
            return self
                .send_tool_text(id, &pretty(&json!({"stopped": false})), false)
                .await;
        }

        // The task may have finished just before this request was read; its
        // completion is then already waiting in the channel. Report the real
        // outcome instead of pretending to stop a finished task.
        let early = {
            let run = self.running.as_mut().expect("checked above");
            match run.rx.try_recv() {
                Ok(result) => Some(Completion::Result(result)),
                Err(oneshot::error::TryRecvError::Closed) => Some(Completion::Lost),
                Err(oneshot::error::TryRecvError::Empty) => None,
            }
        };
        if let Some(completion) = early {
            self.finish_running(completion).await?;
            return self
                .send_tool_text(id, &pretty(&json!({"stopped": false})), false)
                .await;
        }

        let run = self.running.take().expect("checked above");
        run.handle.abort();
        // Aborting drops the client session future (and with it the WebSocket
        // to the brain). Give cancellation a brief moment so the presenter has
        // settled, then record and answer the pending run_task request.
        let _ = tokio::time::timeout(Duration::from_millis(500), run.handle).await;
        let recorded = run.presenter.snapshot();
        let outcome = {
            let record = &mut self.tasks[run.task_index];
            record.apply_recorded(recorded);
            record.status = TaskState::Cancelled;
            record.summary = "Zastaveno".to_string();
            record.error = None;
            record.outcome_json()
        };
        self.send_tool_text(&run.request_id, &pretty(&outcome), false)
            .await?;
        self.send_tool_text(id, &pretty(&json!({"stopped": true})), false)
            .await
    }

    async fn on_eof(&mut self) {
        if let Some(run) = self.running.take() {
            let RunningTask {
                task_index,
                handle,
                presenter,
                ..
            } = run;
            handle.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
            let recorded = presenter.snapshot();
            let record = &mut self.tasks[task_index];
            record.apply_recorded(recorded);
            record.status = TaskState::Cancelled;
            record.summary = "Zastaveno".to_string();
            record.error = None;
        }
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

        // tools/list exposes the five pilot_ tools with JSON Schemas.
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
                "pilot_health"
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
