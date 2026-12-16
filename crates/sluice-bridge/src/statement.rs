//! A single financial read. Never attach it to background spend or quota requests.
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::{BridgeState, desktop::origin, state::api_error};

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Request {
    Start { proof: String },
    Read { proof: String, id: String },
}

#[derive(Deserialize, Serialize)]
struct Pending {
    id: String,
}

#[derive(Deserialize, Serialize)]
struct Change {
    created_at: i64,
    delta_micro: i64,
}

#[derive(Deserialize, Serialize)]
struct Statement {
    currency: String,
    balance_micro: i64,
    entries: Vec<Change>,
}

fn valid(value: &str, size: usize) -> bool {
    value.len() == size && value.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn device(state: &BridgeState, token: &str) -> Option<(String, String)> {
    let portal = origin(&state.config.resolved_portal_url()?).ok()?;
    let inner = state.inner.lock().await;
    let session = inner.tokens.iter().find(|t| {
        !t.revoked
            && t.token == token
            && t.kind == "cli"
            && t.auth_source.as_deref() == Some("portal")
            && t.issuing_portal.as_ref() == Some(&portal)
    })?;
    Some((portal, session.upstream_key(state)?.to_owned()))
}

pub(super) async fn request(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Request>,
) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(token) => token,
        Err(response) => return response,
    };
    let denied = || {
        api_error(
            StatusCode::FORBIDDEN,
            "statement_denied",
            "Sign in and approve a new statement request.",
        )
    };
    let Some((portal, key)) = device(&state, &token).await else {
        return denied();
    };
    let valid_request = match &body {
        Request::Start { proof } => valid(proof, 64),
        Request::Read { proof, id } => valid(proof, 64) && valid(id, 32),
    };
    if !valid_request {
        return denied();
    }
    let unavailable = || {
        api_error(
            StatusCode::BAD_GATEWAY,
            "statement_unavailable",
            "Check your statement in Sluice Portal.",
        )
    };
    let Ok(mut reply) = state
        .http
        .post(format!("{portal}/portal/api/device/statement"))
        .timeout(Duration::from_secs(8))
        .bearer_auth(&key)
        .json(&body)
        .send()
        .await
    else {
        return unavailable();
    };
    match reply.status() {
        StatusCode::OK => (),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return denied(),
        _ => return unavailable(),
    }
    let mut data = Vec::new();
    loop {
        match reply.chunk().await {
            Ok(Some(chunk)) if data.len() + chunk.len() <= 8192 => data.extend_from_slice(&chunk),
            Ok(None) => break,
            _ => return unavailable(),
        }
    }
    if device(&state, &token).await != Some((portal, key)) {
        return denied();
    }
    let mut answer = match body {
        Request::Start { .. } => match serde_json::from_slice::<Pending>(&data) {
            Ok(value) if valid(&value.id, 32) => Json(value).into_response(),
            _ => return unavailable(),
        },
        Request::Read { .. } => match serde_json::from_slice::<Statement>(&data) {
            Ok(value) if value.currency == "CNY" && value.entries.len() <= 3 => Json(value).into_response(),
            _ => return unavailable(),
        },
    };
    answer
        .headers_mut()
        .insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
    answer
}
