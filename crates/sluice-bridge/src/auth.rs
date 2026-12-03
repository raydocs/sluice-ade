use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{
    BridgeState, DeviceFlowEntry, StoredToken, api_error, default_tenant_json, default_user_json, extract_credential,
    is_expired,
};
use crate::store::{now_rfc3339, now_unix_secs};

#[derive(Debug, Deserialize)]
pub struct StartDeviceRequest {
    pub client: Option<String>,
    #[allow(dead_code)]
    pub client_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TokenPollRequest {
    pub device_code: Option<String>,
    pub grant_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceQuery {
    pub code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceActionBody {
    pub user_code: String,
    pub action: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTokenRequest {
    pub label: Option<String>,
}

pub async fn start_device_login(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<StartDeviceRequest>,
) -> Response {
    let device_code = format!("dev_{}", uuid::Uuid::new_v4().simple());
    let raw_hex = uuid::Uuid::new_v4().simple().to_string();
    let user_code = format!(
        "{}-{}",
        raw_hex[..4].to_ascii_uppercase(),
        raw_hex[4..8].to_ascii_uppercase()
    );
    let base = state.base_url_for(&headers);
    let verification_uri = format!("{base}/device");
    let verification_uri_complete = format!("{base}/device?code={user_code}");
    let expires_in = 600i64;
    let interval = if state.config.auto_approve { 1 } else { 2 };

    let mut inner = state.inner.lock().await;
    inner.device_flows.insert(
        device_code.clone(),
        DeviceFlowEntry {
            device_code: device_code.clone(),
            user_code: user_code.clone(),
            client_label: body.client.unwrap_or_else(|| "Sluice ADE".to_string()),
            expires_at_unix: now_unix_secs() + expires_in,
            approved: state.config.auto_approve,
            denied: false,
            issued_token: None,
        },
    );

    Json(json!({
        "device_code": device_code,
        "user_code": user_code,
        "verification_uri": verification_uri,
        "verification_uri_complete": verification_uri_complete,
        "expires_in": expires_in,
        "interval": interval,
    }))
    .into_response()
}

pub async fn device_page(State(state): State<BridgeState>, Query(query): Query<DeviceQuery>) -> Html<String> {
    let code = query.code.unwrap_or_default();
    let escaped = html_escape(&code);
    let inner = state.inner.lock().await;
    let client_name = inner
        .device_flows
        .values()
        .find(|f| f.user_code.eq_ignore_ascii_case(&code))
        .map(|f| html_escape(&f.client_label))
        .unwrap_or_else(|| "Sluice ADE Client".to_string());

    Html(format!(
        r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Sluice ADE Sign-In</title></head>
<body style="font-family: -apple-system, sans-serif; max-width: 460px; margin: 64px auto; padding: 24px;">
  <h2>Approve Sluice ADE Device</h2>
  <p>Client: <strong>{client_name}</strong></p>
  <form method="post" action="/device/approve">
    <label>Device code:<br>
      <input name="user_code" value="{escaped}" style="padding:8px; width:100%; margin:8px 0; font-size:16px;">
    </label>
    <div style="display:flex; gap:12px; margin-top:16px;">
      <button type="submit" name="action" value="approve" style="padding:10px 18px; background:#111; color:#fff; border:0; border-radius:6px; cursor:pointer;">Approve</button>
      <button type="submit" name="action" value="deny" style="padding:10px 18px; background:#eee; color:#111; border:0; border-radius:6px; cursor:pointer;">Deny</button>
    </div>
  </form>
</body>
</html>"#
    ))
}

pub async fn approve_device_form(State(state): State<BridgeState>, body_bytes: bytes::Bytes) -> Response {
    let mut user_code = String::new();
    let mut action = String::new();
    for (k, v) in url::form_urlencoded::parse(&body_bytes) {
        match k.as_ref() {
            "user_code" => user_code = v.into_owned(),
            "action" => action = v.into_owned(),
            _ => {}
        }
    }
    let deny = action == "deny";
    let mut inner = state.inner.lock().await;
    let found = inner
        .device_flows
        .values_mut()
        .find(|entry| entry.user_code.eq_ignore_ascii_case(user_code.trim()));
    let Some(entry) = found else {
        return (
            StatusCode::NOT_FOUND,
            Html("<h3>Device code not found or expired.</h3>"),
        )
            .into_response();
    };
    if deny {
        entry.denied = true;
        return Html("<h3>Sign-in denied. You may close this window.</h3>").into_response();
    }
    entry.approved = true;
    Html("<h3>Sign-in approved for Sluice ADE. You may return to the app.</h3>").into_response()
}

pub async fn approve_device_json(State(state): State<BridgeState>, Json(body): Json<DeviceActionBody>) -> Response {
    let deny = body.action.as_deref() == Some("deny");
    let mut inner = state.inner.lock().await;
    let found = inner
        .device_flows
        .values_mut()
        .find(|entry| entry.user_code.eq_ignore_ascii_case(body.user_code.trim()));
    let Some(entry) = found else {
        return api_error(StatusCode::NOT_FOUND, "not_found", "Unknown device code.");
    };
    if deny {
        entry.denied = true;
    } else {
        entry.approved = true;
    }
    Json(json!({ "ok": true, "approved": entry.approved, "denied": entry.denied })).into_response()
}

pub async fn poll_device_token(State(state): State<BridgeState>, Json(body): Json<TokenPollRequest>) -> Response {
    if body.grant_type.as_deref() != Some("urn:ietf:params:oauth:grant-type:device_code") {
        return api_error(StatusCode::BAD_REQUEST, "unsupported_grant_type", "Invalid grant_type.");
    }
    let Some(device_code) = body.device_code.as_deref() else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_request", "Missing device_code.");
    };

    let mut inner = state.inner.lock().await;
    let Some(entry) = inner.device_flows.get_mut(device_code) else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "expired_token",
            "Device code expired or unknown.",
        );
    };
    if is_expired(entry.expires_at_unix) {
        return api_error(StatusCode::BAD_REQUEST, "expired_token", "Device code expired.");
    }
    if entry.denied {
        return api_error(StatusCode::BAD_REQUEST, "access_denied", "Access denied.");
    }
    if !entry.approved {
        return api_error(
            StatusCode::BAD_REQUEST,
            "authorization_pending",
            "Authorization pending.",
        );
    }

    let token = if let Some(existing) = &entry.issued_token {
        existing.clone()
    } else {
        let tok = format!("nxp_sluice_{}", uuid::Uuid::new_v4().simple());
        let label = entry.client_label.clone();
        entry.issued_token = Some(tok.clone());
        inner.tokens.push(StoredToken {
            id: format!("tok_{}", uuid::Uuid::new_v4().simple()),
            token: tok.clone(),
            label,
            kind: "cli".to_string(),
            created_at: now_rfc3339(),
            revoked: false,
        });
        let snapshot = inner.tokens.clone();
        drop(inner);
        state.persist_tokens(&snapshot).await;
        return Json(json!({
            "access_token": tok,
            "token_type": "Bearer",
            "tenant": default_tenant_json(),
            "user": default_user_json(),
            "role": "owner",
            "expires_at": Value::Null,
        }))
        .into_response();
    };

    Json(json!({
        "access_token": token,
        "token_type": "Bearer",
        "tenant": default_tenant_json(),
        "user": default_user_json(),
        "role": "owner",
        "expires_at": Value::Null,
    }))
    .into_response()
}

pub async fn whoami(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "kind": "person",
        "userId": "usr_sluice_local",
        "email": "local@sluice.ade",
        "name": "Sluice User",
        "tenantId": "ten_sluice_local",
        "role": "owner",
    }))
    .into_response()
}

pub async fn logout(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    if let Some(presented) = extract_credential(&headers) {
        let mut inner = state.inner.lock().await;
        for tok in &mut inner.tokens {
            if tok.token == presented {
                tok.revoked = true;
            }
        }
        let snapshot = inner.tokens.clone();
        drop(inner);
        state.persist_tokens(&snapshot).await;
    }
    Json(json!({ "ok": true })).into_response()
}

pub async fn list_tokens(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let items: Vec<Value> = inner
        .tokens
        .iter()
        .filter(|t| !t.revoked)
        .map(|t| {
            let prefix: String = t.token.chars().take(12).collect();
            json!({
                "id": t.id,
                "label": t.label,
                "kind": t.kind,
                "prefix": prefix,
                "createdAt": t.created_at,
                "lastUsedAt": t.created_at,
            })
        })
        .collect();
    Json(json!({ "tokens": items })).into_response()
}

pub async fn create_token(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<CreateTokenRequest>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let label = body
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Sluice ADE Key")
        .to_string();
    let tok = format!("nxp_sluice_{}", uuid::Uuid::new_v4().simple());
    let id = format!("tok_{}", uuid::Uuid::new_v4().simple());
    let created_at = now_rfc3339();
    let mut inner = state.inner.lock().await;
    inner.tokens.push(StoredToken {
        id: id.clone(),
        token: tok.clone(),
        label: label.clone(),
        kind: "api".to_string(),
        created_at: created_at.clone(),
        revoked: false,
    });
    let snapshot = inner.tokens.clone();
    drop(inner);
    state.persist_tokens(&snapshot).await;
    (
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "label": label,
            "token": tok,
            "createdAt": created_at,
        })),
    )
        .into_response()
}

pub async fn delete_token(State(state): State<BridgeState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let mut inner = state.inner.lock().await;
    let mut found = false;
    for tok in &mut inner.tokens {
        if tok.id == id {
            tok.revoked = true;
            found = true;
        }
    }
    if !found {
        return api_error(StatusCode::NOT_FOUND, "not_found", "Token not found.");
    }
    let snapshot = inner.tokens.clone();
    drop(inner);
    state.persist_tokens(&snapshot).await;
    Json(json!({ "ok": true })).into_response()
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
