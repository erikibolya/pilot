//! WebSocket session runner for the Pilot client.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pilot_lines::parse_line;
use pilot_protocol::{
    BrainToClient, ClientToBrain, FrameCrop, FrameImage, SessionCreate, TaskStatus,
    PROTOCOL_VERSION,
};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::{ClientConfig, ClientError, Confirmer, Executor, MonitorMode, Presenter, TaskOutcome};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Send one JSON protocol message to the brain.
async fn send_msg(socket: &mut Socket, msg: &ClientToBrain) -> Result<(), ClientError> {
    let payload = serde_json::to_string(msg)
        .map_err(|err| ClientError::Protocol(format!("nelze serializovat zprávu: {err}")))?;
    socket
        .send(Message::text(payload))
        .await
        .map_err(|err| ClientError::Transport(format!("nelze odeslat zprávu mozku: {err}")))
}

/// Receive one protocol message, answering WebSocket pings and skipping
/// non-protocol frames. `Ok(None)` means the stream ended or closed.
async fn recv_msg(
    socket: &mut Socket,
    timeout: Duration,
) -> Result<Option<BrainToClient>, ClientError> {
    loop {
        let next = match tokio::time::timeout(timeout, socket.next()).await {
            Ok(next) => next,
            Err(_) => return Err(ClientError::Timeout(timeout)),
        };
        let message = match next {
            None => return Ok(None),
            Some(Err(err)) => {
                return Err(ClientError::Transport(format!(
                    "chyba spojení s mozkem: {err}"
                )))
            }
            Some(Ok(message)) => message,
        };
        match message {
            Message::Text(text) => {
                let parsed: BrainToClient = serde_json::from_str(text.as_str()).map_err(|err| {
                    ClientError::Protocol(format!("nelze přečíst zprávu mozku: {err}"))
                })?;
                return Ok(Some(parsed));
            }
            Message::Ping(payload) => {
                socket.send(Message::Pong(payload)).await.map_err(|err| {
                    ClientError::Transport(format!("nelze odpovědět na ping: {err}"))
                })?;
            }
            Message::Close(_) => return Ok(None),
            Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
}

struct CapturedFrames {
    frames: Vec<FrameImage>,
    /// Virtual-screen origin `(left, top)` of the captured monitor.
    origin: Option<(i32, i32)>,
}

/// How long DWM gets to settle a window after `move_foreground_window_to_primary`
/// before the first screenshot; 120 ms was too short and captured ghosted frames.
const WINDOW_MOVE_SETTLE: Duration = Duration::from_millis(420);

/// Optionally brings the foreground window to the primary monitor (in
/// `MonitorMode::Primary`) and captures the target monitor. Any `inspect`
/// regions from the command batch are cropped + enlarged from the same capture
/// and appended as `crop` frames (full monitor frame stays first).
fn capture_frames(
    cfg: &ClientConfig,
    presenter: &mut dyn Presenter,
    executor: &mut dyn Executor,
    label: &str,
    inspect_regions: &[(i32, i32, i32, i32)],
) -> Option<CapturedFrames> {
    if let Some(frames) = cfg.test_frames.clone() {
        executor.set_capture_viewport(None);
        presenter.trace(
            "screenshot",
            serde_json::json!({
                "label": label,
                "test_frames": frames.len(),
                "width": frames.first().map(|f| f.width),
                "height": frames.first().map(|f| f.height),
            }),
        );
        return Some(CapturedFrames {
            frames,
            origin: None,
        });
    }
    if !cfg.capture_screens {
        return None;
    }
    let monitor = match cfg.monitor_mode {
        MonitorMode::Primary => {
            match pilot_capture::move_foreground_window_to_primary() {
                Ok(true) => {
                    presenter.trace(
                        "window_moved_to_primary",
                        serde_json::json!({
                            "phase": label,
                            "settle_ms": WINDOW_MOVE_SETTLE.as_millis() as u64,
                        }),
                    );
                    // Let DWM finish relocating/maximizing the window before grabbing it.
                    std::thread::sleep(WINDOW_MOVE_SETTLE);
                }
                Ok(false) => {}
                Err(error) => presenter.trace(
                    "window_move_error",
                    serde_json::json!({ "phase": label, "error": error }),
                ),
            }
            pilot_capture::primary_monitor()
        }
        MonitorMode::Active => {
            pilot_capture::foreground_monitor().or_else(pilot_capture::cursor_monitor)
        }
    };
    let capture_result = match monitor {
        Some(monitor) => pilot_capture::capture_monitor_jpeg_with_inspections(
            &monitor,
            70,
            inspect_regions,
        ),
        None => pilot_capture::capture_primary_jpeg_with_inspections(70, inspect_regions),
    };
    match capture_result {
        Ok((capture, crops)) => {
            use base64::Engine as _;
            executor.set_capture_viewport(Some((capture.origin_x, capture.origin_y)));
            presenter.log(
                "info",
                &format!(
                    "Snímek obrazovky: monitor {} ({}, origin {},{}), {}x{}",
                    capture.monitor,
                    if capture.is_primary { "primární" } else { "vedlejší" },
                    capture.origin_x,
                    capture.origin_y,
                    capture.width,
                    capture.height
                ),
            );
            let saved = presenter.save_debug_screenshot(
                label,
                &capture.jpeg,
                capture.width,
                capture.height,
                capture.monitor,
            );
            presenter.trace(
                "screenshot",
                serde_json::json!({
                    "label": label,
                    "width": capture.width,
                    "height": capture.height,
                    "monitor": capture.monitor,
                    "monitors": capture.monitors,
                    "is_primary": capture.is_primary,
                    "origin_x": capture.origin_x,
                    "origin_y": capture.origin_y,
                    "monitor_mode": cfg.monitor_mode.as_str(),
                    "bytes": capture.jpeg.len(),
                    "saved_path": saved,
                    "inspect_crops": crops.len(),
                }),
            );
            let data_base64 = base64::engine::general_purpose::STANDARD.encode(&capture.jpeg);
            let mut frames = Vec::with_capacity(1 + crops.len());
            frames.push(FrameImage {
                monitor: capture.monitor,
                monitors: capture.monitors,
                width: capture.width,
                height: capture.height,
                mime: "image/jpeg".to_string(),
                data_base64,
                crop: None,
            });
            for (index, crop) in crops.into_iter().enumerate() {
                let crop_label = format!("{label}-inspect-{}", index + 1);
                let crop_saved = presenter.save_debug_screenshot(
                    &crop_label,
                    &crop.jpeg,
                    crop.width,
                    crop.height,
                    crop.monitor,
                );
                presenter.log(
                    "info",
                    &format!(
                        "Zvětšený výřez inspekce: x={} y={} {}x{} (zoom {}x -> {}x{})",
                        crop.region_x,
                        crop.region_y,
                        crop.region_width,
                        crop.region_height,
                        crop.zoom,
                        crop.width,
                        crop.height
                    ),
                );
                presenter.trace(
                    "screenshot",
                    serde_json::json!({
                        "label": crop_label,
                        "width": crop.width,
                        "height": crop.height,
                        "monitor": crop.monitor,
                        "monitors": crop.monitors,
                        "bytes": crop.jpeg.len(),
                        "saved_path": crop_saved,
                        "zoom": crop.zoom,
                        "crop": {
                            "x": crop.region_x,
                            "y": crop.region_y,
                            "width": crop.region_width,
                            "height": crop.region_height,
                        },
                    }),
                );
                let data_base64 =
                    base64::engine::general_purpose::STANDARD.encode(&crop.jpeg);
                frames.push(FrameImage {
                    monitor: crop.monitor,
                    monitors: crop.monitors,
                    width: crop.width,
                    height: crop.height,
                    mime: "image/jpeg".to_string(),
                    data_base64,
                    crop: Some(FrameCrop {
                        x: crop.region_x,
                        y: crop.region_y,
                        width: crop.region_width,
                        height: crop.region_height,
                    }),
                });
            }
            Some(CapturedFrames {
                frames,
                origin: Some((capture.origin_x, capture.origin_y)),
            })
        }
        Err(error) => {
            presenter.log(
                "warn",
                &format!("Snímek obrazovky se nepodařilo zachytit: {error}"),
            );
            presenter.trace(
                "screenshot_error",
                serde_json::json!({ "label": label, "error": error.to_string() }),
            );
            None
        }
    }
}

fn trace_elements(presenter: &mut dyn Presenter, phase: &str, elements: &[pilot_protocol::ElementInfo], secure_focus: bool) {
    const MAX_TRACE_ELEMENTS: usize = 120;
    let listed: Vec<serde_json::Value> = elements
        .iter()
        .take(MAX_TRACE_ELEMENTS)
        .map(|element| {
            serde_json::json!({
                "index": element.index,
                "role": element.role,
                "name": element.name,
                "is_password": element.is_password,
                "rect": element.rect,
            })
        })
        .collect();
    presenter.trace(
        "ui_elements",
        serde_json::json!({
            "phase": phase,
            "count": elements.len(),
            "truncated": elements.len() > MAX_TRACE_ELEMENTS,
            "secure_focus": secure_focus,
            "elements": listed,
        }),
    );
}

/// Element rectangles come from UI Automation in absolute virtual-screen
/// coordinates; convert them to the captured monitor's coordinate space so the
/// safety gate judges raw screenshot clicks correctly on any monitor.
fn shift_elements_to_viewport(
    elements: &mut [pilot_protocol::ElementInfo],
    origin: Option<(i32, i32)>,
) {
    if let Some((ox, oy)) = origin {
        for element in elements {
            if let Some(rect) = element.rect.as_mut() {
                rect.x -= ox;
                rect.y -= oy;
            }
        }
    }
}

async fn send_elements(
    socket: &mut Socket,
    session: &str,
    executor: &mut dyn Executor,
    presenter: &mut dyn Presenter,
    phase: &str,
    origin: Option<(i32, i32)>,
) -> Result<(), ClientError> {
    let mut elements = executor.snapshot_elements();
    shift_elements_to_viewport(&mut elements, origin);
    let secure_focus = executor.secure_focus();
    trace_elements(presenter, phase, &elements, secure_focus);
    send_msg(
        socket,
        &ClientToBrain::Elements {
            session: session.to_string(),
            elements,
            secure_focus,
        },
    )
    .await
}

/// Sends any follow-up utterances queued while the task runs as
/// `ClientToBrain::UserFollowUp` so the brain can steer the active task.
async fn send_pending_followups(
    socket: &mut Socket,
    session: &str,
    presenter: &mut dyn Presenter,
    followups: Option<&mut UnboundedReceiver<String>>,
    phase: &str,
) -> Result<(), ClientError> {
    let Some(rx) = followups else {
        return Ok(());
    };
    while let Ok(text) = rx.try_recv() {
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        presenter.trace(
            "user_followup",
            serde_json::json!({ "text": text, "phase": phase }),
        );
        send_msg(
            socket,
            &ClientToBrain::UserFollowUp {
                session: session.to_string(),
                text,
            },
        )
        .await?;
    }
    Ok(())
}

/// Receive one brain message while checking the optional follow-up channel
/// between short reads, so user speech during a running task reaches the
/// brain promptly without cancelling the WebSocket.
async fn recv_next_message(
    socket: &mut Socket,
    cfg: &ClientConfig,
    session: &str,
    presenter: &mut dyn Presenter,
    followups: Option<&mut UnboundedReceiver<String>>,
    last_activity: &mut std::time::Instant,
) -> Result<Option<BrainToClient>, ClientError> {
    if followups.is_none() {
        let msg = match recv_msg(socket, cfg.run_timeout).await {
            Ok(msg) => msg,
            Err(ClientError::Timeout(_)) => {
                presenter.trace(
                    "client_error",
                    serde_json::json!({"kind": "timeout", "timeout_ms": cfg.run_timeout.as_millis() as u64}),
                );
                let stop = ClientToBrain::Stop {
                    session: session.to_string(),
                };
                let _ = tokio::time::timeout(Duration::from_millis(250), send_msg(socket, &stop)).await;
                return Err(ClientError::Timeout(cfg.run_timeout));
            }
            Err(err) => {
                presenter.trace(
                    "client_error",
                    serde_json::json!({"kind": "receive", "message": err.to_string()}),
                );
                return Err(err);
            }
        };
        if msg.is_some() {
            *last_activity = std::time::Instant::now();
        }
        return Ok(msg);
    }

    let mut followups = followups;
    loop {
        send_pending_followups(socket, session, presenter, followups.as_deref_mut(), "receive")
            .await?;
        match recv_msg(socket, Duration::from_millis(120)).await {
            Ok(Some(msg)) => {
                *last_activity = std::time::Instant::now();
                return Ok(Some(msg));
            }
            Ok(None) => return Ok(None),
            Err(ClientError::Timeout(_)) => {
                if last_activity.elapsed() >= cfg.run_timeout {
                    presenter.trace(
                        "client_error",
                        serde_json::json!({"kind": "timeout", "timeout_ms": cfg.run_timeout.as_millis() as u64}),
                    );
                    let stop = ClientToBrain::Stop {
                        session: session.to_string(),
                    };
                    let _ = tokio::time::timeout(Duration::from_millis(250), send_msg(socket, &stop))
                        .await;
                    return Err(ClientError::Timeout(cfg.run_timeout));
                }
                continue;
            }
            Err(err) => {
                presenter.trace(
                    "client_error",
                    serde_json::json!({"kind": "receive", "message": err.to_string()}),
                );
                return Err(err);
            }
        }
    }
}

/// Persistent client session: one WebSocket connection and one brain session
/// reused across multiple `run_text` calls (turns).
pub struct ClientSession {
    socket: Socket,
    session: String,
}

impl ClientSession {
    /// Connect to the brain and create one session (handshake logs are emitted
    /// once here, not per task).
    pub async fn connect(
        cfg: &ClientConfig,
        _executor: &mut dyn Executor,
        presenter: &mut dyn Presenter,
        _confirmer: &dyn Confirmer,
    ) -> Result<Self, ClientError> {
        // 1. Connect to the brain WebSocket.
        let (mut socket, _response) =
            match tokio::time::timeout(cfg.run_timeout, connect_async(cfg.brain_url.as_str()))
                .await
            {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => {
                    return Err(ClientError::Connect {
                        url: cfg.brain_url.clone(),
                        message: err.to_string(),
                    })
                }
                Err(_) => return Err(ClientError::Timeout(cfg.run_timeout)),
            };

        // 2. Create the session.
        let create = ClientToBrain::SessionCreate(SessionCreate {
            protocol: PROTOCOL_VERSION,
            client: cfg.client_name.clone(),
            platform: cfg.platform,
            mode: cfg.mode,
            private_app: cfg.private_app.clone(),
            language: cfg.language.clone(),
            autonomy: cfg.autonomy.clone(),
            app_notes: cfg.app_notes.clone(),
            active_app: cfg.active_app.clone(),
        });
        send_msg(&mut socket, &create).await?;

        // 3. Wait for SessionCreated (handling Log/State that arrive first).
        let session = loop {
            match recv_msg(&mut socket, cfg.run_timeout).await? {
                None => {
                    return Err(ClientError::Transport(
                        "spojení s mozkem se uzavřelo před vytvořením relace".into(),
                    ))
                }
                Some(BrainToClient::SessionCreated(created)) => {
                    if created.protocol != PROTOCOL_VERSION {
                        return Err(ClientError::Protocol(format!(
                            "mozek používá protokol {}, klient očekává {}",
                            created.protocol, PROTOCOL_VERSION
                        )));
                    }
                    let provider = created.provider.unwrap_or_else(|| "neuvedeno".to_string());
                    presenter.log(
                        "info",
                        &format!("Připojeno k mozku {} ({provider})", created.brain),
                    );
                    if !created.hosted_services.is_empty() {
                        presenter.log(
                            "info",
                            &format!(
                                "Služby, které uvidí data: {}",
                                created.hosted_services.join(", ")
                            ),
                        );
                    }
                    presenter.trace(
                        "client_connected",
                        serde_json::json!({
                            "brain": created.brain,
                            "provider": provider,
                            "hosted_services": created.hosted_services,
                        }),
                    );
                    break created.session;
                }
                Some(BrainToClient::Log { level, message, .. }) => {
                    presenter.log(&level, &message);
                }
                Some(BrainToClient::State { state, .. }) => {
                    presenter.state(&state);
                }
                Some(other) => {
                    return Err(ClientError::Protocol(format!(
                        "očekávána zpráva session_created, přišlo: {other:?}"
                    )))
                }
            }
        };

        Ok(Self { socket, session })
    }

    /// Brain session id created during [`ClientSession::connect`].
    pub fn session_id(&self) -> &str {
        &self.session
    }

    /// Run one task on the persistent session: send fresh frames/elements and
    /// the user text, execute commands, report their results and fresh UI
    /// after each command batch, and wait for the terminal TaskUpdate.
    pub async fn run_text(
        &mut self,
        text: &str,
        cfg: &ClientConfig,
        executor: &mut dyn Executor,
        presenter: &mut dyn Presenter,
        confirmer: &dyn Confirmer,
    ) -> Result<TaskOutcome, ClientError> {
        self.run_text_with_followups(text, cfg, executor, presenter, confirmer, None)
            .await
    }

    /// Like [`ClientSession::run_text`], but forwards speech captured while the
    /// task is running (`followups`) to the brain as `UserFollowUp` messages so
    /// the planner can incorporate it or switch to a new instruction.
    pub async fn run_text_with_followups(
        &mut self,
        text: &str,
        cfg: &ClientConfig,
        executor: &mut dyn Executor,
        presenter: &mut dyn Presenter,
        confirmer: &dyn Confirmer,
        mut followups: Option<&mut UnboundedReceiver<String>>,
    ) -> Result<TaskOutcome, ClientError> {
        let session = self.session.clone();
        let socket = &mut self.socket;
        let mut command_batch_index: u32 = 0;
        let mut capture_origin: Option<(i32, i32)> = None;
        let mut last_activity = std::time::Instant::now();

        presenter.trace(
            "user_text",
            serde_json::json!({
                "text": text,
                "mode": format!("{:?}", cfg.mode),
                "private_app": cfg.private_app,
                "language": cfg.language,
                "active_app": cfg.active_app,
                "app_notes": cfg.app_notes,
                "autonomy": cfg.autonomy,
                "vision": cfg.capture_screens,
                "monitor_mode": cfg.monitor_mode.as_str(),
                "run_timeout_ms": cfg.run_timeout.as_millis() as u64,
            }),
        );

        // Reset any previous task's coordinate viewport before the first capture.
        executor.set_capture_viewport(None);

        // Optionally attach screenshot(s) for vision before the task.
        if let Some(captured) = capture_frames(cfg, presenter, executor, "initial", &[]) {
            capture_origin = captured.origin;
            send_msg(
                socket,
                &ClientToBrain::Frames {
                    session: session.clone(),
                    frames: captured.frames,
                },
            )
            .await?;
        }

        // Always send the (possibly empty) element table and secure-focus flag,
        // then the user text.
        send_elements(socket, &session, executor, presenter, "initial", capture_origin).await?;
        send_msg(
            socket,
            &ClientToBrain::UserText {
                session: session.clone(),
                text: text.to_string(),
                active_app: cfg.active_app.clone(),
                app_notes: cfg.app_notes.clone(),
                autonomy: cfg.autonomy.clone(),
            },
        )
        .await?;

        // Process brain messages until a terminal TaskUpdate or error.
        loop {
            let msg = match recv_next_message(
                socket,
                cfg,
                &session,
                presenter,
                followups.as_deref_mut(),
                &mut last_activity,
            )
            .await
            {
                Ok(Some(msg)) => msg,
                Ok(None) => {
                    presenter.trace(
                        "client_error",
                        serde_json::json!({"kind": "transport", "message": "connection closed before task finished"}),
                    );
                    return Err(ClientError::Transport(
                        "spojení s mozkem se uzavřelo před dokončením úkolu".into(),
                    ));
                }
                Err(err) => return Err(err),
            };

            match msg {
                BrainToClient::Speech { text, kind, .. } => presenter.speech(&text, kind),
                BrainToClient::QuestionRequest {
                    question_id,
                    question,
                    options,
                    ..
                } => {
                    presenter.trace(
                        "question_request",
                        serde_json::json!({
                            "question_id": &question_id,
                            "question": &question,
                            "options": &options,
                        }),
                    );
                    let answer = confirmer
                        .ask_async(&question, &options)
                        .await
                        .unwrap_or_default();
                    presenter.trace(
                        "question_reply",
                        serde_json::json!({
                            "question_id": &question_id,
                            "answer": &answer,
                        }),
                    );
                    let reply = ClientToBrain::QuestionReply {
                        session: session.clone(),
                        question_id,
                        answer,
                    };
                    let text = serde_json::to_string(&reply)
                        .map_err(|error| ClientError::Protocol(error.to_string()))?;
                    socket
                        .send(Message::text(text))
                        .await
                        .map_err(|error| ClientError::Transport(error.to_string()))?;
                }
                BrainToClient::Commands {
                    task_id, commands, ..
                } => {
                    let had_commands = !commands.is_empty();
                    command_batch_index += 1;
                    presenter.trace(
                        "planner_commands",
                        serde_json::json!({
                            "batch": command_batch_index,
                            "task_id": task_id,
                            "commands": commands.iter().map(|line| serde_json::json!({
                                "id": line.id,
                                "line": line.line,
                            })).collect::<Vec<_>>(),
                        }),
                    );
                    let mut needs_paint_settle = false;
                    let mut inspect_regions: Vec<(i32, i32, i32, i32)> = Vec::new();
                    for line in commands {
                        let started = std::time::Instant::now();
                        let parsed = parse_line(&line.line);
                        let is_open = matches!(&parsed, Ok(pilot_lines::Command::Open { .. }));
                        let before_hwnd = if is_open {
                            pilot_capture::foreground_window_handle()
                        } else {
                            0
                        };
                        let mut acts_on_desktop = false;
                        let (ok, outcome) = match parsed {
                            Ok(command) => {
                                if let pilot_lines::Command::Inspect { x, y, w, h } = &command {
                                    let region = (*x, *y, *w, *h);
                                    if inspect_regions.len() < pilot_capture::MAX_INSPECT_CROPS
                                        && !inspect_regions.contains(&region)
                                    {
                                        inspect_regions.push(region);
                                    }
                                }
                                if matches!(&command, pilot_lines::Command::Overlay { .. }) {
                                    // Overlay appearance is owned by the presenter/runtime,
                                    // not by the desktop input executor.
                                    match presenter.control_overlay(&command) {
                                        Ok(outcome) => {
                                            presenter.log("info", &outcome);
                                            (true, outcome)
                                        }
                                        Err(err) => {
                                            presenter
                                                .log("error", &format!("{}: {err}", line.line));
                                            (false, err)
                                        }
                                    }
                                } else if matches!(&command, pilot_lines::Command::Mcp { .. }) {
                                    match presenter.control_mcp(&command) {
                                        Ok(outcome) => {
                                            presenter.log("info", &outcome);
                                            (true, outcome)
                                        }
                                        Err(err) => {
                                            presenter
                                                .log("error", &format!("{}: {err}", line.line));
                                            (false, err)
                                        }
                                    }
                                } else {
                                    acts_on_desktop = !matches!(
                                        &command,
                                        pilot_lines::Command::Wait { .. }
                                            | pilot_lines::Command::Open { .. }
                                            | pilot_lines::Command::Inspect { .. }
                                            | pilot_lines::Command::Say { .. }
                                            | pilot_lines::Command::Answer { .. }
                                            | pilot_lines::Command::Ask { .. }
                                            | pilot_lines::Command::Mcp { .. }
                                            | pilot_lines::Command::Done { .. }
                                            | pilot_lines::Command::TaskAdd { .. }
                                            | pilot_lines::Command::TaskActivate { .. }
                                            | pilot_lines::Command::TaskDone { .. }
                                            | pilot_lines::Command::Note { .. }
                                            | pilot_lines::Command::Remember { .. }
                                            | pilot_lines::Command::Forget { .. }
                                            | pilot_lines::Command::AutomationAdd { .. }
                                            | pilot_lines::Command::AutomationPause { .. }
                                            | pilot_lines::Command::AutomationResume { .. }
                                            | pilot_lines::Command::AutomationRemove { .. }
                                            | pilot_lines::Command::Clear
                                    );
                                    match executor.execute(&command, &line.line) {
                                        Ok(outcome) => {
                                            presenter.log("info", &outcome);
                                            (true, outcome)
                                        }
                                        Err(err) => {
                                            presenter.log(
                                                "error",
                                                &format!("{}: {err}", line.line),
                                            );
                                            (false, err)
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                let message =
                                    format!("neplatný příkaz {}: {err}", line.line);
                                presenter.log("error", &message);
                                (false, message)
                            }
                        };
                        if ok && acts_on_desktop {
                            needs_paint_settle = true;
                        }
                        if is_open && ok {
                            // Give the launched app/browser time to create and focus its
                            // window before deciding which monitor to capture and (in
                            // Primary mode) moving it to the primary monitor.
                            let settle_started = std::time::Instant::now();
                            let current = loop {
                                tokio::time::sleep(Duration::from_millis(80)).await;
                                let handle = pilot_capture::foreground_window_handle();
                                if (handle != 0 && handle != before_hwnd)
                                    || settle_started.elapsed() >= Duration::from_millis(650)
                                {
                                    break handle;
                                }
                            };
                            let mut moved_to_primary = false;
                            let mut move_error: Option<String> = None;
                            if cfg.monitor_mode == MonitorMode::Primary {
                                match pilot_capture::move_foreground_window_to_primary() {
                                    Ok(moved) => moved_to_primary = moved,
                                    Err(error) => move_error = Some(error),
                                }
                            }
                            // Small head start for the page/window to paint before the
                            // fresh screenshot is captured for the next planner turn.
                            tokio::time::sleep(Duration::from_millis(550)).await;
                            presenter.trace(
                                "window_settle",
                                serde_json::json!({
                                    "cmd_id": line.id,
                                    "before_hwnd": before_hwnd,
                                    "foreground_hwnd": current,
                                    "waited_ms": settle_started.elapsed().as_millis() as u64,
                                    "moved_to_primary": moved_to_primary,
                                    "move_error": move_error,
                                    "monitor_mode": cfg.monitor_mode.as_str(),
                                }),
                            );
                        }
                        presenter.trace(
                            "command_result",
                            serde_json::json!({
                                "batch": command_batch_index,
                                "task_id": task_id,
                                "cmd_id": line.id,
                                "line": line.line,
                                "ok": ok,
                                "outcome": outcome,
                                "duration_ms": started.elapsed().as_millis() as u64,
                            }),
                        );
                        send_msg(
                            socket,
                            &ClientToBrain::CommandResult {
                                session: session.clone(),
                                task_id: task_id.clone(),
                                cmd_id: line.id,
                                ok,
                                outcome,
                            },
                        )
                        .await?;
                    }
                    // Forward anything the user said while the commands were
                    // executing as soon as the batch finishes.
                    send_pending_followups(
                        socket,
                        &session,
                        presenter,
                        followups.as_deref_mut(),
                        "after_commands",
                    )
                    .await?;
                    // After the batch, let the brain observe fresh UI when
                    // vision/frames are enabled: frames first, then elements.
                    if had_commands && (cfg.capture_screens || cfg.test_frames.is_some()) {
                        // Give UI repaint/navigation a moment to start before
                        // the screenshot for the next planner turn (clicks/keys
                        // often return before the app visibly changes).
                        let mut paint_settle_ms: u64 = 0;
                        if needs_paint_settle {
                            paint_settle_ms = 400;
                            tokio::time::sleep(Duration::from_millis(paint_settle_ms)).await;
                        }
                        send_pending_followups(
                            socket,
                            &session,
                            presenter,
                            followups.as_deref_mut(),
                            "before_fresh_ui",
                        )
                        .await?;
                        let phase = format!("after_commands_{command_batch_index}");
                        if let Some(captured) =
                            capture_frames(cfg, presenter, executor, &phase, &inspect_regions)
                        {
                            capture_origin = captured.origin;
                            send_msg(
                                socket,
                                &ClientToBrain::Frames {
                                    session: session.clone(),
                                    frames: captured.frames,
                                },
                            )
                            .await?;
                        }
                        send_elements(
                            socket,
                            &session,
                            executor,
                            presenter,
                            &phase,
                            capture_origin,
                        )
                        .await?;
                        presenter.trace(
                            "fresh_ui_sent",
                            serde_json::json!({
                                "batch": command_batch_index,
                                "phase": phase,
                                "paint_settle_ms": paint_settle_ms,
                            }),
                        );
                    }
                }
                BrainToClient::ConfirmationRequest {
                    confirm_id,
                    summary,
                    risk,
                    ..
                } => {
                    presenter.trace(
                        "confirmation_request",
                        serde_json::json!({
                            "confirm_id": confirm_id,
                            "summary": summary,
                            "risk": format!("{risk:?}"),
                        }),
                    );
                    let approved = confirmer.confirm_async(&summary, risk).await;
                    presenter.trace(
                        "confirmation_reply",
                        serde_json::json!({
                            "confirm_id": confirm_id,
                            "summary": summary,
                            "approved": approved,
                        }),
                    );
                    send_msg(
                        socket,
                        &ClientToBrain::ConfirmationReply {
                            session: session.clone(),
                            confirm_id,
                            approved,
                        },
                    )
                    .await?;
                    let message = if approved {
                        format!("Potvrzeno: {summary}")
                    } else {
                        format!("Zamítnuto: {summary}")
                    };
                    presenter.log("info", &message);
                }
                BrainToClient::TaskUpdate {
                    task_id,
                    status,
                    summary,
                    ..
                } => {
                    presenter.trace(
                        "task_update",
                        serde_json::json!({
                            "task_id": task_id,
                            "status": format!("{status:?}"),
                            "summary": summary,
                        }),
                    );
                    match status {
                        TaskStatus::Done | TaskStatus::Cancelled => {
                            return Ok(TaskOutcome {
                                task_id,
                                status,
                                summary,
                            });
                        }
                        TaskStatus::Failed => return Err(ClientError::TaskFailed(summary)),
                        TaskStatus::Running => presenter.state("running"),
                        TaskStatus::WaitingConfirmation => {
                            presenter.state("waiting_confirmation")
                        }
                    }
                }
                BrainToClient::State { state, .. } => presenter.state(&state),
                BrainToClient::Log { level, message, .. } => presenter.log(&level, &message),
                BrainToClient::Error { code, message, .. } => {
                    presenter.trace(
                        "brain_error",
                        serde_json::json!({"code": code, "message": message}),
                    );
                    return Err(ClientError::Brain { code, message });
                }
                BrainToClient::SessionCreated(_) => {}
            }
        }
    }
}

/// Connect to the brain, create a session, run one text task and return when
/// the brain reports the task as done, cancelled or failed.
pub async fn run_text(
    cfg: &ClientConfig,
    text: &str,
    executor: &mut dyn Executor,
    presenter: &mut dyn Presenter,
    confirmer: &dyn Confirmer,
) -> Result<TaskOutcome, ClientError> {
    let mut session = ClientSession::connect(cfg, executor, presenter, confirmer).await?;
    session
        .run_text(text, cfg, executor, presenter, confirmer)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::sync::{Arc, Mutex};

    use pilot_protocol::{
        AppNoteEntry, CommandLine, ElementInfo, Mode, Platform, RiskLevel, SessionCreated,
        SpeechKind,
    };
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;
    use tokio_tungstenite::accept_async;

    use crate::{ApproveConfirmer, DenyConfirmer, FakeExecutor, Presenter, CLIENT_NAME};

    type ServerSocket = WebSocketStream<TcpStream>;

    struct MockBrain {
        url: String,
        handle: JoinHandle<()>,
    }

    impl MockBrain {
        async fn start<F, Fut>(script: F) -> Self
        where
            F: FnOnce(ServerSocket) -> Fut + Send + 'static,
            Fut: Future<Output = ()> + Send + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.expect("accept failed");
                let ws = accept_async(stream).await.expect("ws accept failed");
                let run = async move { script(ws).await };
                if tokio::time::timeout(Duration::from_secs(5), run)
                    .await
                    .is_err()
                {
                    panic!("mock brain script timed out");
                }
            });
            Self {
                url: format!("ws://{addr}/v1/session"),
                handle,
            }
        }

        async fn finish(self) {
            match tokio::time::timeout(Duration::from_secs(5), self.handle).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => panic!("mock brain task failed: {err}"),
                Err(_) => panic!("mock brain did not finish in time"),
            }
        }
    }

    async fn recv_client(ws: &mut ServerSocket) -> ClientToBrain {
        let message = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for client message")
            .expect("client closed the connection")
            .expect("websocket error");
        match message {
            Message::Text(text) => {
                serde_json::from_str(text.as_str()).expect("invalid client JSON")
            }
            other => panic!("expected text frame from client, got {other:?}"),
        }
    }

    async fn send_brain(ws: &mut ServerSocket, message: BrainToClient) {
        let text = serde_json::to_string(&message).unwrap();
        ws.send(Message::text(text)).await.expect("send failed");
    }

    async fn send_session_created(ws: &mut ServerSocket, provider: Option<&str>, hosted: &[&str]) {
        send_brain(
            ws,
            BrainToClient::SessionCreated(SessionCreated {
                session: "s1".into(),
                protocol: PROTOCOL_VERSION,
                brain: "pilot-brain/test".into(),
                provider: provider.map(str::to_string),
                hosted_services: hosted.iter().map(|s| s.to_string()).collect(),
            }),
        )
        .await;
    }

    /// Shared presenter recorder (clonable so tests can inspect it after the run).
    #[derive(Clone, Default)]
    struct Recorder {
        speech: Arc<Mutex<Vec<(String, SpeechKind)>>>,
        logs: Arc<Mutex<Vec<(String, String)>>>,
        states: Arc<Mutex<Vec<String>>>,
        traces: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    }

    impl Recorder {
        fn speeches(&self) -> Vec<(String, SpeechKind)> {
            self.speech.lock().unwrap().clone()
        }

        fn has_trace(&self, category: &str, needle: &str) -> bool {
            self.traces
                .lock()
                .unwrap()
                .iter()
                .any(|(c, data)| c == category && data.to_string().contains(needle))
        }

        fn trace_categories(&self) -> Vec<String> {
            self.traces
                .lock()
                .unwrap()
                .iter()
                .map(|(category, _)| category.clone())
                .collect()
        }

        fn states(&self) -> Vec<String> {
            self.states.lock().unwrap().clone()
        }

        fn has_log(&self, level: &str, needle: &str) -> bool {
            self.logs
                .lock()
                .unwrap()
                .iter()
                .any(|(l, m)| l == level && m.contains(needle))
        }

        fn log_count(&self, level: &str, needle: &str) -> usize {
            self.logs
                .lock()
                .unwrap()
                .iter()
                .filter(|(l, m)| l == level && m.contains(needle))
                .count()
        }
    }

    impl Presenter for Recorder {
        fn speech(&mut self, text: &str, kind: SpeechKind) {
            self.speech.lock().unwrap().push((text.to_string(), kind));
        }

        fn log(&mut self, level: &str, message: &str) {
            self.logs
                .lock()
                .unwrap()
                .push((level.to_string(), message.to_string()));
        }

        fn state(&mut self, state: &str) {
            self.states.lock().unwrap().push(state.to_string());
        }

        fn trace(&mut self, category: &str, data: serde_json::Value) {
            self.traces
                .lock()
                .unwrap()
                .push((category.to_string(), data));
        }
    }

    async fn run_with_limit(
        cfg: &ClientConfig,
        text: &str,
        executor: &mut FakeExecutor,
        presenter: &mut Recorder,
        confirmer: &dyn Confirmer,
    ) -> Result<TaskOutcome, ClientError> {
        tokio::time::timeout(
            Duration::from_secs(5),
            run_text(cfg, text, executor, presenter, confirmer),
        )
        .await
        .expect("run_text timed out")
    }

    #[tokio::test]
    async fn happy_path_runs_commands_and_returns_done() {
        let mock = MockBrain::start(|mut ws| async move {
            match recv_client(&mut ws).await {
                ClientToBrain::SessionCreate(create) => {
                    assert_eq!(create.protocol, PROTOCOL_VERSION);
                    assert_eq!(create.client, CLIENT_NAME);
                    assert_eq!(create.platform, Platform::Windows);
                    assert_eq!(create.mode, Mode::Drive);
                    assert!(create.private_app.is_none());
                    assert_eq!(create.language.as_deref(), Some("cs"));
                    assert!(create.autonomy.is_none());
                    assert!(create.app_notes.is_empty());
                    assert!(create.active_app.is_none());
                }
                other => panic!("expected SessionCreate, got {other:?}"),
            }

            // Log and State before SessionCreated must be handled, not rejected.
            send_brain(
                &mut ws,
                BrainToClient::Log {
                    session: "s1".into(),
                    level: "info".into(),
                    message: "start".into(),
                },
            )
            .await;
            send_brain(
                &mut ws,
                BrainToClient::State {
                    session: "s1".into(),
                    state: "thinking".into(),
                },
            )
            .await;
            send_session_created(&mut ws, Some("fake:demo"), &["OpenCode", "DeepSeek"]).await;

            match recv_client(&mut ws).await {
                ClientToBrain::Elements {
                    session,
                    elements,
                    secure_focus,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(elements.len(), 1);
                    assert_eq!(elements[0].index, 1);
                    assert_eq!(elements[0].name, "Save");
                    assert!(!secure_focus);
                }
                other => panic!("expected Elements, got {other:?}"),
            }

            match recv_client(&mut ws).await {
                ClientToBrain::UserText {
                    session,
                    text,
                    active_app,
                    app_notes,
                    autonomy,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(text, "klikni na Uložit");
                    assert!(active_app.is_none());
                    assert!(app_notes.is_empty());
                    assert!(autonomy.is_none());
                }
                other => panic!("expected UserText, got {other:?}"),
            }

            send_brain(
                &mut ws,
                BrainToClient::Speech {
                    session: "s1".into(),
                    text: "Ahoj".into(),
                    kind: SpeechKind::Say,
                },
            )
            .await;

            send_brain(
                &mut ws,
                BrainToClient::Commands {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    commands: vec![
                        CommandLine {
                            id: "c1".into(),
                            line: "click 10 20".into(),
                        },
                        CommandLine {
                            id: "c2".into(),
                            line: "scroll 1 2 0 3".into(),
                        },
                    ],
                },
            )
            .await;

            // The client reports each executed command back to the brain.
            for (expected_id, expected_outcome) in [
                ("c1", "[fake] click 10 20"),
                ("c2", "[fake] scroll 1 2 0 3"),
            ] {
                match recv_client(&mut ws).await {
                    ClientToBrain::CommandResult {
                        session,
                        task_id,
                        cmd_id,
                        ok,
                        outcome,
                    } => {
                        assert_eq!(session, "s1");
                        assert_eq!(task_id, "t1");
                        assert_eq!(cmd_id, expected_id);
                        assert!(ok);
                        assert_eq!(outcome, expected_outcome);
                    }
                    other => panic!("expected CommandResult, got {other:?}"),
                }
            }

            send_brain(
                &mut ws,
                BrainToClient::State {
                    session: "s1".into(),
                    state: "acting".into(),
                },
            )
            .await;
            send_brain(
                &mut ws,
                BrainToClient::Log {
                    session: "s1".into(),
                    level: "debug".into(),
                    message: "hotovo".into(),
                },
            )
            .await;
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        let mut executor =
            FakeExecutor::new(Mode::Drive).with_elements(vec![ElementInfo::new(1, "Save")]);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "klikni na Uložit",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");

        assert_eq!(
            outcome,
            TaskOutcome {
                task_id: "t1".into(),
                status: TaskStatus::Done,
                summary: "Hotovo".into(),
            }
        );
        assert_eq!(
            executor.executed,
            vec!["click 10 20".to_string(), "scroll 1 2 0 3".to_string()]
        );
        assert_eq!(
            presenter.speeches(),
            vec![("Ahoj".to_string(), SpeechKind::Say)]
        );
        assert!(presenter.has_log("info", "Připojeno k mozku pilot-brain/test (fake:demo)"));
        assert!(presenter.has_log("info", "Služby, které uvidí data: OpenCode, DeepSeek"));
        assert!(presenter.has_log("info", "[fake] click 10 20"));
        assert!(presenter.has_log("info", "[fake] scroll 1 2 0 3"));
        assert!(presenter.has_log("info", "start"));
        assert!(presenter.has_log("debug", "hotovo"));
        assert_eq!(
            presenter.states(),
            vec!["thinking".to_string(), "acting".to_string(),]
        );

        mock.finish().await;
    }

    #[test]
    fn element_rects_shift_into_secondary_monitor_coordinates() {
        use pilot_protocol::ElementRect;
        let mut elements = vec![
            ElementInfo {
                index: 1,
                name: "Napsat".into(),
                role: "tlačítko".into(),
                is_password: false,
                rect: Some(ElementRect::new(-1900, 100, 80, 30)),
            },
            ElementInfo {
                index: 2,
                name: "Bez rectu".into(),
                role: "text".into(),
                is_password: false,
                rect: None,
            },
        ];
        shift_elements_to_viewport(&mut elements, Some((-1920, 0)));
        assert_eq!(
            elements[0].rect,
            Some(ElementRect::new(20, 100, 80, 30))
        );
        assert_eq!(elements[1].rect, None);
        // Primary monitor origin (0,0) / None leaves coordinates untouched.
        shift_elements_to_viewport(&mut elements, Some((0, 0)));
        assert_eq!(
            elements[0].rect,
            Some(ElementRect::new(20, 100, 80, 30))
        );
        shift_elements_to_viewport(&mut elements, None);
        assert_eq!(
            elements[0].rect,
            Some(ElementRect::new(20, 100, 80, 30))
        );
    }

    #[tokio::test]
    async fn dry_run_logs_without_executing() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, None, &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::Commands {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    commands: vec![CommandLine {
                        id: "c1".into(),
                        line: "click 10 20".into(),
                    }],
                },
            )
            .await;
            match recv_client(&mut ws).await {
                ClientToBrain::CommandResult {
                    session,
                    task_id,
                    cmd_id,
                    ok,
                    outcome,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(task_id, "t1");
                    assert_eq!(cmd_id, "c1");
                    assert!(ok);
                    assert_eq!(outcome, "[dry-run] click 10 20");
                }
                other => panic!("expected CommandResult, got {other:?}"),
            }
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Dry run".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "klikni",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");

        assert_eq!(outcome.status, TaskStatus::Done);
        assert!(executor.executed.is_empty());
        assert!(presenter.has_log("info", "[dry-run] click 10 20"));
        assert!(presenter.has_log("info", "Připojeno k mozku pilot-brain/test (neuvedeno)"));
        assert!(!presenter.has_log("info", "Služby, které uvidí data"));
        // Structured debug trace hooks fire along the user-visible path.
        let categories = presenter.trace_categories();
        for expected in [
            "client_connected",
            "user_text",
            "ui_elements",
            "planner_commands",
            "command_result",
            "task_update",
        ] {
            assert!(
                categories.iter().any(|category| category == expected),
                "missing trace category {expected} in {categories:?}"
            );
        }
        assert!(presenter.has_trace("user_text", "klikni"));
        assert!(presenter.has_trace("command_result", "\"ok\":true"));
        assert!(presenter.has_trace("command_result", "click 10 20"));

        mock.finish().await;
    }

    #[tokio::test]
    async fn denied_confirmation_sends_false_and_finishes() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::ConfirmationRequest {
                    session: "s1".into(),
                    confirm_id: "q1".into(),
                    summary: "Smazat soubor?".into(),
                    risk: RiskLevel::High,
                    expires_in_ms: 30_000,
                },
            )
            .await;
            match recv_client(&mut ws).await {
                ClientToBrain::ConfirmationReply {
                    session,
                    confirm_id,
                    approved,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(confirm_id, "q1");
                    assert!(!approved, "DenyConfirmer must reply false");
                }
                other => panic!("expected ConfirmationReply, got {other:?}"),
            }
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Zrušeno uživatelem".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "smaž to",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");

        assert_eq!(outcome.status, TaskStatus::Done);
        assert_eq!(outcome.summary, "Zrušeno uživatelem");
        assert!(presenter.has_log("info", "Zamítnuto: Smazat soubor?"));
        assert!(executor.executed.is_empty());

        mock.finish().await;
    }

    #[tokio::test]
    async fn approved_confirmation_sends_true() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::ConfirmationRequest {
                    session: "s1".into(),
                    confirm_id: "q2".into(),
                    summary: "Odeslat formulář?".into(),
                    risk: RiskLevel::Medium,
                    expires_in_ms: 30_000,
                },
            )
            .await;
            match recv_client(&mut ws).await {
                ClientToBrain::ConfirmationReply {
                    session,
                    confirm_id,
                    approved,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(confirm_id, "q2");
                    assert!(approved, "ApproveConfirmer must reply true");
                }
                other => panic!("expected ConfirmationReply, got {other:?}"),
            }
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Odesláno".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "odešli to",
            &mut executor,
            &mut presenter,
            &ApproveConfirmer,
        )
        .await
        .expect("run_text failed");

        assert_eq!(outcome.status, TaskStatus::Done);
        assert_eq!(outcome.summary, "Odesláno");
        assert!(presenter.has_log("info", "Potvrzeno: Odeslat formulář?"));

        mock.finish().await;
    }

    #[tokio::test]
    async fn brain_error_returns_brain_error() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::Error {
                    session: "s1".into(),
                    code: "missing_key".into(),
                    message: "Chybí API klíč".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let err = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect_err("expected brain error");

        match err {
            ClientError::Brain { code, message } => {
                assert_eq!(code, "missing_key");
                assert_eq!(message, "Chybí API klíč");
            }
            other => panic!("expected Brain error, got {other:?}"),
        }

        mock.finish().await;
    }

    #[tokio::test]
    async fn invalid_and_failing_commands_are_logged_not_fatal() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::Commands {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    commands: vec![
                        CommandLine {
                            id: "c1".into(),
                            line: "fly 1 2".into(),
                        },
                        CommandLine {
                            id: "c2".into(),
                            line: "click 10 20".into(),
                        },
                    ],
                },
            )
            .await;
            match recv_client(&mut ws).await {
                ClientToBrain::CommandResult {
                    cmd_id,
                    ok,
                    outcome,
                    ..
                } => {
                    assert_eq!(cmd_id, "c1");
                    assert!(!ok);
                    assert!(
                        outcome.contains("neplatný příkaz") && outcome.contains("fly 1 2"),
                        "{outcome}"
                    );
                }
                other => panic!("expected CommandResult for parse error, got {other:?}"),
            }
            match recv_client(&mut ws).await {
                ClientToBrain::CommandResult {
                    cmd_id,
                    ok,
                    outcome,
                    ..
                } => {
                    assert_eq!(cmd_id, "c2");
                    assert!(!ok);
                    assert!(
                        outcome.contains("Guide"),
                        "executor error must be reported: {outcome}"
                    );
                }
                other => panic!("expected CommandResult for executor error, got {other:?}"),
            }
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Doběhlo".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Guide);
        let mut executor = FakeExecutor::new(Mode::Guide);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "zkus to",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("command errors must not abort the task");

        assert_eq!(outcome.status, TaskStatus::Done);
        assert!(presenter.has_log("error", "neplatný příkaz fly 1 2"));
        assert!(presenter.has_log("error", "click 10 20:"));
        assert!(executor.executed.is_empty());

        mock.finish().await;
    }

    #[tokio::test]
    async fn protocol_version_mismatch_is_rejected() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_brain(
                &mut ws,
                BrainToClient::SessionCreated(SessionCreated {
                    session: "s1".into(),
                    protocol: PROTOCOL_VERSION + 1,
                    brain: "pilot-brain/test".into(),
                    provider: None,
                    hosted_services: vec![],
                }),
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let err = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect_err("expected protocol error");

        assert!(matches!(err, ClientError::Protocol(_)));

        mock.finish().await;
    }

    #[tokio::test]
    async fn unexpected_handshake_message_is_protocol_error() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_brain(
                &mut ws,
                BrainToClient::Speech {
                    session: "s1".into(),
                    text: "Ahoj".into(),
                    kind: SpeechKind::Reply,
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let err = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect_err("expected protocol error");

        assert!(matches!(err, ClientError::Protocol(_)));

        mock.finish().await;
    }

    #[tokio::test]
    async fn closed_stream_before_done_is_transport_error() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            ws.close(None).await.ok();
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let err = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect_err("expected transport error");

        match err {
            ClientError::Transport(message) => {
                assert!(message.contains("před dokončením úkolu"));
            }
            other => panic!("expected Transport error, got {other:?}"),
        }

        mock.finish().await;
    }

    #[tokio::test]
    async fn timeout_sends_stop_and_returns_timeout() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            match recv_client(&mut ws).await {
                ClientToBrain::Stop { session } => assert_eq!(session, "s1"),
                other => panic!("expected Stop on timeout, got {other:?}"),
            }
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        cfg.run_timeout = Duration::from_millis(200);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let err = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect_err("expected timeout");

        match err {
            ClientError::Timeout(duration) => assert_eq!(duration, Duration::from_millis(200)),
            other => panic!("expected Timeout error, got {other:?}"),
        }

        mock.finish().await;
    }

    #[tokio::test]
    async fn cancelled_task_update_returns_cancelled_outcome() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Cancelled,
                    summary: "Zastaveno".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect("cancelled is a normal outcome");

        assert_eq!(
            outcome,
            TaskOutcome {
                task_id: "t1".into(),
                status: TaskStatus::Cancelled,
                summary: "Zastaveno".into(),
            }
        );

        mock.finish().await;
    }

    #[tokio::test]
    async fn ping_is_answered_with_pong_and_session_continues() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            ws.send(Message::Ping(b"ping".to_vec().into()))
                .await
                .unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("timed out waiting for Pong")
                .expect("client closed")
                .expect("ws error");
            match reply {
                Message::Pong(payload) => assert_eq!(payload.as_ref(), b"ping"),
                other => panic!("expected Pong, got {other:?}"),
            }
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect("run_text failed");

        assert_eq!(outcome.status, TaskStatus::Done);

        mock.finish().await;
    }

    #[tokio::test]
    async fn autonomy_settings_are_sent_in_session_create() {
        use pilot_protocol::AutonomySettings;

        let expected = AutonomySettings {
            level: 4,
            allow_passwords: true,
            allow_payments: true,
            allow_terminal: true,
            allow_send_without_confirm: true,
        };
        let expected_in_mock = expected.clone();
        let mock = MockBrain::start(move |mut ws| async move {
            match recv_client(&mut ws).await {
                ClientToBrain::SessionCreate(create) => {
                    assert_eq!(create.autonomy, Some(expected_in_mock));
                }
                other => panic!("expected SessionCreate, got {other:?}"),
            }
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        assert!(cfg.autonomy.is_none());
        cfg.autonomy = Some(expected);
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "klikni",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");
        assert_eq!(outcome.status, TaskStatus::Done);

        mock.finish().await;
    }

    #[tokio::test]
    async fn followups_are_forwarded_while_task_is_running() {
        use pilot_protocol::FrameImage;
        let frame = FrameImage {
            monitor: 1,
            monitors: 1,
            width: 64,
            height: 32,
            mime: "image/jpeg".into(),
            data_base64: "AAAA".into(),
            crop: None,
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let mock = MockBrain::start(move |mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(recv_client(&mut ws).await, ClientToBrain::Frames { .. }));
            assert!(matches!(recv_client(&mut ws).await, ClientToBrain::Elements { .. }));
            assert!(matches!(recv_client(&mut ws).await, ClientToBrain::UserText { .. }));
            send_brain(
                &mut ws,
                BrainToClient::Commands {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    commands: vec![CommandLine {
                        id: "c1".into(),
                        line: "click 10 20".into(),
                    }],
                },
            )
            .await;
            tx.send("vlastne klikni jinam".to_string()).unwrap();
            assert!(matches!(recv_client(&mut ws).await, ClientToBrain::CommandResult { .. }));
            match recv_client(&mut ws).await {
                ClientToBrain::UserFollowUp { session, text } => {
                    assert_eq!(session, "s1");
                    assert_eq!(text, "vlastne klikni jinam");
                }
                other => panic!("expected UserFollowUp, got {other:?}"),
            }
            assert!(matches!(recv_client(&mut ws).await, ClientToBrain::Frames { .. }));
            assert!(matches!(recv_client(&mut ws).await, ClientToBrain::Elements { .. }));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        cfg.test_frames = Some(vec![frame]);
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();
        let mut session = ClientSession::connect(&cfg, &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect("connect");
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            session.run_text_with_followups(
                "klikni",
                &cfg,
                &mut executor,
                &mut presenter,
                &DenyConfirmer,
                Some(&mut rx),
            ),
        )
        .await
        .expect("run_text_with_followups timed out")
        .expect("run_text_with_followups failed");
        assert_eq!(outcome.status, TaskStatus::Done);
        assert!(presenter.has_trace("user_followup", "vlastne klikni jinam"));
        mock.finish().await;
    }

    #[test]
    fn run_text_future_is_send() {
        fn assert_send<T: Send>(_: T) {}

        let cfg = ClientConfig::new("ws://127.0.0.1:1/v1/session", Platform::Linux, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();
        let confirmer = DenyConfirmer;
        let future = run_text(&cfg, "ahoj", &mut executor, &mut presenter, &confirmer);
        assert_send(future);
    }

    #[tokio::test]
    async fn test_frames_are_sent_before_elements_and_user_text() {
        let frame = FrameImage {
            monitor: 1,
            monitors: 2,
            width: 64,
            height: 32,
            mime: "image/jpeg".into(),
            data_base64: "AAAA".into(),
            crop: None,
        };
        let expected = frame.clone();

        let mock = MockBrain::start(move |mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;

            match recv_client(&mut ws).await {
                ClientToBrain::Frames { session, frames } => {
                    assert_eq!(session, "s1");
                    assert_eq!(frames, vec![expected]);
                }
                other => panic!("expected Frames before Elements, got {other:?}"),
            }
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Vidím".into(),
                },
            )
            .await;
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        assert!(!cfg.capture_screens);
        cfg.test_frames = Some(vec![frame]);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "co vidíš?",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");

        assert_eq!(outcome.status, TaskStatus::Done);
        assert_eq!(outcome.summary, "Vidím");
        // Test frames are pre-built; they must not log a real capture.
        assert!(!presenter.has_log("info", "Snímek obrazovky:"));

        mock.finish().await;
    }

    #[tokio::test]
    async fn secure_focus_flag_is_sent_with_elements() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            match recv_client(&mut ws).await {
                ClientToBrain::Elements {
                    session,
                    elements,
                    secure_focus,
                } => {
                    assert_eq!(session, "s1");
                    assert!(elements.is_empty());
                    assert!(secure_focus, "executor secure_focus must reach the brain");
                }
                other => panic!("expected Elements, got {other:?}"),
            }
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        let mut executor = FakeExecutor::new(Mode::Drive).with_secure_focus(true);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "tajne",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");
        assert_eq!(outcome.status, TaskStatus::Done);
        mock.finish().await;
    }

    #[tokio::test]
    async fn failed_task_update_returns_task_failed() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Failed,
                    summary: "Plán neprošel".into(),
                },
            )
            .await;
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::DryRun);
        let mut executor = FakeExecutor::new(Mode::DryRun);
        let mut presenter = Recorder::default();

        let err = run_with_limit(&cfg, "ahoj", &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect_err("expected task failure");

        match err {
            ClientError::TaskFailed(summary) => assert_eq!(summary, "Plán neprošel"),
            other => panic!("expected TaskFailed, got {other:?}"),
        }

        mock.finish().await;
    }

    fn test_frame(data: &str) -> FrameImage {
        FrameImage {
            monitor: 1,
            monitors: 2,
            width: 64,
            height: 32,
            mime: "image/jpeg".into(),
            data_base64: data.into(),
            crop: None,
        }
    }

    #[tokio::test]
    async fn client_session_runs_two_tasks_on_one_connection_and_session() {
        let frame = test_frame("AAAA");
        let mock_frame = frame.clone();
        let mock = MockBrain::start(move |mut ws| async move {
            match recv_client(&mut ws).await {
                ClientToBrain::SessionCreate(_) => {}
                other => panic!("expected SessionCreate, got {other:?}"),
            }
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;

            for (index, (expected_text, summary)) in
                [("prvni", "Jedna"), ("druhy", "Dva")].into_iter().enumerate()
            {
                match recv_client(&mut ws).await {
                    ClientToBrain::Frames { session, frames } => {
                        assert_eq!(session, "s1");
                        assert_eq!(frames, vec![mock_frame.clone()]);
                    }
                    other => panic!("expected Frames on task {index}, got {other:?}"),
                }
                match recv_client(&mut ws).await {
                    ClientToBrain::Elements { session, .. } => assert_eq!(session, "s1"),
                    other => panic!("expected Elements on task {index}, got {other:?}"),
                }
                match recv_client(&mut ws).await {
                    ClientToBrain::UserText {
                        session,
                        text,
                        active_app,
                        app_notes,
                        autonomy,
                    } => {
                        assert_eq!(session, "s1");
                        assert_eq!(text, expected_text);
                        assert!(active_app.is_none());
                        assert!(app_notes.is_empty());
                        assert!(autonomy.is_none());
                    }
                    other => panic!("expected UserText on task {index}, got {other:?}"),
                }
                send_brain(
                    &mut ws,
                    BrainToClient::TaskUpdate {
                        session: "s1".into(),
                        task_id: format!("t{}", index + 1),
                        status: TaskStatus::Done,
                        summary: summary.into(),
                    },
                )
                .await;
            }
            // If the client opened a new connection or sent another
            // session_create, the mock script would not complete cleanly.
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        cfg.test_frames = Some(vec![frame]);
        let mut executor =
            FakeExecutor::new(Mode::Drive).with_elements(vec![ElementInfo::new(1, "Save")]);
        let mut presenter = Recorder::default();

        let mut session = ClientSession::connect(&cfg, &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect("connect failed");
        assert_eq!(session.session_id(), "s1");

        let first = tokio::time::timeout(
            Duration::from_secs(5),
            session.run_text("prvni", &cfg, &mut executor, &mut presenter, &DenyConfirmer),
        )
        .await
        .expect("first run_text timed out")
        .expect("first run_text failed");
        assert_eq!(
            first,
            TaskOutcome {
                task_id: "t1".into(),
                status: TaskStatus::Done,
                summary: "Jedna".into(),
            }
        );

        let second = tokio::time::timeout(
            Duration::from_secs(5),
            session.run_text("druhy", &cfg, &mut executor, &mut presenter, &DenyConfirmer),
        )
        .await
        .expect("second run_text timed out")
        .expect("second run_text failed");
        assert_eq!(
            second,
            TaskOutcome {
                task_id: "t2".into(),
                status: TaskStatus::Done,
                summary: "Dva".into(),
            }
        );

        assert_eq!(
            presenter.log_count("info", "Připojeno k mozku"),
            1,
            "handshake logs must be emitted once per session"
        );
        assert_eq!(presenter.log_count("info", "Služby, které uvidí data"), 0);

        drop(session);
        mock.finish().await;
    }

    #[tokio::test]
    async fn commands_report_results_then_fresh_frames_and_elements() {
        let frame = test_frame("AAAA");
        let mock_frame = frame.clone();
        let mock = MockBrain::start(move |mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;

            match recv_client(&mut ws).await {
                ClientToBrain::Frames { frames, .. } => {
                    assert_eq!(frames, vec![mock_frame.clone()])
                }
                other => panic!("expected initial Frames, got {other:?}"),
            }
            match recv_client(&mut ws).await {
                ClientToBrain::Elements {
                    session,
                    elements,
                    secure_focus,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(elements.len(), 1);
                    assert_eq!(elements[0].name, "Save");
                    assert!(!secure_focus);
                }
                other => panic!("expected initial Elements, got {other:?}"),
            }
            match recv_client(&mut ws).await {
                ClientToBrain::UserText { text, .. } => assert_eq!(text, "udelej to"),
                other => panic!("expected UserText, got {other:?}"),
            }

            send_brain(
                &mut ws,
                BrainToClient::Commands {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    commands: vec![
                        CommandLine {
                            id: "c1".into(),
                            line: "click 10 20".into(),
                        },
                        CommandLine {
                            id: "c2".into(),
                            line: "fly 1 2".into(),
                        },
                    ],
                },
            )
            .await;

            // 1) CommandResults first, in batch order.
            match recv_client(&mut ws).await {
                ClientToBrain::CommandResult {
                    session,
                    task_id,
                    cmd_id,
                    ok,
                    outcome,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(task_id, "t1");
                    assert_eq!(cmd_id, "c1");
                    assert!(ok);
                    assert_eq!(outcome, "[fake] click 10 20");
                }
                other => panic!("expected CommandResult c1, got {other:?}"),
            }
            match recv_client(&mut ws).await {
                ClientToBrain::CommandResult {
                    session,
                    task_id,
                    cmd_id,
                    ok,
                    outcome,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(task_id, "t1");
                    assert_eq!(cmd_id, "c2");
                    assert!(!ok);
                    assert!(
                        outcome.contains("neplatný příkaz") && outcome.contains("fly 1 2"),
                        "{outcome}"
                    );
                }
                other => panic!("expected CommandResult c2, got {other:?}"),
            }

            // 2) Fresh frames and elements after the batch.
            match recv_client(&mut ws).await {
                ClientToBrain::Frames { session, frames } => {
                    assert_eq!(session, "s1");
                    assert_eq!(frames, vec![mock_frame.clone()]);
                }
                other => panic!("expected fresh Frames after batch, got {other:?}"),
            }
            match recv_client(&mut ws).await {
                ClientToBrain::Elements {
                    session,
                    elements,
                    secure_focus,
                } => {
                    assert_eq!(session, "s1");
                    assert_eq!(elements.len(), 1);
                    assert_eq!(elements[0].name, "Save");
                    assert!(!secure_focus);
                }
                other => panic!("expected fresh Elements after batch, got {other:?}"),
            }

            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        cfg.test_frames = Some(vec![frame]);
        let mut executor =
            FakeExecutor::new(Mode::Drive).with_elements(vec![ElementInfo::new(1, "Save")]);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "udelej to",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");
        assert_eq!(outcome.status, TaskStatus::Done);
        assert_eq!(executor.executed, vec!["click 10 20".to_string()]);
        assert!(presenter.has_log("error", "neplatný příkaz fly 1 2"));

        mock.finish().await;
    }

    #[tokio::test]
    async fn client_config_app_notes_and_active_app_reach_session_create() {
        let notes = vec![AppNoteEntry {
            app: "Notepad".into(),
            note: "Ulož přes Ctrl+S".into(),
        }];
        let notes_in_mock = notes.clone();
        let mock = MockBrain::start(move |mut ws| async move {
            match recv_client(&mut ws).await {
                ClientToBrain::SessionCreate(create) => {
                    assert_eq!(create.app_notes, notes_in_mock);
                    assert_eq!(create.active_app.as_deref(), Some("notepad"));
                }
                other => panic!("expected SessionCreate, got {other:?}"),
            }
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::Elements { .. }
            ));
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::UserText { .. }
            ));
            send_brain(
                &mut ws,
                BrainToClient::TaskUpdate {
                    session: "s1".into(),
                    task_id: "t1".into(),
                    status: TaskStatus::Done,
                    summary: "Hotovo".into(),
                },
            )
            .await;
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        assert!(cfg.app_notes.is_empty());
        assert!(cfg.active_app.is_none());
        cfg.app_notes = notes;
        cfg.active_app = Some("notepad".into());
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();

        let outcome = run_with_limit(
            &cfg,
            "uloz to",
            &mut executor,
            &mut presenter,
            &DenyConfirmer,
        )
        .await
        .expect("run_text failed");
        assert_eq!(outcome.status, TaskStatus::Done);
        mock.finish().await;
    }

    #[tokio::test]
    async fn dropping_client_session_closes_the_socket() {
        let mock = MockBrain::start(|mut ws| async move {
            assert!(matches!(
                recv_client(&mut ws).await,
                ClientToBrain::SessionCreate(_)
            ));
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;
            loop {
                match tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
                    Ok(None) => break,
                    Ok(Some(Ok(Message::Close(_)))) => break,
                    Ok(Some(Err(_))) => break,
                    Ok(Some(Ok(_))) => continue,
                    Err(_) => panic!("socket stayed open after dropping ClientSession"),
                }
            }
        })
        .await;

        let cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();
        let session = ClientSession::connect(&cfg, &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect("connect failed");
        drop(session);

        mock.finish().await;
    }

    #[tokio::test]
    async fn user_text_carries_current_app_notes_and_autonomy_per_task() {
        let notepad_notes = vec![AppNoteEntry {
            app: "notepad".into(),
            note: "Neposílat e-maily".into(),
        }];
        let chrome_notes = vec![AppNoteEntry {
            app: "chrome".into(),
            note: "Používej záložky".into(),
        }];
        let level2 = pilot_protocol::AutonomySettings {
            level: 2,
            ..pilot_protocol::AutonomySettings::default()
        };
        let level4 = pilot_protocol::AutonomySettings {
            level: 4,
            ..pilot_protocol::AutonomySettings::default()
        };
        let notepad_notes_mock = notepad_notes.clone();
        let chrome_notes_mock = chrome_notes.clone();
        let level2_mock = level2.clone();
        let level4_mock = level4.clone();

        let mock = MockBrain::start(move |mut ws| async move {
            match recv_client(&mut ws).await {
                ClientToBrain::SessionCreate(create) => {
                    assert_eq!(create.active_app.as_deref(), Some("notepad"));
                    assert_eq!(create.app_notes, notepad_notes_mock);
                    assert_eq!(create.autonomy, Some(level2_mock.clone()));
                }
                other => panic!("expected SessionCreate, got {other:?}"),
            }
            send_session_created(&mut ws, Some("fake:demo"), &[]).await;

            for (index, expected_text) in ["prvni", "druhy"].into_iter().enumerate() {
                assert!(matches!(
                    recv_client(&mut ws).await,
                    ClientToBrain::Elements { .. }
                ));
                match recv_client(&mut ws).await {
                    ClientToBrain::UserText {
                        session,
                        text,
                        active_app,
                        app_notes,
                        autonomy,
                    } => {
                        assert_eq!(session, "s1");
                        assert_eq!(text, expected_text);
                        if index == 0 {
                            assert_eq!(active_app.as_deref(), Some("notepad"));
                            assert_eq!(app_notes, notepad_notes_mock);
                            assert_eq!(autonomy, Some(level2_mock.clone()));
                        } else {
                            assert_eq!(active_app.as_deref(), Some("chrome"));
                            assert_eq!(app_notes, chrome_notes_mock);
                            assert_eq!(autonomy, Some(level4_mock.clone()));
                        }
                    }
                    other => panic!("expected UserText on task {index}, got {other:?}"),
                }
                send_brain(
                    &mut ws,
                    BrainToClient::TaskUpdate {
                        session: "s1".into(),
                        task_id: format!("t{}", index + 1),
                        status: TaskStatus::Done,
                        summary: "Hotovo".into(),
                    },
                )
                .await;
            }
        })
        .await;

        let mut cfg = ClientConfig::new(&mock.url, Platform::Windows, Mode::Drive);
        cfg.active_app = Some("notepad".into());
        cfg.app_notes = notepad_notes;
        cfg.autonomy = Some(level2);
        let mut executor = FakeExecutor::new(Mode::Drive);
        let mut presenter = Recorder::default();

        let mut session = ClientSession::connect(&cfg, &mut executor, &mut presenter, &DenyConfirmer)
            .await
            .expect("connect failed");
        let first = tokio::time::timeout(
            Duration::from_secs(5),
            session.run_text("prvni", &cfg, &mut executor, &mut presenter, &DenyConfirmer),
        )
        .await
        .expect("first run_text timed out")
        .expect("first run_text failed");
        assert_eq!(first.status, TaskStatus::Done);

        // The user switches app, edits notes and changes autonomy while the
        // client keeps the same persistent WebSocket session.
        cfg.active_app = Some("chrome".into());
        cfg.app_notes = chrome_notes;
        cfg.autonomy = Some(level4);

        let second = tokio::time::timeout(
            Duration::from_secs(5),
            session.run_text("druhy", &cfg, &mut executor, &mut presenter, &DenyConfirmer),
        )
        .await
        .expect("second run_text timed out")
        .expect("second run_text failed");
        assert_eq!(second.status, TaskStatus::Done);

        drop(session);
        mock.finish().await;
    }
}
