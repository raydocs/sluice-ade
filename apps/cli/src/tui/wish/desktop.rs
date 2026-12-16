//! One local pipe per composer. The terminal App owns admission, ordering and checkpoints.
use super::super::{App, Theme};
use super::{Command, Context, Journal, Queue, Style, TurnEvent, json, safe_text};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "lowercase")]
enum Request {
    Send {
        task: String,
        text: String,
        image: Option<String>,
        after_failure: Option<u64>,
        #[serde(default)]
        save: bool,
    },
    Recover {
        task: String,
        wave: u64,
        action: Recovery,
        waiting: Option<u64>,
        version: Option<String>,
        expected: Option<String>,
    },
    Evidence {
        task: String,
        wave: u64,
        id: usize,
        page: usize,
    },
    Stop {
        task: String,
        wave: u64,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Recovery {
    Verify,
    Acknowledge,
    Accept,
    Recheck,
    Remove,
    Resume,
}

fn recovery(journal: &Journal) -> serde_json::Value {
    use super::session::Review;
    let checks = match journal.review() {
        Some(Review::NotStarted) => "Independent checks not started",
        Some(Review::Failed) => "Independent checks ran · review failed",
        Some(Review::InvalidVerdict) => "Independent checks ran · verdict unknown",
        Some(Review::MissingTest) => "No independent test recorded",
        _ => "Independent checks unknown",
    };
    let (_, _, waiting, interrupted) = journal.restore();
    let first = waiting.first();
    let text = first
        .map(|v| v.1.as_str())
        .filter(|text| super::session::retainable(text) && !journal.needs_reference());
    let version = if !interrupted && first.is_some() {
        journal.changed_version()
    } else {
        None
    };
    let incomplete = version.as_deref() == Some(super::session::INCOMPLETE);
    json!({"protocol":1,"checks":checks,"interrupted":interrupted,"review":journal.pending_review(),"count":waiting.len(),
        "version":version.filter(|_| !incomplete),"incomplete":incomplete,
        "waiting":first.map(|v|v.0),"text":text.map(safe_text),"expired":journal.needs_reference()})
}

enum Message {
    Request(Request),
    Worker(u64, TurnEvent),
    Closed,
}

fn input(tx: mpsc::SyncSender<Message>) {
    let mut stdin = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        if stdin.by_ref().take(8 << 20).read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") {
            break;
        }
        let Ok(request) = serde_json::from_slice(&line) else {
            break;
        };
        if tx.send(Message::Request(request)).is_err() {
            return;
        }
    }
    let _ = tx.send(Message::Closed);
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
    if journal.native() {
        return emit(
            "blocked",
            active,
            json!(format!(
                "Check sluice wish /status in this project. Resolve pending work and turn off /persist before opening Desktop Wish.\n{}",
                safe_text(&journal.status())
            )),
        );
    }
    let restore = || {
        let mut app = App::new(Theme::new(Style::new(false), None), super::MODEL.into(), None, vec![]);
        app.wishes = true;
        app.restore_wishes(journal.clone(), 100);
        app
    };
    let mut app = restore();
    let mut queue = Queue::default();
    queue.journal = Some(journal.clone());
    let (tx, rx) = mpsc::sync_channel(1);
    let (events, results) = mpsc::channel();
    let worker = tx.clone();
    std::thread::spawn(move || {
        for (wave, event) in results {
            if worker.send(Message::Worker(wave, event)).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || input(tx));
    let mut reference = None;
    let mut paused = interrupted || !waiting.is_empty();
    let mut reviewing = false;
    let mut failed = None;
    let mut stopping = false;
    emit(if paused { "paused" } else { "ready" }, active, recovery(&journal))?;
    loop {
        let (wave, event) = match rx.recv() {
            Ok(Message::Request(Request::Evidence {
                task: id,
                wave,
                id: receipt,
                page,
            })) if id == task && wave == active && !app.running() => {
                let output = journal
                    .control(&format!("/evidence {receipt} {page}"))
                    .map_err(|e| e.to_string())?;
                emit(
                    "evidence",
                    active,
                    json!({"id":receipt,"page":page,"text":safe_text(&output)}),
                )?;
                continue;
            }
            Ok(Message::Request(Request::Recover {
                task: id,
                wave,
                action,
                waiting,
                version,
                expected,
            })) if id == task && wave == active && paused && !app.running() => {
                let (_, _, items, unknown) = journal.restore();
                let first = items.first();
                if first.map(|item| item.0) != waiting {
                    continue;
                }
                match (action, first) {
                    (Recovery::Verify, _) if unknown && journal.pending_review() => {
                        let Some(expected) = expected else { continue };
                        let Some(command) = app.verify_desktop_wish(&expected) else {
                            return emit(
                                "blocked",
                                active + 1,
                                json!("Cannot start review. Inspect edits and the checkpoint. Nothing was resent."),
                            );
                        };
                        reviewing = true;
                        failed = None;
                        active += 1;
                        emit(
                            "resumed",
                            active,
                            json!({"text":"Independent review only", "remaining":true}),
                        )?;
                        queue.handle(command, &ctx.cwd, &events);
                        continue;
                    }
                    (Recovery::Recheck, Some(_)) if !unknown => {}
                    (Recovery::Accept, Some(_)) if !unknown => {
                        let Some(version) = version else { continue };
                        if let Err(error) = journal.control(&format!("/accept {wave} {version}"))
                            && error.kind() != io::ErrorKind::InvalidInput
                        {
                            return Err(error.to_string());
                        }
                    }
                    (Recovery::Acknowledge, _) if unknown => {
                        journal
                            .control(&format!("/resolve {wave}"))
                            .map_err(|e| e.to_string())?;
                    }
                    (Recovery::Remove, Some((n, ..))) => {
                        journal.control(&format!("/drop {n}")).map_err(|e| e.to_string())?;
                    }
                    (Recovery::Resume, Some((_, text, _)))
                        if !unknown && !journal.needs_reference() && super::session::retainable(text) =>
                    {
                        let Some(command) = app.resume_desktop_wish() else {
                            let state = recovery(&journal);
                            if state["incomplete"] == true || state["version"].is_string() {
                                app = restore();
                                emit("paused", active, state)?;
                                continue;
                            }
                            return emit(
                                "blocked",
                                active + 1,
                                json!("Cannot resume. Inspect the project and checkpoint. No work started."),
                            );
                        };
                        paused = items.len() > 1;
                        failed = None;
                        active += 1;
                        emit("resumed", active, json!({"text":safe_text(text),"remaining":paused}))?;
                        queue.handle(command, &ctx.cwd, &events);
                        continue;
                    }
                    _ => continue,
                }
                app.restore_wishes(journal.clone(), 100);
                let state = recovery(&journal);
                paused = state["interrupted"] == true || state["count"] != 0;
                emit(if paused { "paused" } else { "ready" }, active, state)?;
                continue;
            }
            Ok(Message::Request(Request::Send {
                task: id,
                after_failure,
                ..
            })) if id == task && (paused || stopping || after_failure != failed) => {
                emit(
                    "rejected",
                    active,
                    json!("Queue paused. Inspect waiting work before sending."),
                )?;
                continue;
            }
            Ok(Message::Request(Request::Send {
                task: id,
                text,
                image,
                save,
                ..
            })) if id == task && !paused => {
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
                journal.save_next_waiting_text(save && app.running());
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
                failed = None;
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
                continue;
            }
            Ok(Message::Request(Request::Stop { task: id, wave })) if id == task && wave == active && app.running() => {
                stopping = true;
                queue.handle(Command::Stop, &ctx.cwd, &events);
                continue;
            }
            Ok(Message::Worker(wave, event)) => (wave, event),
            Ok(Message::Request(_)) => continue,
            Ok(Message::Closed) | Err(_) => return Ok(()),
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
                let review_only = std::mem::take(&mut reviewing);
                let waiting = review_only.then(|| recovery(&journal));
                if review_only {
                    paused = waiting.as_ref().is_some_and(|state| state["count"] != 0);
                }
                emit(
                    "complete",
                    wave,
                    json!({"reference":result["reference"],"summary":receipt.summary,"review":receipt.review,"render":render,"receipts":journal.receipts(),"review_only":waiting}),
                )?;
                if review_only {
                    app = restore();
                    stopping = false;
                    continue;
                }
            }
            TurnEvent::Done(Err(error)) => {
                // Never let App::event dispatch a queued writer after a failed wave.
                app = restore();
                reviewing = false;
                stopping = false;
                reference = None;
                failed = Some(wave);
                let state = recovery(&journal);
                paused = state["interrupted"] == true || state["count"] != 0;
                emit(
                    "failed",
                    wave,
                    json!({"reason":safe_text(&error.message),"receipts":journal.receipts(),"recovery":state}),
                )?;
                continue;
            }
            _ => continue,
        }
        if std::mem::take(&mut stopping) && !journal.restore().2.is_empty() {
            app = restore();
            paused = true;
            reference = None;
            emit("paused", active, recovery(&journal))?;
        } else if let Some(command @ Command::Send { turn, .. }) = app.event(wave, event, 100, 0) {
            active = turn;
            emit("started", turn, json!(null))?;
            queue.handle(command, &ctx.cwd, &events);
        } else if app.quit {
            return emit(
                "blocked",
                wave + 1,
                json!("Cannot checkpoint the next wish. Check sluice wish /status before retrying."),
            );
        } else if paused {
            emit("paused", active, recovery(&journal))?;
        }
    }
}

#[test]
fn review_only_requires_a_completed_writer_and_preserves_waiting_work() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let config = dir.path().join("config.json");
    let journal = Journal::open(&config, dir.path())?;
    journal.update(1, &[(1, "later".into(), vec![])], false, Some((1, false)))?;
    let mut app = App::new(Theme::new(Style::new(false), None), super::MODEL.into(), None, vec![]);
    app.wishes = true;
    app.restore_wishes(journal.clone(), 100);
    assert!(app.verify_desktop_wish("never replay").is_none());
    journal.writer_completed()?;
    assert_eq!(recovery(&journal)["checks"], "Independent checks not started");
    assert!(app.verify_desktop_wish(" ").is_none());
    assert!(matches!(app.verify_desktop_wish("check spacing"),
        Some(Command::Send { turn: 2, prompt, images, .. }) if prompt == "/verify check spacing" && images.is_empty()));
    assert!(app.verify_desktop_wish("duplicate").is_none());
    assert_eq!(recovery(&journal)["waiting"], 1);
    Ok(())
}

#[test]
fn recovery_requires_consent_per_item_and_starts_only_one_writer() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = tempfile::tempdir()?;
    let config = home.path().join("config.json");
    let tracked = dir.path().join("tracked");
    std::fs::write(&tracked, "initial")?;
    for args in [
        &["init", "-q"][..],
        &["add", "tracked"],
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-qm",
            "base",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(dir.path())
                .args(args)
                .status()?
                .success()
        );
    }
    let untracked = dir.path().join("new component");
    std::fs::create_dir(&untracked)?;
    let file = untracked.join("view.txt");
    std::fs::write(&file, "before")?;
    let journal = Journal::open(&config, dir.path())?;
    let app = |journal: Journal| {
        let mut app = App::new(Theme::new(Style::new(false), None), super::MODEL.into(), None, vec![]);
        app.wishes = true;
        app.restore_wishes(journal, 100);
        app
    };
    let mut original = app(journal.clone());
    for (text, save) in [
        ("first", false),
        ("private", false),
        ("password", true),
        ("second", true),
        ("third", true),
    ] {
        journal.save_next_waiting_text(save);
        original.desktop_wish(text.into(), None).map_err(io::Error::other)?;
    }
    drop(original);
    drop(journal);
    std::fs::write(&file, "edited")?;
    let journal = Journal::open(&config, dir.path())?;
    assert_eq!(recovery(&journal)["interrupted"], true);
    journal.control("/resolve 1")?;
    assert!(
        recovery(&journal)["version"].is_string(),
        "same-length untracked edit must block recovery"
    );
    assert!(app(journal.clone()).resume_desktop_wish().is_none());
    let accept = || {
        format!(
            "/accept 1 {}",
            recovery(&journal)["version"]
                .as_str()
                .expect("changed workspace version")
        )
    };
    let stale = accept();
    let large = untracked.join("large");
    std::fs::File::create(&large)?.set_len((256 << 20) + 1)?;
    assert_eq!(recovery(&journal)["incomplete"], true);
    assert!(recovery(&journal)["version"].is_null());
    assert!(journal.control(&stale).is_err());
    assert!(journal.changed_since_write());
    assert!(app(journal.clone()).resume_desktop_wish().is_none());
    std::fs::remove_file(large)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&untracked, std::fs::Permissions::from_mode(0o000))?;
        if std::fs::read_dir(&untracked).is_err() {
            assert_eq!(recovery(&journal)["incomplete"], true);
        }
        std::fs::set_permissions(&untracked, std::fs::Permissions::from_mode(0o700))?;
    }
    assert_eq!(recovery(&journal)["incomplete"], false);
    std::fs::write(&tracked, "new edits")?;
    assert!(journal.control(&stale).is_err());
    journal.control(&accept())?;
    assert!(recovery(&journal)["version"].is_null());
    for id in [1, 2] {
        assert!(recovery(&journal)["text"].is_null());
        journal.control(&format!("/drop {id}"))?;
    }
    assert_eq!(recovery(&journal)["text"], "second");
    let mut restored = app(journal.clone());
    assert!(restored.resume_desktop_wish().is_some());
    journal.progress("done", true, false)?;
    let done = TurnEvent::Done(Ok(json!({"content":"done","model":super::MODEL})));
    assert!(restored.event(2, done, 100, 0).is_none());
    assert_eq!(recovery(&journal)["text"], "third");
    assert!(!journal.active());
    Ok(())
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
