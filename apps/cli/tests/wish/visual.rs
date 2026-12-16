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
    Ok(())
}
