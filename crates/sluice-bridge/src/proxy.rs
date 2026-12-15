use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use serde_json::{Value, json};

use crate::control_plane::fetch_catalog_models;
use crate::privacy_mask::{StreamingUnmasker, restore_with_map};
use crate::quota;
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

pub async fn anthropic_oauth_usage(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let upstream_key = state.upstream_api_key(Some(&token)).await;
    if let Some(key) = upstream_key.as_deref() {
        let url = format!("{}/api/oauth/usage", state.config.sluice_url);
        if let Ok(resp) = state
            .http
            .get(&url)
            .header("x-api-key", key)
            .bearer_auth(key)
            .timeout(Duration::from_secs(4))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(body) = resp.json::<Value>().await
        {
            quota::ingest_oauth_usage_json(&state, key, &body).await;
            return Json(body).into_response();
        }
    }

    if let Some((owner, at, observed)) = state.inner.lock().await.observed_header_quota.clone()
        && upstream_key.is_some_and(|key| state.scope(&key) == owner)
        && at.elapsed() < Duration::from_secs(15)
    {
        let mut out = serde_json::Map::new();
        let mut limits = Vec::new();
        for w in observed {
            let resets_rfc = w.resets_at.and_then(|ms| {
                time::OffsetDateTime::from_unix_timestamp_nanos((ms as i128) * 1_000_000)
                    .ok()
                    .and_then(|dt| dt.format(&time::format_description::well_known::Rfc3339).ok())
            });
            let kind = if w.label == "Session" {
                out.insert(
                    "five_hour".to_string(),
                    json!({ "utilization": w.used_percent, "resets_at": resets_rfc }),
                );
                "session"
            } else {
                out.insert(
                    "seven_day".to_string(),
                    json!({ "utilization": w.used_percent, "resets_at": resets_rfc }),
                );
                "weekly_all"
            };
            limits.push(json!({
                "kind": kind,
                "percent": w.used_percent,
                "resets_at": resets_rfc,
                "is_active": true,
            }));
        }
        out.insert("limits".to_string(), Value::Array(limits));
        return Json(Value::Object(out)).into_response();
    }

    api_error(
        StatusCode::BAD_GATEWAY,
        "usage_unavailable",
        "Sluice usage unavailable.",
    )
}

pub async fn openai_usage(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let upstream_key = state.upstream_api_key(Some(&token)).await;
    if let Some(key) = upstream_key {
        let url = format!("{}/v1/usage", state.config.sluice_url);
        if let Ok(resp) = state
            .http
            .get(&url)
            .bearer_auth(&key)
            .header("x-api-key", &key)
            .timeout(Duration::from_secs(4))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(mut body) = resp.json::<Value>().await
        {
            quota::ingest_v1_usage_json(&state, &key, &body).await;
            // Sluice's compatibility endpoint hardcodes credits.balance to "0".
            if let Some(object) = body.as_object_mut() {
                object.remove("credits");
            }
            return Json(body).into_response();
        }
    }

    api_error(
        StatusCode::BAD_GATEWAY,
        "usage_unavailable",
        "Sluice usage unavailable.",
    )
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
    product_tag: &'static str,
) -> Response {
    let presented_token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    if let Err((spent, limit, code)) = state.check_usage_limit().await {
        return (
            StatusCode::PAYMENT_REQUIRED,
            Json(json!({
                "error": {
                    "code": code,
                    "message": format!(
                        "Local bridge limit reached (${spent:.2} / ${limit:.2}). Contact the bridge operator."
                    ),
                    "type": "billing_error",
                }
            })),
        )
            .into_response();
    }
    let Some(upstream_key) = state.upstream_api_key(Some(&presented_token)).await else {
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
            state
                .record_spend_call(state.scope(&upstream_key), product_tag, None, &model_name, "error", 0.0)
                .await;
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
    let rate_limit_headers: Vec<(HeaderName, HeaderValue)> = upstream_resp
        .headers()
        .iter()
        .filter(|(name, _)| {
            let lower = name.as_str().to_ascii_lowercase();
            lower.starts_with("anthropic-ratelimit-") || lower.starts_with("x-ratelimit-")
        })
        .filter_map(|(name, value)| {
            let hdr_name = HeaderName::from_bytes(name.as_str().as_bytes()).ok()?;
            let hdr_val = HeaderValue::from_bytes(value.as_bytes()).ok()?;
            Some((hdr_name, hdr_val))
        })
        .collect();
    let scope = state.scope(&upstream_key);
    if status.is_success() {
        quota::record_observed_headers(&state, &scope, upstream_resp.headers()).await;
    }

    if !status.is_success() || !is_stream {
        let body = upstream_resp.bytes().await;
        let outcome = if status.is_success() && body.is_ok() {
            "ok"
        } else {
            "error"
        };
        state
            .record_spend_call(scope, product_tag, None, &model_name, outcome, 0.0)
            .await;
        let raw_bytes = match body {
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
        attach_bridge_headers(response.headers_mut(), masked_count, &rate_limit_headers);
        return response;
    }

    let upstream = tracked_stream(state, scope, product_tag, model_name, upstream_resp);
    let stream = build_unmasked_stream(upstream, mask_map);
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    response.headers_mut().insert(
        CONTENT_TYPE,
        content_type.unwrap_or_else(|| HeaderValue::from_static("text/event-stream")),
    );
    attach_bridge_headers(response.headers_mut(), masked_count, &rate_limit_headers);
    response
}

fn attach_bridge_headers(
    headers: &mut HeaderMap,
    masked_count: usize,
    rate_limit_headers: &[(HeaderName, HeaderValue)],
) {
    if masked_count > 0
        && let Ok(val) = HeaderValue::from_str(&masked_count.to_string())
    {
        headers.insert("x-sluice-masked-count", val);
    }
    for (name, val) in rate_limit_headers {
        headers.insert(name.clone(), val.clone());
    }
}

pub(crate) fn tracked_stream(
    state: BridgeState,
    scope: String,
    product: &'static str,
    model: String,
    response: reqwest::Response,
) -> futures::stream::BoxStream<'static, Result<Bytes, reqwest::Error>> {
    futures::stream::unfold(Some((state, scope, model, response)), move |input| async move {
        let (state, scope, model, mut response) = input?;
        match response.chunk().await {
            Ok(Some(chunk)) => Some((Ok(chunk), Some((state, scope, model, response)))),
            result => {
                let outcome = if result.is_ok() { "ok" } else { "error" };
                state
                    .record_spend_call(scope, product, None, &model, outcome, 0.0)
                    .await;
                result.err().map(|err| (Err(err), None))
            }
        }
    })
    .boxed()
}

fn build_unmasked_stream(
    upstream_stream: futures::stream::BoxStream<'static, Result<Bytes, reqwest::Error>>,
    mask_map: HashMap<String, String>,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send {
    let unmasker = StreamingUnmasker::new(mask_map);
    futures::stream::unfold(
        (upstream_stream, unmasker, false),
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
