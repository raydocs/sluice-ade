//! Fixed synthetic turns. Run each turn in a new process and inspect what reaches both roles.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn recall_across_models_and_revisions() -> std::io::Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path();
    let bin = root.join("codex");
    fs::write(
        &bin,
        r#"#!/bin/sh
set -eu
if test "$1" = login; then echo 'Logged in using ChatGPT'; exit; fi
case "$*" in *"--model $EXPECTED"*) ;; *) exit 9;; esac
case "$*" in
  *workspace-write*) cat > writer;;
  *read-only*) cat > reviewer
    node --test check.js >/dev/null
    echo '{"type":"item.completed","item":{"type":"command_execution","command":"node --test check.js","exit_code":0,"aggregated_output":"passed"}}';;
  *) exit 8;;
esac
echo '{"type":"item.completed","item":{"type":"agent_message","text":"PASS"}}'
echo '{"type":"turn.completed"}'
"#,
    )?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700))?;
    assert!(
        Command::new("git")
            .current_dir(root)
            .args(["init", "-q"])
            .status()?
            .success()
    );
    fs::write(root.join("check.js"), "require('assert').ok(true)")?;
    let run = |request: &str, model: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_sluice"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("PATH", std::env::var_os("PATH").expect("Node and Git"))
            .env("NEXUS_CODEX_BIN", &bin)
            .env("SLUICE_WISH_MODEL", model)
            .env("EXPECTED", model)
            .args(["wish", request])
            .output()
            .expect("Wish");
        assert!(
            out.status.success(),
            "{request}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let mut errors = Vec::new();
    let mut index = 0;
    for (request, expected) in [
        (
            "/memory save startup Warm shader pipelines before rendering | bench-A",
            "",
        ),
        (
            "/memory save billing Decimal invoice totals before settlement | bench-B",
            "",
        ),
        ("/memory save 性能 首屏延迟使用抽样统计 | bench-C", ""),
        ("/memory on", ""),
        ("Fix startup", "startup@1"),
        ("Measure rendering after shader warm-up", "startup@1"),
        ("Revisit invoice settlement limits", "billing@2"),
        ("检查首屏的延迟分布", "性能@3"),
        ("优化性能", "性能@3"),
        ("继续上次的项目", ""),
        ("Check startup and invoice settlement together", ""),
        ("Compare billing with startup", ""),
        ("Measure shader alone", ""),
        ("Move the toolbar", ""),
        ("/memory save startup@1 Lazy texture uploads on demand | bench-D", ""),
        ("Measure rendering after shader warm-up", ""),
        ("Revisit uploads of texture assets", "startup@4"),
        ("Fix startup", "startup@4"),
        ("/memory retire startup@4 obsolete", ""),
        ("Fix startup", ""),
        ("Revisit uploads of texture assets", ""),
        ("Improve performance", "性能@3"),
        (
            "/memory save limits Update existing thresholds 10000 20000 用户付款时校验账户名 | bench-E",
            "",
        ),
        ("修改用户名颜色", ""),
        ("Update existing toolbar icons", ""),
        ("Set viewport bounds 10000 20000", ""),
        ("/memory off", ""),
        ("Revisit invoice settlement limits", ""),
    ] {
        run(request, if index % 2 == 0 { "model-a" } else { "model-b" });
        if request.starts_with('/') {
            continue;
        }
        index += 1;
        let writer = fs::read_to_string(root.join("writer"))?;
        let reviewer = fs::read_to_string(root.join("reviewer"))?;
        let context = |s: &str| s.split_once(request).expect("request").1.trim_end().to_owned();
        let (w, r) = (context(&writer), context(&reviewer));
        let hit = if expected.is_empty() {
            w.is_empty() && r.is_empty()
        } else {
            w.contains(expected) && r.contains(expected)
        };
        println!(
            "{index}: {expected:?} {} {} B",
            if hit {
                "ok"
            } else if w.is_empty() {
                "miss"
            } else {
                "wrong"
            },
            w.len() + r.len()
        );
        if !hit {
            errors.push(request);
        }
        if hit {
            for (topic, decision, evidence) in [
                ("startup@1", "Warm shader", "bench-A"),
                ("billing@2", "Decimal invoice", "bench-B"),
                ("性能@3", "抽样统计", "bench-C"),
                ("startup@4", "Lazy texture", "bench-D"),
            ] {
                assert_eq!(w.contains(decision), expected == topic);
                assert_eq!(r.contains(evidence), expected == topic);
                assert!(!w.contains(evidence) && !r.contains(decision));
            }
        }
    }
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}
