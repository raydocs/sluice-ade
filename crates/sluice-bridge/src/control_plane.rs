use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header::{ETAG, IF_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{
    AgentSessionRecord, BridgeState, CachedModels, api_error, default_tenant_json, default_user_json, etag_string,
};
use crate::store::now_rfc3339;

const MODELS_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
pub struct ModelsQuery {
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StartAgentSessionRequest {
    pub agent: String,
    pub via: Option<String>,
    pub model: Option<String>,
    pub team: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AgentCheckRequest {
    pub agent: Option<String>,
    pub model: Option<String>,
}

pub async fn tenants_me(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "user": default_user_json(),
        "tenant": default_tenant_json(),
        "role": "owner",
        "permissions": [
            "products.use",
            "agents.use",
            "budgets.manage",
            "provider_keys.manage",
            "members.manage",
            "policies.manage"
        ],
        "teams": [
            { "id": "team_default", "slug": "default", "name": "Default" }
        ],
        "team": { "id": "team_default", "slug": "default", "name": "Default" },
    }))
    .into_response()
}

pub async fn list_orgs(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "orgs": [{
            "id": "ten_sluice_local",
            "slug": "sluice",
            "name": "Sluice ADE",
            "kind": "personal",
            "current": true,
            "role": "owner",
        }]
    }))
    .into_response()
}

pub async fn switch_org(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    Json(json!({
        "token": token,
        "tenant": default_tenant_json(),
        "role": "owner",
    }))
    .into_response()
}

pub async fn get_org_settings(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let etag = etag_string(inner.org_settings_version);
    drop(inner);
    let mut resp = Json(json!({
        "agentSubscriptions": true,
        "webSearch.engine": "off",
        "webSearch.requireZdr": false,
    }))
    .into_response();
    if let Ok(val) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn list_members(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "members": [{
            "userId": "usr_sluice_local",
            "email": "local@sluice.ade",
            "name": "Sluice User",
            "role": "owner",
        }]
    }))
    .into_response()
}

pub async fn list_teams(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "teams": [{ "id": "team_default", "slug": "default", "name": "Default", "members": 1 }]
    }))
    .into_response()
}

pub async fn list_modules(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "modules": [] })).into_response()
}

pub async fn list_providers(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let host = state.config.sluice_url.clone();
    Json(json!({
        "data": [
            { "id": "anthropic", "name": "Anthropic (via Sluice)", "status": "active", "apiHost": host },
            { "id": "openai", "name": "OpenAI (via Sluice)", "status": "active", "apiHost": host },
            { "id": "google", "name": "Google Gemini (via Sluice)", "status": "active", "apiHost": host }
        ]
    }))
    .into_response()
}

pub async fn list_provider_keys(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "keys": [] })).into_response()
}

pub async fn fetch_catalog_models(state: &BridgeState, presented_token: Option<&str>) -> Vec<Value> {
    {
        let inner = state.inner.lock().await;
        if let Some(cached) = &inner.models_cache
            && cached.fetched_at.elapsed() < MODELS_CACHE_TTL
        {
            return cached.models.clone();
        }
    }

    let endpoint = format!("{}/v1/models", state.config.sluice_url);
    let mut req = state.http.get(&endpoint).timeout(Duration::from_secs(4));
    if let Some(key) = state.upstream_api_key(presented_token) {
        req = req.bearer_auth(key);
    }

    let mut mapped: Vec<Value> = Vec::new();
    if let Ok(resp) = req.send().await
        && resp.status().is_success()
        && let Ok(body) = resp.json::<Value>().await
        && let Some(items) = body.get("data").and_then(Value::as_array)
    {
        let mut set_claude_default = false;
        let mut set_codex_default = false;
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let owner = item
                .get("owned_by")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(normalize_owner)
                .unwrap_or_else(|| infer_owner(id));
            let mut default_for = Vec::new();
            if owner == "anthropic" && !set_claude_default {
                set_claude_default = true;
                default_for.push("chat");
                default_for.push("claude");
            } else if owner == "openai" && !set_codex_default {
                set_codex_default = true;
                default_for.push("codex");
            }
            let display_name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            mapped.push(json!({
                "id": id,
                "name": display_name,
                "owned_by": owner,
                "provider": "sluice",
                "status": "supported",
                "allowed": true,
                "surfaces": ["chat", "agents"],
                "context_window": item.get("context_window").and_then(Value::as_u64).unwrap_or(200_000),
                "max_output_tokens": item.get("max_output_tokens").and_then(Value::as_u64).unwrap_or(16_384),
                "pricing": item.get("pricing").cloned().unwrap_or_else(|| json!({ "input": 3.0, "output": 15.0, "unit": "1M" })),
                "default_for": default_for,
            }));
        }
    }

    if mapped.is_empty() {
        mapped = fallback_models();
    }

    let mut inner = state.inner.lock().await;
    inner.models_cache = Some(CachedModels {
        fetched_at: Instant::now(),
        models: mapped.clone(),
    });
    mapped
}

pub async fn list_models(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Query(_query): Query<ModelsQuery>,
) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let models = fetch_catalog_models(&state, Some(&token)).await;
    Json(json!({ "object": "list", "data": models })).into_response()
}

pub async fn get_agent_access(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let payload = build_agent_access_json(&inner.agent_access.routes);
    let etag = etag_string(inner.agent_access.etag_version);
    drop(inner);
    let mut resp = Json(payload).into_response();
    if let Ok(val) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn put_agent_access(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let Some(obj) = body.as_object() else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_request", "Expected JSON object.");
    };

    let mut inner = state.inner.lock().await;
    let expected_etag = etag_string(inner.agent_access.etag_version);
    if let Some(if_match) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok())
        && if_match.trim() != expected_etag
    {
        return api_error(
            StatusCode::PRECONDITION_FAILED,
            "version_mismatch",
            "Agent access changed concurrently.",
        );
    }

    for (agent, value) in obj {
        if !matches!(
            agent.as_str(),
            "claude" | "codex" | "antigravity" | "cursor" | "opencode" | "grok"
        ) {
            return api_error(StatusCode::BAD_REQUEST, "invalid_agent", "Unknown agent.");
        }
        let next_route = if value.is_null() {
            None
        } else if let Some(r) = value.as_str() {
            if r != "gateway" && r != "subscription" {
                return api_error(StatusCode::BAD_REQUEST, "invalid_route", "Invalid route.");
            }
            if r == "gateway" && !matches!(agent.as_str(), "claude" | "codex") {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "route_unsupported",
                    "This agent only runs on its own plan.",
                );
            }
            Some(r.to_string())
        } else {
            return api_error(
                StatusCode::BAD_REQUEST,
                "invalid_route",
                "Route must be string or null.",
            );
        };
        inner.agent_access.routes.insert(agent.clone(), next_route);
    }
    inner.agent_access.etag_version += 1;
    let payload = build_agent_access_json(&inner.agent_access.routes);
    let new_etag = etag_string(inner.agent_access.etag_version);
    let snapshot = inner.agent_access.clone();
    drop(inner);
    state.persist_agent_access(&snapshot).await;

    let mut resp = Json(payload).into_response();
    if let Ok(val) = HeaderValue::from_str(&new_etag) {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn check_agent_model(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<AgentCheckRequest>,
) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let agent = body.agent.as_deref().unwrap_or("claude");
    let models = fetch_catalog_models(&state, Some(&token)).await;
    let picked = if body
        .model
        .as_deref()
        .is_none_or(|m| m.is_empty() || m == "nexus/auto" || m == "auto")
    {
        models
            .iter()
            .find(|m| {
                let owner = m.get("owned_by").and_then(Value::as_str).unwrap_or("");
                if agent == "codex" {
                    owner == "openai"
                } else {
                    owner == "anthropic"
                }
            })
            .or_else(|| models.first())
            .and_then(|m| m.get("id").and_then(Value::as_str))
            .unwrap_or("claude-sonnet-4-6")
            .to_string()
    } else {
        body.model.unwrap_or_default()
    };
    let provider_model = picked
        .split_once('/')
        .map(|(_, rest)| rest.to_string())
        .unwrap_or_else(|| picked.clone());
    Json(json!({
        "allowed": true,
        "model": picked,
        "providerModel": provider_model,
        "defaultFrom": { "level": "organization" },
    }))
    .into_response()
}

pub async fn route_agent(State(state): State<BridgeState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let token = match state.authenticate(&headers).await {
        Ok(tok) => tok,
        Err(resp) => return resp,
    };
    let agent = body.get("agent").and_then(Value::as_str).unwrap_or("claude");
    let models = fetch_catalog_models(&state, Some(&token)).await;
    let model = models
        .iter()
        .find(|m| {
            let owner = m.get("owned_by").and_then(Value::as_str).unwrap_or("");
            if agent == "codex" {
                owner == "openai"
            } else {
                owner == "anthropic"
            }
        })
        .or_else(|| models.first())
        .and_then(|m| m.get("id").and_then(Value::as_str))
        .unwrap_or("claude-sonnet-4-6");
    Json(json!({
        "model": model,
        "effort": Value::Null,
    }))
    .into_response()
}

pub async fn start_agent_session(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<StartAgentSessionRequest>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let id = format!("ags_{}", uuid::Uuid::new_v4().simple());
    let via = body.via.unwrap_or_else(|| "nexus".to_string());
    let team = body.team.unwrap_or_else(|| "default".to_string());
    let access = if via == "subscription" { "subscription" } else { "nexus" }.to_string();
    let now = now_rfc3339();

    let record = AgentSessionRecord {
        id: id.clone(),
        agent: body.agent.clone(),
        via: via.clone(),
        model: body.model.clone(),
        team: team.clone(),
        access: access.clone(),
        status: "active".to_string(),
        created_at: now.clone(),
        ended_at: None,
        last_heartbeat_at: Some(now.clone()),
        usage: None,
    };
    let mut inner = state.inner.lock().await;
    inner.agent_sessions.insert(0, record);
    if inner.agent_sessions.len() > 200 {
        inner.agent_sessions.truncate(200);
    }
    let snapshot = inner.agent_sessions.clone();
    drop(inner);
    state.persist_agent_sessions(&snapshot).await;

    (
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "agent": body.agent,
            "via": via,
            "model": body.model,
            "team": team,
            "access": access,
            "status": "active",
            "createdAt": now,
        })),
    )
        .into_response()
}

pub async fn list_agent_sessions(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let items: Vec<Value> = inner
        .agent_sessions
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "agent": s.agent,
                "via": s.via,
                "model": s.model,
                "team": s.team,
                "access": s.access,
                "status": s.status,
                "createdAt": s.created_at,
                "endedAt": s.ended_at,
            })
        })
        .collect();
    Json(json!({ "sessions": items })).into_response()
}

pub async fn get_agent_session(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let Some(s) = inner.agent_sessions.iter().find(|s| s.id == id) else {
        return api_error(StatusCode::NOT_FOUND, "session_not_found", "Agent session not found.");
    };
    Json(json!({
        "id": s.id,
        "agent": s.agent,
        "via": s.via,
        "model": s.model,
        "team": s.team,
        "access": s.access,
        "status": s.status,
        "createdAt": s.created_at,
        "endedAt": s.ended_at,
    }))
    .into_response()
}

pub async fn end_agent_session(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let mut inner = state.inner.lock().await;
    let Some(s) = inner.agent_sessions.iter_mut().find(|s| s.id == id) else {
        return api_error(StatusCode::NOT_FOUND, "session_not_found", "Agent session not found.");
    };
    s.status = "ended".to_string();
    s.ended_at = Some(now_rfc3339());
    let snapshot = inner.agent_sessions.clone();
    drop(inner);
    state.persist_agent_sessions(&snapshot).await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn heartbeat_agent_session(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let mut inner = state.inner.lock().await;
    if let Some(s) = inner.agent_sessions.iter_mut().find(|s| s.id == id) {
        s.last_heartbeat_at = Some(now_rfc3339());
    }
    Json(json!({ "ok": true })).into_response()
}

pub async fn record_agent_usage(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let mut inner = state.inner.lock().await;
    if let Some(s) = inner.agent_sessions.iter_mut().find(|s| s.id == id) {
        s.usage = Some(body);
    }
    let snapshot = inner.agent_sessions.clone();
    drop(inner);
    state.persist_agent_sessions(&snapshot).await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn get_spend(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let total = format!("{:.6}", inner.spend.total_usd);
    Json(json!({
        "totalUsd": total,
        "monthUsdDecimal": total,
        "nexusPays": {
            "pays": true,
            "payer": "credits",
        }
    }))
    .into_response()
}

pub async fn get_spend_calls(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let calls: Vec<Value> = inner
        .spend
        .calls
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "at": c.at,
                "status": c.status,
                "product": c.product,
                "capability": c.capability,
                "model": c.model,
                "costUsd": format!("{:.6}", c.cost_usd),
                "userId": c.user_id,
            })
        })
        .collect();
    Json(json!({
        "from": "2026-01-01",
        "to": now_rfc3339(),
        "calls": calls,
        "nextCursor": Value::Null,
    }))
    .into_response()
}

pub async fn get_budgets(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "monthlyUsdDecimal": Value::Null,
        "personDefaultMonthlyUsdDecimal": Value::Null,
        "people": [],
    }))
    .into_response()
}

pub async fn get_own_budget(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let inner = state.inner.lock().await;
    let spent = format!("{:.6}", inner.spend.total_usd);
    let mut resp = Json(json!({
        "monthlyUsdDecimal": Value::Null,
        "spentUsdDecimal": spent,
        "remainingUsdDecimal": Value::Null,
    }))
    .into_response();
    if let Ok(val) = HeaderValue::from_str("\"1\"") {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn get_billing_summary(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({
        "plan": "sluice",
        "pricing": { "freeStartMaxOutputUsd": Value::Null },
    }))
    .into_response()
}

pub async fn list_notifications(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "items": [], "nextCursor": Value::Null })).into_response()
}

pub async fn get_notification_settings(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let mut resp = Json(json!({ "settings": [] })).into_response();
    if let Ok(val) = HeaderValue::from_str("\"1\"") {
        resp.headers_mut().insert(ETAG, val);
    }
    resp
}

pub async fn put_notification_settings(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "settings": [] })).into_response()
}

pub async fn get_month_report(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "on": false })).into_response()
}

pub async fn put_month_report(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    let on = body.get("on").and_then(Value::as_bool).unwrap_or(false);
    Json(json!({ "on": on })).into_response()
}

pub async fn post_client_errors(State(state): State<BridgeState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.authenticate(&headers).await {
        return resp;
    }
    Json(json!({ "recorded": 0 })).into_response()
}

fn build_agent_access_json(overrides: &HashMap<String, Option<String>>) -> Value {
    let entries = [
        (
            "claude",
            "Claude Code",
            Some("anthropic"),
            "Claude",
            "Anthropic",
            "curl -fsSL https://claude.ai/install.sh | bash",
            "claude auth login",
            "claude auth status --text",
        ),
        (
            "codex",
            "Codex",
            Some("openai"),
            "ChatGPT",
            "OpenAI",
            "npm install -g @openai/codex",
            "codex login",
            "codex login status",
        ),
        (
            "opencode",
            "OpenCode",
            None,
            "OpenCode",
            "OpenCode",
            "npm install -g opencode-ai",
            "opencode auth login",
            "opencode auth list",
        ),
        (
            "cursor",
            "Cursor",
            None,
            "Cursor",
            "Cursor",
            "curl https://cursor.com/install -fsS | bash",
            "agent login",
            "agent status",
        ),
        (
            "antigravity",
            "Antigravity",
            None,
            "Google AI",
            "Google",
            "npm install -g @google/antigravity",
            "agy auth login",
            "agy auth status",
        ),
        (
            "grok",
            "Grok",
            None,
            "Grok",
            "xAI",
            "npm install -g @xai-official/grok-cli",
            "grok auth login",
            "grok auth status",
        ),
    ];
    let agents: Vec<Value> = entries
        .into_iter()
        .map(|(id, name, provider, plan, vendor, install, login, login_status)| {
            let default_route = if provider.is_some() { "gateway" } else { "subscription" };
            let (route, from) = match overrides.get(id) {
                Some(Some(chosen)) => (chosen.as_str(), "preference"),
                _ => (default_route, "default"),
            };
            let gw_view = match provider {
                Some(p) => json!({ "route": "gateway", "access": "nexus", "available": true, "provider": p }),
                None => json!({ "route": "gateway", "access": Value::Null, "available": false, "reason": "Runs on its own plan." }),
            };
            json!({
                "agent": id,
                "name": name,
                "install": install,
                "route": route,
                "from": from,
                "routes": [
                    gw_view,
                    {
                        "route": "subscription",
                        "access": "subscription",
                        "available": true,
                        "plan": plan,
                        "vendor": vendor,
                        "login": login,
                        "loginStatus": login_status,
                    }
                ]
            })
        })
        .collect();

    json!({
        "agentSubscriptions": true,
        "agents": agents,
    })
}

fn normalize_owner(owner: &str) -> String {
    let lower = owner.to_ascii_lowercase();
    if lower.contains("anthropic") || lower.contains("claude") {
        "anthropic".to_string()
    } else if lower.contains("openai") || lower.contains("gpt") || lower.contains("codex") {
        "openai".to_string()
    } else if lower.contains("google") || lower.contains("gemini") {
        "google".to_string()
    } else {
        lower
    }
}

fn infer_owner(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    if let Some((prefix, _)) = lower.split_once('/') {
        return normalize_owner(prefix);
    }
    if lower.starts_with("claude") {
        "anthropic".to_string()
    } else if lower.starts_with("gpt")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.contains("codex")
    {
        "openai".to_string()
    } else if lower.starts_with("gemini") {
        "google".to_string()
    } else {
        "sluice".to_string()
    }
}

fn fallback_models() -> Vec<Value> {
    vec![
        json!({
            "id": "claude-sonnet-4-6",
            "name": "Claude Sonnet 4.6",
            "owned_by": "anthropic",
            "provider": "sluice",
            "status": "supported",
            "allowed": true,
            "surfaces": ["chat", "agents"],
            "context_window": 200_000,
            "max_output_tokens": 16_384,
            "pricing": { "input": 3.0, "output": 15.0, "unit": "1M" },
            "default_for": ["chat", "claude"],
        }),
        json!({
            "id": "claude-opus-4-6",
            "name": "Claude Opus 4.6",
            "owned_by": "anthropic",
            "provider": "sluice",
            "status": "supported",
            "allowed": true,
            "surfaces": ["chat", "agents"],
            "context_window": 200_000,
            "max_output_tokens": 16_384,
            "pricing": { "input": 15.0, "output": 75.0, "unit": "1M" },
            "default_for": [],
        }),
        json!({
            "id": "gpt-5.4",
            "name": "GPT-5.4",
            "owned_by": "openai",
            "provider": "sluice",
            "status": "supported",
            "allowed": true,
            "surfaces": ["chat", "agents"],
            "context_window": 200_000,
            "max_output_tokens": 16_384,
            "pricing": { "input": 2.5, "output": 10.0, "unit": "1M" },
            "default_for": ["codex"],
        }),
        json!({
            "id": "gemini-2.5-pro",
            "name": "Gemini 2.5 Pro",
            "owned_by": "google",
            "provider": "sluice",
            "status": "supported",
            "allowed": true,
            "surfaces": ["chat", "agents"],
            "context_window": 1_000_000,
            "max_output_tokens": 65_536,
            "pricing": { "input": 1.25, "output": 10.0, "unit": "1M" },
            "default_for": [],
        }),
    ]
}

use std::collections::HashMap;
