use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::{SinkExt, channel::mpsc};
use gpui_kit::{Image, ImageFormat};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{
    Arc,
    mpsc::{SyncSender, sync_channel},
};

pub(super) enum Input {
    Send(String, String, Option<Arc<Vec<u8>>>, bool, Option<u64>),
    Recover(String, u64, &'static str, Option<u64>, Option<String>),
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
        let env = crate::code_run::agent_env();
        let name = if cfg!(windows) { "sluice.exe" } else { "sluice" };
        let child = env
            .get("PATH")
            .and_then(|dirs| {
                std::env::split_paths(dirs)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join(name))
                    .find(|p| p.is_file())
            })
            .and_then(|exe| {
                nexus_workbench::process::command(exe)
                    .env_clear()
                    .envs(env)
                    .current_dir(path)
                    .args(["wish", "--stdio"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
            });
        let Some(mut child) = child else {
            push(Err(
                "Wish unavailable. Install the matching sluice CLI on Desktop’s PATH and reopen Wish.".into(),
            ));
            return;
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
        loop {
            let mut line = vec![];
            if stdout.by_ref().take(8 << 20).read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") {
                break;
            }
            let Ok(mut event) = serde_json::from_slice::<Event>(&line) else {
                break;
            };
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
        push(Err(
            "Wish disconnected. The write outcome is unknown. Inspect edits, then close and reopen Wish. Nothing was resent.".into(),
        ));
        if let Err(error) = child.wait() {
            log::warn!("Wish process: {error}");
        }
    });
    (tx, stream)
}
