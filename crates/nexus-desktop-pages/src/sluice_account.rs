use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Div, px};
use serde_json::Value;

use crate::{palette::Palette, ui};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Account {
    gateway: String,
    windows: Vec<(String, String, String)>,
    calls: Option<u64>,
    recent: Vec<(String, String, String)>,
    portal: Option<String>,
}

impl Account {
    pub(crate) fn mark_unavailable(&mut self) {
        self.calls = None;
        self.recent.clear();
        self.windows = vec![(
            "Quota unavailable".into(),
            "Check your connection and sign-in.".into(),
            String::new(),
        )];
    }

    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let quota = value.get("sluiceQuota")?;
        let host = quota["upstreamHost"].as_str().unwrap_or("Sluice Gateway");
        let name = value["sluiceAccount"].as_str().unwrap_or("API key");
        let mut windows = Vec::new();
        for window in quota["windows"].as_array().into_iter().flatten() {
            let (Some(label), Some(used)) = (window["label"].as_str(), window["usedPercent"].as_f64()) else {
                continue;
            };
            let reset = window["resetsAt"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|at| format!("Resets {}", at.with_timezone(&chrono::Local).format("%b %d, %H:%M")))
                .unwrap_or_default();
            windows.push((label.to_owned(), reset, format!("{used:.1}% used")));
        }
        if windows.is_empty() {
            windows.push((
                "Quota unavailable".into(),
                if quota["error"].is_string() {
                    "Check your connection and sign-in."
                } else {
                    "No quota window available for this key."
                }
                .into(),
                String::new(),
            ));
        }
        let recent = value["sluiceRecent"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
            .filter_map(|call| {
                let at = chrono::DateTime::parse_from_rfc3339(call["at"].as_str()?).ok()?;
                let status = match call["status"].as_str()? {
                    "ok" => "Completed",
                    "error" => "Failed",
                    _ => return None,
                };
                Some((
                    call["model"].as_str()?.to_owned(),
                    at.with_timezone(&chrono::Local).format("%b %d, %H:%M:%S").to_string(),
                    status.into(),
                ))
            })
            .collect();
        // A gateway response cannot choose a payment destination.
        let portal = option_env!("SLUICE_DESKTOP_PORTAL")
            .map(|root| root.trim_end_matches('/'))
            .filter(|root| value["sluiceAccount"].is_string() && value["sluicePortal"] == *root)
            .map(|root| format!("{root}/portal/"));
        Some(Self {
            gateway: format!("{name} · {host}"),
            windows,
            calls: value["sluiceCalls"].as_u64(),
            recent,
            portal,
        })
    }

    pub(crate) fn view(&self, palette: Palette, refresh: impl IntoElement) -> Div {
        let calls = self
            .calls
            .map_or_else(|| "Unavailable".to_string(), |count| count.to_string());
        let row = |title: String, detail: String, value: String| {
            Some(
                ui::card_row()
                    .child(ui::group_lines(title, detail, palette))
                    .child(ui::setting_lines(value, "", palette))
                    .into_any_element(),
            )
        };
        let rows = self
            .windows
            .iter()
            .cloned()
            .map(|(title, detail, value)| row(title, detail, value))
            .chain([row(
                "Local calls".into(),
                "For this key in the last 500 bridge records".into(),
                calls,
            )])
            .chain(
                self.recent
                    .iter()
                    .cloned()
                    .map(|(model, at, status)| row(model, at, status)),
            );
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(ui::setting("Sluice Gateway", self.gateway.clone(), refresh, palette))
            .child(ui::group(rows, palette))
            .child(ui::settings_notice(
                "Balance and account usage unavailable",
                "Local calls do not show charges. Linked plans and custom providers bill separately.",
                palette,
            ))
            .when_some(self.portal.clone(), |page, link| {
                page.child(ui::setting(
                    "Balance, plans and payments",
                    "Check the account in your browser before paying.",
                    ui::web_link("sluice-portal", "Open Sluice Portal", palette)
                        .on_click(move |_, _, cx| crate::external_link::open(&link, cx)),
                    palette,
                ))
            })
    }
}

#[test]
fn missing_quota_is_not_zero_usage() {
    use serde_json::json;
    assert!(Account::parse(&json!({"remainingUsd": 0})).is_none());
    let missing = Account::parse(&json!({"sluiceQuota":{"error":"failed"}})).expect("failed snapshot");
    assert_eq!(missing.calls, None);
    assert_eq!(missing.windows[0].0, "Quota unavailable");
    let zero = Account::parse(&json!({"sluiceCalls":0,"sluiceQuota":{"windows":[{"label":"Weekly","usedPercent":0}]}}))
        .expect("unused quota");
    assert_eq!(zero.calls, Some(0));
    assert_eq!(zero.windows[0].2, "0.0% used");
}
