//! Local mock-WebSocket tests for [`DeepgramLive`] (no real network or API keys).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pilot_voice::{CloudStreamConfig, DeepgramLive, LiveEvent, VoiceError};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::accept_hdr_async;

fn live_cfg() -> CloudStreamConfig {
    CloudStreamConfig {
        provider: "deepgram".to_string(),
        api_key: "test-key".to_string(),
        model: "nova-3".to_string(),
        language: "cs".to_string(),
    }
}

async fn next_event(live: &mut DeepgramLive) -> LiveEvent {
    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(event) = live.try_recv() {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for LiveEvent")
}

fn results_message(transcript: &str, is_final: bool, speech_final: bool) -> Message {
    let json = format!(
        r#"{{"type":"Results","channel":{{"alternatives":[{{"transcript":"{transcript}"}}]}},"is_final":{is_final},"speech_final":{speech_final}}}"#
    );
    Message::Text(json.into())
}

#[tokio::test]
async fn live_stream_sends_pcm_emits_partials_responds_ping_and_finishes_with_transcript() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    let auth_header: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let auth_for_server = Arc::clone(&auth_header);

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = accept_hdr_async(tcp, move |request: &Request, response: Response| {
            let value = request
                .headers()
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            *auth_for_server.lock().unwrap() = value;
            Ok(response)
        })
        .await
        .expect("server handshake");

        let mut binary_payloads: Vec<Vec<u8>> = Vec::new();
        let mut pong_payloads: Vec<Vec<u8>> = Vec::new();
        let mut text_messages: Vec<String> = Vec::new();
        let mut saw_close_stream = false;

        while let Some(message) = ws.next().await {
            let message = message.expect("server recv");
            match message {
                Message::Binary(bytes) => {
                    binary_payloads.push(bytes.to_vec());
                    if binary_payloads.len() == 1 {
                        ws.send(Message::Ping(b"ping-1".to_vec().into()))
                            .await
                            .expect("send ping");
                        ws.send(results_message("ahoj", false, false))
                            .await
                            .expect("send interim");
                        ws.send(results_message("jak se máš", true, false))
                            .await
                            .expect("send final");
                    }
                }
                Message::Pong(bytes) => pong_payloads.push(bytes.to_vec()),
                Message::Text(text) => {
                    text_messages.push(text.to_string());
                    if text.as_str().contains("CloseStream") {
                        saw_close_stream = true;
                        // Final segment that arrives only after CloseStream -> must be collected
                        // by finish().
                        ws.send(results_message("dobře", true, true))
                            .await
                            .expect("send trailing final");
                        ws.send(Message::Close(None)).await.expect("send close");
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        (
            binary_payloads,
            pong_payloads,
            text_messages,
            saw_close_stream,
        )
    });

    let cfg = live_cfg();
    let url = format!("ws://{addr}/v1/listen?model=nova-3&language=cs&interim_results=true");
    let mut live = DeepgramLive::connect_with_url(&cfg, &url)
        .await
        .expect("connect to mock server");

    // Empty chunk is accepted and produces no frame.
    live.send_samples(&[]).expect("empty samples are a no-op");
    let samples = [1i16, -2, 300, i16::MIN];
    live.send_samples(&samples).expect("queue PCM samples");

    assert_eq!(
        next_event(&mut live).await,
        LiveEvent::Partial {
            text: "ahoj".to_string(),
            is_final: false,
        }
    );
    assert_eq!(
        next_event(&mut live).await,
        LiveEvent::Partial {
            text: "jak se máš".to_string(),
            is_final: true,
        }
    );

    let transcript = timeout(Duration::from_secs(7), live.finish())
        .await
        .expect("finish must be bounded")
        .expect("finish returns transcript");
    assert_eq!(transcript.text, "jak se máš dobře");

    let (binary_payloads, pong_payloads, text_messages, saw_close_stream) =
        timeout(Duration::from_secs(5), server)
            .await
            .expect("server task completes")
            .expect("server task panics");

    assert_eq!(
        auth_header.lock().unwrap().as_deref(),
        Some("Token test-key")
    );
    assert_eq!(binary_payloads.len(), 1);
    let expected_pcm: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
    assert_eq!(binary_payloads[0], expected_pcm);
    assert_eq!(pong_payloads, vec![b"ping-1".to_vec()]);
    assert!(
        saw_close_stream,
        "expected CloseStream text frame, got {text_messages:?}"
    );
}

#[tokio::test]
async fn live_server_error_emits_error_event_and_finish_fails_when_empty() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = accept_hdr_async(tcp, |_request: &Request, response: Response| {
            Ok(response)
        })
        .await
        .expect("server handshake");

        // Wait for the first audio frame, then report a Deepgram error and close.
        while let Some(message) = ws.next().await {
            if let Message::Binary(_) = message.expect("server recv") {
                ws.send(Message::Text(
                    r#"{"type":"Error","err_code":"BAD_REQUEST","err_msg":"boom"}"#.into(),
                ))
                .await
                .expect("send error");
                ws.send(Message::Close(None)).await.expect("send close");
                break;
            }
        }
    });

    let cfg = live_cfg();
    let url = format!("ws://{addr}/v1/listen");
    let mut live = DeepgramLive::connect_with_url(&cfg, &url)
        .await
        .expect("connect to mock server");
    live.send_samples(&[10, -10, 20]).expect("queue PCM samples");

    match next_event(&mut live).await {
        LiveEvent::Error { message } => {
            assert!(message.contains("boom"), "message: {message}");
        }
        other => panic!("expected LiveEvent::Error, got {other:?}"),
    }

    let error = timeout(Duration::from_secs(7), live.finish())
        .await
        .expect("finish must be bounded")
        .expect_err("empty transcript after server error must fail");
    match error {
        VoiceError::SttHttp(message) => {
            assert!(message.contains("boom"), "message: {message}");
        }
        other => panic!("expected SttHttp, got {other:?}"),
    }

    timeout(Duration::from_secs(5), server)
        .await
        .expect("server task completes")
        .expect("server task panics");
}

#[tokio::test]
async fn live_server_close_with_transcript_emits_final_event_and_finish_returns_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = accept_hdr_async(tcp, |_request: &Request, response: Response| {
            Ok(response)
        })
        .await
        .expect("server handshake");

        while let Some(message) = ws.next().await {
            if let Message::Binary(_) = message.expect("server recv") {
                ws.send(results_message("Ahoj", false, false))
                    .await
                    .expect("send interim");
                ws.send(results_message("světe", true, true))
                    .await
                    .expect("send final");
                ws.send(Message::Close(None)).await.expect("send close");
                break;
            }
        }
    });

    let cfg = live_cfg();
    let url = format!("ws://{addr}/v1/listen");
    let mut live = DeepgramLive::connect_with_url(&cfg, &url)
        .await
        .expect("connect to mock server");
    live.send_samples(&[7, 8, 9]).expect("queue PCM samples");

    assert_eq!(
        next_event(&mut live).await,
        LiveEvent::Partial {
            text: "Ahoj".to_string(),
            is_final: false,
        }
    );
    assert_eq!(
        next_event(&mut live).await,
        LiveEvent::Partial {
            text: "světe".to_string(),
            is_final: true,
        }
    );
    assert_eq!(
        next_event(&mut live).await,
        LiveEvent::Final {
            text: "světe".to_string(),
        }
    );

    let transcript = timeout(Duration::from_secs(7), live.finish())
        .await
        .expect("finish must be bounded")
        .expect("transcript available");
    assert_eq!(transcript.text, "světe");

    timeout(Duration::from_secs(5), server)
        .await
        .expect("server task completes")
        .expect("server task panics");
}

#[tokio::test]
async fn live_clean_close_without_transcript_emits_final_empty_and_finish_fails() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = accept_hdr_async(tcp, |_request: &Request, response: Response| {
            Ok(response)
        })
        .await
        .expect("server handshake");

        while let Some(message) = ws.next().await {
            if let Message::Binary(_) = message.expect("server recv") {
                ws.send(Message::Close(None)).await.expect("send close");
                break;
            }
        }
    });

    let cfg = live_cfg();
    let url = format!("ws://{addr}/v1/listen");
    let mut live = DeepgramLive::connect_with_url(&cfg, &url)
        .await
        .expect("connect to mock server");
    live.send_samples(&[1, 2, 3]).expect("queue PCM samples");

    assert_eq!(
        next_event(&mut live).await,
        LiveEvent::Final {
            text: String::new(),
        }
    );

    let error = timeout(Duration::from_secs(7), live.finish())
        .await
        .expect("finish must be bounded")
        .expect_err("empty transcript after close must fail");
    assert!(matches!(error, VoiceError::SttHttp(_)));

    timeout(Duration::from_secs(5), server)
        .await
        .expect("server task completes")
        .expect("server task panics");
}

#[tokio::test]
async fn live_abort_stops_background_tasks_and_closes_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = accept_hdr_async(tcp, |_request: &Request, response: Response| {
            Ok(response)
        })
        .await
        .expect("server handshake");

        // Keep reading until the client aborts and the connection goes away.
        while let Some(message) = ws.next().await {
            if message.is_err() {
                break;
            }
        }
    });

    let cfg = live_cfg();
    let url = format!("ws://{addr}/v1/listen");
    let live = DeepgramLive::connect_with_url(&cfg, &url)
        .await
        .expect("connect to mock server");
    live.send_samples(&[5, 6, 7]).expect("queue PCM samples");
    tokio::time::sleep(Duration::from_millis(50)).await;
    live.abort();

    timeout(Duration::from_secs(3), server)
        .await
        .expect("abort must close the server connection")
        .expect("server task panics");
}

#[tokio::test]
async fn live_connect_with_url_validates_before_connecting() {
    let mut cfg = live_cfg();
    cfg.provider = "other".to_string();
    let error = DeepgramLive::connect_with_url(&cfg, "ws://127.0.0.1:1/v1/listen")
        .await
        .err()
        .expect("bad provider must fail");
    assert!(matches!(error, VoiceError::SttConfig(_)));

    let mut cfg = live_cfg();
    cfg.api_key = "   ".to_string();
    let error = DeepgramLive::connect_with_url(&cfg, "ws://127.0.0.1:1/v1/listen")
        .await
        .err()
        .expect("missing key must fail");
    assert!(matches!(error, VoiceError::SttConfig(_)));

    let mut cfg = live_cfg();
    cfg.api_key = "bad\nkey".to_string();
    let error = DeepgramLive::connect_with_url(&cfg, "ws://127.0.0.1:1/v1/listen")
        .await
        .err()
        .expect("invalid header key must fail");
    assert!(matches!(error, VoiceError::SttConfig(_)));

    // Invalid URL fails before touching any real service.
    let error = DeepgramLive::connect_with_url(&live_cfg(), "not-a-ws-url")
        .await
        .err()
        .expect("bad URL must fail");
    assert!(matches!(
        error,
        VoiceError::SttConfig(_) | VoiceError::SttHttp(_)
    ));
}
