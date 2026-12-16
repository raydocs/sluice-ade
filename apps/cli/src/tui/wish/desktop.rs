//! One local pipe per composer. The terminal App owns admission, ordering and checkpoints.
use super::super::{App, Theme};
use super::{Command, Context, Journal, Queue, Style, TurnEvent, json, safe_text};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "lowercase")]
enum Request {
    Send {
        task: String,
        text: String,
        image: Option<String>,
    },
    Stop {
        task: String,
        wave: u64,
    },
}

fn input(tx: mpsc::SyncSender<Request>) {
    let mut stdin = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        if stdin.by_ref().take(8 << 20).read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") {
            break;
        }
        let Ok(request) = serde_json::from_slice(&line) else {
            break;
        };
        if tx.send(request).is_err() {
            break;
        }
    }
}

pub(super) fn run(ctx: &Context) -> Result<(), String> {
    if !crate::session_log::allow_local_cache() {
        return Err("Desktop Wish needs a local checkpoint.".into());
    }
    let journal = Journal::open(&ctx.config_path, &ctx.cwd).map_err(|e| e.to_string())?;
    let task = super::super::agent::sessions::new_id();
    let mut out = io::stdout().lock();
    let mut emit = |kind: &str, wave: u64, data: serde_json::Value| -> Result<(), String> {
        writeln!(out, "{}", json!({"task":task,"wave":wave,"kind":kind,"data":data}))
            .and_then(|_| out.flush())
            .map_err(|e| e.to_string())
    };
    let (mut active, _, waiting, interrupted) = journal.restore();
    if interrupted || !waiting.is_empty() || journal.native() {
        return emit(
            "blocked",
            active,
            json!(format!(
                "Check sluice wish /status in this project. Resolve pending work and turn off /persist before opening Desktop Wish.\n{}",
                safe_text(&journal.status())
            )),
        );
    }
    let mut app = App::new(Theme::new(Style::new(false), None), super::MODEL.into(), None, vec![]);
    app.wishes = true;
    app.restore_wishes(journal.clone(), 100);
    let mut queue = Queue::default();
    queue.journal = Some(journal.clone());
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || input(tx));
    let (events, results) = mpsc::channel();
    let mut reference = None;
    emit("ready", active, json!({"expired":journal.needs_reference()}))?;
    loop {
        let request = if app.running() {
            rx.try_recv()
        } else {
            rx.recv().map_err(|_| mpsc::TryRecvError::Disconnected)
        };
        match request {
            Ok(Request::Send { task: id, text, image }) if id == task => {
                let text = text.trim();
                if text.is_empty()
                    || text.len() > 32_768
                    || text.contains("[Image #")
                    || (text.starts_with('/') && (text != "/new" || image.is_some()))
                {
                    emit("rejected", active, json!("Enter a plain wish or /new alone."))?;
                    continue;
                }
                if let Some(data) = &image
                    && STANDARD.decode(data).ok().is_none_or(|b| {
                        b.len() > nexus_client::base::images::MAX_IMAGE_BYTES || super::decode_image(&b).is_err()
                    })
                {
                    emit(
                        "rejected",
                        active,
                        json!("Invalid image. Paste a screenshot up to 5 MiB."),
                    )?;
                    continue;
                }
                let attached = image.is_some();
                let image = image.map(|data| json!({"name":"reference.png","data":data}));
                let (wave, command) = match app.desktop_wish(text.into(), image) {
                    Ok(value) => value,
                    Err(error) => {
                        emit("rejected", active, json!(error))?;
                        if app.quit {
                            return Ok(());
                        }
                        continue;
                    }
                };
                if attached {
                    reference = Some(wave);
                } else if text == "/new" {
                    reference = None;
                }
                emit(
                    "accepted",
                    wave,
                    json!({"reference":reference,"queued":command.is_none()}),
                )?;
                if let Some(command) = command {
                    active = wave;
                    queue.handle(command, &ctx.cwd, &events);
                }
            }
            Ok(Request::Stop { task: id, wave }) if id == task && wave == active && app.running() => {
                queue.handle(Command::Stop, &ctx.cwd, &events);
            }
            Ok(_) => continue,
            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let Ok((wave, event)) = results.recv_timeout(Duration::from_millis(40)) else {
            continue;
        };
        if wave != active {
            continue;
        }
        match &event {
            TurnEvent::Note(text) => {
                emit("progress", wave, json!(text))?;
                continue;
            }
            TurnEvent::Done(Ok(result)) => {
                let receipt = journal.swap_receipt(None).unwrap_or_else(|| super::session::Receipt {
                    summary: result["content"].as_str().unwrap_or_default().to_owned(),
                    review: String::new(),
                    render: None,
                });
                let render = receipt.render.map(|bytes| STANDARD.encode(bytes));
                emit(
                    "complete",
                    wave,
                    json!({"reference":result["reference"],"summary":receipt.summary,"review":receipt.review,"render":render}),
                )?;
            }
            TurnEvent::Done(Err(error)) => {
                emit("failed", wave, json!(safe_text(&error.message)))?;
                return Ok(());
            }
            _ => continue,
        }
        if let Some(command @ Command::Send { turn, .. }) = app.event(wave, event, 100, 0) {
            active = turn;
            emit("started", turn, json!(null))?;
            queue.handle(command, &ctx.cwd, &events);
        } else if app.quit {
            return emit(
                "blocked",
                wave + 1,
                json!("Cannot checkpoint the next wish. Check sluice wish /status before retrying."),
            );
        }
    }
}

#[test]
fn queued_wish_cannot_start_after_losing_the_checkpoint_directory() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let journal = Journal::open(&dir.path().join("config.json"), dir.path())?;
    let mut app = App::new(Theme::new(Style::new(false), None), super::MODEL.into(), None, vec![]);
    app.wishes = true;
    app.restore_wishes(journal.clone(), 100);
    let (wave, _) = app.desktop_wish("First".into(), None).map_err(io::Error::other)?;
    let (_, next) = app.desktop_wish("Second".into(), None).map_err(io::Error::other)?;
    assert!(next.is_none());
    journal.progress("done", true, false)?;
    std::fs::rename(dir.path().join("agent-sessions"), dir.path().join("unavailable"))?;
    let done = TurnEvent::Done(Ok(json!({"content":"done","model":super::MODEL})));
    assert!(app.event(wave, done, 100, 0).is_none());
    assert!(app.quit);
    assert_eq!(journal.restore().2.len(), 1);
    Ok(())
}
