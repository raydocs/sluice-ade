//! An explicit second opinion on the request, without repository access or an API credential.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nexus_client::agent_entries::Agent;
use nexus_client::local_agents::{Login, find_agent, read_claude_status};
use tokio::io::AsyncWriteExt;

pub(super) async fn advice(cwd: &Path, request: &str) -> Result<String, String> {
    let bin = find_agent(Agent::Claude, &std::env::vars().collect(), cfg!(windows), cwd)
        .ok()
        .flatten()
        .ok_or("Claude Code not found. Remove /consult to use Codex alone.")?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let command = || {
        let mut cmd = super::command(&bin, dir.path());
        cmd.arg("--safe-mode");
        cmd
    };
    let status = tokio::time::timeout(
        Duration::from_secs(15),
        command().args(["auth", "status", "--json"]).output(),
    )
    .await
    .map_err(|_| "Claude login check timed out")?
    .map_err(|e| e.to_string())?;
    let (login, plan) = read_claude_status(&String::from_utf8_lossy(&status.stdout));
    if !status.status.success() || login != Login::Plan || !matches!(plan.as_deref(), Some("max" | "pro" | "ultra")) {
        return Err("Claude subscription login required. No API fallback. Remove /consult to use Codex alone.".into());
    }
    let mut child = command()
        .args([
            "-p",
            "--tools",
            "",
            "--disallowedTools",
            "mcp__*",
            "--max-turns",
            "1",
            "--no-session-persistence",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let input = format!(
        "Give a short second opinion on implementation risks and a discriminating test. You have only the request, not the project.\n{request}"
    );
    child
        .stdin
        .take()
        .ok_or("Missing Claude input")?
        .write_all(input.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || text.trim().is_empty() {
        return Err("Claude consultation failed. Check plan access and CLI version. No API fallback.".into());
    }
    Ok(text.chars().take(2000).collect())
}
