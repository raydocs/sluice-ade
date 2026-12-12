//! Local turns share the terminal composer and its FIFO. A PDF selects offline comparison before agent discovery.

mod codex;
mod documents;

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Command, Style, clipboard, turn::TurnEvent};
use crate::Context;
use crate::error::CliError;
use crate::safe_text::safe_text;

pub(super) const MODEL: &str = "gpt-6.3-astra";
const HELP: &str = "sluice wish [--file PDF] [--file screenshot.png] [\"request\"]\nWithout arguments, open the composer. PDF comparison runs locally. Coding uses Codex with ChatGPT only.";

pub(crate) fn run(args: &[String], ctx: &Context) -> i32 {
    if args == ["--help"] {
        ctx.io.out(HELP);
        return 0;
    }
    let result = if args.is_empty() && ctx.picker {
        super::session(ctx, &Style::new(ctx.color), None, &[], None, false).map_err(|e| e.to_string())
    } else {
        once(args, ctx).map(|answer| ctx.io.out(&safe_text(&answer)))
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            ctx.io.err(&safe_text(&error));
            1
        }
    }
}

fn once(mut args: &[String], ctx: &Context) -> Result<String, String> {
    let mut files = Vec::new();
    while let [flag, path, rest @ ..] = args
        && flag == "--file"
    {
        files.push(attachment(path).ok_or("Expected a PDF or image path.")??);
        args = rest;
    }
    let [prompt] = args else { return Err(HELP.into()) };
    if prompt.trim().is_empty() || prompt.starts_with('-') {
        return Err(HELP.into());
    }
    let (_stop, stopped) = oneshot::channel();
    execute(&ctx.cwd, prompt, &files, &OnceLock::new(), stopped, &|note| {
        ctx.io.err(&note)
    })
}

pub(super) fn attachment(text: &str) -> Option<Result<Value, String>> {
    let text = text.trim().trim_matches(['\'', '"']);
    let path = Path::new(text.strip_prefix("file://").unwrap_or(text));
    if !path.extension()?.eq_ignore_ascii_case("pdf") {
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
            return Err("Cannot read PDF. Select a local file up to 32 MiB.".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Ok(
            json!({"name":path.file_name().unwrap_or_default().to_string_lossy(), "pdf":true,
            "data":base64::engine::general_purpose::STANDARD.encode(bytes)}),
        )
    })())
}

#[derive(Default)]
pub(super) struct Queue {
    stop: Option<oneshot::Sender<()>>,
    previous: String,
    documents: Arc<Vec<Value>>,
    report: Arc<OnceLock<documents::Report>>,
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
                let local = !self.documents.is_empty() || images.iter().any(|file| file["pdf"] == true);
                let files = if local {
                    if !images.is_empty() {
                        self.report = Arc::default();
                        let current = Arc::make_mut(&mut self.documents);
                        let replace = images.iter().any(|f| f["pdf"] == true);
                        current.retain(|f| !replace && f["pdf"] == true);
                        current.extend(images);
                    }
                    self.documents.clone()
                } else {
                    Arc::new(images)
                };
                let report = self.report.clone();
                let request = if local || self.previous.is_empty() {
                    prompt.clone()
                } else {
                    format!(
                        "Previous request (context only): {}\nCurrent request: {prompt}",
                        self.previous
                    )
                };
                self.previous = if local {
                    String::new()
                } else {
                    prompt.chars().take(2000).collect()
                };
                let cwd = cwd.to_owned();
                std::thread::spawn(move || {
                    let note = |msg| {
                        let _ = events.send((turn, TurnEvent::Note(format!("Wave {turn} · {msg}"))));
                    };
                    let result = execute(&cwd, &request, &files, &report, stopped, &note)
                        .map(|answer| json!({"content":safe_text(&answer), "model":if local { "Local comparison" } else { MODEL }}))
                        .map_err(|msg| CliError::new(format!("Wave {turn}: {}", safe_text(&msg))));
                    let _ = events.send((turn, TurnEvent::Done(result)));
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

struct File {
    name: String,
    path: PathBuf,
    pdf: bool,
}

fn execute(
    cwd: &Path,
    prompt: &str,
    files: &[Value],
    report: &OnceLock<documents::Report>,
    stopped: oneshot::Receiver<()>,
    note: &dyn Fn(String),
) -> Result<String, String> {
    if let Some(saved) = report.get() {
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
            if inputs.iter().any(|f| f.pdf) {
                note("Comparing locally · no network".into());
                let evidence = documents::compare(&inputs).await?;
                Ok(report.get_or_init(|| evidence).answer(prompt))
            } else {
                codex::deliver(cwd, prompt, &inputs, note).await
            }
        };
        tokio::select! {
            _ = stopped => Err("Stopped. Inspect any partial edits before continuing.".into()),
            result = tokio::time::timeout(Duration::from_secs(1800), work) => result.map_err(|_| "Wave timed out after 30 minutes.")?,
        }
    })
}
