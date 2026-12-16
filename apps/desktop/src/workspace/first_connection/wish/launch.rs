use nexus_client::{
    agent_entries::Agent,
    local_agents::{bin_variable, find_agent},
};
use nexus_workbench::process;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

fn trusted_dirs(project: &Path, dirs: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    dirs.filter(|dir| dir.is_absolute())
        .filter_map(|dir| dir.canonicalize().ok())
        .filter(|dir| dir.is_dir() && !dir.starts_with(project))
        .collect()
}

fn executable(project: &Path, dirs: &[PathBuf], program: &str) -> Result<PathBuf, String> {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    #[cfg(unix)]
    let mut denied: Option<PathBuf> = None;
    for dir in dirs.iter().filter(|dir| dir.is_absolute()) {
        let Ok(path) = dir.join(&name).canonicalize() else {
            continue;
        };
        if path.starts_with(project) || !path.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
                denied.get_or_insert(path);
                continue;
            }
        }
        return Ok(path);
    }
    #[cfg(unix)]
    if let Some(path) = denied {
        return Err(format!(
            "Cannot execute {}. Restore execute permission for the trusted program, then reconnect.",
            path.display()
        ));
    }
    if program == "sluice" {
        return Err("Missing sluice CLI. Codex alone cannot start Wish. From the matching Sluice ADE source checkout, run:\ncargo install --locked --path apps/cli --root ~/.local --bin sluice\nThen reconnect. Your draft stays here.".into());
    }
    Err(format!("Missing {name}"))
}

#[cfg(any(windows, test))]
fn normalize_windows(env: &mut HashMap<String, String>) {
    for key in ["PATH".to_owned(), bin_variable(Agent::Codex)] {
        let mut alias = None;
        env.retain(|name, value| {
            if name != &key && name.eq_ignore_ascii_case(&key) {
                alias = Some(value.clone());
                return false;
            }
            true
        });
        if let Some(value) = alias {
            env.entry(key).or_insert(value);
        }
    }
}

fn trusted_command(project: &Path, program: &str, mut env: HashMap<String, String>) -> Result<Command, String> {
    let root = project
        .canonicalize()
        .map_err(|_| "Project unavailable. Reopen the project folder.")?;
    #[cfg(windows)]
    normalize_windows(&mut env);
    let cargo = env.get("HOME").map(|home| Path::new(home).join(".cargo/bin"));
    let dirs = trusted_dirs(&root, std::env::split_paths(&env["PATH"]).chain(cargo));
    let exe = executable(&root, &dirs, program)?;
    let path = std::env::join_paths(&dirs).map_err(|_| "Invalid PATH. Check the CLI install folder.")?;
    env.insert("PATH".into(), path.to_string_lossy().into_owned());
    if program == "sluice"
        && let Ok(Some(codex)) = find_agent(Agent::Codex, &env, cfg!(windows), project)
    {
        if !codex.is_absolute() || !codex.canonicalize().is_ok_and(|path| !path.starts_with(&root)) {
            return Err("Install Codex outside this project and reconnect.".into());
        }
        env.insert(bin_variable(Agent::Codex), codex.to_string_lossy().into_owned());
    }
    let mut command = process::command(&exe);
    command.env_clear().envs(env);
    Ok(command)
}

pub(super) fn git(project: &Path) -> Result<Command, String> {
    let mut git = trusted_command(project, "git", crate::code_run::agent_env())?;
    git.arg("-C").arg(project);
    Ok(git)
}

pub(super) fn start(project: &Path) -> Result<Child, String> {
    let mut command = trusted_command(project, "sluice", crate::code_run::agent_env())?;
    command
        .current_dir(project)
        .args(["wish", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            format!(
                "Cannot start {}: {error}. Check project access and reinstall the matching CLI.",
                command.get_program().to_string_lossy()
            )
        })
}

#[test]
fn windows_environment_has_one_path_and_one_codex_override() {
    let key = bin_variable(Agent::Codex);
    let mut env = HashMap::from([
        ("Path".into(), ".".into()),
        ("PATH".into(), "trusted".into()),
        (key.to_ascii_lowercase(), "custom.exe".into()),
    ]);
    normalize_windows(&mut env);
    assert_eq!(env.len(), 2);
    assert_eq!(env["PATH"], "trusted");
    assert_eq!(env[&key], "custom.exe");
}

#[cfg(all(unix, test))]
#[test]
fn finder_path_ignores_checkout_and_skips_non_executables() -> std::io::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let project = home.canonicalize()?.join("project");
    let local = home.join(".local/bin");
    std::fs::create_dir(&project)?;
    std::fs::create_dir_all(&local)?;
    process::write_fake_script(&project.join("sluice"), "#!/bin/sh\nexit 1");
    symlink(project.join("sluice"), home.join("sluice"))?;
    symlink(&project, home.join("tools"))?;
    let mut dirs = trusted_dirs(
        &project,
        [PathBuf::from("."), project.clone(), home.join("tools"), home.to_owned()].into_iter(),
    );
    assert_eq!(dirs, [home.canonicalize()?]);
    assert!(executable(&project, &dirs, "sluice").unwrap_err().contains("Missing"));
    process::write_fake_script(&project.join("git"), "#!/bin/sh\nexit 1");
    symlink(project.join("git"), home.join("git"))?;
    process::write_fake_script(&local.join("git"), "#!/bin/sh\nprintf %s \"$PATH\"");
    let path = std::env::join_paths([
        PathBuf::from("."),
        project.clone(),
        home.join("tools"),
        home.to_owned(),
        local.clone(),
    ])
    .expect("test path");
    let env = HashMap::from([("PATH".into(), path.to_string_lossy().into_owned())]);
    let output = trusted_command(&project, "git", env).expect("trusted git").output()?;
    assert!(output.status.success());
    assert_eq!(
        std::env::split_paths(&String::from_utf8(output.stdout).expect("path")).collect::<Vec<_>>(),
        [home.canonicalize()?, local.canonicalize()?]
    );
    let blocked = home.join("locked");
    std::fs::create_dir(&blocked)?;
    std::fs::write(blocked.join("sluice"), "no")?;
    dirs.push(blocked);
    assert!(
        executable(&project, &dirs, "sluice")
            .unwrap_err()
            .contains("permission")
    );
    let bin = local.join("sluice");
    process::write_fake_script(&bin, "#!/bin/sh\nexit 0");
    dirs.extend(process::usual_dirs(Some(home)));
    assert_eq!(
        executable(&project, &dirs, "sluice").expect("local CLI"),
        bin.canonicalize()?
    );
    Ok(())
}
