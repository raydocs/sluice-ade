use nexus_workbench::process;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

fn executable(project: &Path, dirs: &[PathBuf]) -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "sluice.exe" } else { "sluice" };
    let project = project
        .canonicalize()
        .map_err(|_| "Project unavailable. Reopen the project folder.")?;
    let mut denied = None;
    for dir in dirs.iter().filter(|dir| dir.is_absolute()) {
        let Ok(path) = dir.join(name).canonicalize() else {
            continue;
        };
        if path.starts_with(&project) || !path.is_file() {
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
    Err(match denied {
        Some(path) => format!("Cannot execute {}. Restore execute permission for the trusted CLI, then reconnect.", path.display()),
        None => "Missing sluice CLI. Codex alone cannot start Wish. From the matching Sluice ADE source checkout, run:\ncargo install --locked --path apps/cli --root ~/.local --bin sluice\nThen reconnect. Your draft stays here.".into(),
    })
}

pub(super) fn start(project: &Path) -> Result<Child, String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut dirs: Vec<_> = std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .filter(|p| p.is_absolute())
        .collect();
    dirs.extend(process::usual_dirs(home.as_deref()));
    if let Some(home) = home {
        dirs.push(home.join(".cargo/bin"));
    }
    let exe = executable(project, &dirs)?;
    let path = std::env::join_paths(&dirs).map_err(|_| "Invalid PATH. Check the CLI install folder.")?;
    process::command(&exe)
        .env("PATH", path)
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
    let project = home.join("project");
    let local = home.join(".local/bin");
    std::fs::create_dir(&project)?;
    std::fs::create_dir_all(&local)?;
    process::write_fake_script(&project.join("sluice"), "#!/bin/sh\nexit 1");
    symlink(project.join("sluice"), home.join("sluice"))?;
    let mut dirs = vec![PathBuf::from("."), project.clone(), home.to_owned()];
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
