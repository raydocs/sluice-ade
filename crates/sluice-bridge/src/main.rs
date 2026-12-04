use std::path::PathBuf;

use serde::Deserialize;
use sluice_bridge::store::default_state_dir;
use sluice_bridge::{AuthMode, BridgeConfig, serve};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileConfig {
    sluice_url: Option<String>,
    portal_url: Option<String>,
    auth_mode: Option<String>,
    sluice_api_key: Option<String>,
    listen_addr: Option<String>,
    public_url: Option<String>,
    privacy_mask: Option<bool>,
    custom_mask_terms: Option<Vec<String>>,
    auto_approve: Option<bool>,
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn env_bool(name: &str) -> Option<bool> {
    env_nonempty(name).map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"))
}

#[tokio::main]
async fn main() {
    let state_dir: PathBuf = env_nonempty("SLUICE_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_state_dir);

    let file_cfg: FileConfig = std::fs::read(state_dir.join("bridge.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();

    let mut cfg = BridgeConfig {
        state_dir,
        ..BridgeConfig::default()
    };

    if let Some(url) = env_nonempty("SLUICE_URL").or(file_cfg.sluice_url) {
        cfg.sluice_url = url;
    }
    if let Some(portal_url) = env_nonempty("SLUICE_PORTAL_URL").or(file_cfg.portal_url) {
        cfg.portal_url = Some(portal_url);
    }
    if let Some(raw_mode) = env_nonempty("SLUICE_AUTH_MODE").or(file_cfg.auth_mode)
        && let Some(mode) = AuthMode::parse(&raw_mode)
    {
        cfg.auth_mode = mode;
    }
    if let Some(key) = env_nonempty("SLUICE_API_KEY").or(file_cfg.sluice_api_key) {
        cfg.sluice_api_key = Some(key);
    }
    if let Some(listen) = env_nonempty("SLUICE_BRIDGE_LISTEN").or(file_cfg.listen_addr) {
        cfg.listen_addr = listen;
    }
    if let Some(public_url) = env_nonempty("SLUICE_BRIDGE_PUBLIC_URL").or(file_cfg.public_url) {
        cfg.public_url = Some(public_url);
    }
    if let Some(mask) = env_bool("SLUICE_PRIVACY_MASK").or(file_cfg.privacy_mask) {
        cfg.privacy_mask = mask;
    }
    if let Some(terms) = env_nonempty("SLUICE_PRIVACY_TERMS") {
        cfg.custom_mask_terms = terms
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    } else if let Some(terms) = file_cfg.custom_mask_terms {
        cfg.custom_mask_terms = terms;
    }
    if let Some(auto) = env_bool("SLUICE_BRIDGE_AUTO_APPROVE").or(file_cfg.auto_approve) {
        cfg.auto_approve = auto;
    }

    let resolved_portal = cfg.resolved_portal_url();
    let auth_label = if resolved_portal.is_some() { "portal" } else { "local" };
    eprintln!(
        "sluice-bridge listening on http://{} (upstream: {}, auth: {}, portal: {}, privacy_mask: {}, state: {})",
        cfg.listen_addr,
        cfg.sluice_url,
        auth_label,
        resolved_portal.as_deref().unwrap_or("disabled"),
        cfg.privacy_mask,
        cfg.state_dir.display()
    );

    if let Err(err) = serve(cfg).await {
        eprintln!("sluice-bridge failed: {err}");
        std::process::exit(1);
    }
}
