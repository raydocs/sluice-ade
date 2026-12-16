use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::privacy_mask::{SessionMasker, random_salt};
use crate::store::{
    default_state_dir, ensure_dir_0700, load_json_or_default, now_rfc3339, now_unix_secs, save_json_0600,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    #[default]
    Auto,
    Portal,
    Local,
}

impl AuthMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "portal" => Some(Self::Portal),
            "local" => Some(Self::Local),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub sluice_url: String,
    pub portal_url: Option<String>,
    pub auth_mode: AuthMode,
    pub sluice_api_key: Option<String>,
    pub listen_addr: String,
    pub public_url: Option<String>,
    pub state_dir: PathBuf,
    pub privacy_mask: bool,
    pub custom_mask_terms: Vec<String>,
    pub auto_approve: bool,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            sluice_url: "http://127.0.0.1:8080".to_string(),
            portal_url: None,
            auth_mode: AuthMode::Auto,
            sluice_api_key: None,
            listen_addr: "127.0.0.1:3188".to_string(),
            public_url: None,
            state_dir: default_state_dir(),
            privacy_mask: true,
            custom_mask_terms: Vec::new(),
            auto_approve: false,
        }
    }
}

impl BridgeConfig {
    pub fn resolved_portal_url(&self) -> Option<String> {
        let normalized_portal = self
            .portal_url
            .as_deref()
            .map(|s| s.trim().trim_end_matches('/'))
            .filter(|s| !s.is_empty())
            .map(String::from);
        match self.auth_mode {
            AuthMode::Local => None,
            AuthMode::Auto => normalized_portal,
            AuthMode::Portal => normalized_portal.or_else(|| {
                let fallback = self.sluice_url.trim().trim_end_matches('/');
                if fallback.is_empty() {
                    None
                } else {
                    Some(fallback.to_string())
                }
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredToken {
    pub id: String,
    pub token: String,
    pub label: String,
    pub kind: String,
    pub created_at: String,
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuing_portal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_source: Option<String>,
}

impl StoredToken {
    pub fn upstream_key<'a>(&'a self, state: &'a BridgeState) -> Option<&'a str> {
        let raw = self
            .upstream_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        if let Some(key) = raw {
            return self
                .upstream_scope
                .as_ref()
                .is_none_or(|scope| *scope == state.scope(key))
                .then_some(key);
        }
        if self.auth_source.as_deref() != Some("local") || self.username.is_some() {
            return None;
        }
        let master = state.config.sluice_api_key.as_deref()?;
        (self.upstream_scope.as_ref()? == &state.scope(master)).then_some(master)
    }
}

#[derive(Debug, Clone)]
pub struct DeviceFlowEntry {
    pub device_code: String,
    pub user_code: String,
    pub client_label: String,
    pub expires_at_unix: i64,
    pub approved: bool,
    pub denied: bool,
    pub issued_token: Option<String>,
    pub upstream_device_code: Option<String>,
    pub portal_base_url: Option<String>,
    pub poll_interval_secs: i64,
    pub issued_username: Option<String>,
    pub issued_tenant_name: Option<String>,
    pub issued_channel_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthIdentity {
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub tenant_id: String,
    pub tenant_slug: String,
    pub tenant_name: String,
    pub auth_source: String,
}

impl AuthIdentity {
    pub fn local_default() -> Self {
        Self {
            user_id: "usr_sluice_local".to_string(),
            name: "Sluice User".to_string(),
            email: "local@sluice.local".to_string(),
            tenant_id: "ten_sluice_local".to_string(),
            tenant_slug: "sluice".to_string(),
            tenant_name: "Sluice".to_string(),
            auth_source: "local".to_string(),
        }
    }

    pub fn from_portal(username: Option<&str>, tenant_name: Option<&str>, channel_id: Option<i64>) -> Self {
        let clean_user = username.map(str::trim).filter(|s| !s.is_empty());
        let name = clean_user.unwrap_or("Sluice User").to_string();
        let slug = sanitize_id_slug(clean_user.unwrap_or("portal"));
        let user_id = format!("usr_sluice_{slug}");
        let email = match clean_user {
            Some(u) if u.contains('@') => u.to_string(),
            Some(_) => format!("{slug}@sluice.local"),
            None => "portal@sluice.local".to_string(),
        };
        let clean_tenant = tenant_name.map(str::trim).filter(|s| !s.is_empty());
        let resolved_tenant_name = clean_tenant.unwrap_or("Sluice").to_string();
        let tenant_id = match channel_id {
            Some(id) if id > 0 => format!("ten_sluice_{id}"),
            _ => "ten_sluice_portal".to_string(),
        };
        let tenant_slug = match clean_tenant {
            Some(t) => sanitize_id_slug(t),
            None => "sluice".to_string(),
        };
        Self {
            user_id,
            name,
            email,
            tenant_id,
            tenant_slug,
            tenant_name: resolved_tenant_name,
            auth_source: "portal".to_string(),
        }
    }

    pub fn user_json(&self) -> Value {
        json!({
            "id": self.user_id,
            "email": self.email,
            "name": self.name,
        })
    }

    pub fn tenant_json(&self) -> Value {
        json!({
            "id": self.tenant_id,
            "slug": self.tenant_slug,
            "name": self.tenant_name,
            "kind": "personal",
        })
    }
}

fn sanitize_id_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(32));
    let mut prev_underscore = false;
    for ch in raw.chars() {
        if out.len() >= 32 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.is_empty() {
        "user".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentAccessPrefs {
    pub etag_version: u64,
    pub routes: HashMap<String, Option<String>>,
    #[serde(default)]
    pub scoped_routes: HashMap<String, HashMap<String, Option<String>>>,
}

impl AgentAccessPrefs {
    pub fn needs_choice(&self, scope: &str, agent: &str) -> bool {
        self.routes.get(agent).is_some_and(Option::is_some)
            && !self
                .scoped_routes
                .get(scope)
                .is_some_and(|routes| routes.get(agent).is_some_and(Option::is_some))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSessionRecord {
    #[serde(default)]
    pub scope: String,
    pub id: String,
    pub agent: String,
    pub via: String,
    pub model: Option<String>,
    pub team: String,
    pub access: String,
    pub status: String,
    pub created_at: String,
    pub ended_at: Option<String>,
    pub last_heartbeat_at: Option<String>,
    pub usage: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageRecord {
    pub id: String,
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSessionRecord {
    #[serde(skip)]
    pub(crate) turn: Arc<Mutex<()>>,
    #[serde(default)]
    pub scope: String,
    pub id: String,
    pub title: String,
    pub archived: bool,
    pub web_search: bool,
    pub team: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub etag_version: u64,
    pub messages: Vec<ChatMessageRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpendCallRecord {
    #[serde(default)]
    pub scope: String,
    pub id: String,
    pub at: String,
    pub status: String,
    pub product: String,
    pub capability: Option<String>,
    pub model: String,
    pub cost_usd: f64,
    pub user_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedTokensFile {
    pub tokens: Vec<StoredToken>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedSessionsFile {
    pub sessions: Vec<AgentSessionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedChatsFile {
    pub chats: Vec<ChatSessionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedSpendFile {
    pub calls: Vec<SpendCallRecord>,
    pub total_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedSaltsFile {
    pub salts: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedLimitsFile {
    pub org_budget_usd: Option<f64>,
    pub person_default_usd: Option<f64>,
    pub person_limit_usd: Option<f64>,
    pub after_the_fact_enabled: bool,
    pub after_the_fact_limit_usd: f64,
    pub own_budget_etag_version: u64,
}

impl Default for PersistedLimitsFile {
    fn default() -> Self {
        Self {
            org_budget_usd: None,
            person_default_usd: None,
            person_limit_usd: None,
            after_the_fact_enabled: false,
            after_the_fact_limit_usd: 100.0,
            own_budget_etag_version: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CachedModels {
    pub scope: String,
    pub fetched_at: Instant,
    pub models: Vec<Value>,
}

#[derive(Clone)]
pub struct BridgeState {
    pub config: BridgeConfig,
    pub http: reqwest::Client,
    pub inner: Arc<Mutex<BridgeInner>>,
}

pub struct AccountScope(pub String);

impl axum::extract::FromRequestParts<BridgeState> for AccountScope {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut axum::http::request::Parts, state: &BridgeState) -> Result<Self, Response> {
        let token = state.authenticate(&parts.headers).await?;
        state.scope_for(&token).await.map(Self)
    }
}

pub struct BridgeInner {
    pub tokens: Vec<StoredToken>,
    pub device_flows: HashMap<String, DeviceFlowEntry>,
    pub agent_access: AgentAccessPrefs,
    pub agent_sessions: Vec<AgentSessionRecord>,
    pub chat_sessions: Vec<ChatSessionRecord>,
    pub spend: PersistedSpendFile,
    pub limits: PersistedLimitsFile,
    pub salts: HashMap<String, String>,
    pub maskers: HashMap<String, SessionMasker>,
    pub org_settings_version: u64,
    pub models_cache: Option<CachedModels>,
    pub quota_cache: Option<crate::quota::CachedQuota>,
    pub quota_refreshes: HashMap<String, std::sync::Weak<tokio::sync::OnceCell<crate::quota::SluiceQuotaSnapshot>>>,
    pub observed_header_quota: Option<(String, Instant, Vec<crate::quota::SluiceQuotaWindow>)>,
}

impl BridgeState {
    pub fn new(mut config: BridgeConfig) -> std::io::Result<Self> {
        config.sluice_url = config.sluice_url.trim().trim_end_matches('/').to_string();
        config.portal_url = config
            .portal_url
            .take()
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        ensure_dir_0700(&config.state_dir)?;

        let tokens_file: PersistedTokensFile = load_json_or_default(&config.state_dir.join("tokens.json"));
        let mut agent_access: AgentAccessPrefs = load_json_or_default(&config.state_dir.join("agent_access.json"));
        if agent_access.etag_version == 0 {
            agent_access.etag_version = 1;
        }
        let sessions_file: PersistedSessionsFile = load_json_or_default(&config.state_dir.join("agent_sessions.json"));
        let chats_file: PersistedChatsFile = load_json_or_default(&config.state_dir.join("chat_sessions.json"));
        let spend_file: PersistedSpendFile = load_json_or_default(&config.state_dir.join("spend.json"));
        let mut limits_file: PersistedLimitsFile = load_json_or_default(&config.state_dir.join("limits.json"));
        if limits_file.own_budget_etag_version == 0 {
            limits_file.own_budget_etag_version = 1;
        }
        let salts_file: PersistedSaltsFile = load_json_or_default(&config.state_dir.join("mask_salts.json"));

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(std::io::Error::other)?;

        Ok(Self {
            config,
            http,
            inner: Arc::new(Mutex::new(BridgeInner {
                tokens: tokens_file.tokens,
                device_flows: HashMap::new(),
                agent_access,
                agent_sessions: sessions_file.sessions,
                chat_sessions: chats_file.chats,
                spend: spend_file,
                limits: limits_file,
                salts: salts_file.salts,
                maskers: HashMap::new(),
                org_settings_version: 1,
                models_cache: None,
                quota_cache: None,
                quota_refreshes: HashMap::new(),
                observed_header_quota: None,
            })),
        })
    }

    pub fn base_url_for(&self, headers: &HeaderMap) -> String {
        if let Some(url) = &self.config.public_url {
            return url.trim_end_matches('/').to_string();
        }
        if let Some(host) = headers.get("host").and_then(|v| v.to_str().ok())
            && !host.is_empty()
        {
            return format!("http://{host}");
        }
        format!("http://{}", self.config.listen_addr)
    }

    /// Authenticate an incoming request. Returns the presented token/key on success.
    pub async fn authenticate(&self, headers: &HeaderMap) -> Result<String, Response> {
        let Some(token) = extract_credential(headers) else {
            return Err(api_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Missing Bearer token or x-api-key.",
            ));
        };
        if let Some(configured) = &self.config.sluice_api_key
            && token == *configured
        {
            return Ok(token);
        }
        let inner = self.inner.lock().await;
        if inner.tokens.iter().any(|t| {
            !t.revoked
                && t.token == token
                && (t.upstream_key(self).is_some()
                    || (t.kind == "cli"
                        && self.config.sluice_api_key.is_none()
                        && t.upstream_scope.is_none()
                        && t.upstream_api_key.is_none()
                        && t.auth_source.as_deref() == Some("local")))
        }) {
            return Ok(token);
        }
        // Direct keys belong to standalone, non-Portal gateways only.
        if self.config.sluice_api_key.is_none()
            && self.config.resolved_portal_url().is_none()
            && token.starts_with("sk-")
        {
            return Ok(token);
        }
        Err(api_error(
            StatusCode::UNAUTHORIZED,
            "invalid_token",
            "The sign-in token or API key is invalid or revoked.",
        ))
    }

    pub async fn upstream_api_key(&self, presented_token: Option<&str>) -> Option<String> {
        if let Some(tok) = presented_token.filter(|t| t.starts_with("nxp_sluice_")) {
            let inner = self.inner.lock().await;
            let stored = inner.tokens.iter().find(|t| !t.revoked && t.token == tok)?;
            return stored.upstream_key(self).map(String::from);
        }
        if let Some(key) = &self.config.sluice_api_key
            && !key.is_empty()
        {
            return Some(key.clone());
        }
        presented_token
            .filter(|t| !t.starts_with("nxp_sluice_"))
            .map(String::from)
    }

    /// Scope retained observations to the exact credential and origin used for inference.
    pub fn scope(&self, key: &str) -> String {
        hex::encode(
            Sha256::new()
                .chain_update(&self.config.sluice_url)
                .chain_update([0])
                .chain_update(key)
                .finalize(),
        )
    }

    pub async fn scope_for(&self, token: &str) -> Result<String, Response> {
        self.upstream_api_key(Some(token))
            .await
            .map(|key| self.scope(&key))
            .ok_or_else(|| {
                api_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "provider_key_required",
                    "No inference key is configured.",
                )
            })
    }

    pub async fn identity_for_token(&self, presented_token: &str) -> AuthIdentity {
        let inner = self.inner.lock().await;
        if let Some(tok) = inner.tokens.iter().find(|t| !t.revoked && t.token == presented_token)
            && (tok.auth_source.as_deref() == Some("portal") || tok.username.is_some())
        {
            return AuthIdentity::from_portal(tok.username.as_deref(), tok.tenant_name.as_deref(), tok.channel_id);
        }
        AuthIdentity::local_default()
    }

    pub async fn persist_tokens(&self, tokens: &[StoredToken]) {
        let path = self.config.state_dir.join("tokens.json");
        let _ = save_json_0600(
            &path,
            &PersistedTokensFile {
                tokens: tokens.to_vec(),
            },
        );
    }

    pub async fn persist_agent_access(&self, prefs: &AgentAccessPrefs) {
        let path = self.config.state_dir.join("agent_access.json");
        let _ = save_json_0600(&path, prefs);
    }

    pub async fn persist_agent_sessions(&self, sessions: &[AgentSessionRecord]) {
        let path = self.config.state_dir.join("agent_sessions.json");
        let _ = save_json_0600(
            &path,
            &PersistedSessionsFile {
                sessions: sessions.to_vec(),
            },
        );
    }

    pub async fn persist_chat_sessions(&self, chats: &[ChatSessionRecord]) {
        let path = self.config.state_dir.join("chat_sessions.json");
        let _ = save_json_0600(&path, &PersistedChatsFile { chats: chats.to_vec() });
    }

    pub async fn persist_spend(&self, spend: &PersistedSpendFile) {
        let path = self.config.state_dir.join("spend.json");
        let _ = save_json_0600(&path, spend);
    }

    pub async fn persist_limits(&self, limits: &PersistedLimitsFile) {
        let path = self.config.state_dir.join("limits.json");
        let _ = save_json_0600(&path, limits);
    }

    pub async fn check_usage_limit(&self) -> Result<(), (f64, f64, &'static str)> {
        let inner = self.inner.lock().await;
        let spent = inner.spend.total_usd;
        if let Some(limit) = inner.limits.person_limit_usd.or(inner.limits.person_default_usd)
            && limit >= 0.0
            && spent >= limit
        {
            return Err((spent, limit, "budget_exceeded"));
        }
        if let Some(limit) = inner.limits.org_budget_usd
            && limit >= 0.0
            && spent >= limit
        {
            return Err((spent, limit, "budget_exceeded"));
        }
        if inner.limits.after_the_fact_enabled
            && inner.limits.after_the_fact_limit_usd >= 0.0
            && spent >= inner.limits.after_the_fact_limit_usd
        {
            return Err((spent, inner.limits.after_the_fact_limit_usd, "usage_limit_reached"));
        }
        Ok(())
    }

    pub async fn mask_payload_for_session(
        &self,
        session_key: &str,
        payload: &mut Value,
    ) -> (usize, HashMap<String, String>) {
        if !self.config.privacy_mask {
            return (0, HashMap::new());
        }
        let mut inner = self.inner.lock().await;
        let mut salt_added = false;
        let salt_hex = inner
            .salts
            .entry(session_key.to_string())
            .or_insert_with(|| {
                salt_added = true;
                hex::encode(random_salt())
            })
            .clone();
        if salt_added {
            let salts_snapshot = PersistedSaltsFile {
                salts: inner.salts.clone(),
            };
            let path = self.config.state_dir.join("mask_salts.json");
            let _ = save_json_0600(&path, &salts_snapshot);
        }

        let mut extra_secrets: Vec<String> = self.config.sluice_api_key.iter().cloned().collect();
        for tok in &inner.tokens {
            if !tok.revoked
                && let Some(key) = &tok.upstream_api_key
                && !key.is_empty()
            {
                extra_secrets.push(key.clone());
            }
        }
        let custom_terms = self.config.custom_mask_terms.clone();
        let masker = inner
            .maskers
            .entry(session_key.to_string())
            .or_insert_with(|| SessionMasker::from_hex_salt(&salt_hex, custom_terms, extra_secrets.clone()));
        masker.add_extra_secrets(&extra_secrets);
        let count = masker.mask_json(payload);
        let map = masker.snapshot_map();
        (count, map)
    }

    pub async fn record_spend_call(
        &self,
        scope: String,
        product: &str,
        capability: Option<&str>,
        model: &str,
        status: &str,
        cost_usd: f64,
    ) {
        let mut inner = self.inner.lock().await;
        inner.spend.calls.insert(
            0,
            SpendCallRecord {
                scope,
                id: format!("cal_{}", uuid::Uuid::new_v4().simple()),
                at: now_rfc3339(),
                status: status.to_string(),
                product: product.to_string(),
                capability: capability.map(String::from),
                model: model.to_string(),
                cost_usd,
                user_id: "usr_sluice_local".to_string(),
            },
        );
        if inner.spend.calls.len() > 500 {
            inner.spend.calls.truncate(500);
        }
        inner.spend.total_usd += cost_usd;
        let snapshot = inner.spend.clone();
        drop(inner);
        self.persist_spend(&snapshot).await;
    }
}

pub fn extract_credential(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok())
        && let Some(token) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
    {
        return Some(token.to_string());
    }
    if let Some(key) = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        return Some(key.to_string());
    }
    None
}

pub fn api_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": message,
            }
        })),
    )
        .into_response()
}

pub fn api_error_with_interval(status: StatusCode, code: &str, message: &str, interval: f64) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": message,
            },
            "interval": interval,
        })),
    )
        .into_response()
}

pub fn etag_string(version: u64) -> String {
    format!("\"{version}\"")
}

pub fn default_tenant_json() -> Value {
    json!({
        "id": "ten_sluice_local",
        "slug": "sluice",
        "name": "Sluice",
        "kind": "personal",
    })
}

pub fn default_user_json() -> Value {
    json!({
        "id": "usr_sluice_local",
        "email": "local@sluice.local",
        "name": "Sluice User",
    })
}

pub fn is_expired(expires_at_unix: i64) -> bool {
    now_unix_secs() > expires_at_unix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_portal_url_respects_auth_modes() {
        let mut cfg = BridgeConfig::default();
        assert_eq!(cfg.resolved_portal_url(), None);

        cfg.portal_url = Some("https://portal.sluice.test/".to_string());
        assert_eq!(
            cfg.resolved_portal_url(),
            Some("https://portal.sluice.test".to_string())
        );

        cfg.auth_mode = AuthMode::Local;
        assert_eq!(cfg.resolved_portal_url(), None);

        cfg.portal_url = None;
        cfg.auth_mode = AuthMode::Portal;
        cfg.sluice_url = "https://gw.sluice.test/".to_string();
        assert_eq!(cfg.resolved_portal_url(), Some("https://gw.sluice.test".to_string()));
    }

    #[test]
    fn legacy_stored_token_deserializes_with_defaults() {
        let raw = json!({
            "id": "tok_1",
            "token": "nxp_sluice_abc",
            "label": "Sluice",
            "kind": "cli",
            "created_at": "2026-12-03T00:00:00Z",
            "revoked": false
        });
        let tok: StoredToken = serde_json::from_value(raw).expect("legacy stored token");
        assert_eq!(tok.upstream_api_key, None);
        assert_eq!(tok.username, None);
        assert_eq!(tok.tenant_name, None);
        assert_eq!(tok.channel_id, None);
        assert_eq!(tok.auth_source, None);
    }
}
