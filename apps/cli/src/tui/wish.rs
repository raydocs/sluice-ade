//! Documents stay offline unless the user opens an analysis session explicitly.

mod codex;
mod documents;
mod memory;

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
const HELP: &str = "sluice wish [--analyze] [--file PATH]... [\"request\"]\nWithout a request, open the composer. PDF, TXT, MD and CSV stay local by default. Otherwise Codex can edit your project. --analyze sends text and images to ChatGPT for read-only analysis without web search.";

pub(crate) fn run(args: &[String], ctx: &Context) -> i32 {
    if args == ["--help"] {
        ctx.io.out(HELP);
        return 0;
    }
    let analyze = args.first().is_some_and(|arg| arg == "--analyze");
    let args = &args[usize::from(analyze)..];
    let result = if args.is_empty() && ctx.picker {
        super::session(ctx, &Style::new(ctx.color), None, &[], None, false, analyze).map_err(|e| e.to_string())
    } else {
        once(args, ctx, analyze).map(|answer| ctx.io.out(&safe_text(&answer)))
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            ctx.io.err(&safe_text(&error));
            1
        }
    }
}

fn once(mut args: &[String], ctx: &Context, analyze: bool) -> Result<String, String> {
    let mut files = Vec::new();
    while let [flag, path, rest @ ..] = args
        && flag == "--file"
    {
        files.push(attachment(path).ok_or("Expected a document or image path.")??);
        args = rest;
    }
    let [prompt] = args else { return Err(HELP.into()) };
    if prompt.trim().is_empty() || prompt.starts_with('-') {
        return Err(HELP.into());
    }
    let (_stop, stopped) = oneshot::channel();
    execute(
        &ctx.cwd,
        (prompt, prompt),
        &files,
        &OnceLock::new(),
        analyze,
        stopped,
        &|note| ctx.io.err(&note),
    )
}

pub(super) fn attachment(text: &str) -> Option<Result<Value, String>> {
    let text = text.trim().trim_matches(['\'', '"']);
    let path = Path::new(text.strip_prefix("file://").unwrap_or(text));
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "pdf" | "txt" | "md" | "csv") {
        return clipboard::image_file(text).map(|image| {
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
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Ok(
            json!({"name":path.file_name().unwrap_or_default().to_string_lossy(), "pdf":extension == "pdf", "textFile":extension != "pdf",
            "data":base64::engine::general_purpose::STANDARD.encode(bytes)}),
        )
    })())
}

pub(super) fn document(file: &Value) -> bool {
    file["pdf"] == true || file["textFile"] == true
}

#[derive(Default)]
pub(super) struct Queue {
    pub analyze: bool,
    stop: Option<oneshot::Sender<()>>,
    offline: bool,
    completed: Option<oneshot::Receiver<ContextSnapshot>>,
}

#[derive(Default)]
struct ContextSnapshot {
    previous: String,
    documents: Vec<Value>,
    report: OnceLock<documents::Report>,
}

impl Queue {
    pub fn handle(&mut self, command: Command, cwd: &Path, events: &Sender<(u64, TurnEvent)>) {
        let events = events.clone();
        match command {
            Command::Send {
                turn, prompt, images, ..
            } => {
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
                let (save, completed) = oneshot::channel();
                self.completed = Some(completed);
                let files = if local || analyze {
                    if new_files {
                        context.report = OnceLock::new();
                        let replace = images.iter().any(document);
                        context.documents.retain(|f| !replace && document(f));
                        context.documents.extend(images);
                    }
                    std::mem::take(&mut context.documents)
                } else {
                    images
                };
                let request =
                    if local || context.previous.is_empty() || prompt.trim_start().starts_with('/') || new_files {
                        prompt.clone()
                    } else {
                        format!(
                            "Previous request (context only): {}\nCurrent request: {prompt}",
                            context.previous
                        )
                    };
                let cwd = cwd.to_owned();
                std::thread::spawn(move || {
                    let note = |msg| {
                        let _ = events.send((turn, TurnEvent::Note(format!("Wave {turn} · {msg}"))));
                    };
                    let outcome = if local && !files.iter().any(document) {
                        Err("Offline session. Reattach the document after a failed or cancelled request.".into())
                    } else {
                        execute(
                            &cwd,
                            (&request, &prompt),
                            &files,
                            &context.report,
                            analyze,
                            stopped,
                            &note,
                        )
                    };
                    let command = prompt.split_whitespace().next();
                    let model = match command {
                        Some("/plans") => "Login checks",
                        Some("/ask") => "Single consultation",
                        Some("/memory") => "Local decisions",
                        _ if local => "Local comparison",
                        _ => MODEL,
                    };
                    let result = outcome
                        .map(|answer| {
                            if local || analyze {
                                context.documents = files;
                            }
                            if !local && !matches!(command, Some("/plans" | "/memory" | "/ask")) {
                                context.previous = if command == Some("/use") {
                                    String::new()
                                } else {
                                    prompt.chars().take(2000).collect()
                                };
                            }
                            let _ = save.send(context);
                            json!({"content":safe_text(&answer), "model":model})
                        })
                        .map_err(|msg| CliError::new(format!("Wave {turn}: {}", safe_text(&msg))));
                    let _ = events.send((turn, TurnEvent::Done(result)));
                });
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
                self.completed = None;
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

struct File {
    name: String,
    path: PathBuf,
    pdf: bool,
}

impl File {
    fn image(&self) -> bool {
        !self.pdf && !self.path.extension().is_some_and(|ext| ext == "txt")
    }
}

fn execute(
    cwd: &Path,
    (prompt, current): (&str, &str),
    files: &[Value],
    report: &OnceLock<documents::Report>,
    analyze: bool,
    stopped: oneshot::Receiver<()>,
    note: &dyn Fn(String),
) -> Result<String, String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err("Add a request for the attachments.".into());
    }
    let recalled;
    let prompt = match prompt.split_whitespace().next() {
        Some("/memory" | "/use" | "/ask") if analyze || !files.is_empty() => {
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
        Some("/drop" | "/next" | "/btw") => {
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
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        inputs.push(File {
            name: name.into(),
            path,
            pdf,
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
                codex::deliver(cwd, prompt, current.trim(), &inputs, note).await
            }
        };
        tokio::select! {
            _ = stopped => Err("Stopped. Inspect any partial edits before continuing.".into()),
            result = tokio::time::timeout(Duration::from_secs(1800), work) => result.map_err(|_| "Wave timed out after 30 minutes.")?,
        }
    })
}
