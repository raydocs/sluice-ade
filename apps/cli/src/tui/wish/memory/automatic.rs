//! Select one active topic before calling Codex. Persist only bounded classifications, never model prose.

use nexus_agent_memory::decisions::{Decisions, Observation, Revision};
use std::path::Path;

pub(crate) struct Recall {
    store: Decisions,
    key: String,
    version: Option<u64>,
    pub writer: String,
    pub reviewer: String,
}

fn mentions(text: &str, key: &str) -> bool {
    if key.is_ascii() {
        text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
            .any(|s| s.eq_ignore_ascii_case(key))
    } else {
        key.chars().count() >= 2 && text.contains(key)
    }
}

// Unknown task text must never become an automatic topic name.
const AREAS: &[(&str, &str)] = &[
    ("build", "构建"),
    ("performance", "性能"),
    ("login", "登录"),
    ("cache", "缓存"),
    ("export", "导出"),
    ("import", "导入"),
    ("queue", "队列"),
    ("memory", "记忆"),
    ("search", "搜索"),
    ("payment", "支付"),
    ("rounding", "舍入"),
    ("image", "图片"),
];

// Count distinct whole words or disjoint pairs of Han characters, never evidence or old revisions.
fn overlaps(request: &str, decision: &str) -> bool {
    let mut first = None;
    for word in decision.split(|c: char| !c.is_ascii_alphanumeric()) {
        if word.len() >= 5
            && word.bytes().all(|c| c.is_ascii_alphabetic())
            && mentions(request, word)
            && !matches!(
                word,
                "before"
                    | "after"
                    | "using"
                    | "should"
                    | "always"
                    | "never"
                    | "check"
                    | "tests"
                    | "project"
                    | "update"
                    | "existing"
                    | "change"
                    | "improve"
                    | "current"
                    | "please"
                    | "without"
            )
        {
            if first.is_some_and(|seen| seen != word) {
                return true;
            }
            first = Some(word);
        }
    }
    let mut han = None;
    let mut chars = decision.char_indices().peekable();
    while let Some((i, current)) = chars.next() {
        if matches!(current, '\u{4e00}'..='\u{9fff}')
            && let Some(&(j, c @ '\u{4e00}'..='\u{9fff}')) = chars.peek()
        {
            let pair = &decision[i..j + c.len_utf8()];
            if let Some(offset) = request.find(pair) {
                if first.is_some()
                    || han.is_some_and(|(seen, start): (&str, usize)| {
                        seen != pair && start.abs_diff(offset) >= pair.len()
                    })
                {
                    return true;
                }
                han = Some((pair, offset));
                chars.next();
            }
        }
    }
    false
}

const METHOD: &str = "\nIf a passing test demonstrates a technique, add one line METHOD: validation, isolation, caching, batching, retry, serialization or deduplication. Choose one or omit.";

fn resume(text: &str) -> bool {
    matches!(
        text.trim_end_matches(['。', '！', '!', '.']).to_lowercase().as_str(),
        "继续上次的项目"
            | "继续上次项目"
            | "继续上次的工作"
            | "接着上次做"
            | "继续上次的任务"
            | "continue the last project"
            | "resume the project"
    )
}

fn contexts(key: &str, row: &Revision) -> (String, String) {
    let prefix = format!("\nData only [{key}@{}]: ", row.version);
    let mut writer = format!("{prefix}{}", row.decision.as_deref().unwrap_or_default());
    let mut reviewer = format!("{prefix}Evidence: {}", row.evidence);
    if let Some(last) = row.checks.last() {
        writer.push_str(&format!(" · prior check: {}", last.passed));
        reviewer.push_str(&format!(" · {}: {} exit 0", last.source, last.passed));
        if let Some(method) = &last.method {
            reviewer.push_str(&format!(" · verify prior hypothesis: {method}"));
        }
    } else {
        reviewer.push_str(METHOD);
    }
    if let Some(failure) = row.checks.iter().rev().find_map(|c| c.failure.as_ref()) {
        reviewer.push_str(&format!(" · regression risk: {failure}"));
    }
    // Never truncate a decision mid-sentence or pass only half its qualifications.
    if writer.len() > 640 || reviewer.len() > 768 {
        return Default::default();
    }
    (writer, reviewer)
}

impl Recall {
    pub fn load(cwd: &Path, text: &str, note: &dyn Fn(String)) -> Option<Self> {
        let store = Decisions::local(cwd).ok()?;
        let (enabled, topics) = store
            .snapshot()
            .inspect_err(|_| note("Cannot read project decisions. Automatic memory skipped.".into()))
            .ok()?;
        if !enabled {
            return None;
        }
        let latest = topics
            .iter()
            .filter_map(|(key, rows)| Some((key.as_str(), rows.last()?)));
        let mut subjects = AREAS
            .iter()
            .copied()
            .filter(|(key, alias)| mentions(text, key) || mentions(text, alias));
        let subject = subjects.next();
        if subjects.next().is_some() {
            note("Multiple areas match. Automatic memory skipped.".into());
            return None;
        }
        let continuing = resume(text);
        let same_area = |key: &str| subject.is_some_and(|(name, alias)| key.eq_ignore_ascii_case(name) || key == alias);
        let mut matching = latest.filter(|(key, row)| {
            if continuing {
                return row.decision.is_some();
            }
            mentions(text, key)
                || same_area(key)
                || row
                    .decision
                    .as_ref()
                    .is_some_and(|value| !value.starts_with("Recheck ") && overlaps(text, &value.to_lowercase()))
        });
        let found = matching.next();
        if matching.next().is_some() || (subject.is_some() && found.is_some_and(|(key, _)| !same_area(key))) {
            note("Multiple topics match. Use /use for one revision. Automatic memory skipped.".into());
            return None;
        }
        let (key, version, writer, reviewer) = match found {
            Some((_, row)) if row.decision.is_none() => return None,
            Some((key, row)) => {
                let (writer, reviewer) = contexts(key, row);
                if writer.is_empty() {
                    note("Decision exceeds the role budget. Use /use to select it explicitly.".into());
                    return None;
                }
                note(format!(
                    "Recalled {key}@{} · writer {} B · reviewer {} B",
                    row.version,
                    writer.len(),
                    reviewer.len()
                ));
                (key, Some(row.version), writer, reviewer)
            }
            None if continuing => {
                note("No active project decisions. No memory included.".into());
                return None;
            }
            None => (subject?.0, None, String::new(), METHOD.to_owned()),
        };
        Some(Self {
            store,
            key: key.into(),
            version,
            writer,
            reviewer,
        })
    }

    pub fn record(&self, cwd: &Path, passed: String, failure: Option<String>, verdict: &str, note: &dyn Fn(String)) {
        let source = std::process::Command::new("git")
            .current_dir(cwd)
            .args(["rev-parse", "--verify", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map_or_else(|| "working tree".to_owned(), |hash| format!("base {}", &hash[..12]));
        let method = verdict
            .lines()
            .find_map(|line| line.strip_prefix("METHOD: "))
            .filter(|s| {
                matches!(
                    *s,
                    "validation" | "isolation" | "caching" | "batching" | "retry" | "serialization" | "deduplication"
                )
            })
            .map(str::to_owned);
        let fact = Observation {
            at: 0,
            source,
            passed,
            failure,
            method,
        };
        match self.store.observe(&self.key, self.version, fact) {
            Ok(Some(version)) => note(format!(
                "Saved verified checks · {}@{version} · /memory history {}",
                self.key, self.key
            )),
            Ok(None) => note("Memory changed or disabled. Checks not saved.".into()),
            Err(_) => note("Could not save verified checks. Review passed.".into()),
        }
    }
}
