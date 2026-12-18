use std::net::SocketAddr;
use std::time::Duration;

use pilot_brain::{start_brain, BrainConfig, BrainHandle};
use pilot_mcp::{serve_http, serve_http_with_ready, HttpMcpConfig, McpConfig};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const TEST_TIMEOUT: Duration = Duration::from_secs(10);
const TOKEN: &str = "secret-token";

struct HttpHarness {
    addr: SocketAddr,
    shutdown: oneshot::Sender<()>,
    server: JoinHandle<Result<(), String>>,
}

impl HttpHarness {
    async fn start(mcp: McpConfig) -> Self {
        let (ready_tx, ready_rx) = oneshot::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let config = HttpMcpConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: TOKEN.to_string(),
            mcp,
        };
        let server = tokio::spawn(serve_http_with_ready(config, ready_tx, async move {
            let _ = shutdown_rx.await;
        }));
        let addr = timeout(TEST_TIMEOUT, ready_rx)
            .await
            .expect("ready callback timed out")
            .expect("ready callback dropped");
        Self {
            addr,
            shutdown: shutdown_tx,
            server,
        }
    }

    async fn shutdown(self) -> Result<(), String> {
        let HttpHarness {
            shutdown, server, ..
        } = self;
        let _ = shutdown.send(());
        timeout(TEST_TIMEOUT, server)
            .await
            .expect("serve_http did not stop after shutdown")
            .expect("serve_http task panicked")
    }
}

async fn post_raw(addr: SocketAddr, token: Option<&str>, body: &str) -> reqwest::Response {
    let client = reqwest::Client::new();
    let mut request = client
        .post(format!("http://{addr}/mcp"))
        .header("Content-Type", "application/json")
        .body(body.to_string());
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    timeout(TEST_TIMEOUT, request.send())
        .await
        .expect("request timed out")
        .expect("request failed")
}

async fn rpc(addr: SocketAddr, token: &str, message: Value) -> (reqwest::StatusCode, Value) {
    let body = serde_json::to_string(&message).unwrap();
    let response = post_raw(addr, Some(token), &body).await;
    let status = response.status();
    let value: Value = response.json().await.expect("response body is not JSON");
    (status, value)
}

async fn call_tool(addr: SocketAddr, id: i64, name: &str, arguments: Value) -> (reqwest::StatusCode, Value) {
    rpc(
        addr,
        TOKEN,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        }),
    )
    .await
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
    timeout(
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
fn http_futures_are_send() {
    fn assert_send<T: Send>(_: T) {}
    let config = HttpMcpConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        token: "t".into(),
        mcp: McpConfig::default(),
    };
    assert_send(serve_http(config.clone(), async {}));
    let (tx, _rx) = oneshot::channel();
    assert_send(serve_http_with_ready(config, tx, async {}));
}

#[tokio::test]
async fn rejects_empty_token() {
    let (tx, _rx) = oneshot::channel();
    let result = serve_http_with_ready(
        HttpMcpConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: String::new(),
            mcp: McpConfig::default(),
        },
        tx,
        async {},
    )
    .await;
    assert_eq!(result, Err("MCP HTTP token must not be empty".to_string()));
}

#[tokio::test]
async fn health_endpoint_needs_no_auth() {
    let server = HttpHarness::start(McpConfig::default()).await;
    let response = timeout(
        TEST_TIMEOUT,
        reqwest::Client::new()
            .get(format!("http://{}/health", server.addr))
            .send(),
    )
    .await
    .expect("health request timed out")
    .expect("health request failed");
    assert_eq!(response.status(), 200);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert!(
        content_type.starts_with("application/json"),
        "content-type: {content_type}"
    );
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body,
        json!({
            "ok": true,
            "name": "pilot-mcp",
            "version": env!("CARGO_PKG_VERSION"),
        })
    );
    server.shutdown().await.expect("serve_http failed");
}

#[tokio::test]
async fn mcp_requires_exact_bearer_token() {
    let server = HttpHarness::start(McpConfig::default()).await;
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    let body = serde_json::to_string(&init).unwrap();

    for token in [None, Some("wrong"), Some("secret-token-extra")] {
        let response = post_raw(server.addr, token, &body).await;
        assert_eq!(
            response.status(),
            401,
            "token {token:?} should be unauthorized"
        );
        let error: Value = response.json().await.expect("401 body must be JSON");
        assert!(error.get("error").is_some(), "unexpected 401 body: {error}");
    }

    // Missing "Bearer " scheme is rejected even with the raw token value.
    let response = reqwest::Client::new()
        .post(format!("http://{}/mcp", server.addr))
        .header("Content-Type", "application/json")
        .header("Authorization", TOKEN)
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);

    let (status, response) = rpc(server.addr, TOKEN, init).await;
    assert_eq!(status, 200);
    assert_eq!(response["result"]["serverInfo"]["name"], "pilot");
    server.shutdown().await.expect("serve_http failed");
}

#[tokio::test]
async fn initialize_tools_list_health_and_protocol_errors() {
    let server = HttpHarness::start(McpConfig {
        brain_url: "ws://127.0.0.1:9999/v1/session".into(),
        fake: true,
        ..Default::default()
    })
    .await;

    // Accept advertises SSE support too; the response is still plain JSON.
    let response = reqwest::Client::new()
        .post(format!("http://{}/mcp", server.addr))
        .header("Authorization", format!("Bearer {TOKEN}"))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"}
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(
        content_type.starts_with("application/json"),
        "content-type: {content_type}"
    );
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["jsonrpc"], "2.0");
    assert_eq!(body["id"], 1);
    assert_eq!(body["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(body["result"]["capabilities"]["tools"], json!({}));
    assert_eq!(body["result"]["serverInfo"]["name"], "pilot");
    assert_eq!(
        body["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    // Notification -> 202 Accepted with empty body.
    let notification =
        serde_json::to_string(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .unwrap();
    let response = post_raw(server.addr, Some(TOKEN), &notification).await;
    assert_eq!(response.status(), 202);
    assert!(response.bytes().await.unwrap().is_empty());

    let (status, pong) = rpc(
        server.addr,
        TOKEN,
        json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(pong["result"], json!({}));

    // tools/list exposes the pilot task and knowledge tools.
    let (status, list) = rpc(
        server.addr,
        TOKEN,
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    )
    .await;
    assert_eq!(status, 200);
    let tools = list["result"]["tools"].as_array().expect("tools array");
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

    // pilot_health returns configuration without a network call.
    let (status, health_response) = call_tool(server.addr, 4, "pilot_health", json!({})).await;
    assert_eq!(status, 200);
    let health = tool_json(&health_response);
    assert_eq!(health["ok"], true);
    assert_eq!(health["brain_url"], "ws://127.0.0.1:9999/v1/session");
    assert_eq!(health["fake"], true);
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

    // Fresh state across requests.
    let (_, status_response) = call_tool(server.addr, 5, "pilot_task_status", json!({})).await;
    assert_eq!(tool_json(&status_response), json!({"status": "none"}));
    let (_, tasks_response) = call_tool(server.addr, 6, "pilot_tasks", json!({})).await;
    assert_eq!(tool_json(&tasks_response), json!({"tasks": []}));
    let (_, stop_response) = call_tool(server.addr, 7, "pilot_stop", json!({})).await;
    assert_eq!(tool_json(&stop_response), json!({"stopped": false}));

    // Unknown method -> -32601 with request id.
    let (status, unknown_method) = rpc(
        server.addr,
        TOKEN,
        json!({"jsonrpc": "2.0", "id": 8, "method": "nope/nope"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(unknown_method["id"], 8);
    assert_eq!(unknown_method["error"]["code"], -32601);

    // Unknown tool -> tool result with isError true.
    let (_, unknown_tool) = call_tool(server.addr, 9, "pilot_does_not_exist", json!({})).await;
    assert_eq!(unknown_tool["result"]["isError"], true);
    assert!(tool_text(&unknown_tool).contains("pilot_does_not_exist"));

    // tools/call missing params.name -> -32602.
    let (status, missing_name) = rpc(
        server.addr,
        TOKEN,
        json!({"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {}}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(missing_name["id"], 10);
    assert_eq!(missing_name["error"]["code"], -32602);

    // run_task validation is still an ordinary tool error.
    let (_, missing_text) = call_tool(server.addr, 11, "pilot_run_task", json!({})).await;
    assert_eq!(missing_text["result"]["isError"], true);

    // Invalid JSON -> -32700 with id null, HTTP 200.
    let response = post_raw(server.addr, Some(TOKEN), "{not json").await;
    assert_eq!(response.status(), 200);
    let parse_error: Value = response.json().await.unwrap();
    assert_eq!(parse_error["jsonrpc"], "2.0");
    assert!(parse_error["id"].is_null(), "{parse_error}");
    assert_eq!(parse_error["error"]["code"], -32700);

    // Batch array (not supported) -> -32600 with id null.
    let (status, batch) = rpc(
        server.addr,
        TOKEN,
        json!([{"jsonrpc": "2.0", "id": 12, "method": "ping"}]),
    )
    .await;
    assert_eq!(status, 200);
    assert!(batch["id"].is_null(), "{batch}");
    assert_eq!(batch["error"]["code"], -32600);

    // Missing method -> -32600 with the request id.
    let (status, missing_method) = rpc(server.addr, TOKEN, json!({"jsonrpc": "2.0", "id": 13})).await;
    assert_eq!(status, 200);
    assert_eq!(missing_method["id"], 13);
    assert_eq!(missing_method["error"]["code"], -32600);

    server.shutdown().await.expect("serve_http failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_task_with_fake_brain_and_shared_state() {
    let mut brain = fake_brain().await;
    let server = HttpHarness::start(McpConfig {
        brain_url: brain.url(),
        fake: true,
        run_timeout: Duration::from_secs(10),
        ..Default::default()
    })
    .await;

    let text = "plan: say \"Ahoj\"\ndone \"Hotovo\"";
    let (status, response) = call_tool(
        server.addr,
        1,
        "pilot_run_task",
        json!({"text": text, "fake": true}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(response["result"]["isError"], false, "{response}");
    let outcome = tool_json(&response);
    assert_eq!(outcome["ok"], true);
    assert_eq!(outcome["status"], "done");
    assert_eq!(outcome["summary"], "Hotovo");
    assert!(tool_text(&response).contains("Hotovo"));
    let speech: Vec<&str> = outcome["speech"]
        .as_array()
        .expect("speech array")
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(speech.contains(&"Ahoj"), "speech: {speech:?}");
    let logs = outcome["logs"].as_array().expect("logs array");
    assert!(
        logs.iter()
            .any(|log| log.as_str().unwrap().contains("fake:demo")),
        "logs: {logs:?}"
    );

    // State is shared across separate HTTP requests.
    let (_, status_response) = call_tool(server.addr, 2, "pilot_task_status", json!({})).await;
    let last = tool_json(&status_response);
    assert_eq!(last["ok"], true);
    assert_eq!(last["status"], "done");
    assert_eq!(last["summary"], "Hotovo");
    assert_eq!(last["speech"], outcome["speech"]);

    let (_, tasks_response) = call_tool(server.addr, 3, "pilot_tasks", json!({})).await;
    let list = tool_json(&tasks_response);
    let tasks = list["tasks"].as_array().expect("tasks array");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], "task-1");
    assert_eq!(tasks[0]["status"], "done");
    assert_eq!(tasks[0]["summary"], "Hotovo");
    assert_eq!(tasks[0]["text"], text);

    server.shutdown().await.expect("serve_http failed");
    brain.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_aborts_running_task_while_other_requests_stay_responsive() {
    // Accept TCP connections but never answer the WebSocket handshake, so the
    // client task stays pending until it is aborted.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });

    let server = HttpHarness::start(McpConfig {
        brain_url: format!("ws://{addr}/v1/session"),
        fake: true,
        run_timeout: Duration::from_secs(60),
        ..Default::default()
    })
    .await;

    let server_addr = server.addr;
    let run_task = tokio::spawn(async move {
        call_tool(
            server_addr,
            1,
            "pilot_run_task",
            json!({"text": "plan: say \"Nikdy\"\ndone \"Nikdy\""}),
        )
        .await
    });

    // Wait until the task is registered as running.
    let mut running = false;
    for attempt in 0..100 {
        let (status, tasks_response) =
            call_tool(server.addr, 10, "pilot_tasks", json!({})).await;
        assert_eq!(status, 200);
        let list = tool_json(&tasks_response);
        if list["tasks"]
            .as_array()
            .and_then(|tasks| tasks.first())
            .is_some_and(|task| task["status"] == "running")
        {
            running = true;
            break;
        }
        let _ = attempt;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(running, "task never reached running state");

    // Other requests are answered while pilot_run_task is still pending.
    let (status, pong) = timeout(
        TEST_TIMEOUT,
        rpc(
            server.addr,
            TOKEN,
            json!({"jsonrpc": "2.0", "id": 11, "method": "ping"}),
        ),
    )
    .await
    .expect("ping was blocked by the running task");
    assert_eq!(status, 200);
    assert_eq!(pong["result"], json!({}));

    let (_, status_response) = timeout(
        TEST_TIMEOUT,
        call_tool(server.addr, 12, "pilot_task_status", json!({})),
    )
    .await
    .expect("task_status was blocked by the running task");
    let running_status = tool_json(&status_response);
    assert_eq!(running_status["status"], "running");
    assert_eq!(running_status["ok"], false);

    // A second task while the first is running is rejected as busy.
    let (_, busy) = call_tool(server.addr, 13, "pilot_run_task", json!({"text": "druhá"})).await;
    assert_eq!(busy["result"]["isError"], true);
    assert!(tool_text(&busy).contains("běží"), "{busy}");

    // pilot_stop in a separate request aborts the task started elsewhere.
    let (status, stopped_response) = timeout(
        TEST_TIMEOUT,
        call_tool(server.addr, 14, "pilot_stop", json!({})),
    )
    .await
    .expect("pilot_stop was blocked by the running task");
    assert_eq!(status, 200);
    assert_eq!(tool_json(&stopped_response), json!({"stopped": true}));

    // The pending pilot_run_task request resolves with the cancelled outcome.
    let (status, run_response) = timeout(TEST_TIMEOUT, run_task)
        .await
        .expect("run_task request did not resolve after stop")
        .expect("run_task client task panicked");
    assert_eq!(status, 200);
    assert_eq!(run_response["jsonrpc"], "2.0");
    assert_eq!(run_response["id"], 1, "{run_response}");
    assert_eq!(run_response["result"]["isError"], false, "{run_response}");
    let outcome = tool_json(&run_response);
    assert_eq!(outcome["ok"], false);
    assert_eq!(outcome["status"], "cancelled");
    assert_eq!(outcome["summary"], "Zastaveno");

    // Shared state now reports cancelled; stopping again reports false.
    let (_, status_response) = call_tool(server.addr, 15, "pilot_task_status", json!({})).await;
    let last = tool_json(&status_response);
    assert_eq!(last["status"], "cancelled");
    let (_, tasks_response) = call_tool(server.addr, 16, "pilot_tasks", json!({})).await;
    let list = tool_json(&tasks_response);
    assert_eq!(list["tasks"][0]["status"], "cancelled");
    let (_, stop_again) = call_tool(server.addr, 17, "pilot_stop", json!({})).await;
    assert_eq!(tool_json(&stop_again), json!({"stopped": false}));

    server.shutdown().await.expect("serve_http failed");
    acceptor.abort();
}

#[tokio::test]
async fn shutdown_stops_server() {
    let server = HttpHarness::start(McpConfig::default()).await;
    let addr = server.addr;
    let response = reqwest::Client::new()
        .get(format!("http://{addr}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    server.shutdown().await.expect("serve_http failed");

    let connect = timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(addr)).await;
    match connect {
        Ok(Ok(_)) => panic!("server still accepts connections after shutdown"),
        Ok(Err(_)) | Err(_) => {}
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_cancels_running_task_and_stops() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });

    let server = HttpHarness::start(McpConfig {
        brain_url: format!("ws://{addr}/v1/session"),
        fake: true,
        run_timeout: Duration::from_secs(60),
        ..Default::default()
    })
    .await;
    let server_addr = server.addr;
    let run_task = tokio::spawn(async move {
        call_tool(
            server_addr,
            1,
            "pilot_run_task",
            json!({"text": "plan: done \"Nikdy\""}),
        )
        .await
    });

    let mut running = false;
    for _ in 0..100 {
        let (_, tasks_response) = call_tool(server.addr, 2, "pilot_tasks", json!({})).await;
        let list = tool_json(&tasks_response);
        if list["tasks"][0]["status"] == "running" {
            running = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(running, "task never reached running state");

    // Shutdown must not hang waiting for the long-running request timeout.
    server.shutdown().await.expect("serve_http failed");
    let (status, run_response) = timeout(TEST_TIMEOUT, run_task)
        .await
        .expect("run_task request did not resolve on shutdown")
        .expect("run_task client task panicked");
    assert_eq!(status, 200);
    let outcome = tool_json(&run_response);
    assert_eq!(outcome["status"], "cancelled");
    acceptor.abort();
}
