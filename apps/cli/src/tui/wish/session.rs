//! A local checkpoint beside terminal sessions. Never put the queue in synced chat history.

use super::super::agent::{sessions, stdio};
use nexus_agent_memory::Repository;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Error, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(in crate::tui) type Waiting = (u64, String, Vec<Value>);
pub(in crate::tui) const OMITTED: &str = "[private or attached wish: /drop and re-enter]";

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    id: String,
    folder: PathBuf,
    instance: String,
    repository: Option<String>,
    wave: u64,
    serial: u64,
    waiting: Vec<(u64, Option<String>)>,
    active: bool,
    progress: String,
    artifact: Option<String>,
    #[serde(default)]
    needs_reference: bool,
    native: bool,
    writer: Option<String>,
    chat: Option<String>,
    review: Option<Review>,
    marks: Vec<String>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) enum Review {
    NotStarted,
    Unconfirmed,
    Interrupted,
    Failed,
    Unavailable,
    MissingTest,
    MissingResult,
    InvalidVerdict,
}

impl Review {
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::NotStarted => "review not started",
            Self::Unconfirmed => "review start unconfirmed",
            Self::Interrupted => "review outcome unknown",
            Self::Failed => "review failed",
            Self::Unavailable => "review unavailable · Codex turn failed",
            Self::MissingTest => "unverified · no recognized standalone test command",
            Self::MissingResult => "unverified · missing test exit or nonempty suite output",
            Self::InvalidVerdict => "unverified · expected PASS or FAIL alone on the first line",
        }
    }
}

struct FileState {
    checkpoint: Option<(File, PathBuf)>,
    revision: Option<[u8; 32]>,
    save_next: bool,
    data: State,
    evidence: super::evidence::Trace,
    receipt: Option<Receipt>,
}

pub(super) struct Receipt {
    pub summary: String,
    pub review: String,
    pub render: Option<Vec<u8>>,
}

#[derive(Clone)]
pub(in crate::tui) struct Journal(Arc<Mutex<FileState>>);

fn directory(config: &Path) -> io::Result<PathBuf> {
    Ok(stdio::session_file(config, "wishes")
        .map_err(Error::other)?
        .with_extension(""))
}

pub(super) fn projects(config: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let dir = directory(config)?;
    if !dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    for entry in fs::read_dir(dir)? {
        let file = entry?.path();
        if file.extension().is_some_and(|s| s == "json")
            && let Ok(bytes) = fs::read(file)
            && let Ok(saved) = serde_json::from_slice::<State>(&bytes)
        {
            list.push((saved.id, saved.folder));
        }
    }
    Ok(list)
}

// Keep the original request out of completed checkpoints. Omit suspicious pending text entirely.
pub(super) fn retainable(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    !prompt.is_empty()
        && prompt.len() <= 4096
        && !prompt.chars().any(char::is_control)
        && !prompt.trim_start().starts_with('/')
        && prompt != OMITTED
        && ![
            "token",
            "password",
            "passwd",
            "secret",
            "credential",
            "api_key",
            "api-key",
            "apikey",
            "api key",
            "bearer",
            "authorization",
            "cookie",
            "private key",
            "sk-",
            "ghp_",
            "github_pat_",
            "密钥",
            "密码",
            "口令",
            "暗号",
            "passphrase",
            "access key",
            "akia",
            "xoxb-",
            "令牌",
            "凭据",
            "@",
            "=",
        ]
        .iter()
        .any(|word| lower.contains(word))
        && !prompt
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|s| s.len() >= 24)
}

// A missing Git baseline and an incomplete scan have different recovery semantics.
pub(super) const INCOMPLETE: &str = "Cannot verify all workspace files";

fn hash_untracked(folder: &Path, status: &[u8], digest: &mut Sha256) -> Option<()> {
    let mut paths = status
        .split(|b| *b == 0)
        .filter_map(|entry| entry.strip_prefix(b"?? "))
        .peekable();
    if paths.peek().is_none() {
        return Some(());
    }
    let root = Repository::checkout(folder)?.canonicalize().ok()?;
    let mut budget = 256_u64 << 20;
    for name in paths {
        #[cfg(unix)]
        let path = root.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(name));
        #[cfg(not(unix))]
        let path = root.join(std::str::from_utf8(name).ok()?);
        if !path.parent()?.canonicalize().ok()?.starts_with(&root) {
            return None;
        }
        let meta = path.symlink_metadata().ok()?;
        let mut content = Sha256::new();
        if meta.is_symlink() {
            content.update(b"link");
            content.update(fs::read_link(path).ok()?.as_os_str().as_encoded_bytes());
        } else if meta.is_file() {
            use std::io::Read;
            budget = budget.checked_sub(meta.len())?;
            content.update(b"file");
            let mut file = File::open(path).ok()?.take(meta.len() + 1);
            let mut buffer = [0; 16384];
            while let n @ 1.. = file.read(&mut buffer).ok()? {
                content.update(&buffer[..n]);
            }
            if file.limit() != 1 {
                return None;
            }
        } else {
            return None;
        }
        digest.update(content.finalize());
    }
    Some(())
}

pub(super) fn artifact(folder: &Path) -> Option<String> {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(folder)
            .args(args)
            .output()
            .ok()?;
        // Git can skip an unreadable directory and still return success.
        (output.status.success() && (!args.contains(&"status") || output.stderr.is_empty())).then_some(output.stdout)
    };
    let head = git(&["rev-parse", "--verify", "HEAD"])?;
    let Some(status) = git(&[
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--no-renames",
        "--untracked-files=all",
        "-z",
    ]) else {
        return Some(INCOMPLETE.into());
    };
    let mut digest = Sha256::new();
    digest.update(&head);
    digest.update(&status);
    if hash_untracked(folder, &status, &mut digest).is_none() {
        return Some(INCOMPLETE.into());
    }
    let Some(diff) = git(&["diff", "--no-ext-diff", "--no-textconv", "--binary", "HEAD"]) else {
        return Some(INCOMPLETE.into());
    };
    digest.update(diff);
    let revision = std::str::from_utf8(&head).ok()?.trim();
    if !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!(
        "HEAD {} · tracked diff + status {}",
        revision.get(..12)?,
        &hex::encode(digest.finalize())[..16]
    ))
}

pub(in crate::tui) fn is_control(text: &str) -> bool {
    matches!(
        text.split_whitespace().next(),
        Some("/status" | "/resolve" | "/accept" | "/persist" | "/evidence")
    )
}

tokio::task_local! {
    static OUTSTANDING: std::cell::Cell<usize>;
    static CURRENT: Option<Journal>;
}

pub(super) fn register(mark: &nexus_workbench::run_mark::RunMark) -> Result<(), String> {
    CURRENT
        .try_with(|journal| {
            if let Some(journal) = journal {
                journal
                    .edit(|s| s.marks.push(mark.to_string()))
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

pub(super) fn record_command(stage: &str, item: &Value) {
    let _ = CURRENT.try_with(|journal| {
        if let Some(journal) = journal {
            journal.record(stage, item);
        }
    });
}

// A cancelled future cannot report completion. Count each parallel child separately.
pub(super) fn dispatched() {
    let _ = OUTSTANDING.try_with(|count| count.set(count.get() + 1));
}

pub(super) fn terminal() {
    let _ = OUTSTANDING.try_with(|count| count.set(count.get() - 1));
}

pub(super) fn review_stage(stage: Review) -> Result<(), String> {
    CURRENT
        .try_with(|journal| {
            if let Some(journal) = journal.as_ref().filter(|j| j.pending_review()) {
                journal.edit(|s| s.review = Some(stage)).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

pub(super) fn tracked(
    journal: Option<&Journal>,
    work: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    OUTSTANDING.sync_scope(std::cell::Cell::new(0), || {
        let result = CURRENT.sync_scope(journal.cloned(), work);
        if let Err(error) = &result
            && let Some(journal) = journal.filter(|j| j.pending_review())
        {
            return Err(format!("{error}\n{}", journal.status()));
        }
        if OUTSTANDING.with(std::cell::Cell::get) != 0 {
            return Err(format!(
                "{} Outcome unknown. Check /status before continuing.",
                result.err().unwrap_or_default()
            ));
        }
        finish(journal, result)
    })
}

fn finish(journal: Option<&Journal>, result: Result<String, String>) -> Result<String, String> {
    if let Some(journal) = journal {
        journal
            .progress(
                if result.is_ok() {
                    "completed"
                } else {
                    "failed · inspect edits"
                },
                true,
                true,
            )
            .map_err(|_| "Cannot save outcome. Inspect /status. Do not retry automatically.")?;
    }
    result
}

fn identity(path: &Path) -> io::Result<String> {
    let meta = fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!("{}:{}:{:?}", meta.dev(), meta.ino(), meta.created().ok()))
    }
    #[cfg(not(unix))]
    {
        Ok(format!("{:?}", meta.created()?))
    }
}

impl Journal {
    pub fn in_memory(folder: &Path) -> Self {
        Self(Arc::new(Mutex::new(FileState {
            checkpoint: None,
            revision: None,
            save_next: false,
            evidence: Default::default(),
            receipt: None,
            data: State {
                id: sessions::new_id(),
                folder: folder.to_owned(),
                ..State::default()
            },
        })))
    }

    pub fn open(config: &Path, folder: &Path) -> io::Result<Self> {
        let folder = folder.canonicalize()?;
        let root = Repository::checkout(&folder).unwrap_or_else(|| folder.clone());
        let mut instance = identity(&folder)?;
        if root.join(".git").try_exists()? {
            instance.push_str(&identity(&root.join(".git"))?);
        }
        let key = hex::encode(Sha256::digest(root.as_os_str().as_encoded_bytes()));
        let dir = directory(config)?;
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(format!("{key}.lock")))?;
        lock.try_lock()
            .map_err(|_| Error::other("Wish already open for this project. Return to that terminal."))?;
        let path = dir.join(format!("{key}.json"));
        let repository = Repository::discover(&folder).map(|r| r.fingerprint());
        let mut revision = None;
        let data = if path.try_exists()? {
            let bytes = fs::read(&path)?;
            revision = Some(Sha256::digest(&bytes).into());
            let mut saved: State = serde_json::from_slice(&bytes)?;
            // Older checkpoints entered this stage only after a successful writer turn.
            if saved.active && saved.progress.starts_with("independent review ") && saved.review.is_none() {
                saved.review = Some(Review::Interrupted);
            }
            if saved.repository != repository || saved.folder != folder || saved.instance != instance {
                return Err(Error::other(format!(
                    "Project identity changed. Inspect {} before continuing.",
                    saved.folder.display()
                )));
            }
            #[cfg(unix)]
            if saved.active {
                use nexus_workbench::run_mark::{RUN_VAR, end_marked, owner_ended};
                for mark in &saved.marks {
                    if owner_ended(mark) {
                        end_marked(RUN_VAR, mark, Some(std::time::Duration::from_millis(250)));
                    }
                }
            }
            saved
        } else {
            State {
                id: sessions::new_id(),
                instance,
                folder,
                repository,
                ..State::default()
            }
        };
        Ok(Self(Arc::new(Mutex::new(FileState {
            checkpoint: Some((lock, path)),
            revision,
            save_next: false,
            data,
            evidence: Default::default(),
            receipt: None,
        }))))
    }

    fn edit(&self, change: impl FnOnce(&mut State)) -> io::Result<()> {
        let mut file = self.0.lock().map_err(|_| Error::other("Checkpoint unavailable"))?;
        let Some((_, path)) = &file.checkpoint else {
            change(&mut file.data);
            return Ok(());
        };
        let revision = if path.try_exists()? {
            Some(Sha256::digest(fs::read(path)?).into())
        } else {
            None
        };
        if file.revision != revision {
            return Err(Error::other(
                "Checkpoint changed outside this session. Stop and inspect /status. No replay.",
            ));
        }
        let mut next = file.data.clone();
        change(&mut next);
        let dir = path.parent().expect("session directory");
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        let bytes = serde_json::to_vec(&next)?;
        tmp.write_all(&bytes)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        file.revision = Some(Sha256::digest(bytes).into());
        file.data = next;
        Ok(())
    }

    pub fn restore(&self) -> (u64, u64, Vec<Waiting>, bool) {
        let file = self.0.lock().expect("checkpoint");
        let s = &file.data;
        (
            s.wave,
            s.serial,
            s.waiting
                .iter()
                .map(|(id, text)| (*id, text.clone().unwrap_or_else(|| OMITTED.into()), vec![]))
                .collect(),
            s.active,
        )
    }

    pub fn status(&self) -> String {
        let file = self.0.lock().expect("checkpoint");
        let s = &file.data;
        let mut lines = vec![
            format!("Wish {} · {}", s.id, s.folder.display()),
            format!(
                "Wave {} · {} · native history {}",
                s.wave,
                s.progress,
                if s.native { "on" } else { "off" }
            ),
        ];
        if s.needs_reference {
            lines.push("Reference stays in this composer only. Reattach after restart or use /new.".into());
        }
        if let Some(id) = &s.writer {
            lines.push(format!("Codex {id} · /continue NEW REQUEST"));
        }
        if let Some(id) = &s.chat {
            lines.push(format!("Read-only Codex {id} · /chat QUESTION"));
        }
        if let Some(check) = &s.artifact {
            lines.push(format!("Checkpoint: {check}"));
            let current = artifact(&s.folder);
            if current.as_deref() == Some(INCOMPLETE) {
                lines.push("Cannot verify workspace. Check unreadable files and the 256 MiB untracked limit.".into());
            } else if current.as_ref() != Some(check) {
                lines.push("Workspace changed since checkpoint. Inspect git status and git diff.".into());
                if !s.active
                    && !s.waiting.is_empty()
                    && let Some(version) = current
                {
                    lines.push(format!(
                        "Accept inspected edits without running work: /accept {} {version}",
                        s.wave
                    ));
                }
            }
        }
        if let Some(stage) = s.review {
            lines.push(format!("Writer completed · {}. /verify EXPECTED RESULT retries only review. /resolve {} skips it without approval.", stage.description(), s.wave));
        } else if s.active {
            lines.push(format!(
                "Outcome unknown. Check workers, edits and billing. /resolve {} acknowledges it without replay.",
                s.wave
            ));
        }
        for (id, text) in &s.waiting {
            lines.push(format!(
                "Waiting #{id}: {}",
                if text.is_some() { "ready" } else { OMITTED }
            ));
        }
        if !s.waiting.is_empty() {
            lines.push("Paused · /next N · /drop N · /resume starts waiting work only".into());
        }
        lines.join("\n")
    }

    pub(super) fn record(&self, stage: &str, item: &Value) {
        self.0.lock().expect("checkpoint").evidence.record(stage, item);
    }

    pub(super) fn receipts(&self) -> Value {
        self.0.lock().expect("checkpoint").evidence.index()
    }

    pub fn control(&self, text: &str) -> io::Result<String> {
        if text.split_whitespace().next() == Some("/evidence") {
            return Ok(self.0.lock().expect("checkpoint").evidence.show(text));
        }
        let (wave, serial, mut waiting, active) = self.restore();
        match text {
            "/status" => return Ok(self.status()),
            _ if text.starts_with("/next ") || text.starts_with("/drop ") => {
                let id = text[6..].trim().parse::<u64>().ok();
                let index = waiting
                    .iter()
                    .position(|(n, _, _)| Some(*n) == id)
                    .ok_or_else(|| Error::other("No such waiting wish"))?;
                let item = waiting.remove(index);
                if text.starts_with("/next ") {
                    waiting.insert(0, item);
                }
                self.update(serial, &waiting, false, None)?;
            }
            "/persist on" | "/persist off" if !active && waiting.is_empty() => {
                if self.0.lock().expect("checkpoint").checkpoint.is_none() {
                    return Err(Error::other("Local sessions disabled by policy"));
                }
                self.edit(|s| {
                    s.native = text == "/persist on";
                    if !s.native {
                        s.writer = None;
                        s.chat = None;
                    }
                })?;
            }
            _ if !active && !waiting.is_empty() && text.starts_with("/accept ") => {
                let version = self
                    .changed_version()
                    .filter(|v| v != INCOMPLETE && text == format!("/accept {wave} {v}"))
                    .ok_or_else(|| {
                        Error::new(
                            io::ErrorKind::InvalidInput,
                            "Version mismatch. Inspect /status before accepting changes.",
                        )
                    })?;
                self.edit(|s| s.artifact = Some(version))?;
            }
            _ if active && text == format!("/resolve {wave}") => {
                self.edit(|s| {
                    s.active = false;
                    s.progress = if s.review.take().is_some() {
                        "Writer completed · unverified · not retried"
                    } else {
                        "acknowledged · not retried"
                    }
                    .into();
                })?;
            }
            _ => {
                return Err(Error::other(
                    "Check /status. Resolve interrupted work before changing settings.",
                ));
            }
        }
        Ok(self.status())
    }

    pub(super) fn save_next_waiting_text(&self, save: bool) {
        self.0.lock().expect("checkpoint").save_next = save;
    }

    pub fn update(
        &self,
        serial: u64,
        waiting: &[Waiting],
        private: bool,
        start: Option<(u64, bool)>,
    ) -> io::Result<()> {
        if start.is_some() {
            let mut file = self.0.lock().expect("checkpoint");
            // The first writer can stop before it produces a review checkpoint.
            if file.data.wave == 0 && file.data.artifact.is_none() {
                file.data.artifact = artifact(&file.data.folder);
            }
            if (!file.data.waiting.is_empty() || file.data.review.is_some())
                && let Some(expected) = &file.data.artifact
                && (expected == INCOMPLETE || artifact(&file.data.folder).as_ref() != Some(expected))
            {
                return Err(Error::other(
                    "Workspace changed since checkpoint. Inspect edits, then resolve or drop stale work.",
                ));
            }
            file.evidence = Default::default();
            file.receipt = None;
        }
        let save_next = std::mem::take(&mut self.0.lock().expect("checkpoint").save_next);
        self.edit(|s| {
            let previous = s.serial;
            s.serial = serial;
            s.needs_reference |= start.is_some_and(|(_, reference)| reference);
            let mut omit = private || s.needs_reference;
            s.waiting = waiting
                .iter()
                .map(|(id, prompt, files)| {
                    omit |= !files.is_empty() || prompt.trim() == "/new";
                    let saved = s.native
                        || (save_next && *id > previous)
                        || s.waiting
                            .iter()
                            .any(|(n, text)| n == id && text.as_ref() == Some(prompt));
                    (*id, (saved && !omit && retainable(prompt)).then(|| prompt.clone()))
                })
                .collect();
            if let Some((wave, _)) = start {
                s.wave = wave;
                s.marks.clear();
                s.active = true;
                s.progress = if s.review.is_some() { "review retry" } else { "started" }.into();
            }
        })
    }

    pub(super) fn swap_receipt(&self, receipt: Option<Receipt>) -> Option<Receipt> {
        std::mem::replace(&mut self.0.lock().expect("checkpoint").receipt, receipt)
    }

    pub(super) fn needs_reference(&self) -> bool {
        self.0.lock().expect("checkpoint").data.needs_reference
    }

    pub(super) fn clear_reference(&self) -> Result<(), String> {
        self.edit(|s| s.needs_reference = false).map_err(|e| e.to_string())
    }

    pub fn active(&self) -> bool {
        self.0.lock().expect("checkpoint").data.active
    }
    pub fn matches(&self, id: &str) -> bool {
        self.0.lock().expect("checkpoint").data.id == id
    }
    pub fn native(&self) -> bool {
        self.0.lock().expect("checkpoint").data.native
    }
    pub fn writer(&self) -> Option<String> {
        self.0.lock().expect("checkpoint").data.writer.clone()
    }
    pub fn chat(&self) -> Option<String> {
        self.0.lock().expect("checkpoint").data.chat.clone()
    }
    pub fn thread(&self, chat: bool, id: Option<String>) -> io::Result<()> {
        self.edit(|s| if chat { s.chat = id } else { s.writer = id })
    }
    pub fn pending_review(&self) -> bool {
        self.review().is_some()
    }
    pub(super) fn review(&self) -> Option<Review> {
        self.0.lock().expect("checkpoint").data.review
    }
    pub fn can_verify(&self, prompt: &str) -> bool {
        self.pending_review()
            && prompt.split_whitespace().next() == Some("/verify")
            && !prompt.trim()[7..].trim().is_empty()
    }
    pub fn writer_completed(&self) -> io::Result<()> {
        self.edit(|s| {
            s.review = Some(Review::NotStarted);
            s.progress = "independent review".into();
        })?;
        let snapshot = artifact(&self.0.lock().expect("checkpoint").data.folder);
        self.edit(|s| s.artifact = snapshot)
    }

    pub(super) fn changed_since_write(&self) -> bool {
        let file = self.0.lock().expect("checkpoint");
        file.data.artifact.as_deref() == Some(INCOMPLETE)
            || file.data.artifact.is_some() && artifact(&file.data.folder) != file.data.artifact
    }

    pub(super) fn changed_version(&self) -> Option<String> {
        let file = self.0.lock().expect("checkpoint");
        let expected = file.data.artifact.as_ref()?;
        let current = artifact(&file.data.folder).unwrap_or_else(|| INCOMPLETE.into());
        (current == INCOMPLETE || &current != expected).then_some(current)
    }

    pub fn progress(&self, stage: &str, finished: bool, check: bool) -> io::Result<()> {
        let snapshot = check.then(|| artifact(&self.0.lock().expect("checkpoint").data.folder));
        self.edit(|s| {
            s.active = !finished;
            s.review = None;
            if finished {
                s.marks.clear();
            }
            s.progress = stage.to_owned();
            if let Some(snapshot) = snapshot {
                s.artifact = snapshot;
            }
        })
    }
}

#[test]
fn replaced_checkpoint_rejects_old_writers_without_overwriting_the_handoff() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("config.json");
    let journal = Journal::open(&config, root.path())?;
    journal.update(0, &[], false, Some((1, false)))?;
    assert!(Journal::open(&config, root.path()).is_err());
    let path = fs::read_dir(directory(&config)?)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "json"))
        .expect("checkpoint");
    let mut next: State = serde_json::from_slice(&fs::read(&path)?)?;
    next.id = sessions::new_id();
    let handoff = serde_json::to_vec(&next)?;
    fs::write(&path, &handoff)?;
    assert!(journal.progress("implementation 2", false, false).is_err());
    assert_eq!(fs::read(&path)?, handoff);
    Ok(())
}

#[test]
fn wish_restart_cannot_detach_a_waiting_followup_from_its_image() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("config.json");
    let open = || Journal::open(&config, root.path());
    let journal = open()?;
    journal.control("/persist on")?;
    let queue = [
        (1, "before".into(), vec![]),
        (2, "match".into(), vec![serde_json::json!({"data":"private"})]),
        (3, "tighter".into(), vec![]),
    ];
    journal.update(3, &queue, false, None)?;
    drop(journal);
    let journal = open()?;
    let saved = journal.restore().2;
    assert_eq!(saved[0].1, "before");
    assert_eq!(saved[1].1, OMITTED);
    assert_eq!(saved[2].1, OMITTED);
    journal.control("/next 3")?;
    journal.control("/drop 2")?;
    assert_eq!(journal.restore().2[0].1, OMITTED);
    journal.update(3, &queue[2..], false, Some((2, true)))?;
    drop(journal);
    let journal = open()?;
    assert!(journal.needs_reference() && journal.active());
    assert_eq!(journal.restore().2[0].1, OMITTED);
    Ok(())
}
