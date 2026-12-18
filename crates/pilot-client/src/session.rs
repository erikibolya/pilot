//! WebSocket session runner for the Pilot client.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pilot_lines::parse_line;
use pilot_protocol::{
    BrainToClient, ClientToBrain, FrameImage, SessionCreate, TaskStatus, PROTOCOL_VERSION,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::{ClientConfig, ClientError, Confirmer, Executor, Presenter, TaskOutcome};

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

/// Connect to the brain, create a session, run one text task and return when
/// the brain reports the task as done, cancelled or failed.
pub async fn run_text(
    cfg: &ClientConfig,
    text: &str,
    executor: &mut dyn Executor,
    presenter: &mut dyn Presenter,
    confirmer: &dyn Confirmer,
) -> Result<TaskOutcome, ClientError> {
    // 1. Connect to the brain WebSocket.
    let (mut socket, _response) =
        match tokio::time::timeout(cfg.run_timeout, connect_async(cfg.brain_url.as_str())).await {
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

    // 3b. Optionally attach screenshot(s) for vision. Test frames take
    // precedence so tests never touch the real desktop.
    let frames = if let Some(frames) = cfg.test_frames.clone() {
        Some(frames)
    } else if cfg.capture_screens {
        match pilot_capture::capture_primary_jpeg(70) {
            Ok(capture) => {
                use base64::Engine as _;
                presenter.log(
                    "info",
                    &format!("Snímek obrazovky: {}x{}", capture.width, capture.height),
                );
                let data_base64 = base64::engine::general_purpose::STANDARD.encode(&capture.jpeg);
                Some(vec![FrameImage {
                    monitor: capture.monitor,
                    monitors: capture.monitors,
                    width: capture.width,
                    height: capture.height,
                    mime: "image/jpeg".to_string(),
                    data_base64,
                }])
            }
            Err(error) => {
                presenter.log(
                    "warn",
                    &format!("Snímek obrazovky se nepodařilo zachytit: {error}"),
                );
                None
            }
        }
    } else {
        None
    };
    if let Some(frames) = frames {
        send_msg(
            &mut socket,
            &ClientToBrain::Frames {
                session: session.clone(),
                frames,
            },
        )
        .await?;
    }

    // 4. Always send the (possibly empty) element table and secure-focus flag,
    // then the user text.
    let elements = executor.snapshot_elements();
    let secure_focus = executor.secure_focus();
    send_msg(
        &mut socket,
        &ClientToBrain::Elements {
            session: session.clone(),
            elements,
            secure_focus,
        },
    )
    .await?;
    send_msg(
        &mut socket,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: text.to_string(),
        },
    )
    .await?;

    // 5. Process brain messages until a terminal TaskUpdate or error.
    loop {
        let msg = match recv_msg(&mut socket, cfg.run_timeout).await {
            Ok(Some(msg)) => msg,
            Ok(None) => {
                return Err(ClientError::Transport(
                    "spojení s mozkem se uzavřelo před dokončením úkolu".into(),
                ))
            }
            Err(ClientError::Timeout(_)) => {
                let stop = ClientToBrain::Stop {
                    session: session.clone(),
                };
                let _ =
                    tokio::time::timeout(Duration::from_millis(250), send_msg(&mut socket, &stop))
                        .await;
                return Err(ClientError::Timeout(cfg.run_timeout));
            }
            Err(err) => return Err(err),
        };

        match msg {
            BrainToClient::Speech { text, kind, .. } => presenter.speech(&text, kind),
            BrainToClient::Commands { commands, .. } => {
                for line in commands {
                    match parse_line(&line.line) {
                        Ok(command) => match executor.execute(&command, &line.line) {
                            Ok(outcome) => presenter.log("info", &outcome),
                            Err(err) => {
                                presenter.log("error", &format!("{}: {err}", line.line));
                            }
                        },
                        Err(err) => {
                            presenter
                                .log("error", &format!("neplatný příkaz {}: {err}", line.line));
                        }
                    }
                }
            }
            BrainToClient::ConfirmationRequest {
                confirm_id,
                summary,
                risk,
                ..
            } => {
                let approved = confirmer.confirm_async(&summary, risk).await;
                send_msg(
                    &mut socket,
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
            } => match status {
                TaskStatus::Done | TaskStatus::Cancelled => {
                    return Ok(TaskOutcome {
                        task_id,
                        status,
                        summary,
                    });
                }
                TaskStatus::Failed => return Err(ClientError::TaskFailed(summary)),
                TaskStatus::Running => presenter.state("running"),
                TaskStatus::WaitingConfirmation => presenter.state("waiting_confirmation"),
            },
            BrainToClient::State { state, .. } => presenter.state(&state),
            BrainToClient::Log { level, message, .. } => presenter.log(&level, &message),
            BrainToClient::Error { code, message, .. } => {
                return Err(ClientError::Brain { code, message })
            }
            BrainToClient::SessionCreated(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::sync::{Arc, Mutex};

    use pilot_protocol::{
        CommandLine, ElementInfo, Mode, Platform, RiskLevel, SessionCreated, SpeechKind,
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
    }

    impl Recorder {
        fn speeches(&self) -> Vec<(String, SpeechKind)> {
            self.speech.lock().unwrap().clone()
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
                ClientToBrain::UserText { session, text } => {
                    assert_eq!(session, "s1");
                    assert_eq!(text, "klikni na Uložit");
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
}
