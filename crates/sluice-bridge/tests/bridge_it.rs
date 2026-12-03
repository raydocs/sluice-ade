use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header::CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use bytes::Bytes;
use futures::stream;
use nexus_client::{Client, ClientOptions, device, sse};
use serde_json::{Value, json};
use sluice_bridge::{BridgeConfig, BridgeState, router};

#[derive(Clone, Default)]
struct MockUpstream {
    seen_requests: Arc<Mutex<Vec<(String, Value, HeaderMap)>>>,
}

async fn mock_models() -> Response {
    Json(json!({
        "object": "list",
        "data": [
            { "id": "claude-sonnet-4-6", "owned_by": "anthropic", "name": "Claude Sonnet 4.6" },
            { "id": "gpt-5.4", "owned_by": "openai", "name": "GPT-5.4" }
        ]
    }))
    .into_response()
}

async fn mock_anthropic_messages(
    State(mock): State<MockUpstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    mock.seen_requests
        .lock()
        .expect("lock")
        .push(("anthropic".to_string(), body.clone(), headers));

    if body.get("model").and_then(Value::as_str) == Some("rate-limit-test") {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": { "type": "rate_limit_error", "message": "Upstream 429" } })),
        )
            .into_response();
        resp.headers_mut().insert("retry-after", HeaderValue::from_static("7"));
        return resp;
    }

    // Echo back the masked user message content split across two chunks right inside a placeholder!
    let echoed = body["messages"][0]["content"].as_str().unwrap_or("").to_string();
    let split_at = echoed.len() / 2;
    let first = format!(
        "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"{}\"}}}}\n\n",
        echoed[..split_at].replace('"', "\\\"")
    );
    // Split a second line across TCP chunks mid-placeholder if one exists.
    let second_part_a = format!(
        "data: {{\"delta\":{{\"text\":\"{}",
        &echoed[split_at..split_at.min(echoed.len())]
    );
    let _ = second_part_a;
    let raw_sse_full = format!(
        "data: {{\"type\":\"content_block_delta\",\"delta\":{{\"text\":\"{}\"}}}}\n\n",
        echoed.replace('"', "\\\"")
    );
    let mid = raw_sse_full.len() / 2;
    let chunk1 = Bytes::from(raw_sse_full.as_bytes()[..mid].to_vec());
    let chunk2 = Bytes::from(raw_sse_full.as_bytes()[mid..].to_vec());
    let _ = first;

    let body_stream = stream::iter(vec![Ok::<Bytes, std::io::Error>(chunk1), Ok(chunk2)]);
    let mut resp = Response::new(Body::from_stream(body_stream));
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    resp
}

async fn mock_openai_responses(
    State(mock): State<MockUpstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    mock.seen_requests
        .lock()
        .expect("lock")
        .push(("responses".to_string(), body.clone(), headers));
    let input = body["input"].as_str().unwrap_or("ok");
    let sse = format!("data: {{\"type\":\"response.output_text.delta\",\"delta\":\"{input}\"}}\n\ndata: [DONE]\n\n");
    let mut resp = Response::new(Body::from(sse));
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    resp
}

async fn mock_chat_completions(
    State(mock): State<MockUpstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    mock.seen_requests
        .lock()
        .expect("lock")
        .push(("chat_completions".to_string(), body.clone(), headers));
    let user_msg = body["messages"]
        .as_array()
        .and_then(|arr| arr.last())
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let sse = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"Reply: {}\"}}}}]}}\n\ndata: [DONE]\n\n",
        user_msg.replace('"', "\\\"")
    );
    let mut resp = Response::new(Body::from(sse));
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    resp
}

async fn spawn_mock_sluice() -> (String, MockUpstream) {
    let mock = MockUpstream::default();
    let app = Router::new()
        .route("/v1/models", get(mock_models))
        .route("/v1/messages", post(mock_anthropic_messages))
        .route("/v1/responses", post(mock_openai_responses))
        .route("/v1/chat/completions", post(mock_chat_completions))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("mock bind");
    let addr = listener.local_addr().expect("mock addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), mock)
}

async fn spawn_bridge(sluice_url: String, state_dir: std::path::PathBuf) -> String {
    let cfg = BridgeConfig {
        sluice_url,
        sluice_api_key: Some("sk-ap-master-test-key-123456".to_string()),
        listen_addr: "127.0.0.1:0".to_string(),
        public_url: None,
        state_dir,
        privacy_mask: true,
        custom_mask_terms: vec!["SecretProjectCodename".to_string()],
        auto_approve: false,
    };
    let state = BridgeState::new(cfg).expect("bridge state");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bridge bind");
    let addr = listener.local_addr().expect("bridge addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn end_to_end_gateway_privacy_chat_and_permissions() {
    let temp_dir = std::env::temp_dir().join(format!("sluice-bridge-it-{}", uuid::Uuid::new_v4()));
    let (sluice_url, mock) = spawn_mock_sluice().await;
    let bridge_url = spawn_bridge(sluice_url, temp_dir.clone()).await;

    // 1. Device login flow (start -> approve -> poll -> whoami -> tenants/me)
    let unauth = Client::new(ClientOptions::new(&bridge_url));
    let started = device::start(&unauth, "sluice-ade test", None, &bridge_url)
        .await
        .expect("start device");
    assert!(!started.user_code.is_empty());

    // First poll before approval -> Pending
    let pending_resp = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await;
    assert!(matches!(
        device::classify(pending_resp, 1.0, false),
        device::Poll::Pending
    ));

    // Approve via JSON endpoint
    let approve = unauth
        .post(
            "/v1/auth/device/approve",
            json!({ "user_code": started.user_code, "action": "approve" }),
        )
        .await
        .expect("approve");
    assert_eq!(approve["approved"], true);

    let granted_raw = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await
        .expect("granted");
    let grant = device::Grant::from_answer(&granted_raw);
    assert!(grant.token.starts_with("nxp_sluice_"));

    let authed = Client::new(ClientOptions {
        api_key: Some(grant.token.clone()),
        ..ClientOptions::new(&bridge_url)
    });
    let whoami = authed.get(nexus_client::devices::WHOAMI).await.expect("whoami");
    assert_eq!(whoami["kind"], "person");
    assert_eq!(whoami["userId"], "usr_sluice_local");

    let tenant = authed.get(nexus_client::account::TENANT).await.expect("tenant");
    assert_eq!(tenant["tenant"]["slug"], "sluice");

    // 2. Models, Providers, Agent Access + ETag PUT, Agent Sessions
    let models = authed.get(nexus_client::models::ALL).await.expect("models");
    assert!(models["data"].as_array().expect("models array").len() >= 2);

    let providers = authed.get(nexus_client::providers::PROVIDERS).await.expect("providers");
    assert_eq!(providers["data"][0]["id"], "anthropic");

    let access = authed
        .get(nexus_client::agent_routes::ACCESS)
        .await
        .expect("agent access");
    assert_eq!(access["agentSubscriptions"], true);

    let updated_access = authed
        .put(nexus_client::agent_routes::ACCESS, json!({ "claude": "subscription" }))
        .await
        .expect("put agent access");
    let claude_entry = updated_access["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .find(|a| a["agent"] == "claude")
        .expect("claude");
    assert_eq!(claude_entry["route"], "subscription");

    let agent_sess = authed
        .post(
            nexus_client::agent_routes::SESSIONS,
            json!({ "agent": "claude", "via": "nexus", "model": "claude-sonnet-4-6" }),
        )
        .await
        .expect("start agent session");
    let ags_id = agent_sess["id"].as_str().expect("session id").to_string();
    authed
        .post(&format!("/v1/agents/sessions/{ags_id}/end"), json!({}))
        .await
        .expect("end agent session");

    // 3. Anthropic streaming SSE + privacy mask + split placeholder restoration + 429 passthrough
    let raw_http = reqwest::Client::new();
    let secret_prompt = "Connect 10.42.9.8 using sk-ant-secret1234567890 for SecretProjectCodename";
    let resp = raw_http
        .post(format!("{bridge_url}/v1/anthropic/v1/messages"))
        .bearer_auth(&grant.token)
        .header("x-nexus-session", "sess-mask-test")
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": true,
            "messages": [{ "role": "user", "content": secret_prompt }]
        }))
        .send()
        .await
        .expect("anthropic sse");
    assert_eq!(resp.status(), 200);
    let masked_count_hdr = resp
        .headers()
        .get("x-sluice-masked-count")
        .and_then(|v| v.to_str().ok())
        .expect("masked header");
    assert_eq!(masked_count_hdr, "3");
    let sse_text = resp.text().await.expect("sse body");
    assert!(
        sse_text.contains(secret_prompt),
        "expected restored prompt in {sse_text}"
    );

    // Verify upstream mock ONLY saw masked tokens, never raw IP / key / custom term!
    {
        let seen = mock.seen_requests.lock().expect("lock");
        let (_, upstream_body, upstream_headers) = &seen[0];
        let upstream_prompt = upstream_body["messages"][0]["content"].as_str().expect("str");
        assert!(!upstream_prompt.contains("10.42.9.8"));
        assert!(!upstream_prompt.contains("sk-ant-secret1234567890"));
        assert!(!upstream_prompt.contains("SecretProjectCodename"));
        assert!(upstream_prompt.contains("«PRIVATE_IP_"));
        assert!(upstream_prompt.contains("«SECRET_KEY_"));
        assert!(upstream_prompt.contains("«CUSTOM_TERM_"));
        assert_eq!(
            upstream_headers.get("x-api-key").and_then(|v| v.to_str().ok()),
            Some("sk-ap-master-test-key-123456")
        );
        assert_eq!(
            upstream_headers.get("x-nexus-session").and_then(|v| v.to_str().ok()),
            Some("sess-mask-test")
        );
    }

    // 429 passthrough
    let err_resp = raw_http
        .post(format!("{bridge_url}/v1/anthropic/v1/messages"))
        .bearer_auth(&grant.token)
        .json(&json!({
            "model": "rate-limit-test",
            "stream": true,
            "messages": [{ "role": "user", "content": "hi" }]
        }))
        .send()
        .await
        .expect("429 resp");
    assert_eq!(err_resp.status(), 429);
    assert_eq!(
        err_resp.headers().get("retry-after").and_then(|v| v.to_str().ok()),
        Some("7")
    );

    // 4. OpenAI Responses SSE passthrough
    let oai_resp = raw_http
        .post(format!("{bridge_url}/v1/openai/v1/responses"))
        .bearer_auth(&grant.token)
        .json(&json!({ "model": "gpt-5.4", "stream": true, "input": "Reach 192.168.1.9" }))
        .send()
        .await
        .expect("responses sse");
    assert_eq!(oai_resp.status(), 200);
    let oai_text = oai_resp.text().await.expect("responses body");
    assert!(oai_text.contains("Reach 192.168.1.9"), "{oai_text}");

    // 5. Chat session create -> stream_chat_message -> get -> rewind
    let created_chat = authed
        .post(nexus_client::chat::SESSIONS, json!({ "title": "Bridge Test Chat" }))
        .await
        .expect("create chat");
    let chat_id = created_chat["id"].as_str().expect("chat id").to_string();

    let mut streamed = String::new();
    let outcome = authed
        .stream_chat_message(
            &chat_id,
            json!({ "content": "Check 10.1.2.3 please", "model": "gpt-5.4" }),
            |chunk| {
                if let Some(delta) = sse::delta(chunk) {
                    streamed.push_str(delta);
                }
            },
        )
        .await
        .expect("stream chat");
    assert_eq!(streamed, "Reply: Check 10.1.2.3 please");
    let q_id = outcome.question["id"].as_str().expect("q id").to_string();

    let detail = authed
        .get(&nexus_client::chat::session(&chat_id))
        .await
        .expect("get chat");
    assert_eq!(detail["messages"].as_array().expect("msgs").len(), 2);

    let rewound = authed
        .post(&nexus_client::chat::rewind(&chat_id), json!({ "messageId": q_id }))
        .await
        .expect("rewind chat");
    assert_eq!(rewound["messages"].as_array().expect("msgs").len(), 0);

    // 6. Verify 0700 dir and 0600 files on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(&temp_dir).expect("dir meta").permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        for file_name in [
            "tokens.json",
            "agent_access.json",
            "agent_sessions.json",
            "chat_sessions.json",
            "mask_salts.json",
        ] {
            let file_mode = std::fs::metadata(temp_dir.join(file_name))
                .expect(file_name)
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600, "{file_name}");
        }
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}
