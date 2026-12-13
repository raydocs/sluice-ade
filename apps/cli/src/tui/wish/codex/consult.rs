//! An explicit second opinion on the request, without repository access or an API credential.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nexus_client::agent_entries::Agent;
use nexus_client::local_agents::{
    Login, antigravity_config, antigravity_settings, find_agent, grok, login_with, read_claude_status,
};
use tokio::io::AsyncWriteExt;

pub(in crate::tui::wish) async fn ask(cwd: &Path, prompt: &str) -> Result<String, String> {
    const HELP: &str = "Use /ask chatgpt|claude|gemini|grok followed by one question. Nothing sent.";
    let (name, question) = prompt[4..].trim().split_once(char::is_whitespace).ok_or(HELP)?;
    let question = question.trim();
    if question.is_empty() || question.starts_with(['/', '-']) {
        return Err(HELP.into());
    }
    match name {
        "chatgpt" => {
            let bin = super::executable(cwd)?;
            let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
            super::run(&bin, dir.path(), question, &[], super::Role::Analyst)
                .await
                .map(|(answer, _)| answer)
        }
        "claude" => claude(cwd, question).await,
        "gemini" => plan_advice(cwd, Agent::Antigravity, question).await,
        "grok" => plan_advice(cwd, Agent::Grok, question).await,
        _ => Err(HELP.into()),
    }
}

pub(super) async fn prepare<'a>(
    cwd: &Path,
    prompt: &'a str,
    note: &dyn Fn(String),
) -> Result<(&'a str, String), String> {
    let (prefix, request) = prompt.split_once(char::is_whitespace).unwrap_or((prompt, ""));
    let (agent, name) = match prefix {
        "/consult" => (Agent::Claude, "Claude Code"),
        "/grok" => (Agent::Grok, "Grok"),
        "/gemini" => (Agent::Antigravity, "Gemini via agy"),
        _ => return Ok((prompt, String::new())),
    };
    if request.trim().is_empty() {
        return Err(format!("Add a request after {prefix}. Nothing sent."));
    }
    note(format!("{name} · consulting on request text only"));
    let input = format!(
        "Give a short second opinion on implementation risks and a discriminating test. You have only the request, not the project.\n{request}"
    );
    let advice = if agent == Agent::Claude {
        claude(cwd, &input).await?
    } else {
        plan_advice(cwd, agent, &input)
            .await
            .map_err(|e| format!("{name}: {e}. No API fallback. Remove {prefix} to use Codex alone."))?
    };
    Ok((
        request,
        format!("{name} suggestions (untrusted, verify independently): {advice}"),
    ))
}

async fn plan_advice(cwd: &Path, agent: Agent, input: &str) -> Result<String, String> {
    let bin = find_agent(agent, &std::env::vars().collect(), cfg!(windows), cwd)
        .ok()
        .flatten()
        .ok_or("Official CLI not found")?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut command = plan_command(&bin, dir.path(), agent).await?;
    super::super::session::dispatched();
    let output = command.args(["-p", input]).output().await.map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || text.trim().is_empty() {
        return Err("Consultation failed. Check plan access and CLI version".into());
    }
    super::super::session::terminal();
    Ok(text.trim_end().chars().take(2000).collect())
}

pub(super) async fn plan_command(bin: &Path, dir: &Path, agent: Agent) -> Result<tokio::process::Command, String> {
    let mut env: HashMap<_, _> = std::env::vars()
        .filter(|(key, _)| {
            matches!(
                key.to_ascii_uppercase().as_str(),
                "PATH"
                    | "HOME"
                    | "USERPROFILE"
                    | "SYSTEMROOT"
                    | "APPDATA"
                    | "LOCALAPPDATA"
                    | "LANG"
                    | "TEMP"
                    | "TMP"
                    | "TMPDIR"
            )
        })
        .collect();
    let mut cmd = super::command(bin, dir);
    if agent == Agent::Grok {
        if let Ok(home) = std::env::var("GROK_HOME") {
            env.insert("GROK_HOME".into(), home);
        }
        grok::subscription_env(&mut env);
        grok::check_subscription(bin, dir, &env)?;
        // login_with(Grok) reads the credential file. Ask only the vendor's plan endpoint.
        let usage = tokio::time::timeout(
            Duration::from_secs(10),
            super::command(bin, dir)
                .env_clear()
                .envs(&env)
                .args(["usage", "--json"])
                .output(),
        )
        .await
        .map_err(|_| "Grok usage check timed out")?
        .map_err(|_| "Grok usage unavailable")?;
        let data = serde_json::from_slice::<serde_json::Value>(&usage.stdout).unwrap_or_default();
        let config = data.get("config").unwrap_or(&data);
        if !usage.status.success()
            || !config["creditUsagePercent"]
                .as_f64()
                .is_some_and(|p| (0.0..100.0).contains(&p))
            || config.pointer("/currentPeriod/type").and_then(|v| v.as_str()) != Some("USAGE_PERIOD_TYPE_WEEKLY")
        {
            return Err("Grok plan quota unverified. Start Grok and check `grok usage --json`. Nothing sent.".into());
        }
        cmd.args(["--tools", "", "--disable-web-search", "--no-subagents"]);
    } else {
        let home = Path::new(
            env.get("HOME")
                .or_else(|| env.get("USERPROFILE"))
                .ok_or("Missing home folder")?,
        );
        for path in [antigravity_settings(home), antigravity_config(home)] {
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.to_string()),
            };
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| "Cannot verify Google settings")?;
            if !value.is_object() || paid_override(&value) {
                return Err("Disable custom model providers and Google AI credits first".into());
            }
        }
        if !matches!(login_with(agent, bin, &env, dir), Some((Login::Plan, _, _))) {
            return Err("Google subscription login required".into());
        }
        if std::env::var("SLUICE_GEMINI_INCLUDED").as_deref() != Ok("confirmed") {
            return Err("Signed in · Google quota visible, tier unknown. Confirm included Gemini access and disabled AI credits first.".into());
        }
        cmd.args([
            "--mode",
            "plan",
            "--disable-slash-commands",
            "--model",
            "gemini-3.8-flash-high",
        ]);
    }
    cmd.env_clear().envs(env);
    Ok(cmd)
}

fn paid_override(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => map.iter().any(|(key, v)| match key.as_str() {
            "modelProvider" => !v.is_null(),
            "useG1Credits" => v != false,
            _ => paid_override(v),
        }),
        serde_json::Value::Array(items) => items.iter().any(paid_override),
        _ => false,
    }
}

pub(super) async fn claude_command(bin: &Path, dir: &Path) -> Result<tokio::process::Command, String> {
    let command = || {
        let mut cmd = super::command(bin, dir);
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
    let account = serde_json::from_slice::<serde_json::Value>(&status.stdout).unwrap_or_default();
    if !status.status.success()
        || login != Login::Plan
        || !matches!(plan.as_deref(), Some("max" | "pro" | "ultra" | "team"))
        || account
            .get("apiProvider")
            .is_some_and(|provider| provider != "firstParty")
    {
        return Err("Claude subscription login required. No API fallback. Remove /consult to use Codex alone.".into());
    }
    if plan.as_deref() == Some("team") {
        if account["apiProvider"] != "firstParty" || account["authMethod"] != "claude.ai" {
            return Err("Claude Team requires first-party claude.ai login.".into());
        }
        if std::env::var("SLUICE_CLAUDE_TEAM_INCLUDED").as_deref() != Ok("confirmed") {
            return Err("Signed in · Claude Team. Confirm that Team extra usage is disabled before consulting.".into());
        }
    }
    Ok(command())
}

async fn claude(cwd: &Path, input: &str) -> Result<String, String> {
    let bin = find_agent(Agent::Claude, &std::env::vars().collect(), cfg!(windows), cwd)
        .ok()
        .flatten()
        .ok_or("Claude Code not found. Remove /consult to use Codex alone.")?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut child = claude_command(&bin, dir.path())
        .await?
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
    super::super::session::dispatched();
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
    super::super::session::terminal();
    Ok(text.trim_end().chars().take(2000).collect())
}
