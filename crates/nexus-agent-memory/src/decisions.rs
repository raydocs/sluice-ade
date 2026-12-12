//! Explicit, clone-local decisions. Keep them out of shared notes, exports and startup prompts.

use crate::{Repository, Store, hash, now, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Error};
use std::path::{Path, PathBuf};

#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    revision: u64,
    topics: BTreeMap<String, Vec<Revision>>,
}

#[derive(Serialize, Deserialize)]
pub struct Revision {
    pub version: u64,
    pub saved_at: u64,
    pub decision: Option<String>,
    pub evidence: String,
}

pub struct Decisions {
    store: Store,
    path: PathBuf,
}

pub enum Change<'a> {
    Save { decision: &'a str, evidence: &'a str },
    Retire(&'a str),
    Forget,
}

impl Decisions {
    pub fn local(cwd: &Path) -> io::Result<Self> {
        let missing = || Error::other("Open a local Git project first.");
        let repo = Repository::discover(cwd).ok_or_else(missing)?;
        let primary = Repository::primary_checkout(cwd).ok_or_else(missing)?.canonicalize()?;
        let key = hash(&format!(
            "{}:{}",
            repo.fingerprint(),
            primary.to_str().ok_or_else(missing)?
        ));
        let store = Store::local()?;
        let path = store.root().join(format!("decisions-{key}.json"));
        Ok(Self { store, path })
    }

    fn read(&self) -> io::Result<Ledger> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Ledger::default()),
            Err(e) => Err(e),
        }
    }

    pub fn topics(&self) -> io::Result<BTreeMap<String, Vec<Revision>>> {
        Ok(self.read()?.topics)
    }

    /// Check the version under the same lock as the write. Forgetting never reuses a version.
    pub fn update(&self, key: &str, expected: Option<u64>, change: Change<'_>) -> io::Result<u64> {
        if key.is_empty() || key.len() > 64 || !key.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) {
            return Err(Error::other(
                "Use letters, digits, - or _ for the topic (64 bytes maximum).",
            ));
        }
        let _lock = self.store.lock()?;
        let mut ledger = self.read()?;
        let current = ledger.topics.get(key).and_then(|rows| rows.last()).map(|r| r.version);
        if current != expected || (expected.is_none() && !matches!(change, Change::Save { .. })) {
            return Err(Error::other(
                "No matching current version. Check /memory first. Nothing changed.",
            ));
        }
        let revision = match change {
            Change::Save { decision, evidence } => Some((Some(decision), evidence)),
            Change::Retire(reason) => Some((None, reason)),
            Change::Forget => None,
        };
        if let Some((decision, evidence)) = revision {
            if evidence.is_empty()
                || decision.is_some_and(str::is_empty)
                || evidence.len() + decision.unwrap_or_default().len() > 512
                || evidence
                    .chars()
                    .chain(decision.unwrap_or_default().chars())
                    .any(char::is_control)
            {
                return Err(Error::other(
                    "Give a decision and evidence, at most 512 bytes together on one line.",
                ));
            }
            ledger.revision = ledger
                .revision
                .checked_add(1)
                .ok_or_else(|| Error::other("Invalid decision version"))?;
            ledger.topics.entry(key.into()).or_default().push(Revision {
                version: ledger.revision,
                saved_at: now().as_secs(),
                decision: decision.map(str::to_owned),
                evidence: evidence.into(),
            });
        } else {
            ledger.topics.remove(key);
        }
        write_atomic(&self.path, &serde_json::to_vec(&ledger)?)?;
        Ok(ledger.revision)
    }
}
