//! End-to-end WebSocket tests against a real loopback brain server.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pilot_brain::{start_brain, BrainConfig, BrainHandle};
use pilot_protocol::{
    AutonomySettings, BrainToClient, ClientToBrain, ElementInfo, Mode, Platform, RiskLevel,
    SessionCreate, SpeechKind, TaskStatus, PROTOCOL_VERSION,
};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONFIRM_MS: u64 = 5_000;

fn fake_config() -> BrainConfig {
    BrainConfig {
        port: 0,
        provider: "fake:demo".to_string(),
        language: "cs".to_string(),
        confirm_timeout: Duration::from_millis(CONFIRM_MS),
        opencode_url: "http://127.0.0.1:1".to_string(),
        opencode_password_file: std::env::temp_dir().join(format!(
            "pilot-brain-test-missing-opencode-{}.json",
            std::process::id()
        )),
        debug_trace: false,
        knowledge_path: None,
        automations_path: None,
        ..BrainConfig::default()
    }
}

async fn send_client(ws: &mut Ws, message: &ClientToBrain) {
    let text = serde_json::to_string(message).expect("serialize client message");
    ws.send(Message::text(text)).await.expect("send ws frame");
}

async fn recv_msg(ws: &mut Ws) -> BrainToClient {
    loop {
        let frame = timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for brain message")
            .expect("websocket closed unexpectedly")
            .expect("websocket error");
        match frame {
            Message::Text(text) => {
                return serde_json::from_str(text.as_str()).expect("parse BrainToClient");
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(frame) => panic!("brain closed the socket: {frame:?}"),
            other => panic!("unexpected ws frame: {other:?}"),
        }
    }
}

async fn connect_and_create(
    config: BrainConfig,
    mode: Mode,
    language: Option<&str>,
) -> (BrainHandle, Ws, String) {
    connect_and_create_with_autonomy(config, mode, language, None).await
}

async fn connect_and_create_with_autonomy(
    config: BrainConfig,
    mode: Mode,
    language: Option<&str>,
    autonomy: Option<AutonomySettings>,
) -> (BrainHandle, Ws, String) {
    let handle = start_brain(config).await.expect("start brain");
    let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
    send_client(
        &mut ws,
        &ClientToBrain::SessionCreate(SessionCreate {
            protocol: PROTOCOL_VERSION,
            client: "pilot-brain-test/0.1.0".to_string(),
            platform: Platform::Fake,
            mode,
            private_app: None,
            language: language.map(str::to_string),
            autonomy,
            app_notes: Vec::new(),
            active_app: None,
        }),
    )
    .await;
    let created = recv_msg(&mut ws).await;
    let session = match created {
        BrainToClient::SessionCreated(created) => {
            assert_eq!(created.protocol, PROTOCOL_VERSION);
            assert_eq!(created.brain, "pilot-brain/0.1.0");
            assert_eq!(created.provider.as_deref(), Some("fake:demo"));
            assert!(created.hosted_services.is_empty());
            assert!(created.session.starts_with('s'), "{}", created.session);
            created.session
        }
        other => panic!("expected session_created, got {other:?}"),
    };
    (handle, ws, session)
}

#[tokio::test]
async fn fake_plan_sends_speech_commands_and_done() {
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::DryRun, Some("cs")).await;

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: say \"Ahoj\"\nclick 10 20\ndone \"Hotovo\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let mut messages = Vec::new();
    loop {
        let message = recv_msg(&mut ws).await;
        let finished = matches!(
            &message,
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            }
        );
        messages.push(message);
        if finished {
            break;
        }
    }

    // Running update is sent immediately; State and Log messages are noise here.
    let meaningful: Vec<BrainToClient> = messages
        .into_iter()
        .filter(|message| {
            !matches!(
                message,
                BrainToClient::Log { .. }
                    | BrainToClient::State { .. }
                    | BrainToClient::TaskUpdate {
                        status: TaskStatus::Running,
                        ..
                    }
            )
        })
        .collect();
    assert_eq!(meaningful.len(), 4, "{meaningful:?}");

    match &meaningful[0] {
        BrainToClient::Speech {
            session: s,
            text,
            kind,
        } => {
            assert_eq!(s, &session);
            assert_eq!(text, "Ahoj");
            assert_eq!(*kind, SpeechKind::Say);
        }
        other => panic!("expected Speech(Ahoj), got {other:?}"),
    }
    match &meaningful[1] {
        BrainToClient::Commands {
            session: s,
            task_id,
            commands,
        } => {
            assert_eq!(s, &session);
            assert_eq!(task_id, "t1");
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0].id, "c1");
            assert_eq!(commands[0].line, "click 10 20");
        }
        other => panic!("expected Commands(click 10 20), got {other:?}"),
    }
    match &meaningful[2] {
        BrainToClient::Speech {
            session: s,
            text,
            kind,
        } => {
            assert_eq!(s, &session);
            assert_eq!(text, "Hotovo");
            assert_eq!(*kind, SpeechKind::Done);
        }
        other => panic!("expected Speech(Done Hotovo), got {other:?}"),
    }
    match &meaningful[3] {
        BrainToClient::TaskUpdate {
            session: s,
            task_id,
            status,
            summary,
        } => {
            assert_eq!(s, &session);
            assert_eq!(task_id, "t1");
            assert_eq!(*status, TaskStatus::Done);
            assert_eq!(summary, "Hotovo");
        }
        other => panic!("expected TaskUpdate Done, got {other:?}"),
    }

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn confirmation_denied_does_not_dispatch_command() {
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::Background, Some("cs")).await;

    send_client(
        &mut ws,
        &ClientToBrain::Elements {
            session: session.clone(),
            elements: vec![ElementInfo {
                index: 2,
                name: "Send".to_string(),
                role: "Button".to_string(),
                is_password: false,
                rect: None,
            }],
            secure_focus: false,
        },
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: press #2\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let confirm_id = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest {
                session: s,
                confirm_id,
                summary,
                risk,
                expires_in_ms,
            } => {
                assert_eq!(s, session);
                assert!(summary.contains("Send"), "{summary}");
                assert_eq!(risk, RiskLevel::High);
                assert_eq!(expires_in_ms, CONFIRM_MS);
                break confirm_id;
            }
            BrainToClient::Commands { .. } => panic!("command dispatched before confirmation"),
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => panic!("task finished before confirmation"),
            _ => {}
        }
    };
    assert_eq!(confirm_id, "c1");

    // A second instruction while the first task is waiting must be rejected with a warning.
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: say \"Druhý\"\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { level, message, .. }
                if message.contains("Ještě běží předchozí úkol.") =>
            {
                assert_eq!(level, "warn");
                break;
            }
            BrainToClient::Commands { .. } => panic!("unexpected command while confirming"),
            BrainToClient::Speech { .. } => panic!("second instruction must not run"),
            _ => {}
        }
    }

    send_client(
        &mut ws,
        &ClientToBrain::ConfirmationReply {
            session: session.clone(),
            confirm_id,
            approved: false,
        },
    )
    .await;

    let mut saw_commands = false;
    let mut saw_denied_log = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { .. } => saw_commands = true,
            BrainToClient::Log { message, .. } if message.contains("Nepotvrzeno") => {
                saw_denied_log = true;
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                summary,
                ..
            } => {
                assert_eq!(summary, "");
                break;
            }
            _ => {}
        }
    }
    assert!(
        !saw_commands,
        "denied command must never be sent to the client"
    );
    assert!(saw_denied_log, "expected Czech 'Nepotvrzeno' log");

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn confirmation_approved_dispatches_command() {
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::Background, Some("cs")).await;

    send_client(
        &mut ws,
        &ClientToBrain::Elements {
            session: session.clone(),
            elements: vec![ElementInfo {
                index: 2,
                name: "Send".to_string(),
                role: "Button".to_string(),
                is_password: false,
                rect: None,
            }],
            secure_focus: false,
        },
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: press #2\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let confirm_id = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest { confirm_id, .. } => break confirm_id,
            BrainToClient::Commands { .. } => panic!("command dispatched before confirmation"),
            _ => {}
        }
    };

    send_client(
        &mut ws,
        &ClientToBrain::ConfirmationReply {
            session: session.clone(),
            confirm_id: confirm_id.clone(),
            approved: true,
        },
    )
    .await;

    let mut commands_line: Option<String> = None;
    let mut running_after_approval = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { commands, .. } => {
                commands_line = commands.first().map(|command| command.line.clone());
                assert_eq!(commands[0].id, confirm_id);
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Running,
                ..
            } => {
                if commands_line.is_some() {
                    running_after_approval = true;
                }
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert_eq!(commands_line.as_deref(), Some("press #2"));
    assert!(
        running_after_approval,
        "task must return to Running after approval"
    );

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn stop_cancels_task_waiting_for_confirmation() {
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::Background, Some("cs")).await;

    send_client(
        &mut ws,
        &ClientToBrain::Elements {
            session: session.clone(),
            elements: vec![ElementInfo {
                index: 2,
                name: "Send".to_string(),
                role: "Button".to_string(),
                is_password: false,
                rect: None,
            }],
            secure_focus: false,
        },
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: press #2\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest { .. } => break,
            BrainToClient::Commands { .. } => panic!("command dispatched before confirmation"),
            _ => {}
        }
    }

    send_client(
        &mut ws,
        &ClientToBrain::Stop {
            session: session.clone(),
        },
    )
    .await;

    let mut saw_commands = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { .. } => saw_commands = true,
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
            _ => {}
        }
    }
    assert!(!saw_commands, "cancelled task must not dispatch commands");

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn protocol_mismatch_is_rejected_and_socket_closed() {
    let handle = start_brain(fake_config()).await.expect("start brain");
    let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
    send_client(
        &mut ws,
        &ClientToBrain::SessionCreate(SessionCreate {
            protocol: PROTOCOL_VERSION + 99,
            client: "pilot-brain-test/0.1.0".to_string(),
            platform: Platform::Fake,
            mode: Mode::DryRun,
            private_app: None,
            language: None,
            autonomy: None,
            app_notes: Vec::new(),
            active_app: None,
        }),
    )
    .await;
    match recv_msg(&mut ws).await {
        BrainToClient::Error {
            session,
            code,
            message,
        } => {
            assert_eq!(session, "");
            assert_eq!(code, "protocol_mismatch");
            assert!(!message.is_empty());
        }
        other => panic!("expected protocol_mismatch error, got {other:?}"),
    }
    let next = timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out waiting for close");
    match next {
        None => {}
        Some(Ok(Message::Close(_))) => {}
        Some(other) => panic!("expected close frame or end of stream, got {other:?}"),
    }
    drop(ws);
    let mut handle = handle;
    handle.shutdown();
}

#[tokio::test]
async fn health_endpoint_reports_brain_and_provider() {
    let handle = start_brain(fake_config()).await.expect("start brain");
    let health_url = format!("http://{}/health", handle.addr);
    let body: serde_json::Value = reqwest::get(&health_url)
        .await
        .expect("health request")
        .json()
        .await
        .expect("health json");
    assert_eq!(body["ok"], true);
    assert_eq!(body["brain"], "pilot-brain/0.1.0");
    assert_eq!(body["provider"], "fake:demo");
    assert!(
        handle.url().starts_with("ws://127.0.0.1:"),
        "{}",
        handle.url()
    );
    assert!(handle.url().ends_with("/v1/session"));
    let mut handle = handle;
    handle.shutdown();
}

#[tokio::test]
async fn auto_provider_falls_back_to_fake_when_opencode_is_missing() {
    let mut config = fake_config();
    config.provider = "auto".to_string();
    let mut handle = start_brain(config).await.expect("start auto brain");
    assert_eq!(handle.provider, "fake:demo");

    let health_url = format!("http://{}/health", handle.addr);
    let body: serde_json::Value = reqwest::get(&health_url)
        .await
        .expect("health request")
        .json()
        .await
        .expect("health json");
    assert_eq!(body["provider"], "fake:demo");
    handle.shutdown();
}

#[tokio::test]
async fn opencode_provider_reports_hosted_service_and_auth_error_per_turn() {
    let mut config = fake_config();
    config.provider = "opencode:deepseek/deepseek-flash".to_string();
    let handle = start_brain(config).await.expect("start opencode brain");
    assert_eq!(handle.provider, "opencode:deepseek/deepseek-flash");
    let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
    send_client(
        &mut ws,
        &ClientToBrain::SessionCreate(SessionCreate {
            protocol: PROTOCOL_VERSION,
            client: "pilot-brain-test/0.1.0".to_string(),
            platform: Platform::Fake,
            mode: Mode::DryRun,
            private_app: None,
            language: None,
            autonomy: None,
            app_notes: Vec::new(),
            active_app: None,
        }),
    )
    .await;
    let session = match recv_msg(&mut ws).await {
        BrainToClient::SessionCreated(created) => {
            assert_eq!(
                created.provider.as_deref(),
                Some("opencode:deepseek/deepseek-flash")
            );
            assert_eq!(
                created.hosted_services,
                vec!["OpenCode (lokální služba)".to_string()]
            );
            created.session
        }
        other => panic!("expected session_created, got {other:?}"),
    };

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session,
            text: "ahoj".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let mut saw_auth_error = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Error { code, message, .. } => {
                assert_eq!(code, "opencode_auth");
                assert!(message.contains("OpenCode"), "{message}");
                assert!(message.contains("service.json"), "{message}");
                saw_auth_error = true;
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Failed,
                summary,
                ..
            } => {
                assert!(summary.contains("OpenCode"), "{summary}");
                break;
            }
            _ => {}
        }
    }
    assert!(saw_auth_error, "expected opencode_auth error message");

    drop(ws);
    let mut handle = handle;
    handle.shutdown();
}

#[tokio::test]
async fn empty_user_text_and_unknown_session_are_ignored_gracefully() {
    let (mut handle, mut ws, session) = connect_and_create(fake_config(), Mode::DryRun, None).await;

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "   ".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { level, message, .. } => {
                assert_eq!(level, "info");
                assert!(message.contains("Prázdný text"), "{message}");
                break;
            }
            other => panic!("expected empty-text log, got {other:?}"),
        }
    }

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: "s999".to_string(),
            text: "plan: say \"Ne\"\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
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
            other => panic!("expected unknown-session log, got {other:?}"),
        }
    }

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn instant_scroll_command_skips_planner() {
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::DryRun, Some("cs")).await;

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

    let mut command_lines: Vec<String> = Vec::new();
    let mut speech: Vec<(String, SpeechKind)> = Vec::new();
    let done_summary = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Speech { text, kind, .. } => speech.push((text, kind)),
            BrainToClient::Commands { commands, .. } => {
                command_lines.extend(commands.into_iter().map(|command| command.line));
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                summary,
                ..
            } => break summary,
            _ => {}
        }
    };

    // instant_commands("scroll down") -> scroll 960 540 0 -3; the fake:demo
    // default planner would have answered scroll 960 540 0 3 / "Posunuto.".
    assert_eq!(command_lines, vec!["scroll 960 540 0 -3".to_string()]);
    assert_eq!(done_summary, "Hotovo.");
    assert!(
        speech.iter().all(|(_, kind)| *kind != SpeechKind::Say),
        "planner must not produce any say: {speech:?}"
    );
    assert_eq!(
        speech,
        vec![("Hotovo.".to_string(), SpeechKind::Done)],
        "only the synthetic done speech is expected"
    );

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn instant_command_still_asks_for_confirmation() {
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::Drive, Some("cs")).await;

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "press ctrl+w".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let confirm_id = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest {
                confirm_id, risk, ..
            } => {
                assert_eq!(risk, RiskLevel::Medium);
                break confirm_id;
            }
            BrainToClient::Commands { .. } => {
                panic!("instant command dispatched without confirmation")
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => panic!("instant task finished before confirmation"),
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

    let mut saw_commands = false;
    let mut saw_denied_log = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { .. } => saw_commands = true,
            BrainToClient::Log { message, .. } if message.contains("Nepotvrzeno") => {
                saw_denied_log = true;
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                summary,
                ..
            } => {
                assert_eq!(summary, "Hotovo.");
                break;
            }
            _ => {}
        }
    }
    assert!(
        !saw_commands,
        "denied instant command must not be dispatched"
    );
    assert!(saw_denied_log);

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn sequential_turns_get_incrementing_task_ids() {
    let (mut handle, mut ws, session) = connect_and_create(fake_config(), Mode::DryRun, None).await;

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: say \"První\"\ndone \"Jedna\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    loop {
        if let BrainToClient::TaskUpdate {
            status: TaskStatus::Done,
            task_id,
            summary,
            ..
        } = recv_msg(&mut ws).await
        {
            assert_eq!(task_id, "t1");
            assert_eq!(summary, "Jedna");
            break;
        }
    }

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: say \"Druhý\"\ndone \"Dva\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    let mut speech: Option<String> = None;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Speech { text, .. } if text == "Druhý" => speech = Some(text),
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                task_id,
                summary,
                ..
            } => {
                assert_eq!(task_id, "t2");
                assert_eq!(summary, "Dva");
                break;
            }
            BrainToClient::Log { message, .. } if message.contains("Ještě běží") => {
                panic!("previous task should be finished before the second instruction");
            }
            _ => {}
        }
    }
    assert_eq!(speech.as_deref(), Some("Druhý"));

    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn task_control_commands_update_store_without_dispatching() {
    let (mut handle, mut ws, session) = connect_and_create(fake_config(), Mode::DryRun, None).await;

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: task add \"koupit mléko\"\ntask done 1\nnote \"bez soli\"\nsay \"Uloženo\"\ndone \"Hotovo\""
                .to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let mut logs = Vec::new();
    let mut commands_seen = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { message, .. } => logs.push(message),
            BrainToClient::Commands { .. } => commands_seen = true,
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                summary,
                ..
            } => {
                assert_eq!(summary, "Hotovo");
                break;
            }
            _ => {}
        }
    }
    assert!(
        !commands_seen,
        "task control lines must not reach the client"
    );
    assert!(
        logs.iter()
            .any(|log| log.contains("Přidán úkol #1") && log.contains("koupit mléko")),
        "{logs:?}"
    );
    assert!(
        logs.iter().any(|log| log.contains("Úkol #1 je hotový")),
        "{logs:?}"
    );
    assert!(
        logs.iter().any(|log| log.contains("Poznámka: bez soli")),
        "{logs:?}"
    );

    drop(ws);
    handle.shutdown();
}

async fn send_elements_and_text(ws: &mut Ws, session: &str, elements: Vec<ElementInfo>, text: &str) {
    send_client(
        ws,
        &ClientToBrain::Elements {
            session: session.to_string(),
            elements,
            secure_focus: false,
        },
    )
    .await;
    send_client(
        ws,
        &ClientToBrain::UserText {
            session: session.to_string(),
            text: text.to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
}

#[tokio::test]
async fn session_autonomy_changes_gate_behavior_for_same_script() {
    let elements = vec![ElementInfo {
        index: 2,
        name: "Send".to_string(),
        role: "Button".to_string(),
        is_password: false,
        rect: None,
    }];
    let script = "plan: press #2\ndone \"\"";

    // Level 2 (same as the default): the Send button asks for confirmation.
    let (mut handle, mut ws, session) = connect_and_create_with_autonomy(
        fake_config(),
        Mode::Background,
        Some("cs"),
        Some(AutonomySettings {
            level: 2,
            ..AutonomySettings::default()
        }),
    )
    .await;
    send_elements_and_text(&mut ws, &session, elements.clone(), script).await;
    let confirm_id = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest {
                confirm_id,
                summary,
                risk,
                ..
            } => {
                assert!(summary.contains("Send"), "{summary}");
                assert_eq!(risk, RiskLevel::High);
                break confirm_id;
            }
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
    drop(ws);
    handle.shutdown();

    // Level 4: the same script dispatches the Send button directly.
    let (mut handle, mut ws, session) = connect_and_create_with_autonomy(
        fake_config(),
        Mode::Background,
        Some("cs"),
        Some(AutonomySettings {
            level: 4,
            ..AutonomySettings::default()
        }),
    )
    .await;
    send_elements_and_text(&mut ws, &session, elements, script).await;
    let mut dispatched = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { commands, .. } => {
                assert_eq!(commands.len(), 1);
                assert_eq!(commands[0].line, "press #2");
                dispatched = true;
            }
            BrainToClient::ConfirmationRequest { .. } => {
                panic!("level 4 must not confirm sending")
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(dispatched, "level 4 must dispatch press #2");
    drop(ws);
    handle.shutdown();

    // Level 1: even an ordinary click is escalated to confirm_all.
    let (mut handle, mut ws, session) = connect_and_create_with_autonomy(
        fake_config(),
        Mode::Drive,
        Some("cs"),
        Some(AutonomySettings {
            level: 1,
            ..AutonomySettings::default()
        }),
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: click 10 20\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    let confirm_id = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest {
                confirm_id,
                summary,
                ..
            } => {
                assert!(
                    summary.starts_with("Povolit akci? kliknout na 10, 20"),
                    "{summary}"
                );
                break confirm_id;
            }
            BrainToClient::Commands { .. } => panic!("level 1 must confirm ordinary click"),
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => panic!("level 1 task finished before confirmation"),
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
            BrainToClient::Commands { .. } => panic!("denied click must not dispatch"),
            _ => {}
        }
    }
    drop(ws);
    handle.shutdown();

    // Level 0: acting commands are denied with the autonomy_prepare code.
    let (mut handle, mut ws, session) = connect_and_create_with_autonomy(
        fake_config(),
        Mode::Drive,
        Some("cs"),
        Some(AutonomySettings {
            level: 0,
            ..AutonomySettings::default()
        }),
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: click 10 20\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    let mut saw_deny_log = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { message, .. } if message.contains("autonomy_prepare") => {
                assert!(message.contains("Prepare"), "{message}");
                saw_deny_log = true;
            }
            BrainToClient::Commands { .. } => panic!("level 0 must not dispatch commands"),
            BrainToClient::ConfirmationRequest { .. } => panic!("level 0 must deny, not confirm"),
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(
        saw_deny_log,
        "level 0 must log the autonomy_prepare denial"
    );
    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn instant_commands_respect_session_autonomy() {
    // Default level 2 asks about ctrl+w; covered elsewhere. Level 4 allows it.
    let (mut handle, mut ws, session) = connect_and_create_with_autonomy(
        fake_config(),
        Mode::Drive,
        Some("cs"),
        Some(AutonomySettings {
            level: 4,
            ..AutonomySettings::default()
        }),
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "press ctrl+w".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    let mut dispatched = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { commands, .. } => {
                assert_eq!(commands.len(), 1);
                assert_eq!(commands[0].line, "press ctrl+w");
                dispatched = true;
            }
            BrainToClient::ConfirmationRequest { .. } => {
                panic!("level 4 instant command must not confirm ctrl+w")
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                summary,
                ..
            } => {
                assert_eq!(summary, "Hotovo.");
                break;
            }
            _ => {}
        }
    }
    assert!(dispatched, "level 4 instant command must dispatch");
    drop(ws);
    handle.shutdown();

    // Level 0 denies the same instant command.
    let (mut handle, mut ws, session) = connect_and_create_with_autonomy(
        fake_config(),
        Mode::Drive,
        Some("cs"),
        Some(AutonomySettings {
            level: 0,
            ..AutonomySettings::default()
        }),
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "press ctrl+w".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    let mut saw_deny_log = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { message, .. } if message.contains("autonomy_prepare") => {
                saw_deny_log = true;
            }
            BrainToClient::Commands { .. } => panic!("level 0 must not dispatch instant command"),
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(saw_deny_log, "level 0 must log autonomy_prepare");
    drop(ws);
    handle.shutdown();
}

#[tokio::test]
async fn secure_focus_from_elements_requires_password_opt_in_for_typing() {
    let handle = start_brain(fake_config()).await.expect("start brain");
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
            autonomy: Some(AutonomySettings {
                level: 2,
                ..AutonomySettings::default()
            }),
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
        &ClientToBrain::Elements {
            session: session.clone(),
            elements: vec![],
            secure_focus: true,
        },
    )
    .await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: type \"tajne\"\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let confirm_id = loop {
        match recv_msg(&mut ws).await {
            BrainToClient::ConfirmationRequest {
                confirm_id,
                summary,
                risk,
                ..
            } => {
                assert!(summary.contains("heslem"), "{summary}");
                assert_eq!(risk, RiskLevel::High);
                break confirm_id;
            }
            BrainToClient::Commands { .. } => panic!("secure typing dispatched before confirmation"),
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => panic!("task finished before confirmation"),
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

    let mut saw_commands = false;
    let mut saw_denied_log = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { .. } => saw_commands = true,
            BrainToClient::Log { message, .. } if message.contains("Nepotvrzeno") => {
                saw_denied_log = true;
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(!saw_commands, "denied secure typing must not dispatch");
    assert!(saw_denied_log, "expected Czech denial log");

    drop(ws);
    let mut handle = handle;
    handle.shutdown();
}

#[tokio::test]
async fn demo_provider_is_dry_run_only_on_real_platforms() {
    let handle = start_brain(fake_config()).await.expect("start brain");
    let (mut ws, _) = connect_async(handle.url()).await.expect("connect ws");
    send_client(
        &mut ws,
        &ClientToBrain::SessionCreate(SessionCreate {
            protocol: PROTOCOL_VERSION,
            client: "pilot-brain-test/0.1.0".to_string(),
            platform: Platform::Windows,
            mode: Mode::Drive,
            private_app: None,
            language: Some("cs".to_string()),
            autonomy: Some(AutonomySettings {
                level: 4,
                ..AutonomySettings::default()
            }),
            app_notes: Vec::new(),
            active_app: None,
        }),
    )
    .await;
    let session = match recv_msg(&mut ws).await {
        BrainToClient::SessionCreated(created) => created,
        other => panic!("expected session_created, got {other:?}"),
    };
    assert_eq!(session.provider.as_deref(), Some("fake:demo"));
    let session = session.session;

    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session: session.clone(),
            text: "plan: click 10 20\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;

    let mut logs: Vec<(String, String)> = Vec::new();
    let mut saw_commands = false;
    let mut saw_confirmation = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { level, message, .. } => logs.push((level, message)),
            BrainToClient::Commands { .. } => saw_commands = true,
            BrainToClient::ConfirmationRequest { .. } => saw_confirmation = true,
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(
        !saw_commands,
        "demo provider must never dispatch raw Commands to a real desktop"
    );
    assert!(!saw_confirmation, "demo dry-run must not ask for confirmations");
    assert!(
        logs.iter().any(|(level, message)| {
            level == "warn"
                && message.contains("Demo provider běží jen v dry-run; nastav OpenCode/model pro reálné akce.")
        }),
        "{logs:?}"
    );
    assert!(
        logs.iter()
            .any(|(level, message)| level == "info" && message.contains("Demo (dry-run): click 10 20")),
        "{logs:?}"
    );

    // Instant commands in the demo are also dry-run only on a real platform.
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
    let mut saw_commands = false;
    let mut saw_dry_log = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Log { message, .. }
                if message.contains("Demo (dry-run): scroll 960 540 0 -3") =>
            {
                saw_dry_log = true;
            }
            BrainToClient::Commands { .. } => saw_commands = true,
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(!saw_commands, "demo instant command must not dispatch");
    assert!(saw_dry_log, "expected demo dry-run log for instant command");

    drop(ws);
    let mut handle = handle;
    handle.shutdown();

    // On the fake platform (CLI/tests) the demo provider still dispatches.
    let (mut handle, mut ws, session) =
        connect_and_create(fake_config(), Mode::Drive, Some("cs")).await;
    send_client(
        &mut ws,
        &ClientToBrain::UserText {
            session,
            text: "plan: click 10 20\ndone \"\"".to_string(),
            active_app: None,
            app_notes: Vec::new(),
            autonomy: None,
        },
    )
    .await;
    let mut dispatched = false;
    loop {
        match recv_msg(&mut ws).await {
            BrainToClient::Commands { commands, .. } => {
                assert_eq!(commands[0].line, "click 10 20");
                dispatched = true;
            }
            BrainToClient::TaskUpdate {
                status: TaskStatus::Done,
                ..
            } => break,
            _ => {}
        }
    }
    assert!(dispatched, "fake platform demo must still dispatch commands");
    drop(ws);
    handle.shutdown();
}
