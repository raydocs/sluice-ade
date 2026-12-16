use super::*;
use uuid::Uuid;

pub(super) enum Read {
    Idle,
    Loading(Uuid),
    Pending {
        id: String,
        proof: String,
    },
    Ready {
        balance: String,
        changes: Vec<(String, String)>,
    },
    Unavailable,
}

fn cny(micro: i64) -> String {
    let sign = if micro < 0 { "−" } else { "" };
    let n = micro.unsigned_abs();
    let mut amount = format!("{sign}¥{}.{:06}", n / 1_000_000, n % 1_000_000);
    let minimum = amount.len() - 4;
    while amount.ends_with('0') && amount.len() > minimum {
        amount.pop();
    }
    amount
}

fn snapshot(value: &Value) -> Option<Read> {
    let entries = value["entries"].as_array()?;
    if value["currency"] != "CNY" || entries.len() > 3 {
        return None;
    }
    let mut changes = Vec::new();
    for entry in entries {
        let at = chrono::DateTime::from_timestamp(entry["created_at"].as_i64()?, 0)?;
        changes.push((
            at.with_timezone(&chrono::Local).format("%b %d, %Y · %H:%M").to_string(),
            cny(entry["delta_micro"].as_i64()?),
        ));
    }
    Some(Read::Ready {
        balance: cny(value["balance_micro"].as_i64()?),
        changes,
    })
}

impl BillingPage {
    fn request_statement(&mut self, portal: String, cx: &mut Context<Self>) {
        if self.marker != self.ctx.gateway.marker() || matches!(self.statement, Read::Loading(_)) {
            return;
        }
        let request = Uuid::new_v4();
        let (body, start) = match std::mem::replace(&mut self.statement, Read::Loading(request)) {
            Read::Pending { id, proof } => (json!({"action":"read", "id":id,"proof":proof}), None),
            _ => {
                let proof = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
                (json!({"action":"start", "proof":proof}), Some(proof))
            }
        };
        cx.notify();
        fetch(
            cx,
            self.ctx
                .gateway
                .request(Verb::Post, nexus_client::billing::STATEMENT.into(), Some(body)),
            move |this, answer, cx| {
                if this.marker != this.ctx.gateway.marker()
                    || !matches!(this.statement, Read::Loading(id) if id == request)
                {
                    return;
                }
                this.statement = answer
                    .ok()
                    .and_then(|value| {
                        let Some(proof) = start else { return snapshot(&value) };
                        let id = value["id"]
                            .as_str()
                            .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))?;
                        crate::external_link::open(&format!("{portal}device/statement#{id}"), cx);
                        Some(Read::Pending {
                            id: id.to_owned(),
                            proof,
                        })
                    })
                    .unwrap_or(Read::Unavailable);
            },
        );
    }

    pub(super) fn statement_view(&self, portal: String, palette: Palette, cx: &mut Context<Self>) -> Div {
        let (title, detail, label) = match &self.statement {
            Read::Idle => (
                "Wallet balance".to_owned(),
                "Approve one read of your CNY balance and last three changes in Portal.".to_owned(),
                "Authorize once",
            ),
            Read::Loading(_) => (
                "Wallet balance".to_owned(),
                "Contacting Sluice Portal…".to_owned(),
                "Waiting…",
            ),
            Read::Pending { id, .. } => (
                format!("Match code {}", &id[..10]),
                "Approve in Portal, then read within two minutes. You can revoke before reading.".to_owned(),
                "Read statement",
            ),
            Read::Unavailable => (
                "Wallet balance unavailable".to_owned(),
                "Check your sign-in or open Portal below. Older gateways require Portal.".to_owned(),
                "Authorize again",
            ),
            Read::Ready { balance, changes } => (
                format!("CNY wallet · {balance}"),
                if changes.is_empty() {
                    "No wallet changes"
                } else {
                    "Latest wallet changes · includes credits and debits"
                }
                .to_owned(),
                "Read again",
            ),
        };
        let button = if matches!(self.statement, Read::Loading(_)) {
            ui::disabled_button("wallet-read", label, palette)
        } else {
            ui::button("wallet-read", label, palette)
                .on_click(cx.listener(move |this, _, _, cx| this.request_statement(portal.clone(), cx)))
        };
        let mut panel = v_flex().w_full().child(ui::setting(title, detail, button, palette));
        if let Read::Ready { changes, .. } = &self.statement {
            for (at, amount) in changes {
                panel = panel.child(
                    ui::card_row()
                        .child(ui::group_lines(at.clone(), "", palette))
                        .child(ui::setting_lines(amount.clone(), "", palette)),
                );
            }
        }
        panel
    }
}

#[core::prelude::v1::test]
fn wallet_keeps_signed_micros_and_rejects_missing_fields() {
    assert_eq!(cny(-12340001), "−¥12.340001");
    assert_eq!(cny(0), "¥0.00");
    assert_eq!(cny(1050000), "¥1.05");
    assert!(snapshot(&json!({"currency":"CNY", "entries":[]})).is_none());
    assert!(snapshot(&json!({"currency":"USD", "balance_micro":0,"entries":[]})).is_none());
    assert!(snapshot(&json!({"currency":"CNY", "balance_micro":0,"entries":[]})).is_some());
}
