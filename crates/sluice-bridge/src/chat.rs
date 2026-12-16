use std::collections::HashMap;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, ETAG, IF_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::control_plane::fetch_catalog_models;
use crate::privacy_mask::StreamingUnmasker;
use crate::state::{AccountScope, BridgeState, ChatMessageRecord, ChatSessionRecord, api_error, etag_string};
use crate::store::now_rfc3339;

#[derive(Debug, Deserialize)]
pub struct ListChatsQuery {
    pub limit: Option<usize>,
    pub archived: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateChatRequest {
    pub title: Option<String>,
    pub team: Option<String>,
    pub web_search: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchChatRequest {
    pub title: Option<String>,
    pub archived: Option<bool>,
    pub web_search: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct RewindChatRequest {
    #[serde(rename = "messageId")]
    pub message_id: String,
}

pub async fn list_sessions(
    State(state): State<BridgeState>,
    AccountScope(scope): AccountScope,
    Query(query): Query<ListChatsQuery>,
) -> Response {
    let inner = state.inner.lock().await;
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let archived_filter = query.archived.as_deref();
    let sessions: Vec<Value> = inner
        .chat_sessions
        .iter()
        .filter(|s| s.scope == scope)
        .filter(|s| match archived_filter {
            Some("only") => s.archived,
            Some("exclude") => !s.archived,
            _ => true,
        })
        .take(limit)
        .map(session_summary_json)
        .collect();
    Json(json!({ "sessions": sessions })).into_response()
}

pub async fn create_session(
    State(state): State<BridgeState>,
    AccountScope(scope): AccountScope,
    Json(body): Json<CreateChatRequest>,
) -> Response {
    let now = now_rfc3339();
    let id = format!("chs_{}", uuid::Uuid::new_v4().simple());
    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("New Chat")
        .to_string();
    let session = ChatSessionRecord {
        turn: Default::default(),
        scope,
        id: id.clone(),
        title,
        archived: false,
        web_search: body.web_search.unwrap_or(false),
        team: body.team,
        created_at: now.clone(),
        updated_at: now,
        etag_version: 1,
        messages: Vec::new(),
    };
    let summary = session_summary_json(&session);
    let mut inner = state.inner.lock().await;
    inner.chat_sessions.insert(0, session);
    let snapshot = inner.chat_sessions.clone();
    drop(inner);
    state.persist_chat_sessions(&snapshot).await;

    (StatusCode::CREATED, Json(summary)).into_response()
}

pub async fn get_session(
    State(state): State<BridgeState>,
    AccountScope(scope): AccountScope,
    Path(id): Path<String>,
) -> Response {
    let inner = state.inner.lock().await;
    let Some(session) = inner.chat_sessions.iter().find(|s| s.id == id && s.scope == scope) else {
        return api_error(StatusCode::NOT_FOUND, "session_not_found", "Chat session not found.");
    };
    let etag = etag_string(session.etag_version);
    let body = session_detail_json(session);
    drop(inner);

    let mut resp = Json(body).into_response();
    if let Ok(val) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn patch_session(
    State(state): State<BridgeState>,
    AccountScope(scope): AccountScope,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PatchChatRequest>,
) -> Response {
    let mut inner = state.inner.lock().await;
    let Some(session) = inner.chat_sessions.iter_mut().find(|s| s.id == id && s.scope == scope) else {
        return api_error(StatusCode::NOT_FOUND, "session_not_found", "Chat session not found.");
    };
    let expected = etag_string(session.etag_version);
    if let Some(if_match) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok())
        && if_match.trim() != expected
    {
        return api_error(
            StatusCode::PRECONDITION_FAILED,
            "version_mismatch",
            "Chat modified concurrently.",
        );
    }
    if let Some(title) = body.title {
        session.title = title;
    }
    if let Some(archived) = body.archived {
        session.archived = archived;
    }
    if let Some(web_search) = body.web_search {
        session.web_search = web_search;
    }
    session.updated_at = now_rfc3339();
    session.etag_version += 1;
    let etag = etag_string(session.etag_version);
    let detail = session_detail_json(session);
    let snapshot = inner.chat_sessions.clone();
    drop(inner);
    state.persist_chat_sessions(&snapshot).await;

    let mut resp = Json(detail).into_response();
    if let Ok(val) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn delete_session(
    State(state): State<BridgeState>,
    AccountScope(scope): AccountScope,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let mut inner = state.inner.lock().await;
    let Some(pos) = inner.chat_sessions.iter().position(|s| s.id == id && s.scope == scope) else {
        return api_error(StatusCode::NOT_FOUND, "session_not_found", "Chat session not found.");
    };
    if let Some(if_match) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok()) {
        let expected = etag_string(inner.chat_sessions[pos].etag_version);
        if if_match.trim() != expected {
            return api_error(
                StatusCode::PRECONDITION_FAILED,
                "version_mismatch",
                "Chat modified concurrently.",
            );
        }
    }
    inner.chat_sessions.remove(pos);
    let snapshot = inner.chat_sessions.clone();
    drop(inner);
    state.persist_chat_sessions(&snapshot).await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn rewind_session(
    State(state): State<BridgeState>,
    AccountScope(scope): AccountScope,
    Path(id): Path<String>,
    Json(body): Json<RewindChatRequest>,
) -> Response {
    let mut inner = state.inner.lock().await;
    let Some(session) = inner.chat_sessions.iter_mut().find(|s| s.id == id && s.scope == scope) else {
        return api_error(StatusCode::NOT_FOUND, "session_not_found", "Chat session not found.");
    };
    let Ok(_turn) = session.turn.clone().try_lock_owned() else {
        return api_error(
            StatusCode::CONFLICT,
            "chat_busy",
            "Wait for the current answer before rewinding.",
        );
    };
    let Some(idx) = session.messages.iter().position(|m| m.id == body.message_id) else {
        return api_error(StatusCode::NOT_FOUND, "message_not_found", "Target message not found.");
    };
    session.messages.truncate(idx);
    session.updated_at = now_rfc3339();
    session.etag_version += 1;
    let detail = session_detail_json(session);
    let snapshot = inner.chat_sessions.clone();
    drop(inner);
    state.persist_chat_sessions(&snapshot).await;
    Json(detail).into_response()
}

pub async fn suggest_next(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "suggestion": Value::Null })).into_response()
}

pub async fn send_message(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let presented_token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let Some(upstream_key) = state.upstream_api_key(Some(&presented_token)).await else {
        return api_error(
            StatusCode::BAD_GATEWAY,
            "provider_key_required",
            "SLUICE_API_KEY is not configured.",
        );
    };

    let content = body.get("content").and_then(Value::as_str).unwrap_or("").to_string();
    if content.trim().is_empty() {
        return api_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Message content cannot be empty.",
        );
    }
    let requested_model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let scope = state.scope(&upstream_key);
    let catalog = fetch_catalog_models(&state, Some(&presented_token)).await;
    let selected = requested_model
        .as_deref()
        .filter(|m| !matches!(*m, "auto" | "nexus/auto"));
    let Some(resolved_model) = catalog
        .iter()
        .filter_map(|model| model["id"].as_str())
        .find(|id| selected.is_none_or(|m| m == *id))
        .map(str::to_owned)
    else {
        return api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "model_unavailable",
            "No matching model is available on this Sluice account. Refresh the model list.",
        );
    };

    let question_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    let now = now_rfc3339();
    let question_record = ChatMessageRecord {
        id: question_id.clone(),
        role: "user".to_string(),
        content: content.clone(),
        model: None,
        requested_model: None,
        cost_usd: None,
        usage: None,
        created_at: now.clone(),
    };
    let question_json = message_to_json(&question_record);

    let turn;
    let history_messages: Vec<Value> = {
        let inner = state.inner.lock().await;
        let Some(session) = inner.chat_sessions.iter().find(|s| s.id == id && s.scope == scope) else {
            return api_error(StatusCode::NOT_FOUND, "session_not_found", "Chat session not found.");
        };
        let Ok(guard) = session.turn.clone().try_lock_owned() else {
            return api_error(
                StatusCode::CONFLICT,
                "chat_busy",
                "Wait for the current answer before sending again.",
            );
        };
        turn = guard;
        session
            .messages
            .iter()
            .chain([&question_record])
            .map(|m| json!({ "role": m.role, "content": m.content }))
            .collect()
    };

    let mut upstream_body = json!({
        "model": resolved_model,
        "messages": history_messages,
        "stream": true,
    });
    let (_masked_count, mask_map) = state.mask_payload_for_session(&id, &mut upstream_body).await;

    let endpoint = format!("{}/v1/chat/completions", state.config.sluice_url);
    let upstream_resp = match state
        .http
        .post(&endpoint)
        .header(AUTHORIZATION, format!("Bearer {upstream_key}"))
        .header("x-nexus-session", &id)
        .header("x-session-id", &id)
        .json(&upstream_body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            state
                .record_spend_call(scope, "chat", None, &resolved_model, "error", 0.0)
                .await;
            return api_error(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                &format!("Failed to reach Sluice at {}: {err}", state.config.sluice_url),
            );
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if !status.is_success() {
        state
            .record_spend_call(scope, "chat", None, &resolved_model, "error", 0.0)
            .await;
        let bytes = upstream_resp.bytes().await.unwrap_or_default();
        let mut resp = Response::new(Body::from(bytes));
        *resp.status_mut() = status;
        resp.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        return resp;
    }

    // Only accepted questions belong in the next turn's history. Desktop restores a refused send as a draft.
    let snapshot = {
        let mut inner = state.inner.lock().await;
        let Some(session) = inner.chat_sessions.iter_mut().find(|s| s.id == id && s.scope == scope) else {
            return api_error(StatusCode::NOT_FOUND, "session_not_found", "Chat session not found.");
        };
        session.messages.push(question_record);
        session.updated_at = now;
        session.etag_version += 1;
        inner.chat_sessions.clone()
    };
    state.persist_chat_sessions(&snapshot).await;
    let upstream = crate::proxy::tracked_stream(state.clone(), scope, "chat", resolved_model.clone(), upstream_resp);
    let stream = build_chat_sse_stream(
        state,
        (id, turn),
        resolved_model,
        requested_model,
        question_json,
        upstream,
        mask_map,
    );

    let mut resp = Response::new(Body::from_stream(stream));
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    resp
}

fn build_chat_sse_stream(
    state: BridgeState,
    (session_id, turn): (String, tokio::sync::OwnedMutexGuard<()>),
    model: String,
    requested_model: Option<String>,
    question_json: Value,
    mut upstream: crate::proxy::TrackedStream,
    mask_map: HashMap<String, String>,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> + Send {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    tokio::spawn(async move {
        let first_event = format!("data: {}\n\n", json!({ "nexus": { "question": question_json } }));
        if tx.send(Ok(Bytes::from(first_event))).await.is_err() {
            return;
        }

        let mut unmasker = StreamingUnmasker::new(mask_map);
        let mut sse_buf = Vec::<u8>::new();
        let mut accumulated = String::new();

        loop {
            let item = tokio::select! {
                biased;
                _ = tx.closed() => return,
                item = upstream.next() => item,
            };
            let Some(item) = item else { break };
            match item {
                Ok(chunk) => {
                    let unmasked = unmasker.push_bytes(&chunk);
                    if !unmasked.is_empty() {
                        sse_buf.extend_from_slice(&unmasked);
                        drain_chat_sse_blocks(&mut sse_buf, &mut accumulated, &tx).await;
                    }
                }
                Err(err) => {
                    let err_ev = format!(
                        "data: {}\n\n",
                        json!({ "error": { "code": "upstream_error", "message": err.to_string() } })
                    );
                    let _ = tx.send(Ok(Bytes::from(err_ev))).await;
                    return;
                }
            }
        }
        let tail = unmasker.finish();
        if !tail.is_empty() {
            sse_buf.extend_from_slice(&tail);
            drain_chat_sse_blocks(&mut sse_buf, &mut accumulated, &tx).await;
        }

        let answer_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        let answer_record = ChatMessageRecord {
            id: answer_id,
            role: "assistant".to_string(),
            content: accumulated,
            model: Some(model.clone()),
            requested_model,
            cost_usd: None,
            usage: None,
            created_at: now_rfc3339(),
        };
        let answer_json = message_to_json(&answer_record);
        let session_json = {
            let mut inner = state.inner.lock().await;
            let mut summary = json!({ "id": session_id });
            if let Some(session) = inner.chat_sessions.iter_mut().find(|s| s.id == session_id) {
                session.messages.push(answer_record);
                session.updated_at = now_rfc3339();
                session.etag_version += 1;
                summary = session_summary_json(session);
            }
            let snapshot = inner.chat_sessions.clone();
            drop(inner);
            state.persist_chat_sessions(&snapshot).await;
            summary
        };

        drop(turn);
        let final_ev = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({ "nexus": { "session": session_json, "message": answer_json } })
        );
        let _ = tx.send(Ok(Bytes::from(final_ev))).await;
    });

    futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|item| (item, rx)) })
}

async fn drain_chat_sse_blocks(
    buf: &mut Vec<u8>,
    accumulated: &mut String,
    tx: &tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
) {
    while let Some(pos) = buf.windows(2).position(|w| w == b"\n\n") {
        let block = String::from_utf8_lossy(&buf[..pos]).to_string();
        buf.drain(..pos + 2);
        let data = block
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(&data)
            && let Some(delta) = parsed.pointer("/choices/0/delta/content").and_then(Value::as_str)
            && !delta.is_empty()
        {
            accumulated.push_str(delta);
            let out_ev = format!(
                "data: {}\n\n",
                json!({ "choices": [{ "delta": { "content": delta } }] })
            );
            if tx.send(Ok(Bytes::from(out_ev))).await.is_err() {
                return;
            }
        }
    }
}

fn session_summary_json(s: &ChatSessionRecord) -> Value {
    json!({
        "id": s.id,
        "title": s.title,
        "archived": s.archived,
        "webSearch": s.web_search,
        "team": s.team,
        "createdAt": s.created_at,
        "updatedAt": s.updated_at,
    })
}

fn session_detail_json(s: &ChatSessionRecord) -> Value {
    let messages: Vec<Value> = s.messages.iter().map(message_to_json).collect();
    json!({
        "id": s.id,
        "title": s.title,
        "archived": s.archived,
        "webSearch": s.web_search,
        "team": s.team,
        "createdAt": s.created_at,
        "updatedAt": s.updated_at,
        "messages": messages,
    })
}

fn message_to_json(m: &ChatMessageRecord) -> Value {
    let mut obj = json!({
        "id": m.id,
        "role": m.role,
        "content": m.content,
        "createdAt": m.created_at,
    });
    if let Some(model) = &m.model {
        obj["model"] = json!(model);
    }
    if let Some(req) = &m.requested_model {
        obj["requestedModel"] = json!(req);
    }
    if let Some(cost) = m.cost_usd {
        obj["costUsd"] = json!(cost);
    }
    if let Some(usage) = &m.usage {
        obj["usage"] = usage.clone();
    }
    obj
}
