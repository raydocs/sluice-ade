//! Volatile command receipts. Never serialize these alongside a checkpoint or send them as follow-up context.
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Trace {
    serial: usize,
    items: VecDeque<(usize, String, String)>,
}

impl Trace {
    pub(super) fn record(&mut self, stage: &str, item: &Value) {
        let output = item["aggregated_output"].as_str().unwrap_or_default();
        let cmd = item["command"].as_str().unwrap_or_default();
        self.serial += 1;
        let header = format!(
            "#{} · {stage} · exit {} · {} bytes",
            self.serial,
            item["exit_code"],
            output.len()
        );
        let mut body = format!("{}\n", cmd.chars().take(512).collect::<String>());
        if output.len() > 65_536 {
            body.push_str(&output[..output.floor_char_boundary(49_152)]);
            body.push_str("\n[output truncated] · final 16 KiB follow\n");
            body.push_str(&output[output.ceil_char_boundary(output.len() - 16_384)..]);
        } else {
            body.push_str(output);
        }
        if self.items.len() == 16 {
            self.items.pop_front();
        }
        self.items.push_back((self.serial, header, body));
    }

    pub(super) fn index(&self) -> Value {
        Value::Array(
            self.items
                .iter()
                .map(|(id, header, body)| {
                    serde_json::json!({
                        "id":id,"label":header,"pages":body.chars().count().div_ceil(2048)
                    })
                })
                .collect(),
        )
    }

    pub(super) fn show(&self, text: &str) -> String {
        if self.items.is_empty() {
            return "No batch evidence in this wave.".into();
        }
        if text == "/evidence" {
            let mut list = vec!["/evidence N [page] · local output may contain sensitive text".to_owned()];
            list.extend(self.items.iter().map(|(_, header, _)| header.clone()));
            return list.join("\n");
        }
        let mut args = text.split_whitespace().skip(1);
        let id = args.next().and_then(|v| v.parse().ok());
        let page = args.next().unwrap_or("1").parse::<usize>().unwrap_or(0);
        let Some((_, header, body)) = self.items.iter().find(|(n, _, _)| Some(*n) == id) else {
            return "Unknown receipt. Check /evidence.".into();
        };
        let pages = body.chars().count().div_ceil(2048);
        if !(1..=pages).contains(&page) || args.next().is_some() {
            return format!("Use /evidence N [page] · pages 1 to {pages}");
        }
        let excerpt: String = body.chars().skip((page - 1) * 2048).take(2048).collect();
        format!("{header} · page {page}/{pages}\n{excerpt}")
    }
}

#[test]
fn command_output_is_local_bounded_and_scoped_to_one_wave() -> std::io::Result<()> {
    use super::session::Journal;
    let root = tempfile::tempdir()?;
    let config = root.path().join("config.json");
    let journal = Journal::open(&config, root.path())?;
    journal.update(0, &[], false, Some((1, false)))?;
    let item = serde_json::json!({"command":"rg needle", "exit_code":1, "aggregated_output":format!("{}final error", "界".repeat(25_000))});
    for _ in 0..17 {
        journal.record("review", &item);
    }
    let index = journal.control("/evidence")?;
    assert!(index.contains("#17 · review · exit 1") && !index.contains("needle") && !index.contains('界'));
    assert!(journal.control("/evidence 1")?.contains("Unknown"));
    assert!(journal.control("/evidence 17")?.contains("rg needle"));
    assert!(journal.control("/evidence 17 9")?.contains("[output truncated]"));
    assert!(journal.control("/evidence 17 11")?.ends_with("final error"));
    assert!(journal.control("/evidence 17 0")?.contains("pages 1 to 11"));
    journal.update(0, &[], false, Some((2, false)))?;
    assert!(journal.control("/evidence")?.contains("No batch"));
    journal.record("writer", &item);
    journal.progress("done", true, false)?;
    drop(journal);
    assert!(
        Journal::open(&config, root.path())?
            .control("/evidence")?
            .contains("No batch")
    );
    Ok(())
}
