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
    AutonomySettings, BrainToClient, ClientToBrain, CommandLine, ElementInfo, FrameImage, Mode,
    Platform, SessionCreated, SpeechKind, TaskStatus, PROTOCOL_VERSION,
};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::task::JoinHandle;

use crate::providers::{hosted_services, PlanBackend};
use crate::{BrainConfig, BrainError, BrainHandle, BRAIN_VERSION};

#[derive(Clone)]
struct AppState {
    config: Arc<BrainConfig>,
    provider: Arc<String>,
    backend: Arc<dyn PlanBackend>,
    hosted: Arc<Vec<String>>,
    sessions: Arc<AtomicU64>,
}

struct SessionMeta {
    id: String,
    platform: Platform,
    mode: Mode,
    language: String,
    autonomy: AutonomySettings,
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

#[derive(Clone)]
struct TaskContext {
    backend: Arc<dyn PlanBackend>,
    session: String,
    task_id: String,
    mode: Mode,
    demo_dry_run_only: bool,
    autonomy: AutonomySettings,
    confirm_timeout: Duration,
    tx: mpsc::UnboundedSender<TaskMsg>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
    tasks: Arc<Mutex<TaskStore>>,
    history: Arc<Mutex<Vec<(String, String)>>>,
    elements: Arc<Mutex<Vec<ElementInfo>>>,
    secure_focus: Arc<AtomicBool>,
    frames: Arc<Mutex<Vec<FrameImage>>>,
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

pub(crate) async fn start(
    config: BrainConfig,
    provider: String,
    backend: Arc<dyn PlanBackend>,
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
    let hosted = hosted_services(&provider);
    let state = AppState {
        config: Arc::new(config),
        provider: Arc::new(provider.clone()),
        backend,
        hosted: Arc::new(hosted),
        sessions: Arc::new(AtomicU64::new(0)),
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

/// Turn instant-command lines into a one-chunk plan script closed by `done`.
fn instant_script(lines: Vec<String>) -> String {
    let mut script = lines.join("\n");
    if !script.is_empty() {
        script.push('\n');
    }
    script.push_str("done \"Hotovo.\"\n");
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
    let meta = SessionMeta {
        id: format!("s{number}"),
        platform: create.platform,
        mode: create.mode,
        language: resolve_language(create.language.as_deref(), &state.config.language),
        autonomy: create.autonomy.unwrap_or_default().clamped(),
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
                                    &meta,
                                    &state,
                                    &elements,
                                    &secure_focus,
                                    &frames,
                                    &tasks,
                                    &history,
                                    &pending,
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
    let _ = sink.close().await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_client_message(
    message: ClientToBrain,
    meta: &SessionMeta,
    state: &AppState,
    elements: &Arc<Mutex<Vec<ElementInfo>>>,
    secure_focus: &Arc<AtomicBool>,
    frames: &Arc<Mutex<Vec<FrameImage>>>,
    tasks: &Arc<Mutex<TaskStore>>,
    history: &Arc<Mutex<Vec<(String, String)>>>,
    pending: &Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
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
        ClientToBrain::UserText { session, text } => {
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
            };
            let (cancel_tx, cancel_rx) = watch::channel(false);
            let context = TaskContext {
                backend: state.backend.clone(),
                session: meta.id.clone(),
                task_id: task_id.clone(),
                mode: effective_mode,
                demo_dry_run_only,
                autonomy: meta.autonomy.clone(),
                confirm_timeout: state.config.confirm_timeout,
                tx: task_tx.clone(),
                pending: pending.clone(),
                tasks: tasks.clone(),
                history: history.clone(),
                elements: elements.clone(),
                secure_focus: secure_focus.clone(),
                frames: frames.clone(),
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
    let elements = context.elements.lock().await.clone();
    let secure_focus = context.secure_focus.load(Ordering::Relaxed);
    let instruction = request.instruction.clone();
    if context.demo_dry_run_only {
        context.log(
            "warn",
            "Demo provider běží jen v dry-run; nastav OpenCode/model pro reálné akce.",
        );
    }
    let mut processor = TurnProcessor::new(context.mode, elements.clone())
        .with_autonomy(Some(context.autonomy.clone()))
        .secure_focus(secure_focus);
    let mut stream: PlanStream = match instant {
        Some(script) => {
            let item: Result<String, PlannerError> = Ok(script);
            Box::pin(futures_util::stream::once(async move { item }))
        }
        None => {
            let tasks_summary = {
                let store = context.tasks.lock().await;
                render_tasks(&store)
            };
            let frames = context.frames.lock().await.clone();
            context
                .backend
                .plan_turn(request, elements, tasks_summary, frames)
        }
    };
    let mut last_speech: Option<String> = None;

    let outcome = 'turn: loop {
        let next = tokio::select! {
            biased;
            _ = wait_cancelled(&mut cancel_rx) => break 'turn TurnOutcome::Cancelled,
            next = stream.next() => next,
        };
        match next {
            Some(Ok(chunk)) => {
                let events = processor.push_chunk(&chunk);
                match handle_events(&context, events, &mut cancel_rx, &mut last_speech).await {
                    EventFlow::Continue => {}
                    EventFlow::Outcome(result) => break 'turn result,
                }
            }
            Some(Err(error)) => break 'turn TurnOutcome::Failed(error),
            None => {
                let events = processor.finish();
                match handle_events(&context, events, &mut cancel_rx, &mut last_speech).await {
                    EventFlow::Continue => break 'turn TurnOutcome::EndedWithoutDone,
                    EventFlow::Outcome(result) => break 'turn result,
                }
            }
        }
    };

    match outcome {
        TurnOutcome::Done { summary } => {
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

async fn handle_events(
    context: &TaskContext,
    events: Vec<TurnEvent>,
    cancel_rx: &mut watch::Receiver<bool>,
    last_speech: &mut Option<String>,
) -> EventFlow {
    for event in events {
        if *cancel_rx.borrow() {
            return EventFlow::Outcome(TurnOutcome::Cancelled);
        }
        match event {
            TurnEvent::Speech { text, kind } => {
                if matches!(kind, SpeechKind::Say | SpeechKind::Reply) {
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
            }
            TurnEvent::Done { summary } => {
                if !summary.is_empty() {
                    context.emit(BrainToClient::Speech {
                        session: context.session.clone(),
                        text: summary.clone(),
                        kind: SpeechKind::Done,
                    });
                }
                return EventFlow::Outcome(TurnOutcome::Done { summary });
            }
            TurnEvent::Command {
                id,
                line,
                command,
                decision,
            } => match handle_command(context, id, line, command, decision, cancel_rx).await {
                EventFlow::Continue => {}
                outcome => return outcome,
            },
        }
    }
    EventFlow::Continue
}

async fn handle_command(
    context: &TaskContext,
    id: String,
    line: String,
    command: Command,
    decision: GateDecision,
    cancel_rx: &mut watch::Receiver<bool>,
) -> EventFlow {
    match command {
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
}
