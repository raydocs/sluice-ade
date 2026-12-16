use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{SinkExt, channel::mpsc};
use gpui_kit::{Image, ImageFormat};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::{
    Arc,
    mpsc::{SyncSender, sync_channel},
};

pub(super) enum Input {
    Send(String, String, Option<Arc<Vec<u8>>>, bool, Option<u64>),
    Recover(String, u64, &'static str, Option<u64>, Option<String>),
    Verify(String, u64, Option<u64>, String),
    Evidence(String, u64, u64, u64),
    Stop(String, u64),
}

#[derive(Deserialize)]
pub(super) struct Event {
    pub task: String,
    pub wave: u64,
    pub kind: String,
    pub data: Value,
    #[serde(skip)]
    pub render: Option<Arc<Image>>,
}

pub(super) fn open(path: PathBuf) -> (SyncSender<Input>, mpsc::Receiver<Result<Event, String>>) {
    let (tx, rx) = sync_channel(2);
    let (mut events, stream) = mpsc::channel(4);
    std::thread::spawn(move || {
        let mut push = |event| futures::executor::block_on(events.send(event)).is_ok();
        let mut child = match super::launch::start(&path) {
            Ok(child) => child,
            Err(reason) => {
                push(Err(reason));
                return;
            }
        };
        let mut stdin = child.stdin.take().expect("piped input");
        std::thread::spawn(move || {
            for input in rx {
                let request = match input {
                    Input::Send(task, text, image, save, after_failure) => {
                        let mut request = json!({"op":"send","task":task,"text":text,"save":save,"image":image.map(|b|STANDARD.encode(&*b))});
                        if let Some(wave) = after_failure {
                            request["after_failure"] = wave.into();
                        }
                        request
                    }
                    Input::Recover(task, wave, action, waiting, version) => {
                        json!({"op":"recover","task":task,"wave":wave,"action":action,"waiting":waiting,"version":version})
                    }
                    Input::Verify(task, wave, waiting, expected) => {
                        json!({"op":"recover","task":task,"wave":wave,"action":"verify","waiting":waiting,"expected":expected})
                    }
                    Input::Evidence(task, wave, id, page) => {
                        json!({"op":"evidence","task":task,"wave":wave,"id":id,"page":page})
                    }
                    Input::Stop(task, wave) => json!({"op":"stop","task":task,"wave":wave}),
                };
                if writeln!(stdin, "{request}").is_err() {
                    break;
                }
            }
        });
        let mut stdout = BufReader::new(child.stdout.take().expect("piped output"));
        let mut connected = false;
        let mut failure =
            "The sluice CLI exited before startup. Close other Wish sessions and check sluice wish /status.";
        loop {
            let mut line = vec![];
            if stdout.by_ref().take(8 << 20).read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") {
                break;
            }
            let Ok(mut event) = serde_json::from_slice::<Event>(&line) else {
                if !connected {
                    failure = INCOMPATIBLE;
                }
                break;
            };
            if !connected && event.kind != "blocked" {
                if !matches!(event.kind.as_str(), "ready" | "paused") || event.data["protocol"] != 1 {
                    failure = INCOMPATIBLE;
                    break;
                }
                connected = true;
                failure = "Wish disconnected. Independent checks unknown. Reconnect to inspect the checkpoint. Nothing was resent.";
            }
            if matches!(event.kind.as_str(), "complete" | "failed" | "paused") {
                event.data["changes"] = json!(changes(&path));
            }
            if event.kind == "complete" {
                event.render = event.data["render"]
                    .take()
                    .as_str()
                    .and_then(|s| STANDARD.decode(s).ok())
                    .filter(|b| {
                        b.len() <= nexus_client::base::images::MAX_IMAGE_BYTES && b.starts_with(b"\x89PNG\r\n\x1a\n")
                    })
                    .map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)));
            }
            if !push(Ok(event)) {
                break;
            }
        }
        drop(stdout);
        if !connected {
            let _ = child.kill();
        }
        push(Err(if connected {
            format!("{failure}\n{}", changes(&path))
        } else {
            failure.into()
        }));
        if let Err(error) = child.wait() {
            log::warn!("Wish process: {error}");
        }
    });
    (tx, stream)
}

const INCOMPATIBLE: &str = "Incompatible sluice CLI. Install the CLI from this Desktop build and reconnect.";

fn changes(path: &std::path::Path) -> String {
    use nexus_workbench::process::stdout_within;
    const UNKNOWN: &str = "Local changes unknown. Check git status in the project.";
    let Ok(mut git) = super::launch::git(path) else {
        return UNKNOWN.into();
    };
    git.args([
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "status",
        "--short",
        "--untracked-files=normal",
        "--",
        ".",
    ]);
    match stdout_within(git, std::time::Duration::from_secs(2)) {
        Some((status, text)) if status.success() && text.is_empty() => "No local changes reported by Git".into(),
        Some((status, text)) if status.success() => {
            let rows = text
                .lines()
                .take(6)
                .map(|line| line.chars().take(110).collect::<String>())
                .collect::<Vec<_>>();
            format!("Current changes · git status (first 6)\n{}", rows.join("\n"))
        }
        _ => UNKNOWN.into(),
    }
}
