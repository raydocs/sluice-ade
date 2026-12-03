use std::collections::HashMap;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use serde_json::{Value, json};

use crate::control_plane::fetch_catalog_models;
use crate::privacy_mask::{StreamingUnmasker, restore_with_map};
use crate::state::{BridgeState, api_error};

#[derive(Debug, Clone, Copy)]
enum UpstreamProtocol {
    Anthropic,
    OpenAi,
}

pub async fn anthropic_messages(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    forward_inference(
        state,
        headers,
        body,
        "/v1/messages",
        UpstreamProtocol::Anthropic,
        "anthropic",
    )
    .await
}

pub async fn anthropic_count_tokens(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    forward_inference(
        state,
        headers,
        body,
        "/v1/messages/count_tokens",
        UpstreamProtocol::Anthropic,
        "anthropic",
    )
    .await
}

pub async fn anthropic_models(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let models = fetch_catalog_models(&state, Some(&token)).await;
    let filtered: Vec<Value> = models
        .into_iter()
        .filter(|m| m.get("owned_by").and_then(Value::as_str) == Some("anthropic"))
        .map(|m| {
            json!({
                "id": m["id"],
                "display_name": m["name"],
                "type": "model",
            })
        })
        .collect();
    Json(json!({ "data": filtered, "has_more": false })).into_response()
}

pub async fn openai_responses(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    forward_inference(
        state,
        headers,
        body,
        "/v1/responses",
        UpstreamProtocol::OpenAi,
        "openai-responses",
    )
    .await
}

pub async fn openai_chat_completions(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    forward_inference(
        state,
        headers,
        body,
        "/v1/chat/completions",
        UpstreamProtocol::OpenAi,
        "openai-completions",
    )
    .await
}

pub async fn openai_models(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let models = fetch_catalog_models(&state, Some(&token)).await;
    Json(json!({ "object": "list", "data": models })).into_response()
}

async fn forward_inference(
    state: BridgeState,
    headers: HeaderMap,
    mut body: Value,
    upstream_path: &str,
    protocol: UpstreamProtocol,
    product_tag: &str,
) -> Response {
    let presented_token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let Some(upstream_key) = state.upstream_api_key(Some(&presented_token)) else {
        return api_error(
            StatusCode::BAD_GATEWAY,
            "provider_key_required",
            "SLUICE_API_KEY is not configured and no upstream key was supplied.",
        );
    };

    let session_id = headers
        .get("x-nexus-session")
        .or_else(|| headers.get("x-session-id"))
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();

    let model_name = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let (masked_count, mask_map) = state.mask_payload_for_session(&session_id, &mut body).await;

    let url = format!("{}{}", state.config.sluice_url, upstream_path);
    let mut req = state.http.post(&url).json(&body);

    match protocol {
        UpstreamProtocol::Anthropic => {
            req = req.header("x-api-key", &upstream_key);
            let version = headers
                .get("anthropic-version")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("2023-06-01");
            req = req.header("anthropic-version", version);
            if let Some(beta) = headers.get("anthropic-beta").and_then(|v| v.to_str().ok()) {
                req = req.header("anthropic-beta", beta);
            }
        }
        UpstreamProtocol::OpenAi => {
            req = req.header(AUTHORIZATION, format!("Bearer {upstream_key}"));
        }
    }
    if session_id != "default" {
        req = req
            .header("x-nexus-session", &session_id)
            .header("x-session-id", &session_id);
    }

    let upstream_resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                &format!("Failed to reach Sluice at {}: {err}", state.config.sluice_url),
            );
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = upstream_resp.headers().get(CONTENT_TYPE).cloned();
    let retry_after = upstream_resp.headers().get(RETRY_AFTER).cloned();

    let status_label = if status.is_success() { "ok" } else { "error" };
    state
        .record_spend_call(product_tag, None, &model_name, status_label, 0.0)
        .await;

    if !status.is_success() || !is_stream {
        let raw_bytes = match upstream_resp.bytes().await {
            Ok(b) => b,
            Err(err) => {
                return api_error(
                    StatusCode::BAD_GATEWAY,
                    "upstream_error",
                    &format!("Error reading Sluice response: {err}"),
                );
            }
        };
        let body_bytes = if mask_map.is_empty() {
            raw_bytes
        } else {
            let text = String::from_utf8_lossy(&raw_bytes);
            Bytes::from(restore_with_map(&mask_map, &text))
        };
        let mut response = Response::new(Body::from(body_bytes));
        *response.status_mut() = status;
        if let Some(ct) = content_type {
            response.headers_mut().insert(CONTENT_TYPE, ct);
        } else {
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        if let Some(ra) = retry_after {
            response.headers_mut().insert(RETRY_AFTER, ra);
        }
        if masked_count > 0
            && let Ok(val) = HeaderValue::from_str(&masked_count.to_string())
        {
            response.headers_mut().insert("x-sluice-masked-count", val);
        }
        return response;
    }

    let stream = build_unmasked_stream(upstream_resp, mask_map);
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    response.headers_mut().insert(
        CONTENT_TYPE,
        content_type.unwrap_or_else(|| HeaderValue::from_static("text/event-stream")),
    );
    if masked_count > 0
        && let Ok(val) = HeaderValue::from_str(&masked_count.to_string())
    {
        response.headers_mut().insert("x-sluice-masked-count", val);
    }
    response
}

fn build_unmasked_stream(
    upstream_resp: reqwest::Response,
    mask_map: HashMap<String, String>,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send {
    let upstream_stream = upstream_resp.bytes_stream();
    let unmasker = StreamingUnmasker::new(mask_map);
    futures::stream::unfold(
        (Box::pin(upstream_stream), unmasker, false),
        |(mut stream, mut unmasker, done)| async move {
            if done {
                return None;
            }
            loop {
                match stream.next().await {
                    Some(Ok(chunk)) => {
                        let out = unmasker.push_bytes(&chunk);
                        if !out.is_empty() {
                            return Some((Ok(Bytes::from(out)), (stream, unmasker, false)));
                        }
                    }
                    Some(Err(err)) => {
                        return Some((Err(std::io::Error::other(err.to_string())), (stream, unmasker, true)));
                    }
                    None => {
                        let tail = unmasker.finish();
                        if tail.is_empty() {
                            return None;
                        }
                        return Some((Ok(Bytes::from(tail)), (stream, unmasker, true)));
                    }
                }
            }
        },
    )
}
