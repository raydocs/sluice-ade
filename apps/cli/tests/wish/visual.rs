use super::*;

#[test]
fn wish_rechecks_the_image_and_login_before_independent_review() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    fs::write(home.join("tracked"), "original")?;
    for args in [
        vec!["init", "-q"],
        vec!["add", "tracked"],
        vec![
            "-c",
            "user.email=test@example.org",
            "-c",
            "user.name=test",
            "commit",
            "-qm",
            "base",
        ],
    ] {
        assert!(Command::new("git").current_dir(home).args(args).status()?.success());
    }
    // The fake provider and the CLI keep their own bookkeeping under the temporary HOME.
    fs::write(home.join(".git/info/exclude"), "/calls\n/.sluice/\n")?;
    let bin = home.join("codex");
    fs::write(
        &bin,
        r##"#!/bin/sh
set -eu
case "$1" in
  login) echo 'Logged in using ChatGPT'; exit;;
  features) exit 1;;
  app-server)
    user=first; modality=image
    if test -e "$HOME/switched"; then user=second; fi
    if test -e "$HOME/blind"; then modality=text; fi
    while read -r line; do
      case "$line" in
        *account/read*) printf '{"id":2,"result":{"account":{"type":"chatgpt","email":"%s"}}}\n' "$user";;
        *model/list*) printf '{"id":3,"result":{"data":[{"model":"fixture","isDefault":true,"inputModalities":["%s"]}]}}\n' "$modality";;
      esac
    done; exit;;
esac
cat >/dev/null
case "$*" in *'--model fixture'*'--image '*--ephemeral*) ;; *) exit 2;; esac
case "$*" in
  *workspace-write*)
    echo writer >> calls
    if test -e "$HOME/hold"; then
      echo $$ >> "$HOME/running"
      sleep 5
      touch "$HOME/late-write"
    fi
    case "$MODE" in
      switch) touch switched;;
      lost) while test "$1" != --image; do shift; done; rm "$2";;
    esac;;
  *read-only*)
    echo review >> calls
    if test "$MODE" = concurrent; then echo external >> tracked; fi
    echo '{"type":"item.completed","item":{"type":"command_execution","command":"node --test","exit_code":0,"aggregated_output":"# pass 1"}}';;
esac
echo '{"type":"item.completed","item":{"type":"agent_message","text":"PASS"}}'
echo '{"type":"turn.completed"}'
"##,
    )?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;
    let path = home.join("layout.png");
    let run = |mode: &str| {
        Command::new(env!("CARGO_BIN_EXE_sluice"))
            .current_dir(home)
            .env_clear()
            .env("HOME", home)
            .env("MODE", mode)
            .env("PATH", std::env::var_os("PATH").expect("PATH"))
            .env("NEXUS_CODEX_BIN", &bin)
            .args(["wish", "--file", "layout.png", "Match the reference"])
            .output()
    };
    fs::write(&path, b"\x89PNG\r\n\x1a\n")?;
    assert!(!run("bad")?.status.success());
    image::RgbImage::new(8, 4).save(path)?;
    for options in [&["--analyze"][..], &["--file", "layout.png"]] {
        let rejected = Command::new(env!("CARGO_BIN_EXE_sluice"))
            .current_dir(home)
            .env_clear()
            .env("HOME", home)
            .env("PATH", std::env::var_os("PATH").expect("PATH"))
            .env("NEXUS_CODEX_BIN", &bin)
            .arg("wish")
            .args(options)
            .arg("/accept 1 stale")
            .output()?;
        assert!(!rejected.status.success() && String::from_utf8_lossy(&rejected.stderr).contains("Nothing sent"));
        assert!(!home.join("calls").exists());
    }
    fs::write(home.join("blind"), "")?;
    assert!(String::from_utf8_lossy(&run("blind")?.stderr).contains("image support"));
    assert!(!home.join("calls").exists());
    fs::remove_file(home.join("blind"))?;
    let direct = run("ok")?;
    assert!(direct.status.success(), "{}", String::from_utf8_lossy(&direct.stderr));
    assert!(String::from_utf8_lossy(&direct.stdout).contains("Visual result unverified"));
    let expired = Command::new(env!("CARGO_BIN_EXE_sluice"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .args(["wish", "再紧一点"])
        .output()?;
    assert!(String::from_utf8_lossy(&expired.stderr).contains("Reference expired"));
    for (mode, message) in [
        ("concurrent", "Workspace changed during visual review"),
        ("lost", "Image lost"),
        ("switch", "profile or model changed"),
    ] {
        let out = run(mode)?;
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains(message) && err.contains("Writer completed"),
            "{err}"
        );
        assert!(!run(mode)?.status.success());
        let wave = err
            .split_once("/resolve ")
            .expect("pending review")
            .1
            .split_whitespace()
            .next()
            .expect("wave number");
        assert!(
            Command::new(env!("CARGO_BIN_EXE_sluice"))
                .current_dir(home)
                .env_clear()
                .env("HOME", home)
                .args(["wish", &format!("/resolve {wave}")])
                .output()?
                .status
                .success()
        );
    }
    assert_eq!(
        fs::read_to_string(home.join("calls"))?,
        "writer\nreview\nwriter\nreview\nwriter\nwriter\n"
    );
    fs::remove_file(home.join("switched"))?;
    desktop_followup(home, &bin)?;
    Ok(())
}

fn desktop_followup(home: &std::path::Path, bin: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use base64::Engine as _;
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_sluice"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("MODE", "ok")
        .env("PATH", std::env::var_os("PATH").ok_or("missing test PATH")?)
        .env("NEXUS_CODEX_BIN", bin)
        .args(["wish", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("missing Wish input")?;
    let mut output = BufReader::new(child.stdout.take().ok_or("missing Wish output")?).lines();
    let mut next = || loop {
        let line = output
            .next()
            .expect("Wish exited before sending an event")
            .expect("read Wish event");
        let event: Value = serde_json::from_str(&line).expect("structured Wish event");
        if event["kind"] != "progress" {
            break event;
        }
    };
    let ready = next();
    assert_eq!(ready["kind"], "ready");
    assert_eq!(ready["data"]["protocol"], 1);
    let task = &ready["task"];
    let wave = ready["wave"].as_u64().ok_or("missing initial wave")? + 1;
    writeln!(input, "{}", json!({"op":"send","task":task,"text":"/ask claude hi"}))?;
    assert_eq!(next()["kind"], "rejected");
    let image = base64::engine::general_purpose::STANDARD.encode(fs::read(home.join("layout.png"))?);
    writeln!(
        input,
        "{}",
        json!({"op":"send","task":task,"text":"Match this","image":image})
    )?;
    writeln!(input, "{}", json!({"op":"send","task":task,"text":"再紧一点"}))?;
    for (kind, id) in [
        ("accepted", wave),
        ("accepted", wave + 1),
        ("complete", wave),
        ("started", wave + 1),
        ("complete", wave + 1),
    ] {
        let event = next();
        assert_eq!(event["task"], *task);
        assert_eq!(event["kind"], kind, "{event}");
        assert_eq!(event["wave"], id);
        if kind != "started" {
            assert_eq!(event["data"]["reference"], wave);
        }
    }
    fs::write(home.join("hold"), "")?;
    let running = home.join("running");
    let wait_for_writer = || {
        for _ in 0..500 {
            if running.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("writer did not start");
    };
    let stopped = wave + 2;
    writeln!(input, "{}", json!({"op":"send","task":task,"text":"Stop this edit"}))?;
    assert_eq!(next()["kind"], "accepted");
    wait_for_writer();
    writeln!(
        input,
        "{}",
        json!({"op":"send","task":task,"text":"Never replay this","image":image,"save":true})
    )?;
    assert_eq!(next()["kind"], "accepted");
    writeln!(input, "{}", json!({"op":"stop","task":task,"wave":stopped}))?;
    let failure = next();
    assert_eq!(failure["kind"], "failed", "{failure}");
    assert_eq!(failure["data"]["recovery"]["interrupted"], true);
    assert_eq!(failure["data"]["recovery"]["checks"], "Independent checks unknown");
    let calls = fs::read(home.join("calls"))?;
    fs::remove_file(&running)?;
    fs::remove_file(home.join("hold"))?;
    let send =
        |after: Option<u64>| json!({"op":"send","task":task,"text":"Fresh edit","image":image,"after_failure":after});
    writeln!(input, "{}", send(Some(stopped)))?;
    assert_eq!(next()["kind"], "rejected");
    let state = &failure["data"]["recovery"];
    assert_eq!(state["count"], 1);
    assert!(state["text"].is_null());
    let recover =
        |action: &str| json!({"op":"recover","action":action,"task":task,"wave":stopped,"waiting":state["waiting"]});
    let large = home.join("large");
    fs::File::create(&large)?.set_len((256 << 20) + 1)?;
    writeln!(input, "{}", recover("acknowledge"))?;
    let paused = next();
    assert_eq!(paused["kind"], "paused");
    assert_eq!(paused["data"]["incomplete"], true);
    fs::remove_file(large)?;
    writeln!(input, "{}", recover("recheck"))?;
    assert_eq!(next()["data"]["incomplete"], false);
    writeln!(input, "{}", recover("remove"))?;
    let ready = next();
    assert_eq!(ready["kind"], "ready");
    assert_eq!(ready["data"]["expired"], true);
    writeln!(input, "{}", send(None))?;
    assert_eq!(next()["kind"], "rejected");
    fs::write(home.join("switched"), "")?;
    writeln!(input, "{}", send(Some(stopped)))?;
    assert_eq!(next()["kind"], "accepted");
    let refused = next();
    assert_eq!(refused["kind"], "failed");
    assert!(
        refused["data"]["reason"]
            .as_str()
            .expect("account refusal reason")
            .contains("account or workspace changed")
    );
    assert_eq!(fs::read(home.join("calls"))?, calls);
    fs::remove_file(home.join("switched"))?;
    writeln!(input, "{}", send(Some(stopped + 1)))?;
    assert_eq!(next()["kind"], "accepted");
    assert_eq!(next()["kind"], "complete");
    fs::write(home.join("hold"), "")?;
    for text in ["Hold this edit", "Do not start this one"] {
        writeln!(input, "{}", json!({"op":"send","task":task,"text":text}))?;
        assert_eq!(next()["kind"], "accepted");
    }
    wait_for_writer();
    drop(input);
    assert!(child.wait()?.success());
    let pids = fs::read_to_string(running)?;
    assert_eq!(pids.lines().count(), 1);
    assert!(
        !Command::new("kill")
            .args(["-0", pids.trim()])
            .output()?
            .status
            .success()
    );
    assert!(!home.join("late-write").exists());
    Ok(())
}
