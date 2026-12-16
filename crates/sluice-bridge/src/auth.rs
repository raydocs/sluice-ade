use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{
    AuthIdentity, BridgeState, DeviceFlowEntry, StoredToken, api_error, api_error_with_interval, extract_credential,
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
    let client_label = sanitize_device_label(body.client.as_deref());

    if let Some(portal_base) = state.config.resolved_portal_url() {
        let start_url = format!("{portal_base}/portal/api/device/start");
        let resp = match state
            .http
            .post(&start_url)
            .json(&json!({ "device": client_label }))
            .timeout(Duration::from_secs(10))
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => {
                return api_error(
                    StatusCode::BAD_GATEWAY,
                    "bad_gateway",
                    "Failed to reach Sluice Portal to start device login.",
                );
            }
        };

        let status = resp.status();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(5.0);

        let payload = resp.json::<Value>().await.unwrap_or(Value::Null);
        if status == StatusCode::TOO_MANY_REQUESTS {
            return api_error_with_interval(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many device sign-in requests; try again shortly.",
                retry_after,
            );
        }
        if !status.is_success() {
            let upstream_msg = payload
                .get("error")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Sluice Portal rejected the device login request.");
            let out_status = if status == StatusCode::SERVICE_UNAVAILABLE {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_GATEWAY
            };
            return api_error(out_status, "upstream_error", upstream_msg);
        }

        let Some(user_code) = payload
            .get("user_code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
        else {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                "Sluice Portal returned an invalid device login payload (missing user_code).",
            );
        };
        let Some(upstream_device_code) = payload
            .get("device_code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
        else {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                "Sluice Portal returned an invalid device login payload (missing device_code).",
            );
        };

        let interval = payload.get("interval").and_then(Value::as_i64).unwrap_or(5).max(1);
        let expires_in = payload.get("expires_in").and_then(Value::as_i64).unwrap_or(600).max(30);
        let encoded_user_code: String = url::form_urlencoded::byte_serialize(user_code.as_bytes()).collect();
        let verification_uri = resolve_portal_url(
            &portal_base,
            payload.get("verify_url").and_then(Value::as_str),
            "/portal/device",
        );
        let verification_uri_complete = resolve_portal_url(
            &portal_base,
            payload.get("verify_url_complete").and_then(Value::as_str),
            &format!("/portal/device?code={encoded_user_code}"),
        );

        let local_device_code = format!("dev_{}", uuid::Uuid::new_v4().simple());
        let mut inner = state.inner.lock().await;
        inner.device_flows.insert(
            local_device_code.clone(),
            DeviceFlowEntry {
                device_code: local_device_code.clone(),
                user_code: user_code.clone(),
                client_label,
                expires_at_unix: now_unix_secs() + expires_in,
                approved: false,
                denied: false,
                issued_token: None,
                upstream_device_code: Some(upstream_device_code),
                portal_base_url: Some(portal_base),
                poll_interval_secs: interval,
                issued_username: None,
                issued_tenant_name: None,
                issued_channel_id: None,
            },
        );

        return Json(json!({
            "device_code": local_device_code,
            "user_code": user_code,
            "verification_uri": verification_uri,
            "verification_uri_complete": verification_uri_complete,
            "expires_in": expires_in,
            "interval": interval,
        }))
        .into_response();
    }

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
            client_label,
            expires_at_unix: now_unix_secs() + expires_in,
            approved: state.config.auto_approve,
            denied: false,
            issued_token: None,
            upstream_device_code: None,
            portal_base_url: None,
            poll_interval_secs: interval,
            issued_username: None,
            issued_tenant_name: None,
            issued_channel_id: None,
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
        .unwrap_or_else(|| "Sluice Client".to_string());

    Html(format!(
        r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Sluice — Device Sign-In</title></head>
<body style="font-family: -apple-system, sans-serif; max-width: 460px; margin: 64px auto; padding: 24px;">
  <h2>Approve Sluice Device</h2>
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
    Html("<h3>Sign-in approved for Sluice. You may return to the app.</h3>").into_response()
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

    let upstream_poll_ctx: Option<(String, String, String, i64)> = {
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
        if let Some(existing) = &entry.issued_token {
            let identity = if entry.portal_base_url.is_some() {
                AuthIdentity::from_portal(
                    entry.issued_username.as_deref(),
                    entry.issued_tenant_name.as_deref(),
                    entry.issued_channel_id,
                )
            } else {
                AuthIdentity::local_default()
            };
            return grant_response(existing, &identity);
        }

        if let (Some(portal_base), Some(up_code)) = (entry.portal_base_url.clone(), entry.upstream_device_code.clone())
        {
            Some((
                portal_base,
                up_code,
                entry.client_label.clone(),
                entry.poll_interval_secs,
            ))
        } else if !entry.approved {
            return api_error(
                StatusCode::BAD_REQUEST,
                "authorization_pending",
                "Authorization pending.",
            );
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
                upstream_api_key: None,
                upstream_scope: state.config.sluice_api_key.as_deref().map(|key| state.scope(key)),
                username: None,
                tenant_name: None,
                channel_id: None,
                issuing_portal: None,
                auth_source: Some("local".to_string()),
            });
            let snapshot = inner.tokens.clone();
            drop(inner);
            state.persist_tokens(&snapshot).await;
            return grant_response(&tok, &AuthIdentity::local_default());
        }
    };

    let Some((portal_base, upstream_device_code, client_label, poll_interval_secs)) = upstream_poll_ctx else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "Missing poll context.",
        );
    };

    let poll_url = format!("{portal_base}/portal/api/device/poll");
    let resp = match state
        .http
        .post(&poll_url)
        .json(&json!({ "device_code": upstream_device_code }))
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => {
            return api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "upstream_unavailable",
                "Sluice Portal is temporarily unreachable.",
            );
        }
    };

    let status = resp.status();
    if status.is_server_error() {
        return api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "upstream_unavailable",
            "Sluice Portal is temporarily unavailable.",
        );
    }
    if status == StatusCode::NOT_FOUND {
        let mut inner = state.inner.lock().await;
        inner.device_flows.remove(device_code);
        return api_error(
            StatusCode::BAD_REQUEST,
            "expired_token",
            "Device code expired or unknown.",
        );
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        let retry_secs = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or((poll_interval_secs.max(5)) as f64);
        let mut inner = state.inner.lock().await;
        if let Some(entry) = inner.device_flows.get_mut(device_code) {
            entry.poll_interval_secs = (retry_secs.ceil() as i64).max(5);
        }
        return api_error_with_interval(
            StatusCode::BAD_REQUEST,
            "slow_down",
            "Polling too fast; slowing down.",
            retry_secs,
        );
    }
    if !status.is_success() {
        return api_error(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "Unexpected error polling Sluice Portal.",
        );
    }

    let payload = match resp.json::<Value>().await {
        Ok(v) => v,
        Err(_) => {
            return api_error(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                "Invalid JSON response from Sluice Portal.",
            );
        }
    };

    let flow_status = payload.get("status").and_then(Value::as_str).unwrap_or("");
    match flow_status {
        "pending" => api_error(
            StatusCode::BAD_REQUEST,
            "authorization_pending",
            "Authorization pending.",
        ),
        "slow_down" => api_error_with_interval(
            StatusCode::BAD_REQUEST,
            "slow_down",
            "Polling too fast; slowing down.",
            (poll_interval_secs.max(5)) as f64,
        ),
        "denied" => {
            let mut inner = state.inner.lock().await;
            if let Some(entry) = inner.device_flows.get_mut(device_code) {
                entry.denied = true;
            }
            api_error(StatusCode::BAD_REQUEST, "access_denied", "Access denied.")
        }
        "approved" => {
            let Some(raw_key) = payload
                .get("raw")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                return api_error(
                    StatusCode::BAD_GATEWAY,
                    "upstream_error",
                    "Sluice Portal approved the flow without issuing a credential.",
                );
            };
            let username = payload
                .get("username")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let channel_id = payload.get("channel").and_then(|c| c.get("id")).and_then(Value::as_i64);
            let tenant_name = payload
                .get("channel")
                .and_then(|c| c.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);

            let mut inner = state.inner.lock().await;
            if let Some(entry) = inner.device_flows.get(device_code)
                && let Some(existing) = &entry.issued_token
            {
                let identity = AuthIdentity::from_portal(
                    entry.issued_username.as_deref(),
                    entry.issued_tenant_name.as_deref(),
                    entry.issued_channel_id,
                );
                return grant_response(existing, &identity);
            }

            let tok = format!("nxp_sluice_{}", uuid::Uuid::new_v4().simple());
            inner.tokens.push(StoredToken {
                id: format!("tok_{}", uuid::Uuid::new_v4().simple()),
                token: tok.clone(),
                label: client_label,
                kind: "cli".to_string(),
                created_at: now_rfc3339(),
                revoked: false,
                upstream_scope: Some(state.scope(&raw_key)),
                upstream_api_key: Some(raw_key),
                username: username.clone(),
                tenant_name: tenant_name.clone(),
                channel_id,
                issuing_portal: Some(portal_base),
                auth_source: Some("portal".to_string()),
            });
            if let Some(entry) = inner.device_flows.get_mut(device_code) {
                entry.approved = true;
                entry.issued_token = Some(tok.clone());
                entry.issued_username = username.clone();
                entry.issued_tenant_name = tenant_name.clone();
                entry.issued_channel_id = channel_id;
            }
            inner.quota_cache = None;
            inner.models_cache = None;
            let snapshot = inner.tokens.clone();
            drop(inner);
            state.persist_tokens(&snapshot).await;

            let identity = AuthIdentity::from_portal(username.as_deref(), tenant_name.as_deref(), channel_id);
            grant_response(&tok, &identity)
        }
        _ => api_error(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "Unknown status returned by Sluice Portal.",
        ),
    }
}

fn grant_response(access_token: &str, identity: &AuthIdentity) -> Response {
    Json(json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "tenant": identity.tenant_json(),
        "user": identity.user_json(),
        "role": "owner",
        "expires_at": Value::Null,
    }))
    .into_response()
}

pub async fn whoami(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let identity = state.identity_for_token(&token).await;
    Json(json!({
        "kind": "person",
        "userId": identity.user_id,
        "email": identity.email,
        "name": identity.name,
        "tenantId": identity.tenant_id,
        "role": "owner",
        "authSource": identity.auth_source,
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
        inner.quota_cache = None;
        inner.models_cache = None;
        let snapshot = inner.tokens.clone();
        drop(inner);
        state.persist_tokens(&snapshot).await;
    }
    Json(json!({ "ok": true })).into_response()
}

pub async fn list_tokens(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let presented = match state.authenticate(&headers).await {
        Ok(token) => token,
        Err(resp) => return resp,
    };
    let key = state.upstream_api_key(Some(&presented)).await;
    let inner = state.inner.lock().await;
    let items: Vec<Value> = inner
        .tokens
        .iter()
        .filter(|t| !t.revoked && (t.token == presented || key.is_some() && t.upstream_key(&state) == key.as_deref()))
        .map(|t| {
            let prefix: String = t.token.chars().take(12).collect();
            json!({
                "id": t.id,
                "label": t.label,
                "kind": t.kind,
                "prefix": prefix,
                "createdAt": t.created_at,
                "lastUsedAt": t.created_at,
                "authSource": t.auth_source.as_deref().unwrap_or("local"),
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
    let presented = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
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
    let inherited = inner
        .tokens
        .iter()
        .find(|t| !t.revoked && t.token == presented)
        .cloned();
    if inherited.is_none() && presented.starts_with("nxp_sluice_") {
        return api_error(StatusCode::UNAUTHORIZED, "invalid_token", "Sign in again.");
    }
    let direct = inherited.is_none() && state.config.sluice_api_key.is_none();
    let scope = match &inherited {
        Some(parent) => match parent.upstream_key(&state) {
            Some(key) => state.scope(key),
            None => {
                return api_error(
                    StatusCode::FORBIDDEN,
                    "provider_key_required",
                    "Sign in with a Sluice key first.",
                );
            }
        },
        None => state.scope(&presented),
    };
    inner.tokens.push(StoredToken {
        id: id.clone(),
        token: tok.clone(),
        label: label.clone(),
        kind: "api".to_string(),
        upstream_scope: Some(scope),
        created_at: created_at.clone(),
        revoked: false,
        upstream_api_key: inherited
            .as_ref()
            .and_then(|t| t.upstream_api_key.clone())
            .or_else(|| direct.then_some(presented)),
        username: inherited.as_ref().and_then(|t| t.username.clone()),
        tenant_name: inherited.as_ref().and_then(|t| t.tenant_name.clone()),
        channel_id: inherited.as_ref().and_then(|t| t.channel_id),
        issuing_portal: None,
        auth_source: inherited
            .and_then(|t| t.auth_source)
            .or_else(|| Some("local".to_string())),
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
    let presented = match state.authenticate(&headers).await {
        Ok(token) => token,
        Err(resp) => return resp,
    };
    let key = state.upstream_api_key(Some(&presented)).await;
    let mut inner = state.inner.lock().await;
    let mut found = false;
    for tok in &mut inner.tokens {
        if tok.id == id && (tok.token == presented || key.is_some() && tok.upstream_key(&state) == key.as_deref()) {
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

pub(crate) fn sanitize_device_label(raw: Option<&str>) -> String {
    let cleaned: String = raw
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let truncated: String = cleaned.chars().take(64).collect();
    let trimmed = truncated.trim();
    if trimmed.is_empty() {
        "Sluice Desktop".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn resolve_portal_url(portal_base: &str, raw: Option<&str>, fallback_path: &str) -> String {
    let base = portal_base.trim().trim_end_matches('/');
    let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return format!("{base}{fallback_path}");
    };
    if let Ok(origin) = url::Url::parse(base)
        && let Ok(link) = origin.join(candidate)
        && link.origin() == origin.origin()
        && link.username().is_empty()
        && link.password().is_none()
    {
        return link.into();
    }
    format!("{base}{fallback_path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_portal_url_handles_relative_and_absolute_paths() {
        assert_eq!(
            resolve_portal_url(
                "https://app.sluice.test/",
                Some("/portal/device?code=AB-CD"),
                "/portal/device"
            ),
            "https://app.sluice.test/portal/device?code=AB-CD"
        );
        assert_eq!(
            resolve_portal_url(
                "https://app.sluice.test/",
                Some("https://portal.other.test/portal/device"),
                "/portal/device"
            ),
            "https://app.sluice.test/portal/device"
        );
        assert_eq!(
            resolve_portal_url("https://app.sluice.test/", None, "/portal/device?code=XYZ"),
            "https://app.sluice.test/portal/device?code=XYZ"
        );
    }

    #[test]
    fn sanitize_device_label_cleans_and_bounds_input() {
        assert_eq!(sanitize_device_label(None), "Sluice Desktop");
        assert_eq!(sanitize_device_label(Some("  \n\t ")), "Sluice Desktop");
        assert_eq!(
            sanitize_device_label(Some("  Sluice   CLI\non\tMac  ")),
            "Sluice CLI on Mac"
        );
        let long = "a".repeat(80);
        assert_eq!(sanitize_device_label(Some(&long)).chars().count(), 64);
    }
}
