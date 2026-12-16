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
use sluice_bridge::{AuthMode, BridgeConfig, BridgeState, router};

#[derive(Clone, Default)]
struct MockUpstream {
    pending: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    seen_requests: Arc<Mutex<Vec<(String, Value, HeaderMap)>>>,
    quota_calls: Arc<Mutex<Vec<&'static str>>>,
    oauth_usage: Arc<Mutex<Option<Value>>>,
    v1_usage: Arc<Mutex<Option<Value>>>,
    ratelimit_headers: Arc<Mutex<Vec<(String, String)>>>,
}

async fn mock_models() -> Response {
    Json(json!({
        "object": "list",
        "data": [
            { "id": "claude-sonnet-4-6", "owned_by": "relay", "display_name": "Claude Sonnet 4.6" },
            { "id": "gpt-5.4", "owned_by": "relay", "name": "GPT-5.4" }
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

    if body["model"] == "error-frame" {
        return Response::new(Body::from("event: error\r\ndata: {}\r\n\r\n"));
    }
    if body["model"] == "broken-stream" {
        let chunks = stream::unfold(0, |step| async move {
            match step {
                0 => Some((Ok(Bytes::from_static(b"data: partial\n\n")), 1)),
                1 => {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    Some((Err(std::io::Error::other("interrupted")), 2))
                }
                _ => None,
            }
        });
        return Response::new(Body::from_stream(chunks));
    }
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
    let extra_headers = mock.ratelimit_headers.lock().expect("lock").clone();
    for (k, v) in extra_headers {
        if let (Ok(name), Ok(val)) = (
            axum::http::HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            resp.headers_mut().insert(name, val);
        }
    }
    resp
}

async fn mock_oauth_usage(State(mock): State<MockUpstream>, headers: HeaderMap) -> Response {
    mock.quota_calls.lock().expect("calls").push("oauth");
    if headers.get("x-api-key").is_some_and(|key| key == "sk-fixture-fallback") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if headers.get("x-api-key").is_some_and(|key| key == "sk-fixture-a") {
        return Json(json!({"limits":[{"kind":"session","percent":17.5}]})).into_response();
    }
    let payload = mock.oauth_usage.lock().expect("lock").clone();
    match payload {
        Some(val) => Json(val).into_response(),
        None => Json(json!({ "limits": [] })).into_response(),
    }
}

async fn mock_v1_usage(State(mock): State<MockUpstream>) -> Response {
    mock.quota_calls.lock().expect("calls").push("v1");
    let payload = mock.v1_usage.lock().expect("lock").clone();
    match payload {
        Some(val) => Json(val).into_response(),
        None => Json(json!({ "rate_limit": null })).into_response(),
    }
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
    if body["stream"] == false {
        return if input == "error-frame" {
            Response::new(Body::from(" \n{\"error\":{\"message\":\"overload\"}}"))
        } else {
            Json(json!({"error":null,"output":[{"text":input}]})).into_response()
        };
    }
    if input == "error-frame" {
        return Response::new(Body::from("data: {\"type\":\"response.failed\"}\n\n"));
    }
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
    if user_msg == "payment refused" {
        mock.pending.notify_one();
        mock.release.notified().await;
        return (
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({"error":{"code":"overloaded","message":"payment required"}})),
        )
            .into_response();
    }
    if user_msg == "stall" {
        return Response::new(Body::from_stream(stream::pending::<Result<Bytes, std::io::Error>>()));
    }
    if user_msg == "error-frame" {
        return Response::new(Body::from(
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: {\"error\":{\"message\":\"overload\"}}\n\n",
        ));
    }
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
        .route("/api/oauth/usage", get(mock_oauth_usage))
        .route("/v1/usage", get(mock_v1_usage))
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
        ..BridgeConfig::default()
    };
    serve_bridge(cfg).await
}

async fn serve_bridge(cfg: BridgeConfig) -> String {
    let state = BridgeState::new(cfg).expect("bridge state");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bridge bind");
    let addr = listener.local_addr().expect("bridge addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn rotating_the_master_does_not_transfer_api_tokens() {
    let state_dir = std::env::temp_dir().join(format!("sluice-rotation-{}", uuid::Uuid::new_v4()));
    let (sluice_url, _) = spawn_mock_sluice().await;
    let config = |key: &str| BridgeConfig {
        sluice_url: sluice_url.clone(),
        state_dir: state_dir.clone(),
        sluice_api_key: Some(key.into()),
        ..Default::default()
    };
    let client = |url: &str, key: &str| {
        Client::new(ClientOptions {
            api_key: Some(key.into()),
            ..ClientOptions::new(url)
        })
    };
    let first = serve_bridge(config("sk-fixture-a")).await;
    let grant = client(&first, "sk-fixture-a")
        .post("/v1/auth/tokens", json!({"label":"test"}))
        .await
        .expect("create token");
    let token = grant["token"].as_str().expect("derived token");
    assert!(client(&first, token).get("/v1/budgets").await.is_ok());
    let second = serve_bridge(config("sk-fixture-b")).await;
    for path in ["/v1/budgets", "/v1/spend", "/v1/auth/tokens"] {
        assert!(client(&second, token).get(path).await.is_err());
    }
    assert_eq!(
        client(&second, "sk-fixture-b")
            .get("/v1/auth/tokens")
            .await
            .expect("list B")["tokens"],
        json!([])
    );
    let path = state_dir.join("tokens.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&path).expect("read tokens")).expect("parse tokens");
    stored["tokens"][0]
        .as_object_mut()
        .expect("record")
        .remove("upstream_scope");
    std::fs::write(path, stored.to_string()).expect("write legacy state");
    let legacy = serve_bridge(config("sk-fixture-a")).await;
    assert!(client(&legacy, token).get("/v1/spend").await.is_err());
    std::fs::remove_dir_all(state_dir).expect("cleanup");
}

#[tokio::test]
async fn clean_eof_after_a_provider_error_does_not_complete_a_chat_or_count_as_success() {
    let dir = std::env::temp_dir().join(format!("sluice-events-{}", uuid::Uuid::new_v4()));
    let (upstream, _) = spawn_mock_sluice().await;
    let url = spawn_bridge(upstream, dir.clone()).await;
    let key = "sk-ap-master-test-key-123456";
    let client = Client::new(ClientOptions {
        api_key: Some(key.into()),
        ..ClientOptions::new(&url)
    });
    let http = reqwest::Client::new();
    for (path, body, marker) in [
        (
            "/v1/openai/v1/responses",
            json!({"input":"error-frame","stream":false}),
            "overload",
        ),
        (
            "/v1/openai/v1/responses",
            json!({"input":"Explain error","stream":false}),
            "Explain error",
        ),
        (
            "/v1/anthropic/v1/messages",
            json!({"model":"error-frame","stream":true}),
            "event: error",
        ),
        (
            "/v1/openai/v1/responses",
            json!({"input":"error-frame","stream":true}),
            "response.failed",
        ),
        (
            "/v1/openai/v1/responses",
            json!({"input":"Explain response.failed","stream":true}),
            "[DONE]",
        ),
    ] {
        let raw = http
            .post(format!("{url}{path}"))
            .bearer_auth(key)
            .json(&body)
            .send()
            .await
            .expect("response");
        assert_eq!(raw.status(), StatusCode::OK);
        assert!(raw.text().await.expect("stream").contains(marker));
    }
    let chat = client
        .post(nexus_client::chat::SESSIONS, json!({"title":"failure"}))
        .await
        .expect("chat");
    let id = chat["id"].as_str().expect("id");
    let text = http
        .post(format!("{url}{}", nexus_client::chat::messages(id)))
        .bearer_auth(key)
        .json(&json!({"content":"error-frame","model":"gpt-5.4"}))
        .send()
        .await
        .expect("chat")
        .text()
        .await
        .expect("sse");
    assert!(text.contains("upstream_error") && !text.contains("[DONE]"), "{text}");
    let detail = client.get(&nexus_client::chat::session(id)).await.expect("detail");
    assert_eq!(detail["messages"].as_array().expect("messages").len(), 1);
    let report = client.get("/v1/analytics/usage").await.expect("report");
    assert_eq!(
        report["totals"]["callsByStatus"],
        json!({"ok":2,"failed":4,"refused":0})
    );
    std::fs::remove_dir_all(dir).expect("cleanup");
}

#[tokio::test]
async fn a_missing_key_is_not_an_empty_history_and_a_broken_body_is_not_success() {
    let state_dir = std::env::temp_dir().join(format!("sluice-history-{}", uuid::Uuid::new_v4()));
    let (sluice_url, _) = spawn_mock_sluice().await;
    let url = serve_bridge(BridgeConfig {
        sluice_url,
        state_dir: state_dir.clone(),
        auto_approve: true,
        ..Default::default()
    })
    .await;
    let local = Client::new(ClientOptions::new(&url));
    let start = device::start(&local, "history", None, &url).await.expect("start");
    let reply = local
        .post(device::TOKEN_PATH, device::token_body(&start.device_code))
        .await
        .expect("grant");
    let grant = device::Grant::from_answer(&reply);
    let http = reqwest::Client::new();
    for path in ["/v1/spend/calls", "/v1/analytics/usage"] {
        let response = http
            .get(format!("{url}{path}"))
            .bearer_auth(&grant.token)
            .send()
            .await
            .expect("history");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.json::<Value>().await.expect("error")["error"]["code"],
            "provider_key_required"
        );
    }
    for stream in [true, false] {
        let response = http
            .post(format!("{url}/v1/anthropic/v1/messages"))
            .bearer_auth("sk-fixture-a")
            .json(&json!({"model":"broken-stream","stream":stream,"messages":[]}))
            .send()
            .await
            .expect("headers");
        if stream {
            assert_eq!(response.status(), StatusCode::OK);
            assert!(response.bytes().await.is_err());
        } else {
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        }
    }
    let report = http
        .get(format!("{url}/v1/analytics/usage"))
        .bearer_auth("sk-fixture-a")
        .send()
        .await
        .expect("report")
        .json::<Value>()
        .await
        .expect("json");
    assert_eq!(
        report["totals"]["callsByStatus"],
        json!({"ok":0,"failed":2,"refused":0})
    );
    std::fs::remove_dir_all(state_dir).expect("cleanup");
}

#[tokio::test]
async fn spend_and_billing_share_a_cold_quota_refresh_per_credential() {
    let state_dir = std::env::temp_dir().join(format!("sluice-refresh-{}", uuid::Uuid::new_v4()));
    let (sluice_url, mock) = spawn_mock_sluice().await;
    *mock.v1_usage.lock().expect("usage") =
        Some(json!({"rate_limit":{"primary_window":{"used_percent":27.0,"limit_window_seconds":18000}}}));
    let url = serve_bridge(BridgeConfig {
        sluice_url,
        state_dir: state_dir.clone(),
        ..Default::default()
    })
    .await;
    for (key, percent, expected) in [
        ("sk-fixture-a", 17.5, vec!["oauth"]),
        ("sk-fixture-fallback", 27.0, vec!["oauth", "v1"]),
    ] {
        let client = Client::new(ClientOptions {
            api_key: Some(key.into()),
            ..ClientOptions::new(&url)
        });
        let (spend, billing) = tokio::try_join!(client.get("/v1/spend"), client.get("/v1/billing")).expect("snapshot");
        assert_eq!(spend["sluiceQuota"], billing["sluiceQuota"]);
        assert_eq!(spend["sluiceQuota"]["windows"][0]["usedPercent"], percent);
        client.get("/v1/spend").await.expect("warm");
        assert_eq!(std::mem::take(&mut *mock.quota_calls.lock().expect("calls")), expected);
        client.get("/v1/sluice/usage?refresh=1").await.expect("force");
        assert_eq!(std::mem::take(&mut *mock.quota_calls.lock().expect("calls")), expected);
    }
    std::fs::remove_dir_all(state_dir).expect("cleanup");
}

#[tokio::test]
async fn switching_credentials_scopes_requests_quota_and_history() {
    let state_dir = std::env::temp_dir().join(format!("sluice-switch-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&state_dir).expect("legacy profile");
    std::fs::write(
        state_dir.join("agent_access.json"),
        r#"{"etag_version":1,"routes":{"claude":"subscription"}}"#,
    )
    .expect("legacy preference");
    let (sluice_url, mock) = spawn_mock_sluice().await;
    let url = serve_bridge(BridgeConfig {
        sluice_url,
        state_dir: state_dir.clone(),
        ..Default::default()
    })
    .await;
    let client = |key: &str| {
        Client::new(ClientOptions {
            api_key: Some(key.into()),
            ..ClientOptions::new(&url)
        })
    };
    let a = client("sk-fixture-a");
    let b = client("sk-fixture-b");
    let access = nexus_client::agent_routes::ACCESS;
    let original = b.get(access).await.expect("B defaults");
    let sessions = nexus_client::agent_routes::SESSIONS;
    assert_eq!(original["agents"][0]["from"], "confirmation_required");
    assert!(a.post(sessions, json!({"agent":"claude","via":"nexus"})).await.is_err());
    let chosen = a.put(access, json!({"claude":"subscription"})).await.expect("A plan");
    assert_ne!(chosen, original);
    assert_eq!(b.get(access).await.expect("B unchanged"), original);
    assert_eq!(a.get(access).await.expect("A retained"), chosen);
    let session = a
        .post(sessions, json!({"agent":"claude","via":"subscription"}))
        .await
        .expect("confirmed A");
    let path = format!("{sessions}/{}", session["id"].as_str().expect("id"));
    assert_eq!(b.get(sessions).await.expect("B sessions")["sessions"], json!([]));
    assert!(b.get(&path).await.is_err());
    for action in ["heartbeat", "usage", "end"] {
        assert!(b.post(&format!("{path}/{action}"), json!({})).await.is_err());
    }
    assert_eq!(a.get(&path).await.expect("still active")["status"], "active");
    let created = a
        .post(nexus_client::chat::SESSIONS, json!({"title":"private"}))
        .await
        .expect("chat A");
    let id = created["id"].as_str().expect("chat id");
    assert_eq!(
        b.get(nexus_client::chat::SESSIONS).await.expect("chat B")["sessions"],
        json!([])
    );
    assert!(b.get(&nexus_client::chat::session(id)).await.is_err());
    assert!(
        b.post(&nexus_client::chat::messages(id), json!({"content":"wrong account"}))
            .await
            .is_err()
    );
    assert!(
        a.post(
            &nexus_client::chat::messages(id),
            json!({"model":"unlisted","content":"wrong model"})
        )
        .await
        .is_err()
    );
    assert_eq!(
        a.get(&nexus_client::chat::session(id)).await.expect("unchanged")["messages"],
        json!([])
    );
    assert!(mock.seen_requests.lock().expect("requests").is_empty());
    let spend = a.get("/v1/spend").await.expect("A");
    assert_eq!(spend["sluiceQuota"]["windows"][0]["usedPercent"], 17.5);
    reqwest::Client::new()
        .post(format!("{url}/v1/anthropic/v1/messages"))
        .bearer_auth("sk-fixture-a")
        .json(&json!({"model":"test-a","messages":[{"role":"user","content":"hello"}]}))
        .send()
        .await
        .expect("call A")
        .error_for_status()
        .expect("accepted");
    assert_eq!(
        mock.seen_requests.lock().expect("lock")[0].2["x-api-key"],
        "sk-fixture-a"
    );
    let other = b.get("/v1/spend").await.expect("B");
    assert_eq!(other["sluiceQuota"]["windows"], json!([]));
    assert_eq!(other["sluiceCalls"], 0);
    assert_eq!(other["sluiceRecent"], json!([]));
    assert_eq!(b.get("/v1/spend/calls").await.expect("history")["calls"], json!([]));
    assert_eq!(b.get("/v1/analytics/usage").await.expect("usage")["totals"]["calls"], 0);
    assert!(
        b.get("/v1/openai/v1/usage")
            .await
            .expect("unseated")
            .get("credits")
            .is_none()
    );
    let billing = a.get("/v1/billing").await.expect("billing A");
    assert!(billing.get("credits").is_none());
    assert!(billing.get("afterTheFact").is_none());
    assert!(b.get("/v1/budgets").await.is_err());
    let derived = a
        .post("/v1/auth/tokens", json!({"label":"fixture"}))
        .await
        .expect("create key");
    assert_eq!(
        b.get("/v1/auth/tokens").await.expect("other tokens")["tokens"],
        json!([])
    );
    let child = client(derived["token"].as_str().expect("key"));
    assert_eq!(child.get("/v1/spend").await.expect("derived A")["sluiceCalls"], 1);
    assert_eq!(billing["sluiceCalls"], 1);
    assert_eq!(billing["sluiceRecent"][0]["model"], "test-a");
    assert_eq!(billing["sluiceQuota"]["windows"][0]["usedPercent"], 17.5);
    assert_eq!(
        a.get("/v1/spend/calls").await.expect("history A")["calls"][0]["model"],
        "test-a"
    );
    std::fs::remove_dir_all(state_dir).expect("cleanup");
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
    assert_eq!(models["data"][0]["name"], "Claude Sonnet 4.6");
    assert!(models["data"][0]["pricing"].is_null());
    assert_eq!(models["data"][1]["default_for"], json!(["codex"]));
    let claude = authed.get("/v1/anthropic/v1/models").await.expect("Claude catalog");
    assert_eq!(claude["data"].as_array().expect("Claude models array").len(), 1);
    assert_eq!(claude["data"][0]["id"], "claude-sonnet-4-6");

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

    let pending = authed.stream_chat_message(
        &chat_id,
        json!({"content":"payment refused","model":"gpt-5.4"}),
        None,
        |_| {},
    );
    let concurrent = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), mock.pending.notified())
            .await
            .expect("pending upstream");
        let send = authed
            .stream_chat_message(&chat_id, json!({"content":"second","model":"gpt-5.4"}), None, |_| {})
            .await;
        assert!(matches!(send, Err(nexus_client::Error::Core(error)) if error.status == 409));
        let rewind = authed
            .post(&nexus_client::chat::rewind(&chat_id), json!({"messageId":"pending"}))
            .await;
        assert!(matches!(rewind, Err(nexus_client::Error::Core(error)) if error.status == 409));
        mock.release.notify_one();
    };
    let (rejected, ()) = tokio::join!(pending, concurrent);
    assert!(matches!(rejected, Err(nexus_client::Error::Core(error)) if error.status == 402));
    let refused = authed
        .get(&nexus_client::chat::session(&chat_id))
        .await
        .expect("chat after refusal");
    assert_eq!(refused["messages"], json!([]));
    let mut streamed = String::new();
    let outcome = authed
        .stream_chat_message(
            &chat_id,
            json!({ "content": "Check 10.1.2.3 please", "model": "gpt-5.4" }),
            None,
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

    let mut stalled = raw_http
        .post(format!("{bridge_url}{}", nexus_client::chat::messages(&chat_id)))
        .bearer_auth(&grant.token)
        .json(&json!({"content":"stall", "model":"gpt-5.4"}))
        .send()
        .await
        .expect("start stalled chat");
    assert_eq!(stalled.status(), 200);
    assert!(stalled.chunk().await.expect("question receipt").is_some());
    drop(stalled);
    let rewound = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match authed
                .post(&nexus_client::chat::rewind(&chat_id), json!({ "messageId": q_id }))
                .await
            {
                Err(nexus_client::Error::Core(error)) if error.status == 409 => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await
                }
                result => break result.expect("rewind chat"),
            }
        }
    })
    .await
    .expect("disconnect releases the turn even if upstream stalls");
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

#[tokio::test]
async fn sluice_usage_limits_quota_and_enforcement() {
    let temp_dir = std::env::temp_dir().join(format!("sluice-bridge-quota-it-{}", uuid::Uuid::new_v4()));
    let (sluice_url, mock) = spawn_mock_sluice().await;
    *mock.oauth_usage.lock().expect("lock") = Some(json!({
        "five_hour": { "utilization": 15.0, "resets_at": "2026-12-03T20:00:00Z" },
        "seven_day": { "utilization": 38.0, "resets_at": "2026-12-08T00:00:00Z" },
        "limits": [
            { "kind": "session", "percent": 15.0, "resets_at": "2026-12-03T20:00:00Z", "is_active": true },
            { "kind": "weekly_all", "percent": 38.0, "resets_at": "2026-12-08T00:00:00Z", "is_active": true },
            { "kind": "weekly_scoped", "percent": 22.0, "resets_at": "2026-12-08T00:00:00Z", "scope": { "model": { "display_name": "Opus" } } }
        ],
        "extra_usage": { "is_enabled": true, "spend_limit_reached": false }
    }));
    *mock.v1_usage.lock().expect("lock") = Some(json!({
        "rate_limit": {
            "allowed": true,
            "limit_reached": false,
            "primary_window": { "used_percent": 27.0, "limit_window_seconds": 18000, "reset_at": 1_796_340_000 },
            "secondary_window": { "used_percent": 61.0, "limit_window_seconds": 604800, "reset_at": 1_796_740_000 }
        },
        "credits": { "has_credits": false, "unlimited": false, "balance": "0" }
    }));
    *mock.ratelimit_headers.lock().expect("lock") = vec![
        (
            "anthropic-ratelimit-unified-5h-utilization".to_string(),
            "0.42".to_string(),
        ),
        (
            "anthropic-ratelimit-unified-5h-reset".to_string(),
            "1796340000".to_string(),
        ),
    ];

    let bridge_url = spawn_bridge(sluice_url, temp_dir.clone()).await;
    let unauth = Client::new(ClientOptions::new(&bridge_url));
    let started = device::start(&unauth, "sluice-quota-it", None, &bridge_url)
        .await
        .expect("start device");
    unauth
        .post(
            "/v1/auth/device/approve",
            json!({ "user_code": started.user_code, "action": "approve" }),
        )
        .await
        .expect("approve");
    let granted_raw = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await
        .expect("granted");
    let grant = device::Grant::from_answer(&granted_raw);
    let authed = Client::new(ClientOptions {
        api_key: Some(grant.token.clone()),
        ..ClientOptions::new(&bridge_url)
    });

    // 1. tenants/me includes org.billing so Settings -> Billing usage limits unlock.
    let tenant = authed.get(nexus_client::account::TENANT).await.expect("tenant");
    let perms = tenant["permissions"].as_array().expect("permissions");
    assert!(perms.iter().any(|p| p == "org.billing"));

    // 2. GET /v1/spend includes Sluice node windows from /api/oauth/usage, and proxied /v1/anthropic/api/oauth/usage passes JSON through.
    let spend = authed.get(nexus_client::spend::SPEND).await.expect("spend");
    assert_eq!(spend["nexusPays"]["payer"], "sluice_gateway");
    assert_eq!(spend["sluiceQuota"]["source"], "sluice_oauth_usage");
    let windows = spend["sluiceQuota"]["windows"].as_array().expect("windows");
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0]["label"], "Session");
    assert_eq!(windows[2]["label"], "Weekly · Opus");

    let oauth_proxy = authed
        .get("/v1/anthropic/api/oauth/usage")
        .await
        .expect("oauth usage proxy");
    assert_eq!(oauth_proxy["limits"].as_array().expect("limits").len(), 3);

    // 3. Fallback to /v1/usage (Codex) when /api/oauth/usage returns empty limits.
    *mock.oauth_usage.lock().expect("lock") = None;
    let refreshed = authed.get("/v1/sluice/usage?refresh=1").await.expect("refresh sluice");
    assert_eq!(refreshed["source"], "sluice_v1_usage");
    assert_eq!(refreshed["windows"].as_array().expect("v1 windows").len(), 2);

    let oai_usage = authed.get("/v1/openai/v1/usage").await.expect("openai usage proxy");
    assert_eq!(oai_usage["rate_limit"]["primary_window"]["used_percent"], 27.0);

    // 4. Unified rate-limit headers are forwarded back and captured when upstream usage endpoints are empty.
    *mock.v1_usage.lock().expect("lock") = None;
    let raw_http = reqwest::Client::new();
    let msg_resp = raw_http
        .post(format!("{bridge_url}/v1/anthropic/v1/messages"))
        .bearer_auth(&grant.token)
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": false,
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .send()
        .await
        .expect("messages");
    assert_eq!(msg_resp.status(), 200);
    assert_eq!(
        msg_resp
            .headers()
            .get("anthropic-ratelimit-unified-5h-utilization")
            .and_then(|v| v.to_str().ok()),
        Some("0.42")
    );
    let from_headers = authed.get("/v1/sluice/usage?refresh=1").await.expect("header fallback");
    assert_eq!(from_headers["source"], "sluice_headers");
    assert_eq!(from_headers["windows"][0]["usedPercent"], 42.0);

    // 5. Budget, Billing & Analytics contract + ETag concurrency guard + 402 enforcement.
    let org_b = authed
        .post(
            nexus_client::account::ORG_BUDGET,
            json!({ "budgetUsdDecimal": "50.00" }),
        )
        .await
        .expect("post org budget");
    assert_eq!(org_b["budgetUsdDecimal"], "50.000000");

    let def_b = authed
        .put(
            nexus_client::spend::PERSON_DEFAULT_BUDGET,
            json!({ "monthlyUsdDecimal": "20.00" }),
        )
        .await
        .expect("put default budget");
    assert_eq!(def_b["monthlyUsdDecimal"], "20.000000");

    let own_resp = raw_http
        .get(format!("{bridge_url}{}", nexus_client::spend::OWN_BUDGET))
        .bearer_auth(&grant.token)
        .send()
        .await
        .expect("own budget");
    assert_eq!(own_resp.status(), 200);
    let etag = own_resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .expect("own budget etag")
        .to_string();
    let own_json: Value = own_resp.json().await.expect("own json");
    assert_eq!(own_json["limitUsdDecimal"], "20.000000");

    // Stale If-Match -> 412
    let stale_put = raw_http
        .put(format!("{bridge_url}/v1/people/usr_sluice_local/budget"))
        .bearer_auth(&grant.token)
        .header("if-match", "\"999\"")
        .json(&json!({ "monthlyUsdDecimal": "0.00" }))
        .send()
        .await
        .expect("stale put");
    assert_eq!(stale_put.status(), 412);

    // Valid If-Match -> sets limit to $0.00 so next inference call is blocked with 402
    let zero_put = raw_http
        .put(format!("{bridge_url}/v1/people/usr_sluice_local/budget"))
        .bearer_auth(&grant.token)
        .header("if-match", &etag)
        .json(&json!({ "monthlyUsdDecimal": "0.00" }))
        .send()
        .await
        .expect("zero put");
    assert_eq!(zero_put.status(), 200);

    let blocked = raw_http
        .post(format!("{bridge_url}/v1/anthropic/v1/messages"))
        .bearer_auth(&grant.token)
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": false,
            "messages": [{ "role": "user", "content": "blocked?" }]
        }))
        .send()
        .await
        .expect("blocked msg");
    assert_eq!(blocked.status(), 402);

    let budgets = authed.get(nexus_client::spend::BUDGETS).await.expect("budgets");
    assert_eq!(budgets["scope"], "org");
    assert_eq!(budgets["people"][0]["atLimit"], true);

    let atf = authed
        .put(
            nexus_client::billing::AFTER_THE_FACT,
            json!({ "enabled": true, "limitUsd": "125.00" }),
        )
        .await
        .expect("put after the fact");
    assert_eq!(atf["afterTheFact"]["enabled"], true);
    assert_eq!(atf["afterTheFact"]["limitUsd"], "125.00");

    let billing = authed.get(nexus_client::billing::SUMMARY).await.expect("billing");
    assert_eq!(billing["afterTheFact"]["limitUsd"], "125.00");
    assert!(billing.get("defaultPaymentMethod").is_none());
    assert_eq!(billing["sluiceQuota"]["source"], "sluice_headers");

    let usage = authed
        .get("/v1/analytics/usage?groupBy=model")
        .await
        .expect("analytics usage");
    assert_eq!(usage["scope"], "sluice_local_key");
    assert_eq!(usage["groupBy"], "model");
    assert!(usage["totals"].get("spentUsd").is_none());
    assert!(usage["totals"]["calls"].as_u64().unwrap_or(0) >= 1);

    // Clear person limit via Nexus client (handles ETag automatically) and confirm inference unblocks.
    authed
        .put(
            &nexus_client::spend::person_budget("usr_sluice_local"),
            json!({ "monthlyUsd": null }),
        )
        .await
        .expect("clear person limit");
    let unblocked = raw_http
        .post(format!("{bridge_url}/v1/anthropic/v1/messages"))
        .bearer_auth(&grant.token)
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": false,
            "messages": [{ "role": "user", "content": "unblocked" }]
        }))
        .send()
        .await
        .expect("unblocked msg");
    assert_eq!(unblocked.status(), 200);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let limits_mode = std::fs::metadata(temp_dir.join("limits.json"))
            .expect("limits.json")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(limits_mode, 0o600);
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[derive(Clone, Default)]
struct MockPortalState {
    poll_step: Arc<Mutex<u32>>,
    mode: Arc<Mutex<String>>,
    redeemed: Arc<Mutex<bool>>,
    seen_start_devices: Arc<Mutex<Vec<String>>>,
    seen_poll_count: Arc<Mutex<u32>>,
    seen_gateway_keys: Arc<Mutex<Vec<String>>>,
    seen_masked_bodies: Arc<Mutex<Vec<Value>>>,
}

async fn portal_device_start(State(st): State<MockPortalState>, Json(body): Json<Value>) -> Response {
    let dev = body.get("device").and_then(Value::as_str).unwrap_or("").to_string();
    st.seen_start_devices.lock().expect("lock").push(dev);
    Json(json!({
        "user_code": "4WMK-3B7Q",
        "device_code": "up_dev_secret_999",
        "verify_url": "/portal/device",
        "verify_url_complete": "/portal/device?code=4WMK-3B7Q",
        "interval": 5,
        "expires_in": 600,
    }))
    .into_response()
}

async fn portal_device_poll(State(st): State<MockPortalState>, Json(body): Json<Value>) -> Response {
    let mut polls = st.seen_poll_count.lock().expect("lock");
    *polls += 1;
    drop(polls);

    assert_eq!(
        body.get("device_code").and_then(Value::as_str),
        Some("up_dev_secret_999")
    );
    let mode = st.mode.lock().expect("lock").clone();
    match mode.as_str() {
        "denied" => return Json(json!({ "status": "denied" })).into_response(),
        "expired" => return (StatusCode::NOT_FOUND, Json(json!({ "error": "expired" }))).into_response(),
        _ => {}
    }

    let mut redeemed = st.redeemed.lock().expect("lock");
    if *redeemed {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "already redeemed" }))).into_response();
    }
    let mut step = st.poll_step.lock().expect("lock");
    *step += 1;
    match *step {
        1 => Json(json!({ "status": "pending" })).into_response(),
        2 => {
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "status": "slow_down", "error": "轮询过快" })),
            )
                .into_response();
            resp.headers_mut().insert("retry-after", HeaderValue::from_static("6"));
            resp
        }
        _ => {
            *redeemed = true;
            Json(json!({
                "status": "approved",
                "raw": "sk-ap-portal-user-secret-123",
                "key": { "id": 7, "name": "sluice-mac" },
                "username": "alice",
                "channel": { "id": 42, "name": "Pro Pool" },
                "mode": "carpool",
            }))
            .into_response()
        }
    }
}

async fn portal_gw_messages(
    State(st): State<MockPortalState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    st.seen_gateway_keys.lock().expect("lock").push(key);
    st.seen_masked_bodies.lock().expect("lock").push(body.clone());
    let text = body["messages"][0]["content"].as_str().unwrap_or("");
    let sse = format!(
        "data: {{\"type\":\"content_block_delta\",\"delta\":{{\"text\":\"{}\"}}}}\n\n",
        text.replace('"', "\\\"")
    );
    let mut resp = Response::new(Body::from(sse));
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    resp
}

async fn portal_gw_oauth_usage(State(st): State<MockPortalState>, headers: HeaderMap) -> Response {
    let key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    st.seen_gateway_keys.lock().expect("lock").push(key);
    Json(json!({
        "limits": [
            { "kind": "session", "group": "g1", "percent": 22.5, "resets_at": "2026-12-03T18:00:00Z", "is_active": true }
        ],
        "extra_usage": { "is_enabled": false, "spend_limit_reached": false }
    }))
    .into_response()
}

async fn mock_statement(headers: HeaderMap, Json(body): Json<Value>) -> Response {
    assert_eq!(headers["authorization"], "Bearer sk-ap-portal-user-secret-123");
    let id = "a".repeat(32);
    if body["action"] == "start" {
        return Json(json!({"id":id,"private":"hidden"})).into_response();
    }
    if body["id"] != id {
        return StatusCode::NOT_FOUND.into_response();
    }
    if body["proof"] != "b".repeat(64) {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(json!({"currency":"CNY","balance_micro":3456789,"private":"hidden",
        "entries":[{"delta_micro":-11,"created_at":1700000000,"memo":"hidden"}]}))
    .into_response()
}

async fn spawn_mock_portal_and_gateway(mode: &str) -> (String, MockPortalState) {
    let st = MockPortalState::default();
    *st.mode.lock().expect("lock") = mode.to_string();
    let app = Router::new()
        .route("/portal/api/device/start", post(portal_device_start))
        .route("/portal/api/device/poll", post(portal_device_poll))
        .route("/portal/api/device/statement", post(mock_statement))
        .route("/v1/messages", post(portal_gw_messages))
        .route("/api/oauth/usage", get(portal_gw_oauth_usage))
        .route("/v1/models", get(mock_models))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("portal bind");
    let addr = listener.local_addr().expect("portal addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), st)
}

#[tokio::test]
async fn portal_device_login_issues_per_user_key_and_identity() {
    let temp_dir = std::env::temp_dir().join(format!("sluice-portal-it-{}", uuid::Uuid::new_v4()));
    let (portal_url, mock_portal) = spawn_mock_portal_and_gateway("happy").await;

    let cfg = BridgeConfig {
        sluice_url: portal_url.clone(),
        portal_url: Some(portal_url.clone()),
        auth_mode: AuthMode::Auto,
        sluice_api_key: None,
        listen_addr: "127.0.0.1:0".to_string(),
        public_url: None,
        state_dir: temp_dir.clone(),
        privacy_mask: true,
        custom_mask_terms: Vec::new(),
        auto_approve: false,
    };
    let state = BridgeState::new(cfg).expect("bridge state");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bridge bind");
    let addr = listener.local_addr().expect("bridge addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });
    let bridge_url = format!("http://{addr}");

    let raw_http = reqwest::Client::new();
    let health: Value = raw_http
        .get(format!("{bridge_url}/healthz"))
        .send()
        .await
        .expect("healthz")
        .json()
        .await
        .expect("health json");
    assert_eq!(health["ok"], true);
    assert_eq!(health["authMode"], "portal");
    assert_eq!(health["portalConfigured"], true);

    let unauth = Client::new(ClientOptions::new(&bridge_url));
    let started = device::start(&unauth, "sluice@macbook", None, &bridge_url)
        .await
        .expect("start portal device");
    assert_eq!(started.user_code, "4WMK-3B7Q");
    assert!(started.device_code.starts_with("dev_"));
    assert_ne!(started.device_code, "up_dev_secret_999");
    assert_eq!(started.link, format!("{portal_url}/portal/device?code=4WMK-3B7Q"));
    assert_eq!(started.interval, 5.0);

    // Poll 1 -> pending
    let r1 = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await;
    assert!(matches!(device::classify(r1, 5.0, false), device::Poll::Pending));

    // Poll 2 -> 429 Retry-After: 6 -> SlowDown(6.0)
    let r2 = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await;
    assert!(matches!(device::classify(r2, 5.0, false), device::Poll::SlowDown(s) if (s - 6.0).abs() < 0.01));

    // Poll 3 -> approved -> local nxp_sluice_* token with alice / Pro Pool
    let r3 = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await;
    let device::Poll::Granted(granted_raw) = device::classify(r3, 6.0, false) else {
        panic!("expected Poll::Granted on poll 3");
    };
    let grant = device::Grant::from_answer(&granted_raw);
    assert!(grant.token.starts_with("nxp_sluice_"));
    assert_eq!(grant.user["name"], "alice");
    assert_eq!(grant.tenant["name"], "Pro Pool");

    // Poll 4 -> idempotent local cache (does NOT hit upstream 404)
    let r4 = unauth
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await
        .expect("cached repoll");
    assert_eq!(r4["access_token"], grant.token);
    assert_eq!(*mock_portal.seen_poll_count.lock().expect("lock"), 3);

    // Identity endpoints & token list (must never leak raw upstream key)
    let authed = Client::new(ClientOptions {
        api_key: Some(grant.token.clone()),
        ..ClientOptions::new(&bridge_url)
    });
    let whoami = authed.get(nexus_client::devices::WHOAMI).await.expect("whoami");
    assert_eq!(whoami["name"], "alice");
    assert_eq!(whoami["authSource"], "portal");

    let tenant = authed.get(nexus_client::account::TENANT).await.expect("tenant");
    assert_eq!(tenant["user"]["name"], "alice");
    assert_eq!(tenant["tenant"]["name"], "Pro Pool");

    let tokens_json = authed.get("/v1/auth/tokens").await.expect("list tokens");
    let tokens_str = serde_json::to_string(&tokens_json).expect("serialize");
    assert!(!tokens_str.contains("sk-ap-portal-user-secret-123"));

    let statement = nexus_client::billing::STATEMENT;
    let start = json!({"action":"start","proof":"b".repeat(64)});
    let pending = authed.post(statement, start.clone()).await.expect("start statement");
    assert_eq!(pending, json!({"id":"a".repeat(32)}));
    let derived = authed
        .post("/v1/auth/tokens", json!({"label":"child"}))
        .await
        .expect("derived");
    let send = |token: &str, body: Value| {
        raw_http
            .post(format!("{bridge_url}{statement}"))
            .bearer_auth(token)
            .json(&body)
            .send()
    };
    assert_eq!(
        send(derived["token"].as_str().expect("derived token"), start.clone())
            .await
            .expect("derived token response")
            .status(),
        403
    );
    for (id, proof, status) in [("a", "c", 403), ("d", "b", 502)] {
        let body = json!({"action":"read", "id":id.repeat(32),"proof":proof.repeat(64)});
        assert_eq!(
            send(&grant.token, body).await.expect("read error response").status(),
            status
        );
    }
    let read = json!({"action":"read", "id":pending["id"],"proof":start["proof"]});
    let reply = send(&grant.token, read).await.expect("statement response");
    assert_eq!(reply.headers()["cache-control"], "no-store");
    assert_eq!(
        reply.json::<Value>().await.expect("statement JSON"),
        json!({"currency":"CNY","balance_micro":3456789,
        "entries":[{"delta_micro":-11,"created_at":1700000000}]})
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(temp_dir.join("tokens.json"))
            .expect("tokens.json")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Usage & inference forward user's approved raw key, and privacy masker scrubs it if echoed
    let sluice_usage = authed.get("/v1/sluice/usage?refresh=1").await.expect("sluice usage");
    assert_eq!(sluice_usage["source"], "sluice_oauth_usage");
    assert_eq!(sluice_usage["windows"][0]["usedPercent"], 22.5);

    let msg_resp = raw_http
        .post(format!("{bridge_url}/v1/anthropic/v1/messages"))
        .bearer_auth(&grant.token)
        .json(&json!({
            "model": "claude-sonnet-4-6",
            "stream": true,
            "messages": [{ "role": "user", "content": "leak check sk-ap-portal-user-secret-123 end" }]
        }))
        .send()
        .await
        .expect("anthropic msg");
    assert_eq!(msg_resp.status(), 200);
    let _ = msg_resp.bytes().await.expect("bytes");

    let seen_keys = mock_portal.seen_gateway_keys.lock().expect("lock").clone();
    assert!(seen_keys.iter().all(|k| k == "sk-ap-portal-user-secret-123"));
    assert!(seen_keys.len() >= 2);
    let masked_bodies = mock_portal.seen_masked_bodies.lock().expect("lock").clone();
    let forwarded = serde_json::to_string(&masked_bodies).expect("json");
    assert!(!forwarded.contains("sk-ap-portal-user-secret-123"));

    let id = tokens_json["tokens"][0]["id"].as_str().expect("device token ID");
    raw_http
        .delete(format!("{bridge_url}/v1/auth/tokens/{id}"))
        .bearer_auth(&grant.token)
        .send()
        .await
        .expect("revocation response")
        .error_for_status()
        .expect("revoke device");
    assert_eq!(
        send(&grant.token, start)
            .await
            .expect("revoked token response")
            .status(),
        401
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn portal_device_login_handles_denied_expired_and_auth_mode_fallback() {
    // 1. Denied + AuthMode::Portal fallback to sluice_url without explicit portal_url
    let temp_denied = std::env::temp_dir().join(format!("sluice-portal-deny-{}", uuid::Uuid::new_v4()));
    let (portal_denied, _) = spawn_mock_portal_and_gateway("denied").await;
    let state_denied = BridgeState::new(BridgeConfig {
        sluice_url: portal_denied,
        portal_url: None,
        auth_mode: AuthMode::Portal,
        state_dir: temp_denied.clone(),
        ..BridgeConfig::default()
    })
    .expect("denied state");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state_denied)).await;
    });
    let client_denied = Client::new(ClientOptions::new(&format!("http://{addr}")));
    let rejected = reqwest::Client::new()
        .get(format!("http://{addr}{}", nexus_client::agent_routes::SESSIONS))
        .bearer_auth("sk-fixture-unverified")
        .send()
        .await
        .expect("direct key");
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
    let started = device::start(&client_denied, "deny-test", None, &format!("http://{addr}"))
        .await
        .expect("start deny");
    let res = client_denied
        .post(device::TOKEN_PATH, device::token_body(&started.device_code))
        .await;
    assert!(matches!(device::classify(res, 5.0, false), device::Poll::Denied));

    // 2. Expired (404 upstream)
    let temp_exp = std::env::temp_dir().join(format!("sluice-portal-exp-{}", uuid::Uuid::new_v4()));
    let (portal_exp, _) = spawn_mock_portal_and_gateway("expired").await;
    let state_exp = BridgeState::new(BridgeConfig {
        sluice_url: portal_exp.clone(),
        portal_url: Some(portal_exp),
        state_dir: temp_exp.clone(),
        ..BridgeConfig::default()
    })
    .expect("exp state");
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind2");
    let addr2 = listener2.local_addr().expect("addr2");
    tokio::spawn(async move {
        let _ = axum::serve(listener2, router(state_exp)).await;
    });
    let client_exp = Client::new(ClientOptions::new(&format!("http://{addr2}")));
    let started_exp = device::start(&client_exp, "exp-test", None, &format!("http://{addr2}"))
        .await
        .expect("start exp");
    let res_exp = client_exp
        .post(device::TOKEN_PATH, device::token_body(&started_exp.device_code))
        .await;
    assert!(matches!(device::classify(res_exp, 5.0, false), device::Poll::Expired));

    let _ = std::fs::remove_dir_all(&temp_denied);
    let _ = std::fs::remove_dir_all(&temp_exp);
}
