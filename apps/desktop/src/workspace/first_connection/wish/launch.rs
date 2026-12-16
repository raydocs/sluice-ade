use nexus_workbench::process;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

fn trusted_dirs(project: &Path, dirs: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    dirs.filter(|dir| dir.is_absolute())
        .filter_map(|dir| dir.canonicalize().ok())
        .filter(|dir| dir.is_dir() && !dir.starts_with(project))
        .collect()
}

fn executable(project: &Path, dirs: &[PathBuf]) -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "sluice.exe" } else { "sluice" };
    #[cfg(unix)]
    let mut denied: Option<PathBuf> = None;
    for dir in dirs.iter().filter(|dir| dir.is_absolute()) {
        let Ok(path) = dir.join(name).canonicalize() else {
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
            "Cannot execute {}. Restore execute permission for the trusted CLI, then reconnect.",
            path.display()
        ));
    }
    Err("Missing sluice CLI. Codex alone cannot start Wish. From the matching Sluice ADE source checkout, run:\ncargo install --locked --path apps/cli --root ~/.local --bin sluice\nThen reconnect. Your draft stays here.".into())
}

pub(super) fn start(project: &Path) -> Result<Child, String> {
    use nexus_client::{agent_entries::Agent, local_agents::find_agent};
    let root = project
        .canonicalize()
        .map_err(|_| "Project unavailable. Reopen the project folder.")?;
    let mut env = crate::code_run::agent_env();
    let cargo = env.get("HOME").map(|home| Path::new(home).join(".cargo/bin"));
    let dirs = trusted_dirs(&root, std::env::split_paths(&env["PATH"]).chain(cargo));
    let exe = executable(&root, &dirs)?;
    let path = std::env::join_paths(&dirs).map_err(|_| "Invalid PATH. Check the CLI install folder.")?;
    env.insert("PATH".into(), path.to_string_lossy().into_owned());
    if let Ok(Some(codex)) = find_agent(Agent::Codex, &env, cfg!(windows), project) {
        if !codex.is_absolute() || !codex.canonicalize().is_ok_and(|path| !path.starts_with(&root)) {
            return Err("Install Codex outside this project and reconnect.".into());
        }
        env.insert(
            nexus_client::local_agents::bin_variable(Agent::Codex),
            codex.to_string_lossy().into_owned(),
        );
    }
    process::command(&exe)
        .env_clear()
        .envs(env)
        .current_dir(project)
        .args(["wish", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            format!(
                "Cannot start {}: {error}. Check project access and reinstall the matching CLI.",
                exe.display()
            )
        })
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
    assert!(executable(&project, &dirs).unwrap_err().contains("Missing"));
    let blocked = home.join("locked");
    std::fs::create_dir(&blocked)?;
    std::fs::write(blocked.join("sluice"), "no")?;
    dirs.push(blocked);
    assert!(executable(&project, &dirs).unwrap_err().contains("permission"));
    let bin = local.join("sluice");
    process::write_fake_script(&bin, "#!/bin/sh\nexit 0");
    dirs.extend(process::usual_dirs(Some(home)));
    assert_eq!(executable(&project, &dirs).unwrap(), bin.canonicalize()?);
    Ok(())
}
