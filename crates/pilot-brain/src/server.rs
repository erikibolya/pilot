//! Loopback HTTP/WebSocket server and per-session turn orchestration.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use pilot_core::{
    PlanRequest, PlanStream, PlannerError, TaskItem, TaskStore, TurnEvent, TurnProcessor,
};
use pilot_gate::GateDecision;
use pilot_lines::Command;
use pilot_protocol::{
    AppNoteEntry, AutonomySettings, BrainToClient, ClientToBrain, CommandLine, ElementInfo,
    FrameImage, Mode, Platform, SessionCreated, SpeechKind, TaskStatus, PROTOCOL_VERSION,
};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::task::JoinHandle;

use crate::automations::{now_epoch, AutomationStore, ScheduleSpec};
use crate::knowledge::KnowledgeStore;
use crate::providers::{hosted_services, PlanBackend};
use crate::routing::looks_complex;
use crate::{BrainConfig, BrainError, BrainHandle, BRAIN_VERSION};

#[derive(Clone)]
struct AppState {
    config: Arc<BrainConfig>,
    provider: Arc<String>,
    backend: Arc<dyn PlanBackend>,
    /// Optional fast model/effort used for simple first turns.
    fast_backend: Option<Arc<dyn PlanBackend>>,
    hosted: Arc<Vec<String>>,
    sessions: Arc<AtomicU64>,
    knowledge: Arc<Mutex<KnowledgeStore>>,
    automations: Arc<Mutex<AutomationStore>>,
}

/// Multi-turn observe/replan bound. Long real tasks (opening apps, navigating
/// browser UI, reading/verifying several steps) can easily take dozens of
/// observe → replan turns, so allow a generous budget of 100.
const MAX_PLANNER_TURNS: usize = 100;
/// How long one planner turn waits for all dispatched command results.
const COMMAND_RESULT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to wait for fresh frames/elements after the last command result.
/// The client captures a screenshot and walks UI Automation (up to ~1.65 s)
/// before sending fresh elements, so 400 ms was too short on busy windows.
const FRESH_UI_WAIT: Duration = Duration::from_millis(2500);
/// Summary sent when the planner uses all turns without finishing.
const TURN_LIMIT_SUMMARY: &str = "Limit kroků vyčerpán";
/// How many consecutive turns containing only invalid lines (or prose instead
/// of commands) are sent back to the planner for correction before giving up.
const MAX_INVALID_RETRIES: usize = 2;
/// Maximum number of parse errors repeated back in the next planner prompt.
const MAX_PARSE_REPORT: usize = 4;

struct SessionMeta {
    id: String,
    platform: Platform,
    mode: Mode,
    language: String,
    autonomy: AutonomySettings,
    app_notes: Vec<AppNoteEntry>,
    active_app: Option<String>,
}

struct ActiveTask {
    task_id: String,
    cancel: watch::Sender<bool>,
    handle: JoinHandle<()>,
}

enum TaskMsg {
    Send(BrainToClient),
    Finished { task_id: String },
}

/// Session-wide observation signals shared by the socket loop and the active
/// task: command results plus fresh-frame/element generations.
#[derive(Clone)]
struct LiveSignals {
    command_results: Arc<Mutex<HashMap<String, (bool, String)>>>,
    results_tx: watch::Sender<u64>,
    frames_tx: watch::Sender<u64>,
    elements_tx: watch::Sender<u64>,
    followups: Arc<Mutex<Vec<String>>>,
    /// Bumped whenever a new follow-up arrives so a running planner turn can
    /// be interrupted and replanned immediately with the new instruction.
    followups_tx: watch::Sender<u64>,
}

impl LiveSignals {
    fn new() -> Self {
        let (results_tx, _) = watch::channel(0u64);
        let (frames_tx, _) = watch::channel(0u64);
        let (elements_tx, _) = watch::channel(0u64);
        let (followups_tx, _) = watch::channel(0u64);
        Self {
            command_results: Arc::new(Mutex::new(HashMap::new())),
            results_tx,
            frames_tx,
            elements_tx,
            followups: Arc::new(Mutex::new(Vec::new())),
            followups_tx,
        }
    }

    async fn clear_followups(&self) {
        self.followups.lock().await.clear();
    }

    async fn push_followup(&self, text: String) {
        let mut followups = self.followups.lock().await;
        followups.push(text);
        // Keep the steering context bounded.
        if followups.len() > 12 {
            let excess = followups.len() - 12;
            followups.drain(..excess);
        }
        drop(followups);
        self.followups_tx.send_modify(|v| *v = v.wrapping_add(1));
    }

    async fn take_followups(&self) -> Vec<String> {
        let mut followups = self.followups.lock().await;
        std::mem::take(&mut *followups)
    }

    async fn has_followups(&self) -> bool {
        !self.followups.lock().await.is_empty()
    }

    async fn clear_results(&self) {
        self.command_results.lock().await.clear();
    }

    async fn record_result(&self, cmd_id: String, ok: bool, outcome: String) {
        self.command_results
            .lock()
            .await
            .insert(cmd_id, (ok, outcome));
        self.results_tx.send_modify(|v| *v = v.wrapping_add(1));
    }
}

#[derive(Clone)]
struct TaskContext {
    backend: Arc<dyn PlanBackend>,
    fast_backend: Option<Arc<dyn PlanBackend>>,
    session: String,
    task_id: String,
    mode: Mode,
    demo_dry_run_only: bool,
    autonomy: AutonomySettings,
    confirm_timeout: Duration,
    tx: mpsc::UnboundedSender<TaskMsg>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
    /// Pending structured questions awaiting a `QuestionReply` from the client.
    questions: Arc<Mutex<HashMap<String, oneshot::Sender<String>>>>,
    tasks: Arc<Mutex<TaskStore>>,
    history: Arc<Mutex<Vec<(String, String)>>>,
    elements: Arc<Mutex<Vec<ElementInfo>>>,
    secure_focus: Arc<AtomicBool>,
    frames: Arc<Mutex<Vec<FrameImage>>>,
    signals: LiveSignals,
    knowledge: Arc<Mutex<KnowledgeStore>>,
    automations: Arc<Mutex<AutomationStore>>,
    debug_trace: bool,
}

impl TaskContext {
    fn emit(&self, message: BrainToClient) {
        let _ = self.tx.send(TaskMsg::Send(message));
    }

    fn log(&self, level: &str, message: impl Into<String>) {
        self.emit(BrainToClient::Log {
            session: self.session.clone(),
            level: level.to_string(),
            message: message.into(),
        });
    }

    /// Structured debug trace event forwarded to the tray runtime's trace file
    /// when `debug.enabled` is on. No-op (no WS traffic) otherwise.
    fn trace(&self, event: &str, data: serde_json::Value) {
        if !self.debug_trace {
            return;
        }
        let payload = serde_json::json!({
            "event": event,
            "task_id": self.task_id,
            "session": self.session,
            "data": data,
        });
        self.emit(BrainToClient::Log {
            session: self.session.clone(),
            level: "trace".to_string(),
            message: payload.to_string(),
        });
    }
}

enum TurnOutcome {
    Done { summary: String },
    Cancelled,
    Failed(PlannerError),
    EndedWithoutDone,
}

enum EventFlow {
    Continue,
    Outcome(TurnOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Close,
}

enum ConfirmOutcome {
    Approved,
    Denied,
    Timeout,
    Cancelled,
}

// ---------------------------------------------------------------- server startup

#[allow(dead_code)]
pub(crate) async fn start(
    config: BrainConfig,
    provider: String,
    backend: Arc<dyn PlanBackend>,
) -> Result<BrainHandle, BrainError> {
    start_with_fast(config, provider, backend, None).await
}

pub(crate) async fn start_with_fast(
    config: BrainConfig,
    provider: String,
    backend: Arc<dyn PlanBackend>,
    fast_backend: Option<Arc<dyn PlanBackend>>,
) -> Result<BrainHandle, BrainError> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port))
        .await
        .map_err(|error| {
            BrainError::msg(format!(
                "Nepodařilo se otevřít port {} na 127.0.0.1: {error}",
                config.port
            ))
        })?;
    let addr: SocketAddr = listener.local_addr().map_err(|error| {
        BrainError::msg(format!("Nepodařilo se zjistit adresu serveru: {error}"))
    })?;
    let mut hosted = hosted_services(&provider);
    if let Some(fast) = &fast_backend {
        for service in hosted_services(&fast.name()) {
            if !hosted.contains(&service) {
                hosted.push(service);
            }
        }
    }
    let knowledge = Arc::new(Mutex::new(KnowledgeStore::open(
        config.knowledge_path.clone(),
    )));
    let automations = Arc::new(Mutex::new(AutomationStore::open(
        config.automations_path.clone(),
    )));
    let state = AppState {
        config: Arc::new(config),
        provider: Arc::new(provider.clone()),
        backend,
        fast_backend,
        hosted: Arc::new(hosted),
        sessions: Arc::new(AtomicU64::new(0)),
        knowledge,
        automations,
    };
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let app = router(state);
    tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        if let Err(error) = server.await {
            tracing::error!(%error, "server pilot-brain skončil chybou");
        }
    });
    Ok(BrainHandle {
        addr,
        provider,
        shutdown: Some(shutdown_tx),
    })
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/session", get(ws_handler))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "brain": BRAIN_VERSION,
        "provider": state.provider.as_str(),
    }))
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

// ---------------------------------------------------------------- helpers

async fn send_msg<S>(sink: &mut S, message: &BrainToClient) -> Result<(), axum::Error>
where
    S: futures_util::Sink<Message, Error = axum::Error> + Unpin,
{
    let text = match serde_json::to_string(message) {
        Ok(text) => text,
        Err(error) => {
            tracing::error!(%error, "nepodařilo se serializovat zprávu pro klienta");
            return Ok(());
        }
    };
    sink.send(Message::Text(text.into())).await
}

async fn send_log(
    sink: &mut SplitSink<WebSocket, Message>,
    session: &str,
    level: &str,
    message: impl Into<String>,
) -> Result<(), axum::Error> {
    send_msg(
        sink,
        &BrainToClient::Log {
            session: session.to_string(),
            level: level.to_string(),
            message: message.into(),
        },
    )
    .await
}

fn resolve_language(session_language: Option<&str>, config_language: &str) -> String {
    let pick = |value: &str| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    };
    session_language
        .and_then(pick)
        .or_else(|| pick(config_language))
        .unwrap_or_else(|| "cs".to_string())
}

fn render_tasks(store: &TaskStore) -> String {
    let active_id = store.active().map(|item| item.id.clone());
    let mut lines: Vec<String> = Vec::new();
    for item in store.items() {
        let mark = if item.done { "x" } else { " " };
        let active = if active_id.as_deref() == Some(item.id.as_str()) {
            " (aktivní)"
        } else {
            ""
        };
        lines.push(format!("- [{mark}] #{} {}{active}", item.id, item.text));
    }
    for note in store.notes() {
        lines.push(format!("- poznámka: {note}"));
    }
    lines.join("\n")
}

fn item_summary_added(item: &TaskItem) -> String {
    format!("Přidán úkol #{}: {}", item.id, item.text)
}

/// True when a `done` summary clearly promises another step in a future turn
/// (for example "v dalším kole ověřím…" / "I will verify next turn"). Models
/// sometimes write this despite the prompt; treating it as final would skip
/// the remaining work.
fn done_promises_more(summary: &str) -> bool {
    let lower = summary.to_lowercase();
    const CUES: &[&str] = &[
        "v dalším kole",
        "v dalsim kole",
        "dalším kroku",
        "dalsim kroku",
        "dále ověř",
        "dále otevř",
        "ověřím",
        "overim",
        "zkusím",
        "zkusim",
        "budu pokračovat",
        "budu pokracovat",
        "pokračovat",
        "pokracovat",
        "počkám",
        "pockam",
        "následně",
        "nasledne",
        "next turn",
        "next step",
        "in the next",
        "i will ",
        "i'll ",
        "will verify",
        "will check",
        "will open",
        "will click",
        "let me check",
        "continuing",
    ];
    CUES.iter().any(|cue| lower.contains(cue))
}

/// Turn instant-command lines into a one-chunk plan script closed by `done`.
fn instant_script(lines: Vec<String>) -> String {
    let mut script = lines.join("\n");
    if !script.is_empty() {
        script.push('\n');
    }
    // Live overlay/mcp control should not replace the visible answer with a
    // "Hotovo." chip; end silently so the overlay change is the only effect.
    let silent = !lines.is_empty()
        && lines.iter().all(|line| {
            line.starts_with("overlay ")
                || line.starts_with("mcp ")
        });
    if silent {
        script.push_str("done \"\"\n");
    } else {
        script.push_str("done \"Hotovo.\"\n");
    }
    script
}

async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    loop {
        if rx.changed().await.is_err() {
            return;
        }
        if *rx.borrow() {
            return;
        }
    }
}

async fn record_history(
    history: &Arc<Mutex<Vec<(String, String)>>>,
    instruction: &str,
    reply: &str,
) {
    let mut history = history.lock().await;
    history.push((instruction.to_string(), reply.to_string()));
    const KEEP: usize = 6;
    if history.len() > KEEP {
        let excess = history.len() - KEEP;
        history.drain(..excess);
    }
}

// ---------------------------------------------------------------- socket loop

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    // --- first message: SessionCreate ---
    let first_text = loop {
        match socket.recv().await {
            Some(Ok(Message::Text(text))) => break text.to_string(),
            Some(Ok(Message::Binary(_))) => {
                let error = BrainToClient::Error {
                    session: String::new(),
                    code: "expected_session_create".to_string(),
                    message: "První zpráva musí být session_create v textové podobě.".to_string(),
                };
                let _ = send_msg(&mut socket, &error).await;
                let _ = socket.send(Message::Close(None)).await;
                return;
            }
            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => continue,
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
        }
    };
    let create = match serde_json::from_str::<ClientToBrain>(&first_text) {
        Ok(ClientToBrain::SessionCreate(create)) => create,
        Ok(_) => {
            let error = BrainToClient::Error {
                session: String::new(),
                code: "expected_session_create".to_string(),
                message: "První zpráva musí být session_create.".to_string(),
            };
            let _ = send_msg(&mut socket, &error).await;
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
        Err(parse_error) => {
            let error = BrainToClient::Error {
                session: String::new(),
                code: "bad_message".to_string(),
                message: format!("Nerozumím první zprávě: {parse_error}"),
            };
            let _ = send_msg(&mut socket, &error).await;
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    if create.protocol != PROTOCOL_VERSION {
        let error = BrainToClient::Error {
            session: String::new(),
            code: "protocol_mismatch".to_string(),
            message: format!(
                "Nepodporovaná verze protokolu {} – potřebuji protokol {}.",
                create.protocol, PROTOCOL_VERSION
            ),
        };
        let _ = send_msg(&mut socket, &error).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    let number = state.sessions.fetch_add(1, Ordering::Relaxed) + 1;
    let mut meta = SessionMeta {
        id: format!("s{number}"),
        platform: create.platform,
        mode: create.mode,
        language: resolve_language(create.language.as_deref(), &state.config.language),
        autonomy: create.autonomy.unwrap_or_default().clamped(),
        app_notes: create.app_notes,
        active_app: create.active_app,
    };
    let created = BrainToClient::SessionCreated(SessionCreated {
        session: meta.id.clone(),
        protocol: PROTOCOL_VERSION,
        brain: BRAIN_VERSION.to_string(),
        provider: Some(state.provider.as_ref().clone()),
        hosted_services: state.hosted.as_ref().clone(),
    });
    if send_msg(&mut socket, &created).await.is_err() {
        return;
    }

    let (mut sink, mut receiver) = socket.split();
    let (task_tx, mut task_rx) = mpsc::unbounded_channel::<TaskMsg>();
    let elements: Arc<Mutex<Vec<ElementInfo>>> = Arc::new(Mutex::new(Vec::new()));
    let secure_focus = Arc::new(AtomicBool::new(false));
    let frames: Arc<Mutex<Vec<FrameImage>>> = Arc::new(Mutex::new(Vec::new()));
    let tasks: Arc<Mutex<TaskStore>> = Arc::new(Mutex::new(TaskStore::new()));
    let history: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let pending: Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let questions: Arc<Mutex<HashMap<String, oneshot::Sender<String>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let signals = LiveSignals::new();
    let mut active: Option<ActiveTask> = None;
    let mut task_counter: u64 = 0;
    let mut closed = false;

    while !closed {
        tokio::select! {
            biased;
            outbound = task_rx.recv() => {
                match outbound {
                    Some(TaskMsg::Send(message)) => {
                        if send_msg(&mut sink, &message).await.is_err() {
                            closed = true;
                        }
                    }
                    Some(TaskMsg::Finished { task_id }) => {
                        let matches_active = active
                            .as_ref()
                            .map(|task| task.task_id == task_id)
                            .unwrap_or(false);
                        if matches_active {
                            active = None;
                        }
                    }
                    None => {}
                }
            }
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let text = text.to_string();
                        match serde_json::from_str::<ClientToBrain>(&text) {
                            Ok(message) => {
                                let flow = handle_client_message(
                                    message,
                                    &mut meta,
                                    &state,
                                    &elements,
                                    &secure_focus,
                                    &frames,
                                    &tasks,
                                    &history,
                                    &pending,
                                    &questions,
                                    &signals,
                                    &task_tx,
                                    &mut active,
                                    &mut task_counter,
                                    &mut sink,
                                ).await;
                                if flow == Flow::Close {
                                    closed = true;
                                }
                            }
                            Err(parse_error) => {
                                let message = BrainToClient::Error {
                                    session: meta.id.clone(),
                                    code: "bad_message".to_string(),
                                    message: format!("Nerozumím zprávě: {parse_error}"),
                                };
                                if send_msg(&mut sink, &message).await.is_err() {
                                    closed = true;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        let message = BrainToClient::Error {
                            session: meta.id.clone(),
                            code: "bad_message".to_string(),
                            message: "Binární zprávy nepodporuji, posílej JSON text.".to_string(),
                        };
                        if send_msg(&mut sink, &message).await.is_err() {
                            closed = true;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        closed = true;
                    }
                    Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                }
            }
        }
    }

    if let Some(task) = active.take() {
        let _ = task.cancel.send(true);
        task.handle.abort();
    }
    pending.lock().await.clear();
    questions.lock().await.clear();
    let _ = sink.close().await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_client_message(
    message: ClientToBrain,
    meta: &mut SessionMeta,
    state: &AppState,
    elements: &Arc<Mutex<Vec<ElementInfo>>>,
    secure_focus: &Arc<AtomicBool>,
    frames: &Arc<Mutex<Vec<FrameImage>>>,
    tasks: &Arc<Mutex<TaskStore>>,
    history: &Arc<Mutex<Vec<(String, String)>>>,
    pending: &Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
    questions: &Arc<Mutex<HashMap<String, oneshot::Sender<String>>>>,
    signals: &LiveSignals,
    task_tx: &mpsc::UnboundedSender<TaskMsg>,
    active: &mut Option<ActiveTask>,
    task_counter: &mut u64,
    sink: &mut SplitSink<WebSocket, Message>,
) -> Flow {
    match message {
        ClientToBrain::SessionCreate(_) => {
            if send_log(sink, &meta.id, "warn", "Session už je vytvořená.")
                .await
                .is_err()
            {
                return Flow::Close;
            }
            Flow::Continue
        }
        ClientToBrain::UserText {
            session,
            text,
            active_app,
            app_notes,
            autonomy,
        } => {
            if session != meta.id {
                if send_log(sink, &meta.id, "warn", "Neznámá session – text ignoruji.")
                    .await
                    .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            let instruction = text.trim().to_string();
            if instruction.is_empty() {
                if send_log(sink, &meta.id, "info", "Prázdný text – ignoruji.")
                    .await
                    .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            if active
                .as_ref()
                .map(|task| task.handle.is_finished())
                .unwrap_or(false)
            {
                *active = None;
            }
            if active.is_some() {
                if send_log(sink, &meta.id, "warn", "Ještě běží předchozí úkol.")
                    .await
                    .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }

            // Apply per-task context from UserText before creating the task:
            // active_app and app_notes replace the session values, autonomy
            // only when supplied (None keeps the session default).
            meta.active_app = active_app
                .map(|app| app.trim().to_string())
                .filter(|app| !app.is_empty());
            meta.app_notes = app_notes;
            if let Some(autonomy) = autonomy {
                meta.autonomy = autonomy.clamped();
            }

            *task_counter += 1;
            let task_id = format!("t{}", *task_counter);
            let running = BrainToClient::TaskUpdate {
                session: meta.id.clone(),
                task_id: task_id.clone(),
                status: TaskStatus::Running,
                summary: String::new(),
            };
            if send_msg(sink, &running).await.is_err() {
                return Flow::Close;
            }
            let thinking = BrainToClient::State {
                session: meta.id.clone(),
                state: "thinking".to_string(),
            };
            if send_msg(sink, &thinking).await.is_err() {
                return Flow::Close;
            }

            // The demo provider must never drive a real desktop: on non-fake
            // platforms outside dry-run it is forced into dry-run and acting
            // commands are only logged, never dispatched.
            let demo_dry_run_only = state.provider.as_str() == "fake:demo"
                && meta.platform != Platform::Fake
                && meta.mode != Mode::DryRun;
            let effective_mode = if demo_dry_run_only {
                Mode::DryRun
            } else {
                meta.mode
            };

            // Instant commands skip the planner entirely and still run through
            // the normal turn processor, gate and confirmation flow.
            let instant = pilot_core::instant::instant_commands(&instruction).map(instant_script);
            let history_snapshot = history.lock().await.clone();
            let request = PlanRequest {
                instruction,
                mode: effective_mode,
                language: meta.language.clone(),
                history: history_snapshot,
                autonomy: meta.autonomy.clone(),
                previous_outcomes: Vec::new(),
                active_app: meta.active_app.clone(),
                app_notes: meta.app_notes.clone(),
                user_followups: Vec::new(),
                knowledge: Vec::new(),
                knowledge_total: 0,
                knowledge_categories: Vec::new(),
                automations_summary: String::new(),
            };
            signals.clear_followups().await;
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let context = TaskContext {
                backend: state.backend.clone(),
                fast_backend: state.fast_backend.clone(),
                session: meta.id.clone(),
                task_id: task_id.clone(),
                mode: effective_mode,
                demo_dry_run_only,
                autonomy: meta.autonomy.clone(),
                confirm_timeout: state.config.confirm_timeout,
                tx: task_tx.clone(),
                pending: pending.clone(),
                questions: questions.clone(),
                tasks: tasks.clone(),
                history: history.clone(),
                elements: elements.clone(),
                secure_focus: secure_focus.clone(),
                frames: frames.clone(),
                signals: signals.clone(),
                knowledge: state.knowledge.clone(),
                automations: state.automations.clone(),
                debug_trace: state.config.debug_trace,
            };
            let handle = tokio::spawn(run_task(context, cancel_rx, request, instant));
            *active = Some(ActiveTask {
                task_id,
                cancel: cancel_tx,
                handle,
            });
            Flow::Continue
        }
        ClientToBrain::ConfirmationReply {
            session,
            confirm_id,
            approved,
        } => {
            if session != meta.id {
                if send_log(
                    sink,
                    &meta.id,
                    "warn",
                    "Neznámá session – potvrzení ignoruji.",
                )
                .await
                .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            if let Some(sender) = pending.lock().await.remove(&confirm_id) {
                let _ = sender.send(approved);
            }
            Flow::Continue
        }
        ClientToBrain::CommandResult {
            session,
            task_id,
            cmd_id,
            ok,
            outcome,
        } => {
            if session != meta.id {
                if send_log(
                    sink,
                    &meta.id,
                    "warn",
                    "Neznámá session – výsledek příkazu ignoruji.",
                )
                .await
                .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            // Results are useful only while their task is active; late or
            // unexpected results are ignored gracefully.
            let matches_active = active
                .as_ref()
                .map(|task| task.task_id == task_id && !task.handle.is_finished())
                .unwrap_or(false);
            if matches_active {
                signals.record_result(cmd_id, ok, outcome).await;
            }
            Flow::Continue
        }
        ClientToBrain::Elements {
            session,
            elements: fresh,
            secure_focus: secure,
        } => {
            if session != meta.id {
                if send_log(sink, &meta.id, "warn", "Neznámá session – prvky ignoruji.")
                    .await
                    .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            *elements.lock().await = fresh;
            secure_focus.store(secure, Ordering::Relaxed);
            signals.elements_tx.send_modify(|v| *v = v.wrapping_add(1));
            Flow::Continue
        }
        ClientToBrain::Frames {
            session,
            frames: fresh,
        } => {
            if session != meta.id {
                if send_log(sink, &meta.id, "warn", "Neznámá session – snímky ignoruji.")
                    .await
                    .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            *frames.lock().await = fresh;
            signals.frames_tx.send_modify(|v| *v = v.wrapping_add(1));
            Flow::Continue
        }
        ClientToBrain::UserFollowUp { session, text } => {
            if session != meta.id {
                if send_log(
                    sink,
                    &meta.id,
                    "warn",
                    "Neznámá session – dodatečný pokyn ignoruji.",
                )
                .await
                .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            let text = text.trim().to_string();
            if text.is_empty() {
                return Flow::Continue;
            }
            let has_active_task = active
                .as_ref()
                .map(|task| !task.handle.is_finished())
                .unwrap_or(false);
            if has_active_task {
                signals.push_followup(text).await;
            } else if send_log(
                sink,
                &meta.id,
                "warn",
                "Dodatečný pokyn přišel, ale žádný úkol neběží – ignoruji.",
            )
            .await
            .is_err()
            {
                return Flow::Close;
            }
            Flow::Continue
        }
        ClientToBrain::QuestionReply {
            session,
            question_id,
            answer,
        } => {
            if session != meta.id {
                if send_log(sink, &meta.id, "warn", "Neznámá session – odpověď ignoruji.")
                    .await
                    .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            let sender = questions.lock().await.remove(&question_id);
            if let Some(sender) = sender {
                let _ = sender.send(answer);
            } else if send_log(
                sink,
                &meta.id,
                "warn",
                "Odpověď na otázku už nečeká (možná byla zrušena).",
            )
            .await
            .is_err()
            {
                return Flow::Close;
            }
            Flow::Continue
        }
        ClientToBrain::Stop { session } => {
            if session != meta.id {
                if send_log(
                    sink,
                    &meta.id,
                    "warn",
                    "Neznámá session – zastavení ignoruji.",
                )
                .await
                .is_err()
                {
                    return Flow::Close;
                }
                return Flow::Continue;
            }
            if let Some(task) = active.as_ref() {
                let _ = task.cancel.send(true);
            }
            Flow::Continue
        }
    }
}

// ---------------------------------------------------------------- task runner

async fn run_task(
    context: TaskContext,
    mut cancel_rx: watch::Receiver<bool>,
    request: PlanRequest,
    instant: Option<String>,
) {
    let instruction = request.instruction.clone();
    context.trace(
        "task_start",
        serde_json::json!({
            "instruction": &instruction,
            "mode": format!("{:?}", context.mode),
            "provider": context.backend.name(),
            "fast_provider": context.fast_backend.as_ref().map(|backend| backend.name()),
            "adaptive_effort": context.fast_backend.is_some(),
            "demo_dry_run_only": context.demo_dry_run_only,
            "active_app": &request.active_app,
            "app_notes": &request.app_notes,
            "autonomy": &context.autonomy,
            "instant": instant.is_some(),
        }),
    );
    if context.demo_dry_run_only {
        context.log(
            "warn",
            "Demo provider běží jen v dry-run; nastav OpenCode/model pro reálné akce.",
        );
    }
    let mut results_rx = context.signals.results_tx.subscribe();
    let mut frames_rx = context.signals.frames_tx.subscribe();
    let mut elements_rx = context.signals.elements_tx.subscribe();
    let mut followups_rx = context.signals.followups_tx.subscribe();
    let mut previous_outcomes: Vec<String> = Vec::new();
    let mut user_followups: Vec<String> = Vec::new();
    let mut last_speech: Option<String> = None;
    let mut instant_script = instant;
    let mut invalid_retries: usize = 0;
    const MAX_FOLLOWUPS: usize = 10;

    // Adaptive effort routing: simple tasks start on the fast tier for a quick
    // response; clearly complex tasks, open tasks and follow-ups go straight to
    // the deep tier. A fast turn that needs another turn escalates for the
    // remainder of the task.
    let adaptive = context.fast_backend.is_some();
    let initial_tasks_summary = {
        let store = context.tasks.lock().await;
        render_tasks(&store)
    };
    let mut escalated = !adaptive
        || looks_complex(
            &request.instruction,
            !initial_tasks_summary.trim().is_empty(),
            &request.user_followups,
        );

    let trim_followups = |followups: &mut Vec<String>| {
        if followups.len() > MAX_FOLLOWUPS {
            let excess = followups.len() - MAX_FOLLOWUPS;
            followups.drain(..excess);
        }
    };

    let outcome = 'turns: loop {
        for turn_index in 0..MAX_PLANNER_TURNS {
            // Fresh per-turn inputs: planner turns see the latest elements,
            // frames and task list.
            let elements = context.elements.lock().await.clone();
            let secure_focus = context.secure_focus.load(Ordering::Relaxed);
            context.signals.clear_results().await;
            let frames_baseline = *frames_rx.borrow();
            let elements_baseline = *elements_rx.borrow();

            let mut processor = TurnProcessor::new(context.mode, elements.clone())
                .with_autonomy(Some(context.autonomy.clone()))
                .secure_focus(secure_focus);
            for follow in context.signals.take_followups().await {
                user_followups.push(follow);
            }
            let _ = followups_rx.borrow_and_update();
            trim_followups(&mut user_followups);
            let mut turn_request = request.clone();
            turn_request.previous_outcomes = previous_outcomes.clone();
            turn_request.user_followups = user_followups.clone();
            turn_request.history = context.history.lock().await.clone();
            {
                let mut knowledge_query = request.instruction.clone();
                if let Some(active_app) = request.active_app.as_deref() {
                    knowledge_query.push(' ');
                    knowledge_query.push_str(active_app);
                }
                for followup in &user_followups {
                    knowledge_query.push(' ');
                    knowledge_query.push_str(followup);
                }
                let knowledge_context = context
                    .knowledge
                    .lock()
                    .await
                    .relevant(&knowledge_query, 8)
                    .unwrap_or_default();
                turn_request.knowledge = knowledge_context.entries;
                turn_request.knowledge_total = knowledge_context.total;
                turn_request.knowledge_categories = knowledge_context.categories;
                turn_request.automations_summary =
                    context.automations.lock().await.render_summary();
            }
            let tasks_summary = {
                let store = context.tasks.lock().await;
                render_tasks(&store)
            };
            let frames = context.frames.lock().await.clone();

            let use_strong = !adaptive || escalated;
            let (active_backend, tier) = if adaptive {
                if use_strong {
                    (context.backend.clone(), "deep")
                } else {
                    (
                        context
                            .fast_backend
                            .as_ref()
                            .cloned()
                            .unwrap_or_else(|| context.backend.clone()),
                        "fast",
                    )
                }
            } else {
                (context.backend.clone(), "single")
            };

            let mut turn_source = "model";
            let mut stream: PlanStream = match instant_script.take() {
                Some(script) => {
                    turn_source = "instant";
                    context.trace(
                        "planner_turn",
                        serde_json::json!({
                            "turn": turn_index + 1,
                            "source": "instant",
                            "instruction": &turn_request.instruction,
                            "previous_outcomes": &turn_request.previous_outcomes,
                        }),
                    );
                    let item: Result<String, PlannerError> = Ok(script);
                    Box::pin(futures_util::stream::once(async move { item }))
                }
                None => {
                    let prompt = crate::prompt::build_prompt_with_frames(
                        &turn_request,
                        &elements,
                        &tasks_summary,
                        context.mode,
                        &frames,
                    );
                    context.trace(
                        "planner_turn",
                        serde_json::json!({
                            "turn": turn_index + 1,
                            "source": "model",
                            "tier": tier,
                            "tier_provider": active_backend.name(),
                            "escalated": escalated,
                            "instruction": &turn_request.instruction,
                            "previous_outcomes": &turn_request.previous_outcomes,
                            "user_followups": &turn_request.user_followups,
                            "active_app": &turn_request.active_app,
                            "app_notes": &turn_request.app_notes,
                            "history": &turn_request.history,
                            "tasks_summary": &tasks_summary,
                            "elements_count": elements.len(),
                            "elements_secure_focus": secure_focus,
                            "elements": &elements,
                            "frames": frames.iter().map(|f| serde_json::json!({
                                "monitor": f.monitor,
                                "monitors": f.monitors,
                                "width": f.width,
                                "height": f.height,
                                "mime": f.mime,
                                "base64_chars": f.data_base64.len(),
                                "crop": f.crop,
                            })).collect::<Vec<_>>(),
                            "prompt": &prompt,
                        }),
                    );
                    active_backend.plan_turn(turn_request, elements, tasks_summary, frames)
                }
            };
            let mut dispatched: Vec<(String, String)> = Vec::new();
            let mut parse_errors: Vec<String> = Vec::new();
            let mut valid_output = false;
            let mut raw_output = String::new();
            let mut asked_question = false;
            let mut followup_interrupted = false;

            let turn_outcome = 'turn: loop {
                let next = loop {
                    tokio::select! {
                        biased;
                        _ = wait_cancelled(&mut cancel_rx) => break 'turn TurnOutcome::Cancelled,
                        changed = followups_rx.changed() => {
                            if changed.is_ok() && context.signals.has_followups().await {
                                // A new spoken instruction arrived while the
                                // model is still planning: abort this turn's
                                // stream and replan immediately with the new
                                // instruction.
                                followup_interrupted = true;
                                break 'turn TurnOutcome::EndedWithoutDone;
                            }
                            if changed.is_err() {
                                break 'turn TurnOutcome::EndedWithoutDone;
                            }
                            // Spurious wake (follow-up already included in this
                            // turn's prompt): keep waiting for the stream.
                        }
                        next = stream.next() => break next,
                    }
                };
                match next {
                    Some(Ok(chunk)) => {
                        raw_output.push_str(&chunk);
                        let events = processor.push_chunk(&chunk);
                        match handle_events(
                            &context,
                            events,
                            &mut cancel_rx,
                            &mut last_speech,
                            &mut dispatched,
                            &mut parse_errors,
                            &mut valid_output,
                            &mut previous_outcomes,
                            &mut asked_question,
                        )
                        .await
                        {
                            EventFlow::Continue => {}
                            EventFlow::Outcome(result) => break 'turn result,
                        }
                    }
                    Some(Err(error)) => break 'turn TurnOutcome::Failed(error),
                    None => {
                        let events = processor.finish();
                        match handle_events(
                            &context,
                            events,
                            &mut cancel_rx,
                            &mut last_speech,
                            &mut dispatched,
                            &mut parse_errors,
                            &mut valid_output,
                            &mut previous_outcomes,
                            &mut asked_question,
                        )
                        .await
                        {
                            EventFlow::Continue => break 'turn TurnOutcome::EndedWithoutDone,
                            EventFlow::Outcome(result) => break 'turn result,
                        }
                    }
                }
            };

            // Speech captured while this turn was being planned/executed.
            let mut followup_during_turn = false;
            for follow in context.signals.take_followups().await {
                user_followups.push(follow);
                followup_during_turn = true;
            }
            trim_followups(&mut user_followups);

            let within_turn_budget = turn_index + 1 < MAX_PLANNER_TURNS;
            if valid_output || !dispatched.is_empty() {
                invalid_retries = 0;
            }
            // A turn where the model wrote nothing but invalid lines (prose
            // instead of commands, a malformed command, …) must not silently
            // end the task. Feed the parse errors back within the turn budget
            // so the planner can correct itself.
            let parse_retry = matches!(&turn_outcome, TurnOutcome::EndedWithoutDone)
                && dispatched.is_empty()
                && !valid_output
                && !parse_errors.is_empty()
                && within_turn_budget
                && invalid_retries < MAX_INVALID_RETRIES;

            if followup_interrupted {
                context.trace(
                    "turn_interrupted",
                    serde_json::json!({
                        "turn": turn_index + 1,
                        "reason": "followup",
                        "partial_output": &raw_output,
                    }),
                );
                context.log(
                    "info",
                    "Nový pokyn od uživatele – přerušuji rozpracované kolo a přeplánuji.",
                );
            }
            let mut turn_outcome = turn_outcome;
            if matches!(&turn_outcome, TurnOutcome::EndedWithoutDone)
                && !dispatched.is_empty()
                && turn_index + 1 >= MAX_PLANNER_TURNS
            {
                turn_outcome = TurnOutcome::Done {
                    summary: TURN_LIMIT_SUMMARY.to_string(),
                };
            }
            let outcome_label = match &turn_outcome {
                TurnOutcome::Done { .. } => "done",
                TurnOutcome::Failed(_) => "failed",
                TurnOutcome::Cancelled => "cancelled",
                TurnOutcome::EndedWithoutDone => "ended_without_done",
            };
            let done_summary = match &turn_outcome {
                TurnOutcome::Done { summary } => Some(summary.clone()),
                _ => None,
            };
            context.trace(
                "planner_response",
                serde_json::json!({
                    "turn": turn_index + 1,
                    "source": turn_source,
                    "raw_output": &raw_output,
                    "dispatched": dispatched.iter().map(|(id, line)| {
                        serde_json::json!({ "id": id, "line": line })
                    }).collect::<Vec<_>>(),
                    "outcome": outcome_label,
                    "done_summary": &done_summary,
                    "followup_during_turn": followup_during_turn,
                    "followup_interrupted": followup_interrupted,
                    "asked_question": asked_question,
                    "parse_errors": &parse_errors,
                    "parse_retry": parse_retry,
                }),
            );

            // Decide whether to continue with another planner turn. A planner
            // that ends its stream without `done` wants to observe the result
            // and replan. A planner that writes `done` together with commands
            // normally finishes immediately, EXCEPT when its summary promises
            // more work in a "next turn" (a known model mistake) — then treat it
            // as provisional, run the commands, and hand the model the fresh
            // screenshot/outcomes for the real next step. New speech captured
            // while the turn ran also keeps the task alive for another turn so
            // the planner can decide whether to incorporate or switch goals.
            // A turn containing only parse errors is sent back for correction.
            let wait_for_next_turn = match &turn_outcome {
                TurnOutcome::Done { summary } => {
                    let promises_more = !dispatched.is_empty()
                        && turn_source != "instant"
                        && within_turn_budget
                        && done_promises_more(summary);
                    let followup_continues = followup_during_turn && within_turn_budget;
                    let question_continues = asked_question && within_turn_budget;
                    if promises_more || followup_continues {
                        context.log(
                            "info",
                            if followup_continues {
                                "Uživatel během kola doplnil pokyn – pokračuji dalším kolem."
                            } else {
                                "Model ukončil kolo přes done, ale slibuje pokračování – čekám na výsledky a předám nový snímek."
                            },
                        );
                    }
                    promises_more || followup_continues || question_continues
                }
                TurnOutcome::EndedWithoutDone => {
                    parse_retry
                        || followup_interrupted
                        || !dispatched.is_empty()
                        || (followup_during_turn && within_turn_budget)
                        || (asked_question && within_turn_budget)
                }
                TurnOutcome::Failed(_) | TurnOutcome::Cancelled => false,
            };
            if !wait_for_next_turn {
                break 'turns turn_outcome;
            }
            // Normal multi-step work stays on the fast (thinking-disabled)
            // tier: a continuation turn is not a reason to jump to the slow
            // deep reasoning variant. Escalate only when the fast model
            // produced an invalid/prose-only reply that needs correction.
            if adaptive && tier == "fast" && parse_retry {
                escalated = true;
                context.trace(
                    "tier_escalate",
                    serde_json::json!({
                        "turn": turn_index + 1,
                        "from": active_backend.name(),
                        "to": context.backend.name(),
                        "reason": "parse_retry",
                    }),
                );
                context.log(
                    "info",
                    "Rychlý model vrátil neplatný výstup – opravu zkusí hlubší úroveň.",
                );
            }
            if parse_retry {
                invalid_retries += 1;
                for error in parse_errors.iter().take(MAX_PARSE_REPORT) {
                    let snippet: String = error.chars().take(180).collect();
                    previous_outcomes.push(format!(
                        "CHYBA PŘEDCHOZÍ ODPOVĚDI: {snippet} – to není platný příkaz. Odpověz znovu POUZE platnými příkazy podle přehledu (žádná próza ani vysvětlování)."
                    ));
                }
                context.log(
                    "info",
                    format!(
                        "Model vrátil jen neplatné řádky – vracím chybu k opravě (pokus {} z {}).",
                        invalid_retries, MAX_INVALID_RETRIES
                    ),
                );
            }
            if dispatched.is_empty() {
                // A follow-up or parse-error retry needs no command execution:
                // go straight to the next turn with the updated context.
                continue;
            }

            let results = match wait_for_command_results(
                &context,
                &dispatched,
                &mut results_rx,
                &mut cancel_rx,
            )
            .await
            {
                ResultsWait::Ready(results) => results,
                ResultsWait::Cancelled => break 'turns TurnOutcome::Cancelled,
                ResultsWait::Timeout => {
                    context.log(
                        "warn",
                        "Nepřišly výsledky příkazů včas – úkol končím.",
                    );
                    break 'turns TurnOutcome::EndedWithoutDone;
                }
            };
            for ((id, line), result) in dispatched.iter().zip(results) {
                let text = result.1.trim();
                let entry = if result.0 {
                    format!("{id} {line} -> ok: {text}")
                } else if text.is_empty() {
                    format!("{id} {line} -> chyba")
                } else {
                    format!("{id} {line} -> chyba: {text}")
                };
                previous_outcomes.push(entry);
            }
            context.trace(
                "turn_results",
                serde_json::json!({
                    "turn": turn_index + 1,
                    "previous_outcomes": &previous_outcomes,
                    "elements_received": *elements_rx.borrow(),
                    "elements_baseline": elements_baseline,
                    "frames_received": *frames_rx.borrow(),
                    "frames_baseline": frames_baseline,
                }),
            );
            let fresh = wait_for_fresh_ui(
                &mut frames_rx,
                frames_baseline,
                &mut elements_rx,
                elements_baseline,
                &mut cancel_rx,
            )
            .await;
            if !fresh {
                break 'turns TurnOutcome::Cancelled;
            }
        }
        // Unreachable while MAX_PLANNER_TURNS > 0; kept as a safe fallback.
        break 'turns TurnOutcome::Done {
            summary: TURN_LIMIT_SUMMARY.to_string(),
        };
    };

    match outcome {
        TurnOutcome::Done { summary } => {
            context.trace(
                "task_finish",
                serde_json::json!({"status": "done", "summary": &summary}),
            );
            if !summary.is_empty() {
                context.emit(BrainToClient::Speech {
                    session: context.session.clone(),
                    text: summary.clone(),
                    kind: SpeechKind::Done,
                });
            }
            let reply = if summary.is_empty() {
                last_speech.unwrap_or_default()
            } else {
                summary.clone()
            };
            if !reply.is_empty() {
                record_history(&context.history, &instruction, &reply).await;
            }
            context.emit(BrainToClient::TaskUpdate {
                session: context.session.clone(),
                task_id: context.task_id.clone(),
                status: TaskStatus::Done,
                summary,
            });
            context.emit(BrainToClient::State {
                session: context.session.clone(),
                state: "idle".to_string(),
            });
        }
        TurnOutcome::Cancelled => {
            context.trace("task_finish", serde_json::json!({"status": "cancelled"}));
            context.emit(BrainToClient::TaskUpdate {
                session: context.session.clone(),
                task_id: context.task_id.clone(),
                status: TaskStatus::Cancelled,
                summary: "Zastaveno.".to_string(),
            });
            context.emit(BrainToClient::State {
                session: context.session.clone(),
                state: "idle".to_string(),
            });
        }
        TurnOutcome::Failed(error) => {
            context.trace(
                "task_finish",
                serde_json::json!({
                    "status": "failed",
                    "code": &error.code,
                    "message": &error.message,
                }),
            );
            context.emit(BrainToClient::Error {
                session: context.session.clone(),
                code: error.code.clone(),
                message: error.message.clone(),
            });
            context.emit(BrainToClient::TaskUpdate {
                session: context.session.clone(),
                task_id: context.task_id.clone(),
                status: TaskStatus::Failed,
                summary: error.message,
            });
            context.emit(BrainToClient::State {
                session: context.session.clone(),
                state: "idle".to_string(),
            });
        }
        TurnOutcome::EndedWithoutDone => {
            context.trace(
                "task_finish",
                serde_json::json!({"status": "done_without_summary"}),
            );
            context.emit(BrainToClient::TaskUpdate {
                session: context.session.clone(),
                task_id: context.task_id.clone(),
                status: TaskStatus::Done,
                summary: String::new(),
            });
            context.emit(BrainToClient::State {
                session: context.session.clone(),
                state: "idle".to_string(),
            });
        }
    }
    let _ = context.tx.send(TaskMsg::Finished {
        task_id: context.task_id.clone(),
    });
}

enum ResultsWait {
    Ready(Vec<(bool, String)>),
    Timeout,
    Cancelled,
}

async fn wait_for_command_results(
    context: &TaskContext,
    dispatched: &[(String, String)],
    results_rx: &mut watch::Receiver<u64>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResultsWait {
    let deadline = tokio::time::Instant::now() + COMMAND_RESULT_TIMEOUT;
    results_rx.borrow_and_update();
    loop {
        if *cancel_rx.borrow() {
            return ResultsWait::Cancelled;
        }
        let ready = {
            let map = context.signals.command_results.lock().await;
            if dispatched.iter().all(|(id, _)| map.contains_key(id)) {
                Some(
                    dispatched
                        .iter()
                        .map(|(id, _)| map.get(id).cloned().unwrap_or_default())
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            }
        };
        if let Some(results) = ready {
            return ResultsWait::Ready(results);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return ResultsWait::Timeout;
        }
        let remaining = deadline - now;
        tokio::select! {
            biased;
            _ = wait_cancelled(cancel_rx) => return ResultsWait::Cancelled,
            changed = tokio::time::timeout(remaining, results_rx.changed()) => {
                match changed {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) | Err(_) => return ResultsWait::Timeout,
                }
            }
        }
    }
}

/// Wait briefly after the last command result for the client to push fresh
/// frames/elements. Returns `false` when cancelled while waiting.
async fn wait_for_fresh_ui(
    frames_rx: &mut watch::Receiver<u64>,
    frames_baseline: u64,
    elements_rx: &mut watch::Receiver<u64>,
    elements_baseline: u64,
    cancel_rx: &mut watch::Receiver<bool>,
) -> bool {
    let sleep = tokio::time::sleep(FRESH_UI_WAIT);
    tokio::pin!(sleep);
    loop {
        if *cancel_rx.borrow() {
            return false;
        }
        let frames_ready = *frames_rx.borrow() != frames_baseline;
        let elements_ready = *elements_rx.borrow() != elements_baseline;
        if frames_ready && elements_ready {
            return true;
        }
        tokio::select! {
            biased;
            _ = wait_cancelled(cancel_rx) => return false,
            _ = &mut sleep => return true,
            changed = frames_rx.changed(), if !frames_ready => {
                if changed.is_err() {
                    return true;
                }
            }
            changed = elements_rx.changed(), if !elements_ready => {
                if changed.is_err() {
                    return true;
                }
            }
        }
    }
}

async fn handle_events(
    context: &TaskContext,
    events: Vec<TurnEvent>,
    cancel_rx: &mut watch::Receiver<bool>,
    last_speech: &mut Option<String>,
    dispatched: &mut Vec<(String, String)>,
    parse_errors: &mut Vec<String>,
    valid_output: &mut bool,
    previous_outcomes: &mut Vec<String>,
    asked_question: &mut bool,
) -> EventFlow {
    for event in events {
        if *cancel_rx.borrow() {
            return EventFlow::Outcome(TurnOutcome::Cancelled);
        }
        match event {
            TurnEvent::Speech { text, kind } => {
                *valid_output = true;
                if matches!(
                    kind,
                    SpeechKind::Say | SpeechKind::Reply | SpeechKind::Answer
                ) {
                    *last_speech = Some(text.clone());
                }
                context.emit(BrainToClient::Speech {
                    session: context.session.clone(),
                    text,
                    kind,
                });
            }
            TurnEvent::ParseError { line, message } => {
                context.log("warn", format!("Nerozumím řádku `{line}`: {message}"));
                if parse_errors.len() < 8 {
                    parse_errors.push(format!("`{line}`: {message}"));
                }
            }
            TurnEvent::Done { summary } => {
                *valid_output = true;
                // The final Speech(Done) is emitted only once the task really
                // finishes (see run_task), so a provisional done that promises
                // another turn does not show a premature final message.
                return EventFlow::Outcome(TurnOutcome::Done { summary });
            }
            TurnEvent::Command {
                id,
                line,
                command,
                decision,
            } => {
                *valid_output = true;
                match handle_command(
                    context,
                    id,
                    line,
                    command,
                    decision,
                    cancel_rx,
                    dispatched,
                    previous_outcomes,
                    asked_question,
                )
                .await
                {
                    EventFlow::Continue => {}
                    outcome => return outcome,
                }
            }
        }
    }
    EventFlow::Continue
}

#[allow(clippy::too_many_arguments)]
async fn handle_command(
    context: &TaskContext,
    id: String,
    line: String,
    command: Command,
    decision: GateDecision,
    cancel_rx: &mut watch::Receiver<bool>,
    dispatched: &mut Vec<(String, String)>,
    previous_outcomes: &mut Vec<String>,
    asked_question: &mut bool,
) -> EventFlow {
    match command {
        Command::Ask { question, options } => {
            let question_id = format!("q-{}-{id}", context.task_id);
            context.emit(BrainToClient::QuestionRequest {
                session: context.session.clone(),
                question_id: question_id.clone(),
                question: question.clone(),
                options: options.clone(),
            });
            context.trace(
                "question",
                serde_json::json!({
                    "question_id": &question_id,
                    "question": &question,
                    "options": &options,
                }),
            );
            context.log("info", format!("Otázka na uživatele: {question}"));
            let (tx, rx) = oneshot::channel::<String>();
            context
                .questions
                .lock()
                .await
                .insert(question_id.clone(), tx);
            let reply = tokio::select! {
                biased;
                _ = wait_cancelled(cancel_rx) => {
                    context.questions.lock().await.remove(&question_id);
                    return EventFlow::Outcome(TurnOutcome::Cancelled);
                }
                reply = rx => reply.ok(),
            };
            context.questions.lock().await.remove(&question_id);
            let answer = reply
                .map(|answer| answer.trim().to_string())
                .filter(|answer| !answer.is_empty())
                .unwrap_or_else(|| "bez odpovědi".to_string());
            previous_outcomes.push(format!(
                "ODPOVĚĎ UŽIVATELE na otázku „{question}“: {answer}"
            ));
            *asked_question = true;
            context.trace(
                "question_answered",
                serde_json::json!({
                    "question_id": &question_id,
                    "question": &question,
                    "answer": &answer,
                }),
            );
            context.log("info", format!("Odpověď uživatele: {answer}"));
            return EventFlow::Continue;
        }
        Command::TaskAdd { text } => {
            let item = {
                let mut store = context.tasks.lock().await;
                store.add(text)
            };
            context.log("info", item_summary_added(&item));
            return EventFlow::Continue;
        }
        Command::TaskActivate { id: task_id } => {
            let result = {
                let mut store = context.tasks.lock().await;
                store.activate(&task_id)
            };
            match result {
                Ok(()) => context.log("info", format!("Aktivní úkol: #{task_id}")),
                Err(message) => context.log("warn", format!("Úkol nelze aktivovat: {message}")),
            }
            return EventFlow::Continue;
        }
        Command::TaskDone { id: task_id } => {
            let result = {
                let mut store = context.tasks.lock().await;
                store.complete(&task_id)
            };
            match result {
                Ok(()) => context.log("info", format!("Úkol #{task_id} je hotový.")),
                Err(message) => context.log("warn", format!("Úkol nelze dokončit: {message}")),
            }
            return EventFlow::Continue;
        }
        Command::Note { text } => {
            context.tasks.lock().await.note(text.clone());
            context.log("info", format!("Poznámka: {text}"));
            return EventFlow::Continue;
        }
        Command::Remember {
            category,
            title,
            text,
            tags,
        } => {
            let mut store = context.knowledge.lock().await;
            let result = store.add(&category, &title, &text, &tags);
            drop(store);
            match result {
                Ok(entry) => {
                    if entry.title.is_empty() {
                        context.log(
                            "info",
                            format!(
                                "Zapamatováno #{} [{}]: {}",
                                entry.id, entry.category, entry.text
                            ),
                        );
                    } else {
                        context.log(
                            "info",
                            format!(
                                "Zapamatováno #{} [{}] {}: {}",
                                entry.id, entry.category, entry.title, entry.text
                            ),
                        );
                    }
                }
                Err(error) => context.log("warn", format!("Znalost nelze uložit: {error}")),
            }
            return EventFlow::Continue;
        }
        Command::Forget { id } => {
            let mut store = context.knowledge.lock().await;
            let result = store.forget(id);
            drop(store);
            match result {
                Ok(entry) => context.log(
                    "info",
                    format!("Zapomenuto #{} [{}]: {}", entry.id, entry.category, entry.text),
                ),
                Err(error) => context.log("warn", error),
            }
            return EventFlow::Continue;
        }
        Command::AutomationAdd {
            instruction,
            schedule,
        } => {
            let spec = match schedule {
                pilot_lines::AutomationSchedule::Every { seconds } => {
                    ScheduleSpec::Every { seconds }
                }
                pilot_lines::AutomationSchedule::Daily { time } => {
                    ScheduleSpec::Daily { time_of_day: time }
                }
                pilot_lines::AutomationSchedule::Once { at } => ScheduleSpec::Once { at },
            };
            let mut store = context.automations.lock().await;
            let result = store.add("", &instruction, &spec, now_epoch());
            drop(store);
            match result {
                Ok(entry) => context.log(
                    "info",
                    format!(
                        "Naplánována automatizace #{} ({}): {}",
                        entry.id,
                        crate::automations::schedule_label(&entry),
                        entry.instruction
                    ),
                ),
                Err(error) => context.log("warn", format!("Automatizaci nelze naplánovat: {error}")),
            }
            return EventFlow::Continue;
        }
        Command::AutomationPause { id } => {
            let mut store = context.automations.lock().await;
            let result = store.set_enabled(id, false);
            drop(store);
            match result {
                Ok(entry) => context.log(
                    "info",
                    format!("Automatizace #{} pozastavena.", entry.id),
                ),
                Err(error) => context.log("warn", error),
            }
            return EventFlow::Continue;
        }
        Command::AutomationResume { id } => {
            let mut store = context.automations.lock().await;
            let result = store.set_enabled(id, true);
            drop(store);
            match result {
                Ok(entry) => context.log(
                    "info",
                    format!("Automatizace #{} obnovena.", entry.id),
                ),
                Err(error) => context.log("warn", error),
            }
            return EventFlow::Continue;
        }
        Command::AutomationRemove { id } => {
            let mut store = context.automations.lock().await;
            let result = store.remove(id);
            drop(store);
            match result {
                Ok(entry) => context.log(
                    "info",
                    format!("Automatizace #{} smazána.", entry.id),
                ),
                Err(error) => context.log("warn", error),
            }
            return EventFlow::Continue;
        }
        _ => {}
    }

    if context.demo_dry_run_only {
        // Never dispatch raw commands from the demo provider to a real
        // desktop, even if the client asked for Drive mode.
        context.log("info", format!("Demo (dry-run): {line}"));
        return EventFlow::Continue;
    }

    match decision {
        GateDecision::Allow | GateDecision::DryRun { .. } => {
            dispatched.push((id.clone(), line.clone()));
            context.emit(BrainToClient::Commands {
                session: context.session.clone(),
                task_id: context.task_id.clone(),
                commands: vec![CommandLine { id, line }],
            });
            EventFlow::Continue
        }
        GateDecision::Confirm { summary, risk, .. } => {
            let expires_in_ms =
                u64::try_from(context.confirm_timeout.as_millis()).unwrap_or(u64::MAX);
            context.emit(BrainToClient::TaskUpdate {
                session: context.session.clone(),
                task_id: context.task_id.clone(),
                status: TaskStatus::WaitingConfirmation,
                summary: summary.clone(),
            });
            let (reply_tx, mut reply_rx) = oneshot::channel::<bool>();
            context.pending.lock().await.insert(id.clone(), reply_tx);
            context.emit(BrainToClient::ConfirmationRequest {
                session: context.session.clone(),
                confirm_id: id.clone(),
                summary,
                risk,
                expires_in_ms,
            });
            let outcome = tokio::select! {
                biased;
                _ = wait_cancelled(cancel_rx) => ConfirmOutcome::Cancelled,
                result = tokio::time::timeout(context.confirm_timeout, &mut reply_rx) => {
                    match result {
                        Ok(Ok(true)) => ConfirmOutcome::Approved,
                        Ok(Ok(false)) | Ok(Err(_)) => ConfirmOutcome::Denied,
                        Err(_) => ConfirmOutcome::Timeout,
                    }
                }
            };
            context.pending.lock().await.remove(&id);
            match outcome {
                ConfirmOutcome::Approved => {
                    dispatched.push((id.clone(), line.clone()));
                    context.emit(BrainToClient::Commands {
                        session: context.session.clone(),
                        task_id: context.task_id.clone(),
                        commands: vec![CommandLine { id, line }],
                    });
                    context.emit(BrainToClient::TaskUpdate {
                        session: context.session.clone(),
                        task_id: context.task_id.clone(),
                        status: TaskStatus::Running,
                        summary: String::new(),
                    });
                    EventFlow::Continue
                }
                ConfirmOutcome::Denied => {
                    context.log("info", "Nepotvrzeno – příkaz se neprovede.");
                    EventFlow::Continue
                }
                ConfirmOutcome::Timeout => {
                    context.log("info", "Potvrzení vypršelo – příkaz se neprovede.");
                    EventFlow::Continue
                }
                ConfirmOutcome::Cancelled => EventFlow::Outcome(TurnOutcome::Cancelled),
            }
        }
        GateDecision::Deny { code, message } => {
            context.log("warn", format!("{message} ({code})"));
            EventFlow::Continue
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;

    use futures_util::stream;
    use pilot_protocol::{FrameImage, Platform, SessionCreate};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

    type TestWs = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

    #[derive(Default)]
    struct CountingBackend {
        turns: StdMutex<Vec<Vec<FrameImage>>>,
    }

    impl CountingBackend {
        fn turns(&self) -> Vec<Vec<FrameImage>> {
            self.turns.lock().unwrap().clone()
        }
    }

    impl PlanBackend for CountingBackend {
        fn name(&self) -> String {
            "test:counting".to_string()
        }

        fn plan_turn(
            &self,
            _request: PlanRequest,
            _elements: Vec<ElementInfo>,
            _tasks_summary: String,
            frames: Vec<FrameImage>,
        ) -> PlanStream {
            self.turns.lock().unwrap().push(frames);
            let item: Result<String, PlannerError> =
                Ok("say \"Vidím\"\ndone \"Hotovo\"\n".to_string());
            Box::pin(stream::once(async move { item }))
        }
    }

    fn frame(monitor: u32, width: u32, data: &str) -> FrameImage {
        FrameImage {
            monitor,
            monitors: 2,
            width,
            height: 32,
            mime: "image/jpeg".into(),
            data_base64: data.into(),
            crop: None,
        }
    }

    async fn send_client(ws: &mut TestWs, message: &ClientToBrain) {
        let text = serde_json::to_string(message).expect("serialize");
        ws.send(Message::text(text)).await.expect("send ws");
    }

    async fn recv_msg(ws: &mut TestWs) -> BrainToClient {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("timed out waiting for brain message")
                .expect("ws closed")
                .expect("ws error");
            match frame {
                Message::Text(text) => {
                    return serde_json::from_str(text.as_str()).expect("parse BrainToClient")
                }
                Message::Ping(_) | Message::Pong(_) => continue,
                other => panic!("unexpected ws frame: {other:?}"),
            }
        }
    }

    async fn wait_for_done(ws: &mut TestWs) -> String {
        loop {
            match recv_msg(ws).await {
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    summary,
                    ..
                } => return summary,
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Failed,
                    summary,
                    ..
                } => panic!("task failed: {summary}"),
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn frames_are_stored_per_session_replaced_and_passed_to_planner() {
        let config = BrainConfig {
            port: 0,
            provider: "test:counting".to_string(),
            language: "cs".to_string(),
            confirm_timeout: Duration::from_secs(2),
            opencode_url: "http://127.0.0.1:1".to_string(),
            opencode_password_file: std::env::temp_dir().join(format!(
                "pilot-brain-frame-test-missing-{}.json",
                std::process::id()
            )),
            debug_trace: false,
            knowledge_path: None,
            automations_path: None,
            ..BrainConfig::default()
        };
        let counting = Arc::new(CountingBackend::default());
        let backend: Arc<dyn PlanBackend> = counting.clone();
        let mut handle = start(config, "test:counting".to_string(), backend)
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode: Mode::DryRun,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy: None,
                app_notes: Vec::new(),
                active_app: None,
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };

        // Turn 1: frames sent before user text reach the planner.
        let first = frame(1, 1920, "AAAA");
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![first.clone()],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "co vidíš?".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Hotovo");
        assert_eq!(counting.turns(), vec![vec![first.clone()]]);

        // Turn 2: no new frames -> the stored frame is still used.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "ještě jednou".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Hotovo");
        assert_eq!(
            counting.turns(),
            vec![vec![first.clone()], vec![first.clone()]]
        );

        // Turn 3: frames are replaced and an instant command skips the planner.
        let second = frame(1, 800, "BBBB");
        let third = frame(2, 640, "CCCC");
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![second.clone(), third.clone()],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "scroll down".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Hotovo.");
        assert_eq!(
            counting.turns().len(),
            2,
            "instant command must skip planner"
        );

        // Turn 4: the planner now sees the replaced frames.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "třetí".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Hotovo");
        assert_eq!(
            counting.turns(),
            vec![
                vec![first.clone()],
                vec![first.clone()],
                vec![second, third],
            ]
        );

        // Unknown session frames are ignored with a warning.
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: "s999".to_string(),
                frames: vec![],
            },
        )
        .await;
        loop {
            match recv_msg(&mut ws).await {
                BrainToClient::Log { level, message, .. } => {
                    assert_eq!(level, "warn");
                    assert!(message.contains("Neznámá session"), "{message}");
                    break;
                }
                BrainToClient::TaskUpdate { .. }
                | BrainToClient::State { .. }
                | BrainToClient::Speech { .. } => {}
                other => panic!("expected unknown-session warning, got {other:?}"),
            }
        }

        drop(ws);
        handle.shutdown();
    }

    #[derive(Debug, Clone)]
    struct CapturedTurn {
        request: PlanRequest,
        elements: Vec<ElementInfo>,
        tasks_summary: String,
        frames: Vec<FrameImage>,
    }

    struct ScriptedBackend {
        scripts: StdMutex<VecDeque<String>>,
        calls: StdMutex<Vec<CapturedTurn>>,
    }

    impl ScriptedBackend {
        fn new(scripts: &[&str]) -> Self {
            Self {
                scripts: StdMutex::new(scripts.iter().map(|s| (*s).to_string()).collect()),
                calls: StdMutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<CapturedTurn> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl PlanBackend for ScriptedBackend {
        fn name(&self) -> String {
            "test:scripted".to_string()
        }

        fn plan_turn(
            &self,
            request: PlanRequest,
            elements: Vec<ElementInfo>,
            tasks_summary: String,
            frames: Vec<FrameImage>,
        ) -> PlanStream {
            self.calls.lock().unwrap().push(CapturedTurn {
                request: request.clone(),
                elements: elements.clone(),
                tasks_summary: tasks_summary.clone(),
                frames: frames.clone(),
            });
            let script = self
                .scripts
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| "done \"\"\n".to_string());
            let item: Result<String, PlannerError> = Ok(script);
            Box::pin(stream::once(async move { item }))
        }
    }

    async fn start_scripted(
        scripts: &[&str],
        mode: Mode,
        app_notes: Vec<AppNoteEntry>,
        active_app: Option<String>,
    ) -> (BrainHandle, TestWs, String, Arc<ScriptedBackend>) {
        start_scripted_with_autonomy(scripts, mode, app_notes, active_app, None).await
    }

    async fn start_scripted_with_autonomy(
        scripts: &[&str],
        mode: Mode,
        app_notes: Vec<AppNoteEntry>,
        active_app: Option<String>,
        autonomy: Option<AutonomySettings>,
    ) -> (BrainHandle, TestWs, String, Arc<ScriptedBackend>) {
        let backend = Arc::new(ScriptedBackend::new(scripts));
        let dyn_backend: Arc<dyn PlanBackend> = backend.clone();
        let config = BrainConfig {
            port: 0,
            provider: "test:scripted".to_string(),
            ..Default::default()
        };
        let handle = start(config, "test:scripted".to_string(), dyn_backend)
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy,
                app_notes,
                active_app,
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };
        (handle, ws, session, backend)
    }

    async fn start_scripted_pair(
        fast_scripts: &[&str],
        deep_scripts: &[&str],
    ) -> (
        BrainHandle,
        TestWs,
        String,
        Arc<ScriptedBackend>,
        Arc<ScriptedBackend>,
    ) {
        let fast = Arc::new(ScriptedBackend::new(fast_scripts));
        let deep = Arc::new(ScriptedBackend::new(deep_scripts));
        let fast_dyn: Arc<dyn PlanBackend> = fast.clone();
        let deep_dyn: Arc<dyn PlanBackend> = deep.clone();
        let config = BrainConfig {
            port: 0,
            provider: "test:scripted".to_string(),
            ..Default::default()
        };
        let handle = start_with_fast(config, "test:scripted".to_string(), deep_dyn, Some(fast_dyn))
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode: Mode::DryRun,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy: None,
                app_notes: Vec::new(),
                active_app: None,
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };
        (handle, ws, session, fast, deep)
    }

    #[tokio::test]
    async fn ask_command_waits_for_question_reply_and_feeds_answer_to_next_turn() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &[
                "ask \"Kam to mám uložit?\" \"Dokumenty\" \"Plocha\"\n",
                "done \"Uloženo do Plochy\"\n",
            ],
            Mode::DryRun,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Ulož ten soubor".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let question_id = loop {
            match recv_msg(&mut ws).await {
                BrainToClient::QuestionRequest {
                    question_id,
                    question,
                    options,
                    ..
                } => {
                    assert_eq!(question, "Kam to mám uložit?");
                    assert_eq!(options, vec!["Dokumenty", "Plocha"]);
                    break question_id;
                }
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                _ => {}
            }
        };
        send_client(
            &mut ws,
            &ClientToBrain::QuestionReply {
                session: session.clone(),
                question_id,
                answer: "Plocha".to_string(),
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Uloženo do Plochy");
        let calls = backend.calls();
        assert_eq!(calls.len(), 2);
        let outcomes = calls[1].request.previous_outcomes.join("\n");
        assert!(outcomes.contains("Kam to mám uložit?"), "{outcomes}");
        assert!(outcomes.contains("Plocha"), "{outcomes}");
        // The question turn does not escalate the fast tier; the answer stays
        // on the same tier unless the task itself is complex.
        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn adaptive_effort_uses_fast_for_simple_and_deep_for_complex_tasks() {
        let (mut handle, mut ws, session, fast, deep) = start_scripted_pair(
            &["done \"Rychle\"\n", "done \"Rychle2\"\n"],
            &["done \"Hloubka\"\n"],
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Ahoj".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Rychle");
        assert_eq!(fast.calls().len(), 1, "simple task starts on the fast tier");
        assert_eq!(deep.calls().len(), 0, "deep tier stays unused for simple task");

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Objednej jízdenku do Brna".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Hloubka");
        assert_eq!(fast.calls().len(), 1, "complex task skips the fast tier");
        assert_eq!(deep.calls().len(), 1, "complex task goes straight to deep");

        drop(ws);
        handle.shutdown();
    }

    struct SlowFirstBackend {
        calls: StdMutex<Vec<PlanRequest>>,
    }

    impl PlanBackend for SlowFirstBackend {
        fn name(&self) -> String {
            "test:slow-first".to_string()
        }

        fn plan_turn(
            &self,
            request: PlanRequest,
            _elements: Vec<ElementInfo>,
            _tasks_summary: String,
            _frames: Vec<FrameImage>,
        ) -> PlanStream {
            let call_index = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(request);
                calls.len()
            };
            if call_index == 1 {
                Box::pin(stream::once(async {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let item: Result<String, PlannerError> = Ok("done \"Late\"".to_string());
                    item
                }))
            } else {
                let item: Result<String, PlannerError> = Ok("done \"Upraveno\"".to_string());
                Box::pin(stream::once(async move { item }))
            }
        }
    }

    #[tokio::test]
    async fn follow_up_interrupts_running_planner_turn_and_replans_immediately() {
        let backend = Arc::new(SlowFirstBackend {
            calls: StdMutex::new(Vec::new()),
        });
        let dyn_backend: Arc<dyn PlanBackend> = backend.clone();
        let config = BrainConfig {
            port: 0,
            provider: "test:slow-first".to_string(),
            ..Default::default()
        };
        let mut handle = start(config, "test:slow-first".to_string(), dyn_backend)
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode: Mode::DryRun,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy: None,
                app_notes: Vec::new(),
                active_app: None,
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "původní úkol".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        // Wait until the first planner call is actually in flight.
        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while backend.calls.lock().unwrap().is_empty() {
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "backend was not called"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let started = tokio::time::Instant::now();
        send_client(
            &mut ws,
            &ClientToBrain::UserFollowUp {
                session: session.clone(),
                text: "nový pokyn".to_string(),
            },
        )
        .await;
        let summary = tokio::time::timeout(Duration::from_secs(3), wait_for_done(&mut ws))
            .await
            .expect("follow-up must interrupt the slow planner turn");
        assert_eq!(summary, "Upraveno");
        assert!(started.elapsed() < Duration::from_secs(3));
        let calls = backend.calls.lock().unwrap();
        assert_eq!(calls.len(), 2, "the slow turn is aborted and replanned");
        assert!(
            calls[1]
                .user_followups
                .iter()
                .any(|text| text == "nový pokyn"),
            "new instruction reached the replanned turn: {:?}",
            calls[1].user_followups
        );
        drop(calls);
        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn adaptive_effort_keeps_normal_continuation_on_fast_tier() {
        let (mut handle, mut ws, session, fast, deep) = start_scripted_pair(
            &["click 10 20\n", "done \"Hotovo\"\n"],
            &["done \"Deep\"\n"],
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "klikni".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let commands = wait_for_commands(&mut ws).await;
        assert_eq!(commands.len(), 1);
        send_client(
            &mut ws,
            &ClientToBrain::CommandResult {
                session: session.clone(),
                task_id: "t1".to_string(),
                cmd_id: "c1".to_string(),
                ok: true,
                outcome: "[fake] click 10 20".to_string(),
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![frame(1, 800, "BBBB")],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Elements {
                session: session.clone(),
                elements: vec![ElementInfo::new(1, "Novy")],
                secure_focus: false,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Hotovo");
        assert_eq!(fast.calls().len(), 2, "both turns stay on the fast tier");
        assert_eq!(deep.calls().len(), 0, "normal continuation does not escalate");
        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn adaptive_effort_escalates_after_invalid_fast_turn() {
        let (mut handle, mut ws, session, fast, deep) = start_scripted_pair(
            &["Toto je próza, ne příkaz.\n"],
            &["done \"Opraveno\"\n"],
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Ahoj".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Opraveno");
        assert_eq!(fast.calls().len(), 1, "first turn runs on the fast tier");
        assert_eq!(
            deep.calls().len(),
            1,
            "invalid fast reply escalates the retry to the deep tier"
        );
        let context = deep.calls()[0].request.previous_outcomes.join("\n");
        assert!(context.contains("CHYBA PŘEDCHOZÍ ODPOVĚDI"), "{context}");

        drop(ws);
        handle.shutdown();
    }

    async fn wait_for_commands(ws: &mut TestWs) -> Vec<CommandLine> {
        loop {
            match recv_msg(ws).await {
                BrainToClient::Commands { commands, .. } => return commands,
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    summary,
                    ..
                } => panic!("task finished before commands were dispatched: {summary}"),
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn history_tasks_and_app_context_persist_across_user_turns() {
        let notes = vec![AppNoteEntry {
            app: "Notepad".to_string(),
            note: "Ukládej přes Ctrl+S".to_string(),
        }];
        let (mut handle, mut ws, session, backend) = start_scripted(
            &[
                "task add \"ukol\"\nsay \"Ahoj\"\ndone \"ok\"\n",
                "say \"Druhy\"\ndone \"hotovo\"\n",
            ],
            Mode::DryRun,
            notes.clone(),
            Some("notepad".to_string()),
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "prvni ukol".to_string(),
                active_app: Some("notepad".to_string()),
                app_notes: notes.clone(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "ok");

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "druhy ukol".to_string(),
                active_app: Some("notepad".to_string()),
                app_notes: notes.clone(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "hotovo");

        let calls = backend.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].request.history.is_empty());
        assert_eq!(calls[0].request.active_app.as_deref(), Some("notepad"));
        assert_eq!(calls[0].request.app_notes, notes);
        assert_eq!(calls[1].request.instruction, "druhy ukol");
        assert_eq!(
            calls[1].request.history,
            vec![("prvni ukol".to_string(), "ok".to_string())]
        );
        assert!(
            calls[1].tasks_summary.contains("#1 ukol"),
            "tasks_summary: {}",
            calls[1].tasks_summary
        );
        assert!(
            calls[1].tasks_summary.contains("- [ ] #1 ukol"),
            "tasks_summary: {}",
            calls[1].tasks_summary
        );

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn multi_turn_observes_command_result_and_replans_with_fresh_ui() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &["click 10 20\n", "say \"Hotovo po kroku\"\ndone \"Hotovo\"\n"],
            Mode::Drive,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "klikni".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let commands = wait_for_commands(&mut ws).await;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].id, "c1");
        assert_eq!(commands[0].line, "click 10 20");

        send_client(
            &mut ws,
            &ClientToBrain::CommandResult {
                session: session.clone(),
                task_id: "t1".to_string(),
                cmd_id: "c1".to_string(),
                ok: true,
                outcome: "[fake] click 10 20".to_string(),
            },
        )
        .await;
        let fresh = frame(1, 800, "BBBB");
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![fresh.clone()],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Elements {
                session: session.clone(),
                elements: vec![ElementInfo::new(1, "Novy")],
                secure_focus: false,
            },
        )
        .await;

        assert_eq!(wait_for_done(&mut ws).await, "Hotovo");

        let calls = backend.calls();
        assert_eq!(calls.len(), 2, "planner must be asked twice");
        assert!(calls[0].request.previous_outcomes.is_empty());
        assert!(calls[0].frames.is_empty());
        assert_eq!(
            calls[1].request.previous_outcomes,
            vec!["c1 click 10 20 -> ok: [fake] click 10 20".to_string()]
        );
        assert_eq!(calls[1].request.instruction, "klikni");
        assert_eq!(calls[1].frames, vec![fresh]);
        assert_eq!(calls[1].elements.len(), 1);
        assert_eq!(calls[1].elements[0].name, "Novy");

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn multi_turn_stops_after_max_turns_with_limit_summary() {
        let scripts = vec!["click 10 20\n"; MAX_PLANNER_TURNS];
        let (mut handle, mut ws, session, backend) =
            start_scripted(&scripts, Mode::Drive, Vec::new(), None).await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "klikej porad".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;

        for turn in 0..MAX_PLANNER_TURNS {
            let commands = wait_for_commands(&mut ws).await;
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0].id, "c1");
            assert_eq!(commands[0].line, "click 10 20");
            send_client(
                &mut ws,
                &ClientToBrain::CommandResult {
                    session: session.clone(),
                    task_id: "t1".to_string(),
                    cmd_id: "c1".to_string(),
                    ok: true,
                    outcome: format!("[fake] krok {}", turn + 1),
                },
            )
            .await;
            send_client(
                &mut ws,
                &ClientToBrain::Frames {
                    session: session.clone(),
                    frames: vec![frame(1, 800, &format!("F{turn}"))],
                },
            )
            .await;
            send_client(
                &mut ws,
                &ClientToBrain::Elements {
                    session: session.clone(),
                    elements: vec![ElementInfo::new(1, format!("E{turn}"))],
                    secure_focus: false,
                },
            )
            .await;
        }

        let mut saw_limit_speech = false;
        let summary = loop {
            match recv_msg(&mut ws).await {
                BrainToClient::Speech { text, kind, .. }
                    if kind == SpeechKind::Done && text == TURN_LIMIT_SUMMARY =>
                {
                    saw_limit_speech = true;
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    summary,
                    ..
                } => break summary,
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Failed,
                    summary,
                    ..
                } => panic!("task failed: {summary}"),
                _ => {}
            }
        };
        assert_eq!(summary, TURN_LIMIT_SUMMARY);
        assert!(saw_limit_speech, "expected limit speech before done update");

        let calls = backend.calls();
        assert_eq!(calls.len(), MAX_PLANNER_TURNS);
        assert!(calls[1].request.previous_outcomes.contains(
            &"c1 click 10 20 -> ok: [fake] krok 1".to_string()
        ));
        assert_eq!(
            calls[MAX_PLANNER_TURNS - 1]
                .request
                .previous_outcomes
                .len(),
            MAX_PLANNER_TURNS - 1
        );
        assert_eq!(calls[1].elements[0].name, "E0");
        assert_eq!(calls[1].frames.len(), 1);

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn stop_cancels_task_waiting_for_command_results() {
        let (mut handle, mut ws, session, backend) =
            start_scripted(&["click 10 20\n"], Mode::Drive, Vec::new(), None).await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "klikni".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let commands = wait_for_commands(&mut ws).await;
        assert_eq!(commands[0].id, "c1");

        send_client(
            &mut ws,
            &ClientToBrain::Stop {
                session: session.clone(),
            },
        )
        .await;

        loop {
            match recv_msg(&mut ws).await {
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Cancelled,
                    summary,
                    ..
                } => {
                    assert_eq!(summary, "Zastaveno.");
                    break;
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    ..
                } => panic!("cancelled task must not finish as Done"),
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                _ => {}
            }
        }
        assert_eq!(backend.calls().len(), 1, "no replan after cancellation");

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn command_result_when_no_task_is_active_is_ignored() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &["say \"Ahoj\"\ndone \"ok\"\n", "done \"dalsi\"\n"],
            Mode::Drive,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "prvni".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "ok");

        // Late result for an already finished task must not close or break the socket.
        send_client(
            &mut ws,
            &ClientToBrain::CommandResult {
                session: session.clone(),
                task_id: "t1".to_string(),
                cmd_id: "c1".to_string(),
                ok: true,
                outcome: "pozdě".to_string(),
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "druhy".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "dalsi");
        assert_eq!(backend.calls().len(), 2);
        assert!(backend.calls()[1].request.previous_outcomes.is_empty());

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn user_text_updates_app_context_per_task_on_same_session() {
        let (mut handle, mut ws, session, backend) =
            start_scripted(&["done \"ok\"\n", "done \"ok\"\n", "done \"ok\"\n"], Mode::Drive, Vec::new(), None)
                .await;

        // Turn 1: Notepad + its note appears in the prompt.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "prvni".to_string(),
                active_app: Some("  notepad  ".to_string()),
                app_notes: vec![AppNoteEntry {
                    app: "notepad".to_string(),
                    note: "Neposílat e-maily".to_string(),
                }],
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "ok");

        // Turn 2: switch to Chrome and replace notes; the notepad note is gone.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "druhy".to_string(),
                active_app: Some("chrome".to_string()),
                app_notes: vec![AppNoteEntry {
                    app: "chrome".to_string(),
                    note: "Používej záložky".to_string(),
                }],
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "ok");

        // Turn 3: blank active_app clears it and empty notes replace the list.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "treti".to_string(),
                active_app: Some("   ".to_string()),
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "ok");

        let calls = backend.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].request.active_app.as_deref(), Some("notepad"));
        assert_eq!(calls[0].request.app_notes.len(), 1);
        let prompt1 = crate::prompt::build_user_prompt(
            &calls[0].request,
            &calls[0].elements,
            &calls[0].tasks_summary,
            calls[0].request.mode,
        );
        assert!(prompt1.contains("--- APLIKACE ---"), "{prompt1}");
        assert!(prompt1.contains("Aktivní aplikace: notepad"), "{prompt1}");
        assert!(
            prompt1.contains("--- POZNÁMKY PRO APLIKACI ---"),
            "{prompt1}"
        );
        assert!(prompt1.contains("Neposílat e-maily"), "{prompt1}");

        assert_eq!(calls[1].request.active_app.as_deref(), Some("chrome"));
        assert_eq!(
            calls[1].request.app_notes,
            vec![AppNoteEntry {
                app: "chrome".to_string(),
                note: "Používej záložky".to_string(),
            }]
        );
        let prompt2 = crate::prompt::build_user_prompt(
            &calls[1].request,
            &calls[1].elements,
            &calls[1].tasks_summary,
            calls[1].request.mode,
        );
        assert!(prompt2.contains("Aktivní aplikace: chrome"), "{prompt2}");
        assert!(prompt2.contains("Používej záložky"), "{prompt2}");
        assert!(
            !prompt2.contains("Neposílat e-maily"),
            "old notepad note must not leak into chrome turn: {prompt2}"
        );
        assert!(!prompt2.contains("notepad"), "{prompt2}");

        assert!(calls[2].request.active_app.is_none());
        assert!(calls[2].request.app_notes.is_empty());
        let prompt3 = crate::prompt::build_user_prompt(
            &calls[2].request,
            &calls[2].elements,
            &calls[2].tasks_summary,
            calls[2].request.mode,
        );
        assert!(!prompt3.contains("--- APLIKACE ---"), "{prompt3}");
        assert!(
            !prompt3.contains("--- POZNÁMKY PRO APLIKACI ---"),
            "{prompt3}"
        );

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn invalid_only_output_is_returned_to_planner_for_correction() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &[
                "scroll 1000 700 0 -600\n",
                "done \"Opraveno\"\n",
            ],
            Mode::Drive,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Zkus to znovu!".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Opraveno");
        let calls = backend.calls();
        assert_eq!(calls.len(), 2, "invalid must be retried within the turn budget");
        let context = calls[1].request.previous_outcomes.join("\n");
        assert!(context.contains("CHYBA PŘEDCHOZÍ ODPOVĚDI"), "{context}");
        assert!(context.contains("scroll 1000 700 0 -600"), "{context}");
        assert!(context.contains("mimo rozsah"), "{context}");
        assert!(context.contains("POUZE platnými příkazy"), "{context}");

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn repeated_prose_only_output_stops_after_retry_cap() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &[
                "I'll wait briefly for the screen to update before checking the result.\n",
                "I will not write any valid command.\n",
                "Still just prose.\n",
            ],
            Mode::Drive,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Odpověz na Messengeru".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "");
        let calls = backend.calls();
        assert_eq!(calls.len(), 3, "two correction retries, then stop");
        assert!(calls[1].request.previous_outcomes.join("\n").contains("CHYBA PŘEDCHOZÍ ODPOVĚDI"));
        assert!(calls[2].request.previous_outcomes.join("\n").contains("CHYBA PŘEDCHOZÍ ODPOVĚDI"));

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn remember_persists_knowledge_for_later_tasks_and_forget_removes_it() {
        let knowledge_dir = std::env::temp_dir().join(format!(
            "pilot-brain-knowledge-test-{}",
            std::process::id()
        ));
        let knowledge_path = knowledge_dir.join("knowledge.db");
        let _ = std::fs::remove_dir_all(&knowledge_dir);
        let backend = Arc::new(ScriptedBackend::new(&[
            "remember \"apps/messenger\" \"Existující tab\" \"Používej existující tab facebook.com/messages\" \"messenger, chat\"\ndone \"Uloženo\"\n",
            "done \"Pokračuji\"\n",
            "forget 1\ndone \"Zapomenuto\"\n",
        ]));
        let dyn_backend: Arc<dyn PlanBackend> = backend.clone();
        let config = BrainConfig {
            port: 0,
            provider: "test:scripted".to_string(),
            knowledge_path: Some(knowledge_path.clone()),
            ..Default::default()
        };
        let mut handle = start(config, "test:scripted".to_string(), dyn_backend)
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode: Mode::Drive,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy: None,
                app_notes: Vec::new(),
                active_app: None,
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Zapamatuj si, jak používat Messenger.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Uloženo");
        let stored = KnowledgeStore::load_strict(&knowledge_path).expect("knowledge db saved");
        let stored_entries = stored.entries().expect("entries");
        assert_eq!(stored_entries.len(), 1);
        assert_eq!(stored_entries[0].id, 1);
        assert_eq!(stored_entries[0].category, "apps/messenger");
        assert_eq!(stored_entries[0].title, "Existující tab");
        assert_eq!(stored_entries[0].tags, vec!["messenger", "chat"]);

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Odpověz Jakubovi v Messengeru.".to_string(),
                active_app: Some("chrome".to_string()),
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Pokračuji");
        let calls = backend.calls();
        assert_eq!(calls.len(), 2, "remember is handled in the brain, not dispatched");
        assert_eq!(calls[1].request.knowledge.len(), 1);
        assert_eq!(calls[1].request.knowledge[0].category, "apps/messenger");
        assert_eq!(calls[1].request.knowledge[0].title, "Existující tab");
        assert_eq!(calls[1].request.knowledge[0].tags, vec!["messenger", "chat"]);
        assert!(calls[1].request.knowledge[0]
            .text
            .contains("facebook.com/messages"));
        assert_eq!(calls[1].request.knowledge_total, 1);
        assert_eq!(calls[1].request.knowledge_categories.len(), 1);
        assert_eq!(
            calls[1].request.knowledge_categories[0].name,
            "apps/messenger"
        );

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Zapomeň to.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Zapomenuto");
        let cleared = KnowledgeStore::load_strict(&knowledge_path).expect("knowledge db readable");
        assert!(cleared.entries().expect("entries").is_empty());

        drop(ws);
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&knowledge_dir);
    }

    #[tokio::test]
    async fn automation_commands_schedule_persist_expose_summary_and_remove() {
        let dir = std::env::temp_dir().join(format!(
            "pilot-brain-automation-test-{}",
            std::process::id()
        ));
        let path = dir.join("automations.db");
        let _ = std::fs::remove_dir_all(&dir);
        let backend = Arc::new(ScriptedBackend::new(&[
            "automation add \"Zkontroluj zprávy od Jakuba.\" every 5 minutes\ndone \"Naplánováno\"\n",
            "done \"Pokračuji\"\n",
            "automation pause 1\ndone \"Pozastaveno\"\n",
            "automation resume 1\ndone \"Obnoveno\"\n",
            "automation remove 1\ndone \"Smazáno\"\n",
        ]));
        let dyn_backend: Arc<dyn PlanBackend> = backend.clone();
        let config = BrainConfig {
            port: 0,
            provider: "test:scripted".to_string(),
            automations_path: Some(path.clone()),
            ..Default::default()
        };
        let mut handle = start(config, "test:scripted".to_string(), dyn_backend)
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode: Mode::Drive,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy: None,
                app_notes: Vec::new(),
                active_app: None,
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Každých 5 minut kontroluj zprávy od Jakuba.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Naplánováno");
        let stored = AutomationStore::load_strict(&path).expect("automation db saved");
        let entries = stored.entries().expect("entries");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, 1);
        assert_eq!(entries[0].schedule_kind, "interval");
        assert_eq!(entries[0].interval_seconds, 300);
        assert_eq!(entries[0].instruction, "Zkontroluj zprávy od Jakuba.");
        assert!(entries[0].enabled);

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Co máš naplánováno?".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Pokračuji");
        let calls = backend.calls();
        assert_eq!(calls.len(), 2);
        assert!(calls[1]
            .request
            .automations_summary
            .contains("#1 [aktivní] každých 5 min"));
        assert!(calls[1]
            .request
            .automations_summary
            .contains("Zkontroluj zprávy od Jakuba."));

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Pozastav to.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Pozastaveno");
        assert!(
            !AutomationStore::load_strict(&path)
                .unwrap()
                .get(1)
                .unwrap()
                .enabled
        );

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Obnov to.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Obnoveno");
        assert!(
            AutomationStore::load_strict(&path)
                .unwrap()
                .get(1)
                .unwrap()
                .enabled
        );

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Smaž to.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        assert_eq!(wait_for_done(&mut ws).await, "Smazáno");
        assert!(AutomationStore::load_strict(&path)
            .unwrap()
            .entries()
            .unwrap()
            .is_empty());

        drop(ws);
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn user_followup_during_running_task_is_forwarded_to_next_planner_turn() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &[
                "click 10 20\n",
                "say \"Měním plán\"\ndone \"Hotovo po doplnění\"\n",
            ],
            Mode::Drive,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "klikni".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let commands = wait_for_commands(&mut ws).await;
        assert_eq!(commands[0].line, "click 10 20");

        // User speaks again while the command is being executed.
        send_client(
            &mut ws,
            &ClientToBrain::UserFollowUp {
                session: session.clone(),
                text: "počkej, klikni radši jinam".to_string(),
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::CommandResult {
                session: session.clone(),
                task_id: "t1".to_string(),
                cmd_id: "c1".to_string(),
                ok: true,
                outcome: "[fake] click 10 20".to_string(),
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![frame(1, 800, "CCCC")],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Elements {
                session: session.clone(),
                elements: vec![ElementInfo::new(1, "Novy")],
                secure_focus: false,
            },
        )
        .await;

        assert_eq!(wait_for_done(&mut ws).await, "Hotovo po doplnění");
        let calls = backend.calls();
        assert_eq!(calls.len(), 2, "planner must be asked again with the follow-up");
        assert_eq!(
            calls[1].request.user_followups,
            vec!["počkej, klikni radši jinam".to_string()]
        );
        let prompt = crate::prompt::build_prompt_with_frames(
            &calls[1].request,
            &calls[1].elements,
            &calls[1].tasks_summary,
            Mode::Drive,
            &calls[1].frames,
        );
        assert!(prompt.contains("DODATEČNÉ POKYNY BĚHEM PRÁCE"));
        assert!(prompt.contains("počkej, klikni radši jinam"));

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn done_with_commands_that_promises_more_continues_with_next_turn() {
        let (mut handle, mut ws, session, backend) = start_scripted(
            &[
                "open \"https://mail.google.com\"\ndone \"Otevírám Gmail, v dalším kole ověřím načtení a otevřu poslední e-mail.\"\n",
                "click 100 200\ndone \"Otevřel jsem poslední e-mail.\"\n",
            ],
            Mode::Drive,
            Vec::new(),
            None,
        )
        .await;

        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: "Otevři Gmail a otevři poslední email.".to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let commands = wait_for_commands(&mut ws).await;
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].id, "c1");
        assert_eq!(commands[0].line, "open \"https://mail.google.com\"");

        send_client(
            &mut ws,
            &ClientToBrain::CommandResult {
                session: session.clone(),
                task_id: "t1".to_string(),
                cmd_id: "c1".to_string(),
                ok: true,
                outcome: "[drive] open \"https://mail.google.com\"".to_string(),
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![frame(1, 1920, "GMAIL")],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Elements {
                session: session.clone(),
                elements: vec![ElementInfo::new(3, "Doručená pošta - Gmail")],
                secure_focus: false,
            },
        )
        .await;

        // The provisional `done` must NOT have ended the task; the next
        // planner call receives the outcome and fresh UI and dispatches click.
        let commands2 = wait_for_commands(&mut ws).await;
        assert_eq!(commands2.len(), 1);
        assert_eq!(commands2[0].line, "click 100 200");

        send_client(
            &mut ws,
            &ClientToBrain::CommandResult {
                session: session.clone(),
                task_id: "t1".to_string(),
                cmd_id: commands2[0].id.clone(),
                ok: true,
                outcome: "[drive] click 100 200".to_string(),
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames: vec![frame(1, 1920, "EMAIL")],
            },
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Elements {
                session: session.clone(),
                elements: vec![ElementInfo::new(1, "E-mail")],
                secure_focus: false,
            },
        )
        .await;

        assert_eq!(wait_for_done(&mut ws).await, "Otevřel jsem poslední e-mail.");
        let calls = backend.calls();
        assert_eq!(calls.len(), 2, "planner must be asked twice");
        assert!(calls[1]
            .request
            .previous_outcomes
            .iter()
            .any(|entry| entry.contains("open \"https://mail.google.com\"")));
        assert_eq!(calls[1].elements[0].name, "Doručená pošta - Gmail");

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn user_text_autonomy_change_takes_effect_on_same_session() {
        let elements = vec![ElementInfo {
            index: 2,
            name: "Send".to_string(),
            role: "Button".to_string(),
            is_password: false,
            rect: None,
        }];
        let script = "press #2";
        let backend_script = "press #2\ndone \"\"\n";
        let (mut handle, mut ws, session, _backend) = start_scripted_with_autonomy(
            &[backend_script; 3],
            Mode::Background,
            Vec::new(),
            None,
            Some(AutonomySettings {
                level: 2,
                ..AutonomySettings::default()
            }),
        )
        .await;
        send_client(
            &mut ws,
            &ClientToBrain::Elements {
                session: session.clone(),
                elements,
                secure_focus: false,
            },
        )
        .await;

        // Turn 1: cautious level 2 asks for confirmation before sending.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: script.to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: Some(AutonomySettings {
                    level: 2,
                    ..AutonomySettings::default()
                }),
            },
        )
        .await;
        let confirm_id = loop {
            match recv_msg(&mut ws).await {
                BrainToClient::ConfirmationRequest { confirm_id, .. } => break confirm_id,
                BrainToClient::Commands { .. } => panic!("level 2 must confirm risky send"),
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    ..
                } => panic!("level 2 task finished before confirmation"),
                _ => {}
            }
        };
        send_client(
            &mut ws,
            &ClientToBrain::ConfirmationReply {
                session: session.clone(),
                confirm_id,
                approved: false,
            },
        )
        .await;
        loop {
            match recv_msg(&mut ws).await {
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    ..
                } => break,
                BrainToClient::Commands { .. } => panic!("denied send must not dispatch"),
                _ => {}
            }
        }

        // Turn 2: level 4 sent in the same session dispatches without confirmation.
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: script.to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: Some(AutonomySettings {
                    level: 4,
                    ..AutonomySettings::default()
                }),
            },
        )
        .await;
        let mut dispatched_line: Option<String> = None;
        loop {
            match recv_msg(&mut ws).await {
                BrainToClient::Commands { commands, .. } => {
                    dispatched_line = commands.first().map(|command| command.line.clone());
                }
                BrainToClient::ConfirmationRequest { .. } => {
                    panic!("level 4 override must not ask for confirmation")
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    ..
                } => break,
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                _ => {}
            }
        }
        assert_eq!(dispatched_line.as_deref(), Some("press #2"));

        // Turn 3: autonomy None keeps the session default (now level 4).
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: script.to_string(),
                active_app: None,
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;
        let mut dispatched_again = false;
        loop {
            match recv_msg(&mut ws).await {
                BrainToClient::Commands { commands, .. } => {
                    assert_eq!(commands[0].line, "press #2");
                    dispatched_again = true;
                }
                BrainToClient::ConfirmationRequest { .. } => {
                    panic!("autonomy None must keep the updated session default")
                }
                BrainToClient::TaskUpdate {
                    status: TaskStatus::Done,
                    ..
                } => break,
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                _ => {}
            }
        }
        assert!(dispatched_again);

        drop(ws);
        handle.shutdown();
    }

    #[tokio::test]
    async fn debug_trace_emits_structured_planner_prompt_and_response_events() {
        let backend = Arc::new(ScriptedBackend::new(&[
            "say \"Ahoj\"\ndone \"Hotovo\"\n",
        ]));
        let dyn_backend: Arc<dyn PlanBackend> = backend.clone();
        let config = BrainConfig {
            port: 0,
            provider: "test:scripted".to_string(),
            debug_trace: true,
            ..Default::default()
        };
        let mut handle = start(config, "test:scripted".to_string(), dyn_backend)
            .await
            .expect("start brain");
        let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
        send_client(
            &mut ws,
            &ClientToBrain::SessionCreate(SessionCreate {
                protocol: PROTOCOL_VERSION,
                client: "pilot-brain-test/0.1.0".to_string(),
                platform: Platform::Fake,
                mode: Mode::DryRun,
                private_app: None,
                language: Some("cs".to_string()),
                autonomy: None,
                app_notes: Vec::new(),
                active_app: Some("chrome".to_string()),
            }),
        )
        .await;
        let session = match recv_msg(&mut ws).await {
            BrainToClient::SessionCreated(created) => created.session,
            other => panic!("expected session_created, got {other:?}"),
        };
        send_client(
            &mut ws,
            &ClientToBrain::UserText {
                session,
                text: "otestuj debug trace".to_string(),
                active_app: Some("chrome".to_string()),
                app_notes: Vec::new(),
                autonomy: None,
            },
        )
        .await;

        let mut traces: Vec<serde_json::Value> = Vec::new();
        loop {
            match recv_msg(&mut ws).await {
                BrainToClient::Log {
                    level, message, ..
                } if level == "trace" => {
                    traces.push(serde_json::from_str(&message).expect("trace JSON"));
                }
                BrainToClient::TaskUpdate { status: TaskStatus::Done, .. } => break,
                BrainToClient::Error { code, message, .. } => {
                    panic!("brain error {code}: {message}")
                }
                _ => {}
            }
        }
        let events: Vec<&str> = traces
            .iter()
            .filter_map(|value| value.get("event").and_then(|event| event.as_str()))
            .collect();
        for expected in [
            "task_start",
            "planner_turn",
            "planner_response",
            "task_finish",
        ] {
            assert!(events.contains(&expected), "missing {expected} in {events:?}");
        }
        let turn = traces
            .iter()
            .find(|value| value["event"] == "planner_turn")
            .expect("planner_turn trace");
        let prompt = turn
            .pointer("/data/prompt")
            .and_then(|value| value.as_str())
            .expect("prompt in trace");
        assert!(prompt.contains("otestuj debug trace"));
        assert_eq!(turn.pointer("/data/elements_count").and_then(|v| v.as_u64()), Some(0));
        let response = traces
            .iter()
            .find(|value| value["event"] == "planner_response")
            .expect("planner_response trace");
        assert_eq!(
            response.pointer("/data/raw_output").and_then(|v| v.as_str()),
            Some("say \"Ahoj\"\ndone \"Hotovo\"\n")
        );
        assert_eq!(
            response.pointer("/data/outcome").and_then(|v| v.as_str()),
            Some("done")
        );
        let finish = traces
            .iter()
            .find(|value| value["event"] == "task_finish")
            .expect("task_finish trace");
        assert_eq!(
            finish.pointer("/data/status").and_then(|v| v.as_str()),
            Some("done")
        );

        drop(ws);
        handle.shutdown();
    }
}
