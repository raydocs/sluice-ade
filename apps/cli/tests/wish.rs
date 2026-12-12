//! The local workflow with a stand-in for the official CLI and a real, failing then passing test.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn wish_requires_chatgpt_and_rechecks_the_repair() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let bin = cwd.join("codex");
    fs::write(cwd.join("check.js"), "require('assert').equal(require('./sum'), 42)").unwrap();
    fs::write(&bin, r##"#!/bin/sh
set -eu
test -z "${OPENAI_API_KEY:-}${SLUICE_API_KEY:-}${NEXUS_API_KEY:-}"
if test "$1" = login; then echo "Logged in using $LOGIN" >&2; exit 0; fi
case "$*" in *'forced_login_method="chatgpt"'*) ;; *) exit 2;; esac
cat > request
case "$*" in
  *workspace-write*)
    echo write >> calls
    if grep -q 'exit 1' request; then echo 'module.exports = 42' > sum.js; else echo 'module.exports = 41' > sum.js; fi
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"Changed sum.js"}}';;
  *read-only*)
    echo review >> calls
    test ! -e review-started || grep -q '42' sum.js
    touch review-started
    status=0
    node --test check.js > test.log 2>&1 || status=$?
    printf '{"type":"item.completed","item":{"type":"command_execution","command":"node --test check.js","exit_code":%s,"aggregated_output":"test.log"}}\n' "$status"
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"PASS"}}';;
  *) exit 3;;
esac
echo '{"type":"turn.completed"}'
"##).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |login| {
        Command::new(env!("CARGO_BIN_EXE_sluice"))
            .current_dir(cwd)
            .env_clear()
            .env("HOME", cwd)
            .env("NEXUS_CODEX_BIN", &bin)
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("LOGIN", login)
            .env("OPENAI_API_KEY", "unused")
            .env("SLUICE_API_KEY", "unused")
            .args(["wish", "Return 42 from sum.js"])
            .output()
            .unwrap()
    };
    let denied = run("an API key");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("No API fallback"));
    assert!(!cwd.join("calls").exists());
    let result = run("ChatGPT");
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(String::from_utf8_lossy(&result.stdout).contains("exit 0 · node --test check.js"));
    assert_eq!(
        fs::read_to_string(cwd.join("calls")).unwrap(),
        "write\nreview\nwrite\nreview\n"
    );
}
