//! Host mounts are for trusted projects only. Each wave owns a fresh SQLite store.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::Value;

use super::{Tree, git};

fn call(root: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new("layerfs")
        .env("LAYERFS_ROOT", root)
        .env("LAYERFS_CALLER", format!("sluice_{}", std::process::id()))
        .args(args)
        .arg("--json")
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let error = if out.stderr.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        };
        return Err(String::from_utf8_lossy(error).chars().take(400).collect());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

pub(super) struct Mount {
    root: PathBuf,
    name: String,
    commit: String,
    mounted: bool,
}

impl Mount {
    fn mount(&mut self) -> Result<PathBuf, String> {
        let result = call(
            &self.root,
            &["workspace", "mount", "wish/app", &self.name, "--host", "--detail"],
        )?;
        self.mounted = true;
        if result["commit"] != self.commit {
            return Err("LayerFS branch moved".into());
        }
        Ok(PathBuf::from(result["path"].as_str().ok_or("Missing LayerFS path")?))
    }

    pub(super) fn checkpoint(&mut self, note: &dyn Fn(String)) -> Result<PathBuf, String> {
        let result = call(
            &self.root,
            &[
                "workspace",
                "commit",
                &format!("host:{}", self.name),
                "--expected",
                &self.commit,
                "-m",
                "Verified Wish worker",
            ],
        )?;
        self.commit = result["commit"].as_str().ok_or("Missing LayerFS commit")?.to_owned();
        self.close()?;
        let path = self.mount()?;
        note(format!("LayerFS {} · remounted {}", self.name, self.commit));
        Ok(path)
    }

    pub(super) fn close(&mut self) -> Result<(), String> {
        if self.mounted {
            call(
                &self.root,
                &["workspace", "unmount", &format!("host:{}", self.name), "--discard"],
            )?;
            self.mounted = false;
        }
        Ok(())
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!(
                "Check LayerFS host:{} under {}: {error}",
                self.name,
                self.root.display()
            );
        }
    }
}

pub(super) fn open<'a>(
    cwd: &'a Path,
    head: &str,
    tmp: &Path,
    count: usize,
    note: &dyn Fn(String),
) -> Result<Vec<Tree<'a>>, String> {
    let parent = std::env::var_os("SLUICE_LAYERFS_ROOT")
        .ok_or("Set SLUICE_LAYERFS_ROOT to a private directory outside the project")?;
    let parent = std::fs::canonicalize(parent).map_err(|e| e.to_string())?;
    if parent.starts_with(cwd.canonicalize().map_err(|e| e.to_string())?) {
        return Err("Keep LayerFS stores outside the project".into());
    }
    let home = tempfile::Builder::new()
        .prefix("wish-")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    let version = call(home.path(), &["--version"])?;
    if version["commit"] != "1a8d46c24de70d217fa95e510c85beb2575ecfc6" || version["dirty"] != false {
        return Err("Install the pinned LayerFS 2.0.0 build".into());
    }
    let start = Instant::now();
    let source = tmp.join("source");
    git(
        cwd,
        &[
            "clone",
            "--no-local",
            "--depth=1",
            "--no-tags",
            "--",
            ".",
            &source.to_string_lossy(),
        ],
    )?;
    if super::base(&source)? != head || !source.join(".git").is_dir() {
        return Err("Snapshot differs from project HEAD".into());
    }
    git(&source, &["remote", "remove", "origin"])?;
    let root = home.keep();
    note(format!("LayerFS 2.0.0 · {}", root.display()));
    call(&root, &["home", "init"])?;
    call(&root, &["store", "create", "wish"])?;
    let init = call(&root, &["project", "init", "wish/app", &source.to_string_lossy()])?;
    let commit = init["commit"].as_str().ok_or("Missing import commit")?;
    note(format!("LayerFS snapshot · {} ms", start.elapsed().as_millis()));
    let mut trees = Vec::new();
    for i in 1..=count {
        let start = Instant::now();
        let name = format!("worker{i}");
        call(&root, &["branch", "fork", "wish/app", &name, "main"])?;
        let mut mount = Mount {
            root: root.clone(),
            name,
            commit: commit.into(),
            mounted: false,
        };
        let path = mount.mount()?;
        if super::base(&path)? != head {
            return Err("Unexpected LayerFS snapshot".into());
        }
        note(format!(
            "LayerFS worker {i} · {} ms to verified checkout",
            start.elapsed().as_millis()
        ));
        trees.push(Tree {
            root: cwd,
            path,
            mount: Some(mount),
        });
    }
    Ok(trees)
}
