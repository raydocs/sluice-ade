use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::state::BridgeState;

const QUOTA_CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SluiceQuotaWindow {
    pub label: String,
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SluiceExtraUsage {
    pub enabled: bool,
    pub spend_limit_reached: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SluiceQuotaSnapshot {
    pub upstream_host: String,
    pub fetched_at_ms: i64,
    pub source: String,
    pub windows: Vec<SluiceQuotaWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<SluiceExtraUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CachedQuota {
    pub scope: String,
    pub fetched_at: Instant,
    pub snapshot: SluiceQuotaSnapshot,
}

pub fn now_unix_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

pub fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    let dt = time::OffsetDateTime::parse(raw.trim(), &time::format_description::well_known::Rfc3339).ok()?;
    let ms = (dt.unix_timestamp_nanos() / 1_000_000) as i64;
    if ms <= 0 { None } else { Some(ms) }
}

pub fn upstream_host(sluice_url: &str) -> String {
    let trimmed = sluice_url.trim().trim_end_matches('/');
    trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed)
        .to_string()
}

pub fn parse_claude_oauth_usage(body: &Value) -> (Vec<SluiceQuotaWindow>, Option<SluiceExtraUsage>) {
    let mut windows = Vec::new();
    if let Some(limits) = body.get("limits").and_then(Value::as_array) {
        for item in limits {
            let kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
            let Some(percent) = item.get("percent").and_then(Value::as_f64) else {
                continue;
            };
            if !(0.0..=100.0).contains(&percent) {
                continue;
            }
            let resets_at = item.get("resets_at").and_then(Value::as_str).and_then(parse_rfc3339_ms);
            let (label, models) = match kind {
                "session" => ("Session".to_string(), Vec::new()),
                "weekly_all" => ("Weekly".to_string(), Vec::new()),
                "weekly_scoped" => {
                    let model = item
                        .get("scope")
                        .and_then(|s| s.get("model"))
                        .and_then(|m| m.get("display_name"))
                        .and_then(Value::as_str)
                        .or_else(|| item.get("group").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Model");
                    (format!("Weekly · {model}"), vec![model.to_string()])
                }
                _ => continue,
            };
            windows.push(SluiceQuotaWindow {
                label,
                used_percent: percent,
                resets_at,
                models,
            });
        }
    }

    if windows.is_empty() {
        for (key, label) in [("five_hour", "Session"), ("seven_day", "Weekly")] {
            let Some(entry) = body.get(key).and_then(Value::as_object) else {
                continue;
            };
            let Some(utilization) = entry.get("utilization").and_then(Value::as_f64) else {
                continue;
            };
            if !(0.0..=100.0).contains(&utilization) {
                continue;
            }
            let resets_at = entry
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_ms);
            windows.push(SluiceQuotaWindow {
                label: label.to_string(),
                used_percent: utilization,
                resets_at,
                models: Vec::new(),
            });
        }
    }

    let extra_usage = body
        .get("extra_usage")
        .and_then(Value::as_object)
        .map(|extra| SluiceExtraUsage {
            enabled: extra.get("is_enabled").and_then(Value::as_bool).unwrap_or(false),
            spend_limit_reached: extra
                .get("spend_limit_reached")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });

    (windows, extra_usage)
}

pub fn parse_codex_v1_usage(body: &Value) -> Vec<SluiceQuotaWindow> {
    let mut windows = Vec::new();
    let Some(rate_limit) = body.get("rate_limit").and_then(Value::as_object) else {
        return windows;
    };

    if let Some(primary) = rate_limit.get("primary_window").and_then(Value::as_object)
        && let Some(used_percent) = primary.get("used_percent").and_then(Value::as_f64)
        && (0.0..=100.0).contains(&used_percent)
    {
        let limit_secs = primary
            .get("limit_window_seconds")
            .and_then(Value::as_i64)
            .unwrap_or(18_000);
        let label = if limit_secs <= 21_600 { "Session" } else { "Primary" };
        let resets_at = primary
            .get("reset_at")
            .and_then(Value::as_i64)
            .filter(|secs| *secs > 0)
            .map(|secs| secs * 1000);
        windows.push(SluiceQuotaWindow {
            label: label.to_string(),
            used_percent,
            resets_at,
            models: Vec::new(),
        });
    }

    if let Some(secondary) = rate_limit.get("secondary_window").and_then(Value::as_object)
        && let Some(used_percent) = secondary.get("used_percent").and_then(Value::as_f64)
        && (0.0..=100.0).contains(&used_percent)
    {
        let resets_at = secondary
            .get("reset_at")
            .and_then(Value::as_i64)
            .filter(|secs| *secs > 0)
            .map(|secs| secs * 1000);
        windows.push(SluiceQuotaWindow {
            label: "Weekly".to_string(),
            used_percent,
            resets_at,
            models: Vec::new(),
        });
    }

    windows
}

pub fn parse_unified_ratelimit_headers(headers: &HeaderMap) -> Vec<SluiceQuotaWindow> {
    let mut windows = Vec::new();
    for (util_hdr, reset_hdr, label) in [
        (
            "anthropic-ratelimit-unified-5h-utilization",
            "anthropic-ratelimit-unified-5h-reset",
            "Session",
        ),
        (
            "anthropic-ratelimit-unified-7d-utilization",
            "anthropic-ratelimit-unified-7d-reset",
            "Weekly",
        ),
    ] {
        let Some(raw_util) = headers
            .get(util_hdr)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<f64>().ok())
        else {
            continue;
        };
        if !(0.0..=100.0).contains(&raw_util) {
            continue;
        }
        let used_percent = if raw_util <= 1.0 { raw_util * 100.0 } else { raw_util };
        let resets_at = headers
            .get(reset_hdr)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|secs| *secs > 0)
            .map(|secs| secs * 1000);
        windows.push(SluiceQuotaWindow {
            label: label.to_string(),
            used_percent,
            resets_at,
            models: Vec::new(),
        });
    }
    windows
}

pub async fn record_observed_headers(state: &BridgeState, scope: &str, headers: &HeaderMap) {
    let windows = parse_unified_ratelimit_headers(headers);
    if windows.is_empty() {
        return;
    }
    let mut inner = state.inner.lock().await;
    inner.observed_header_quota = Some((scope.into(), Instant::now(), windows));
    inner.quota_cache = None;
}

pub async fn ingest_oauth_usage_json(state: &BridgeState, key: &str, body: &Value) {
    let (windows, extra_usage) = parse_claude_oauth_usage(body);
    if windows.is_empty() && extra_usage.is_none() {
        return;
    }
    let snapshot = SluiceQuotaSnapshot {
        upstream_host: upstream_host(&state.config.sluice_url),
        fetched_at_ms: now_unix_ms(),
        source: "sluice_oauth_usage".to_string(),
        windows,
        extra_usage,
        error: None,
    };
    let mut inner = state.inner.lock().await;
    inner.quota_cache = Some(CachedQuota {
        scope: state.scope(key),
        fetched_at: Instant::now(),
        snapshot,
    });
}

pub async fn ingest_v1_usage_json(state: &BridgeState, key: &str, body: &Value) {
    let windows = parse_codex_v1_usage(body);
    if windows.is_empty() {
        return;
    }
    let snapshot = SluiceQuotaSnapshot {
        upstream_host: upstream_host(&state.config.sluice_url),
        fetched_at_ms: now_unix_ms(),
        source: "sluice_v1_usage".to_string(),
        windows,
        extra_usage: None,
        error: None,
    };
    let mut inner = state.inner.lock().await;
    inner.quota_cache = Some(CachedQuota {
        scope: state.scope(key),
        fetched_at: Instant::now(),
        snapshot,
    });
}

pub async fn fetch_sluice_quota(state: &BridgeState, upstream_key: Option<&str>, force: bool) -> SluiceQuotaSnapshot {
    let host = upstream_host(&state.config.sluice_url);
    let Some(key) = upstream_key else {
        return SluiceQuotaSnapshot {
            upstream_host: host,
            fetched_at_ms: now_unix_ms(),
            source: "sluice_unavailable".into(),
            windows: vec![],
            extra_usage: None,
            error: Some("No Sluice credential".into()),
        };
    };
    let scope = state.scope(key);
    let refresh = {
        let mut inner = state.inner.lock().await;
        if !force
            && let Some(cached) = &inner.quota_cache
            && cached.scope == scope
            && cached.fetched_at.elapsed() < QUOTA_CACHE_TTL
        {
            return cached.snapshot.clone();
        }
        // Spend and Billing load together. Share only live requests, never credentials or completed failures.
        inner.quota_refreshes.retain(|_, cell| cell.strong_count() > 0);
        let entry = inner.quota_refreshes.entry(scope.clone()).or_default();
        entry.upgrade().unwrap_or_else(|| {
            let cell = Arc::new(tokio::sync::OnceCell::new());
            *entry = Arc::downgrade(&cell);
            cell
        })
    };
    refresh
        .get_or_init(|| refresh_quota(state, key, scope, host))
        .await
        .clone()
}

async fn refresh_quota(state: &BridgeState, key: &str, scope: String, host: String) -> SluiceQuotaSnapshot {
    let mut last_err: Option<String> = None;

    // 1. Primary: GET <SLUICE_URL>/api/oauth/usage
    let oauth_url = format!("{}/api/oauth/usage", state.config.sluice_url);
    let req = state
        .http
        .get(&oauth_url)
        .timeout(Duration::from_secs(3))
        .header("x-api-key", key)
        .bearer_auth(key);
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(body) = resp.json::<Value>().await {
                let (windows, extra_usage) = parse_claude_oauth_usage(&body);
                if !windows.is_empty() {
                    let snapshot = SluiceQuotaSnapshot {
                        upstream_host: host,
                        fetched_at_ms: now_unix_ms(),
                        source: "sluice_oauth_usage".to_string(),
                        windows,
                        extra_usage,
                        error: None,
                    };
                    let mut inner = state.inner.lock().await;
                    inner.quota_cache = Some(CachedQuota {
                        scope,
                        fetched_at: Instant::now(),
                        snapshot: snapshot.clone(),
                    });
                    return snapshot;
                }
            }
        }
        Ok(resp) => {
            last_err = Some(format!("HTTP {}", resp.status().as_u16()));
        }
        Err(err) => {
            last_err = Some(err.to_string());
        }
    }

    // 2. Fallback: GET <SLUICE_URL>/v1/usage
    let v1_url = format!("{}/v1/usage", state.config.sluice_url);
    let req = state
        .http
        .get(&v1_url)
        .timeout(Duration::from_secs(3))
        .bearer_auth(key)
        .header("x-api-key", key);
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(body) = resp.json::<Value>().await {
                let windows = parse_codex_v1_usage(&body);
                if !windows.is_empty() {
                    let snapshot = SluiceQuotaSnapshot {
                        upstream_host: host,
                        fetched_at_ms: now_unix_ms(),
                        source: "sluice_v1_usage".to_string(),
                        windows,
                        extra_usage: None,
                        error: None,
                    };
                    let mut inner = state.inner.lock().await;
                    inner.quota_cache = Some(CachedQuota {
                        scope,
                        fetched_at: Instant::now(),
                        snapshot: snapshot.clone(),
                    });
                    return snapshot;
                }
            }
            // Clear HTTP error if /v1/usage returned 200 empty windows.
            last_err = None;
        }
        Ok(resp) => {
            if last_err.is_none() {
                last_err = Some(format!("HTTP {}", resp.status().as_u16()));
            }
        }
        Err(err) => {
            if last_err.is_none() {
                last_err = Some(err.to_string());
            }
        }
    }

    // 3. Fallback: observed inference response headers (`anthropic-ratelimit-unified-*`)
    let mut inner = state.inner.lock().await;
    if let Some((owner, at, windows)) = &inner.observed_header_quota
        && *owner == scope
        && at.elapsed() < QUOTA_CACHE_TTL
        && last_err.is_none()
    {
        let snapshot = SluiceQuotaSnapshot {
            upstream_host: host,
            fetched_at_ms: now_unix_ms(),
            source: "sluice_headers".to_string(),
            windows: windows.clone(),
            extra_usage: None,
            error: None,
        };
        return snapshot;
    }

    // 4. Graceful unseated / unreachable snapshot (cached for TTL to avoid hammering upstream)
    let source = if last_err.is_some() {
        "sluice_unreachable"
    } else {
        "sluice_unseated"
    };
    let snapshot = SluiceQuotaSnapshot {
        upstream_host: host,
        fetched_at_ms: now_unix_ms(),
        source: source.to_string(),
        windows: Vec::new(),
        extra_usage: None,
        error: last_err,
    };
    inner.quota_cache = Some(CachedQuota {
        scope,
        fetched_at: Instant::now(),
        snapshot: snapshot.clone(),
    });
    snapshot
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;
    use serde_json::json;

    use super::*;

    #[test]
    fn invalid_usage_is_not_a_full_or_empty_allowance() {
        let body = json!({
            "limits": [{"kind":"session", "percent":-2}],
            "seven_day": {"utilization":101},
            "rate_limit": {"primary_window":{"used_percent":-1},"secondary_window":{"used_percent":110}}
        });
        assert!(parse_claude_oauth_usage(&body).0.is_empty());
        assert!(parse_codex_v1_usage(&body).is_empty());
        let mut headers = HeaderMap::new();
        headers.insert(
            "anthropic-ratelimit-unified-5h-utilization",
            HeaderValue::from_static("-0.5"),
        );
        assert!(parse_unified_ratelimit_headers(&headers).is_empty());
    }

    #[test]
    fn parses_claude_oauth_usage_limits_and_fallback() {
        let rich = json!({
            "five_hour": { "utilization": 12.5, "resets_at": "2026-12-03T18:00:00Z" },
            "seven_day": { "utilization": 34.0, "resets_at": "2026-12-08T00:00:00Z" },
            "limits": [
                { "kind": "session", "group": "g1", "percent": 15.0, "resets_at": "2026-12-03T18:00:00Z", "is_active": true },
                { "kind": "weekly_all", "group": "g1", "percent": 34.0, "resets_at": "2026-12-08T00:00:00Z", "is_active": true },
                { "kind": "weekly_scoped", "group": "opus", "percent": 20.0, "resets_at": "2026-12-08T00:00:00Z", "scope": { "model": { "display_name": "Opus" } } }
            ],
            "extra_usage": { "is_enabled": true, "spend_limit_reached": false }
        });
        let (windows, extra) = parse_claude_oauth_usage(&rich);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].label, "Session");
        assert_eq!(windows[0].used_percent, 15.0);
        assert!(windows[0].resets_at.is_some());
        assert_eq!(windows[2].label, "Weekly · Opus");
        assert_eq!(windows[2].models, vec!["Opus".to_string()]);
        assert_eq!(
            extra,
            Some(SluiceExtraUsage {
                enabled: true,
                spend_limit_reached: false
            })
        );

        let basic = json!({
            "five_hour": { "utilization": 40.0, "resets_at": "2026-12-03T19:00:00Z" },
            "seven_day": { "utilization": 50.0, "resets_at": "2026-12-09T00:00:00Z" }
        });
        let (basic_windows, basic_extra) = parse_claude_oauth_usage(&basic);
        assert_eq!(basic_windows.len(), 2);
        assert_eq!(basic_windows[0].label, "Session");
        assert_eq!(basic_windows[1].label, "Weekly");
        assert_eq!(basic_extra, None);
    }

    #[test]
    fn parses_codex_v1_usage_and_unified_headers() {
        let codex = json!({
            "rate_limit": {
                "allowed": true,
                "limit_reached": false,
                "primary_window": { "used_percent": 18.0, "limit_window_seconds": 18000, "reset_at": 1796340000 },
                "secondary_window": { "used_percent": 45.0, "limit_window_seconds": 604800, "reset_at": 1796740000 }
            }
        });
        let windows = parse_codex_v1_usage(&codex);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "Session");
        assert_eq!(windows[0].resets_at, Some(1_796_340_000_000));
        assert_eq!(windows[1].label, "Weekly");

        let mut headers = HeaderMap::new();
        headers.insert(
            "anthropic-ratelimit-unified-5h-utilization",
            HeaderValue::from_static("0.42"),
        );
        headers.insert(
            "anthropic-ratelimit-unified-5h-reset",
            HeaderValue::from_static("1796340000"),
        );
        let hdr_windows = parse_unified_ratelimit_headers(&headers);
        assert_eq!(hdr_windows.len(), 1);
        assert_eq!(hdr_windows[0].label, "Session");
        assert!((hdr_windows[0].used_percent - 42.0).abs() < 1e-6);
        assert_eq!(hdr_windows[0].resets_at, Some(1_796_340_000_000));
    }
}
