use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::privacy_mask::{SessionMasker, random_salt};
use crate::store::{
    default_state_dir, ensure_dir_0700, load_json_or_default, now_rfc3339, now_unix_secs, save_json_0600,
};

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub sluice_url: String,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredToken {
    pub id: String,
    pub token: String,
    pub label: String,
    pub kind: String,
    pub created_at: String,
    pub revoked: bool,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentAccessPrefs {
    pub etag_version: u64,
    pub routes: HashMap<String, Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSessionRecord {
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
    pub fetched_at: Instant,
    pub models: Vec<Value>,
}

#[derive(Clone)]
pub struct BridgeState {
    pub config: BridgeConfig,
    pub http: reqwest::Client,
    pub inner: Arc<Mutex<BridgeInner>>,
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
    pub observed_header_quota: Vec<crate::quota::SluiceQuotaWindow>,
}

impl BridgeState {
    pub fn new(mut config: BridgeConfig) -> std::io::Result<Self> {
        config.sluice_url = config.sluice_url.trim_end_matches('/').to_string();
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
                observed_header_quota: Vec::new(),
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
        if inner.tokens.iter().any(|t| !t.revoked && t.token == token) {
            return Ok(token);
        }
        // When no master SLUICE_API_KEY is configured, accept direct Sluice API keys (`sk-...`).
        if self.config.sluice_api_key.is_none() && token.starts_with("sk-") {
            return Ok(token);
        }
        Err(api_error(
            StatusCode::UNAUTHORIZED,
            "invalid_token",
            "The sign-in token or API key is invalid or revoked.",
        ))
    }

    pub fn upstream_api_key(&self, presented_token: Option<&str>) -> Option<String> {
        if let Some(key) = &self.config.sluice_api_key
            && !key.is_empty()
        {
            return Some(key.clone());
        }
        presented_token
            .filter(|t| !t.starts_with("nxp_sluice_"))
            .map(String::from)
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

        let extra_secrets: Vec<String> = self.config.sluice_api_key.iter().cloned().collect();
        let custom_terms = self.config.custom_mask_terms.clone();
        let masker = inner
            .maskers
            .entry(session_key.to_string())
            .or_insert_with(|| SessionMasker::from_hex_salt(&salt_hex, custom_terms, extra_secrets));
        let count = masker.mask_json(payload);
        let map = masker.snapshot_map();
        (count, map)
    }

    pub async fn record_spend_call(
        &self,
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

pub fn etag_string(version: u64) -> String {
    format!("\"{version}\"")
}

pub fn default_tenant_json() -> Value {
    json!({
        "id": "ten_sluice_local",
        "slug": "sluice",
        "name": "Sluice ADE",
        "kind": "personal",
    })
}

pub fn default_user_json() -> Value {
    json!({
        "id": "usr_sluice_local",
        "email": "local@sluice.ade",
        "name": "Sluice User",
    })
}

pub fn is_expired(expires_at_unix: i64) -> bool {
    now_unix_secs() > expires_at_unix
}
