//! Documents stay offline unless the user opens an analysis session explicitly.

mod codex;
mod desktop;
mod documents;
mod evidence;
mod memory;
pub(super) mod session;

use session::Journal;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::Sender;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Command, Style, clipboard, turn::TurnEvent};
use crate::Context;
use crate::error::CliError;
use crate::safe_text::safe_text;

pub(super) const MODEL: &str = "Codex";
const HELP: &str = "sluice wish [--analyze] [--file PATH]... [\"request\"]\nsluice wish --sessions | --resume ID\n/batch REQUEST for experimental Codex Code Mode · /evidence [N [page]] in the same composer\n/status · /resolve N · /resume · /verify EXPECTED RESULT for review only\n/persist on enables official Codex history · /chat QUESTION for read-only chat · /continue NEW REQUEST for coding\nWithout a request, open the composer. PDF, TXT, MD and CSV stay local by default. Otherwise Codex can edit your project. --analyze sends text and images to ChatGPT for read-only analysis without web search.";

pub(crate) fn run(args: &[String], ctx: &Context) -> i32 {
    if args == ["--help"] {
        ctx.io.out(HELP);
        ctx.io.out(
            "--experimental-report report-NAME.txt SHA256 QUERY · new data report only, checked against a trusted digest",
        );
        return 0;
    }
    match launch(args, ctx) {
        Ok(()) => 0,
        Err(error) => {
            ctx.io.err(&safe_text(&error));
            1
        }
    }
}

fn launch(args: &[String], ctx: &Context) -> Result<(), String> {
    if args == ["--stdio"] {
        return desktop::run(ctx);
    }
    let analyze = args.first().is_some_and(|arg| arg == "--analyze");
    let mut args = &args[usize::from(analyze)..];
    let mut cwd = ctx.cwd.clone();
    let mut expected = None;
    if !analyze
        && args
            .first()
            .is_some_and(|s| matches!(s.as_str(), "--sessions" | "--resume"))
    {
        if !crate::session_log::allow_local_cache() {
            return Err("Local sessions disabled by policy".into());
        }
        let projects = session::projects(&ctx.config_path).map_err(|e| e.to_string())?;
        if args == ["--sessions"] {
            for (id, path) in projects {
                ctx.io.out(&safe_text(&format!("{id} · {}", path.display())));
            }
            return Ok(());
        }
        let [flag, id, rest @ ..] = args else {
            return Err(HELP.into());
        };
        if flag != "--resume" {
            return Err(HELP.into());
        }
        cwd = projects
            .into_iter()
            .find(|(key, _)| key == id)
            .ok_or("Unknown Wish session")?
            .1;
        expected = Some(id);
        args = rest;
    }
    let journal = if !analyze
        && crate::session_log::allow_local_cache()
        && !matches!(args, [text] if matches!(text.split_whitespace().next(), Some("/plans" | "/memory")))
    {
        let journal = Journal::open(&ctx.config_path, &cwd).map_err(|e| e.to_string())?;
        if expected.is_some_and(|id| !journal.matches(id)) {
            return Err("Session identity changed. Nothing sent.".into());
        }
        Some(journal)
    } else if !analyze && args.is_empty() && ctx.picker {
        Some(Journal::in_memory(&cwd))
    } else {
        None
    };
    if args.is_empty() && ctx.picker {
        return super::session(
            ctx,
            &Style::new(ctx.color),
            None,
            &[],
            None,
            false,
            (analyze, &cwd, journal),
        )
        .map_err(|e| e.to_string());
    }
    if args.is_empty()
        && expected.is_some()
        && let Some(journal) = journal
    {
        ctx.io.out(&safe_text(&journal.status()));
        return Ok(());
    }
    once(args, ctx, &cwd, analyze, journal.as_ref()).map(|answer| ctx.io.out(&safe_text(&answer)))
}

fn once(
    mut args: &[String],
    ctx: &Context,
    cwd: &Path,
    analyze: bool,
    journal: Option<&Journal>,
) -> Result<String, String> {
    if let [flag, name, digest, query] = args
        && flag == "--experimental-report"
        && !analyze
    {
        let journal = journal.ok_or("Reports require a local checkpoint lock.")?;
        let (_, _, waiting, active) = journal.restore();
        if active || !waiting.is_empty() || journal.needs_reference() {
            return Err(journal.status());
        }
        return codex::report(cwd, name, digest, query);
    }
    let mut files = Vec::new();
    while let [flag, path, rest @ ..] = args
        && flag == "--file"
    {
        files.push(attachment(cwd, path).ok_or("Expected a document or image path.")??);
        args = rest;
    }
    let [prompt] = args else { return Err(HELP.into()) };
    if prompt.trim().is_empty() || prompt.starts_with('-') {
        return Err(HELP.into());
    }
    let recovered;
    let mut prompt = prompt.as_str();
    if let Some(journal) = journal {
        let (wave, serial, mut waiting, active) = journal.restore();
        if files.is_empty()
            && (session::is_control(prompt) || matches!(prompt.split_whitespace().next(), Some("/next" | "/drop")))
        {
            return journal.control(prompt.trim()).map_err(|e| e.to_string());
        }
        if active && (!files.is_empty() || !journal.can_verify(prompt)) {
            return Err(journal.status());
        }
        if prompt.trim() == "/resume" && files.is_empty() {
            if waiting.is_empty() || waiting[0].1 == session::OMITTED {
                return Err(journal.status());
            }
            recovered = waiting.remove(0).1;
            prompt = &recovered;
        } else if !waiting.is_empty() && !matches!(prompt.split_whitespace().next(), Some("/verify" | "/continue")) {
            return Err(journal.status());
        }
        let reference = !files.is_empty() && !files.iter().any(document) && !prompt.trim_start().starts_with('/');
        journal
            .update(serial, &waiting, false, Some((wave + 1, reference)))
            .map_err(|e| e.to_string())?;
    }
    let (_stop, stopped) = oneshot::channel();
    session::tracked(journal, || {
        execute(
            cwd,
            (prompt, prompt),
            &files,
            &mut ContextSnapshot::default(),
            (analyze, journal),
            stopped,
            &|note| ctx.io.err(&note),
        )
    })
}

pub(super) fn attachment(cwd: &Path, text: &str) -> Option<Result<Value, String>> {
    let text = text.trim().trim_matches(['\'', '"']);
    let path = cwd.join(text.strip_prefix("file://").unwrap_or(text));
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") && !path.is_file() {
        return Some(Err("Image file missing. Paste the image again.".into()));
    }
    if !matches!(extension.as_str(), "pdf" | "txt" | "md" | "csv") {
        return clipboard::image_file(path.to_str()?).map(|image| {
            image.map(|mut file| {
                if file["data"].as_str().is_some_and(|s| s.starts_with("JVBERi0")) {
                    file["pdf"] = true.into();
                }
                file
            })
        });
    }
    Some((|| {
        if !path.is_file() || path.metadata().map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
            return Err("Cannot read document. Select a local file up to 32 MiB.".into());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        Ok(
            json!({"name":path.file_name().unwrap_or_default().to_string_lossy(), "pdf":extension == "pdf", "textFile":extension != "pdf",
            "data":base64::engine::general_purpose::STANDARD.encode(bytes)}),
        )
    })())
}

#[test]
fn wish_missing_image_paths_cannot_fall_back_to_an_old_reference() {
    for input in [
        "\"screens/new layout.png\"",
        "screens/new layout.png",
        "./new layout.jpg",
    ] {
        assert!(matches!(attachment(Path::new("."), input), Some(Err(_))));
    }
}

pub(super) fn document(file: &Value) -> bool {
    file["pdf"] == true || file["textFile"] == true
}

#[derive(Default)]
pub(super) struct Queue {
    pub analyze: bool,
    pub journal: Option<Journal>,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
    offline: bool,
    completed: Option<oneshot::Receiver<ContextSnapshot>>,
}

impl Drop for Queue {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
struct ContextSnapshot {
    task: Option<codex::Task>,
    previous: String,
    documents: Vec<Value>,
    report: OnceLock<documents::Report>,
}

impl ContextSnapshot {
    fn forget_request(&mut self) {
        if let Some(task) = &mut self.task {
            task.forget_request();
        } else {
            *self = Self::default();
        }
    }
}

impl Queue {
    pub fn handle(&mut self, command: Command, cwd: &Path, events: &Sender<(u64, TurnEvent)>) {
        let events = events.clone();
        match command {
            Command::Send {
                turn, prompt, images, ..
            } => {
                let stopped_before = self.stop.is_none();
                let (stop, stopped) = oneshot::channel();
                self.stop = Some(stop);
                let analyze = self.analyze;
                let new_files = !images.is_empty();
                self.offline |= !analyze && images.iter().any(document);
                let local = self.offline;
                let mut context = self
                    .completed
                    .take()
                    .and_then(|mut rx| rx.try_recv().ok())
                    .unwrap_or_default();
                // A successful result may have crossed Stop in the event queue.
                if stopped_before {
                    context.forget_request();
                }
                let (save, completed) = oneshot::channel();
                self.completed = Some(completed);
                let plain = !prompt.trim_start().starts_with('/');
                let files = if local || analyze {
                    context.task = None;
                    if new_files {
                        context.report = OnceLock::new();
                        let replace = images.iter().any(document);
                        context.documents.retain(|f| !replace && document(f));
                        context.documents.extend(images);
                    }
                    std::mem::take(&mut context.documents)
                } else if plain || prompt.split_whitespace().next() == Some("/batch") {
                    let task = context.task.get_or_insert_default();
                    if plain && !new_files {
                        std::mem::take(&mut task.images)
                    } else {
                        if plain {
                            task.reference_wave = turn;
                        }
                        images
                    }
                } else {
                    images
                };
                let request =
                    if !analyze || context.previous.is_empty() || prompt.trim_start().starts_with('/') || new_files {
                        prompt.clone()
                    } else {
                        format!(
                            "Previous request (context only): {}\nCurrent request: {prompt}",
                            context.previous
                        )
                    };
                let cwd = cwd.to_owned();
                let journal = self.journal.clone();
                self.worker = Some(std::thread::spawn(move || {
                    let note = |msg| {
                        let _ = events.send((turn, TurnEvent::Note(format!("Wave {turn} · {msg}"))));
                    };
                    let outcome = session::tracked(journal.as_ref(), || {
                        if local && !files.iter().any(document) {
                            Err("Offline session. Reattach the document after a failed or cancelled request.".into())
                        } else {
                            execute(
                                &cwd,
                                (&request, &prompt),
                                &files,
                                &mut context,
                                (analyze, journal.as_ref()),
                                stopped,
                                &note,
                            )
                        }
                    });
                    let command = prompt.split_whitespace().next();
                    let model = match command {
                        Some("/plans") => "Login checks",
                        Some("/ask") => "Single consultation",
                        Some("/memory") => "Local decisions",
                        _ if local => "Local comparison",
                        _ => MODEL,
                    };
                    let result = outcome
                        .map(|mut answer| {
                            let mut reference = None;
                            if local || analyze {
                                context.documents = files;
                            } else if plain && let Some(task) = &mut context.task {
                                if !files.is_empty() {
                                    reference = Some(task.reference_wave);
                                    answer.push_str(&format!(
                                        "\nReference from wave {} · /new clears it",
                                        task.reference_wave
                                    ));
                                }
                                task.images = files;
                            }
                            if analyze {
                                context.previous = prompt.chars().take(2000).collect();
                            }
                            json!({"content":safe_text(&answer), "model":model,"reference":reference})
                        })
                        .map_err(|msg| CliError::new(format!("Wave {turn}: {}", safe_text(&msg))));
                    if result.is_err() {
                        context.forget_request();
                    }
                    let _ = save.send(context);
                    let _ = events.send((turn, TurnEvent::Done(result)));
                }));
            }
            Command::Btw { question, .. } if !self.offline && !self.analyze => {
                let cwd = cwd.to_owned();
                std::thread::spawn(move || {
                    let result = codex::side_question(&cwd, &question)
                        .map(|answer| {
                            let _ = events.send((0, TurnEvent::BtwDelta(safe_text(&answer))));
                            0.0
                        })
                        .map_err(|error| CliError::new(safe_text(&error)));
                    let _ = events.send((0, TurnEvent::BtwDone(result)));
                });
            }
            Command::Stop => {
                if let Some(stop) = self.stop.take() {
                    let _ = stop.send(());
                }
            }
            Command::PasteImage => {
                let _ = events.send((0, TurnEvent::Image(clipboard::image())));
            }
            _ => {
                let _ = events.send((0, TurnEvent::Note("Unavailable in local wishes.".into())));
            }
        }
    }
}

#[derive(Clone)]
struct File {
    name: String,
    path: PathBuf,
    pdf: bool,
    vision: Option<codex::Vision>,
    digest: Option<String>,
}

impl File {
    fn image(&self) -> bool {
        !self.pdf && !self.path.extension().is_some_and(|ext| ext == "txt")
    }
}

fn decode_image(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode()
}

fn execute(
    cwd: &Path,
    (prompt, current): (&str, &str),
    files: &[Value],
    context: &mut ContextSnapshot,
    (analyze, journal): (bool, Option<&Journal>),
    stopped: oneshot::Receiver<()>,
    note: &dyn Fn(String),
) -> Result<String, String> {
    let prompt = prompt.trim();
    let report = &context.report;
    if prompt.split_whitespace().next() == Some("/new") {
        if prompt != "/new" || analyze || !files.is_empty() {
            return Err("Use /new alone in a coding session. Nothing sent.".into());
        }
        context.task = None;
        if let Some(journal) = journal {
            journal.clear_reference()?;
        }
        return Ok("Cleared the task and reference. Workspace edits remain.".into());
    }
    if !analyze && journal.is_some_and(Journal::needs_reference) && prompt.split_whitespace().next() == Some("/batch") {
        return Err(
            "Keep the request plain. Visual tasks already choose tools automatically. Use /new to clear the reference."
                .into(),
        );
    }
    if !analyze && !prompt.starts_with('/') && files.is_empty() && journal.is_some_and(Journal::needs_reference) {
        return Err("Reference expired. Reattach the image and goal or use /new. Nothing sent.".into());
    }
    if prompt.is_empty() {
        return Err("Add a request for the attachments.".into());
    }
    let recalled;
    let prompt = match prompt.split_whitespace().next() {
        Some("/continue" | "/verify" | "/chat") if analyze || !files.is_empty() || journal.is_none() => {
            return Err("Use /chat, /continue or /verify in a persistent coding session without attachments.".into());
        }
        Some("/memory" | "/use" | "/ask" | "/batch") if analyze || !files.is_empty() => {
            return Err("Use this command in a coding session without attachments. Nothing sent.".into());
        }
        Some("/memory") => return memory::local(cwd, prompt).map_err(|e| e.to_string()),
        Some("/use") => {
            recalled = memory::recall(cwd, prompt).map_err(|e| e.to_string())?;
            note(format!(
                "Using {} · one wave",
                prompt.split_whitespace().nth(1).unwrap_or_default()
            ));
            recalled.as_str()
        }
        name if session::is_control(prompt) || matches!(name, Some("/drop" | "/next" | "/btw" | "/resume")) => {
            return Err("Use this command in the coding composer without attachments. Nothing sent.".into());
        }
        Some("/plans") if prompt != "/plans" || analyze || !files.is_empty() => {
            return Err("Use /plans alone in a coding session. Nothing sent.".into());
        }
        _ => prompt,
    };
    if prompt.split_whitespace().next() == Some("/find") && (analyze || !files.iter().any(document)) {
        return Err("Use /find with a document in an offline wish. Nothing sent.".into());
    }
    if !analyze && let Some(saved) = report.get() {
        note("Reusing local evidence".into());
        return Ok(saved.answer(prompt));
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut inputs = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let name = file["name"].as_str().ok_or("Missing file name")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(file["data"].as_str().unwrap_or_default())
            .map_err(|e| e.to_string())?;
        let pdf = file["pdf"] == true;
        let ext = if pdf {
            "pdf"
        } else if file["textFile"] == true {
            "txt"
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            "jpg"
        } else if bytes.starts_with(b"GIF8") {
            "gif"
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "webp"
        } else {
            return Err(format!("Unreadable image: {name}"));
        };
        let path = dir.path().join(format!("{index}.{ext}"));
        let digest = if !analyze && !files.iter().any(document) {
            decode_image(&bytes).map_err(|_| format!("Unreadable image: {name}. Reattach it."))?;
            Some(nexus_client::base::sha256_hex(&[&bytes]))
        } else {
            None
        };
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        inputs.push(File {
            name: name.into(),
            path,
            pdf,
            vision: None,
            digest,
        });
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let work = async {
            if prompt == "/plans" {
                return codex::plans(cwd).await;
            }
            if prompt.split_whitespace().next() == Some("/ask") {
                return tokio::time::timeout(Duration::from_secs(120), codex::ask(cwd, prompt)).await
                    .map_err(|_| "Consultation timed out. No API fallback.")?;
            }
            if analyze || inputs.iter().any(|f| !f.image()) {
                let evidence = if let Some(saved) = report.get() {
                    note("Reusing extracted evidence".into());
                    saved
                } else {
                    note("Extracting evidence locally".into());
                    let evidence = documents::compare(&inputs).await?;
                    report.get_or_init(|| evidence)
                };
                if analyze {
                    codex::analyze(dir.path(), prompt, &inputs, evidence, note).await
                } else {
                    Ok(evidence.answer(prompt))
                }
            } else {
                codex::deliver(cwd, prompt, current.trim(), &mut inputs, note, journal, context.task.as_mut()).await
            }
        };
        tokio::select! {
            _ = stopped => Err("Stopped. Inspect any partial edits before continuing.".into()),
            result = tokio::time::timeout(Duration::from_secs(1800), work) => result.map_err(|_| "Wave timed out after 30 minutes.")?,
        }
    })
}
