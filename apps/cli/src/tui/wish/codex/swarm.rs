//! Explicit parallel requests share a base commit, never a writable checkout.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::File;

mod layer;

fn git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).chars().take(500).collect());
    }
    Ok(output.stdout)
}

fn base(cwd: &Path) -> Result<String, String> {
    if !git(cwd, &["rev-parse", "--show-prefix"])?.trim_ascii().is_empty()
        || !git(cwd, &["status", "--porcelain", "--untracked-files=all"])?.is_empty()
    {
        return Err("Run /swarm from a clean Git project root. Use a single wish for existing edits.".into());
    }
    Ok(String::from_utf8_lossy(&git(cwd, &["rev-parse", "HEAD"])?)
        .trim()
        .to_owned())
}

struct Tree<'a> {
    root: &'a Path,
    path: PathBuf,
    mount: Option<layer::Mount>,
}

impl<'a> Tree<'a> {
    fn checkout(root: &'a Path, path: PathBuf, head: &str) -> Result<Self, String> {
        git(root, &["worktree", "add", "--detach", &path.to_string_lossy(), head])?;
        Ok(Self {
            root,
            path,
            mount: None,
        })
    }
}

impl Drop for Tree<'_> {
    fn drop(&mut self) {
        if self.mount.is_none() {
            let _ = git(
                self.root,
                &["worktree", "remove", "--force", &self.path.to_string_lossy()],
            );
        }
    }
}

fn patch(tree: &Path, head: &str, file: &Path) -> Result<Vec<u8>, String> {
    if git(tree, &["rev-parse", "HEAD"])?.trim_ascii() != head.as_bytes() {
        return Err("Worker changed HEAD. No changes applied.".into());
    }
    git(tree, &["add", "-A"])?;
    let names = git(tree, &["diff", "--cached", "--no-renames", "--name-only", "-z"])?;
    if names.is_empty() {
        return Err("Worker produced no changes. No changes applied.".into());
    }
    git(
        tree,
        &[
            "diff",
            "--cached",
            "--no-renames",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--output",
            &file.to_string_lossy(),
        ],
    )?;
    Ok(names)
}

pub(super) async fn wave(
    bin: &Path,
    cwd: &Path,
    prompt: &str,
    files: &[File],
    note: &dyn Fn(String),
) -> Result<String, String> {
    let layer = prompt.strip_prefix("--layerfs ");
    let prompt = layer.unwrap_or(prompt);
    let tasks: Vec<_> = prompt.split(" || ").map(str::trim).collect();
    if !(2..=3).contains(&tasks.len()) || tasks.contains(&"") {
        return Err("Use /swarm task one || task two with two or three independent changes.".into());
    }
    if [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return Err("Start /swarm outside Git hooks with Git environment overrides unset.".into());
    }
    let head = base(cwd)?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut trees = Vec::new();
    if layer.is_some() {
        match layer::open(cwd, &head, dir.path(), tasks.len(), note) {
            Ok(mounts) => trees = mounts,
            Err(error) => note(format!("LayerFS unavailable: {error}. Falling back to Git worktrees.")),
        }
    }
    if trees.is_empty() {
        for i in 0..tasks.len() {
            trees.push(Tree::checkout(cwd, dir.path().join(i.to_string()), &head)?);
        }
    }
    let results = futures::future::join_all(
        tasks
            .iter()
            .zip(&trees)
            .enumerate()
            .map(|(i, (task, tree))| async move {
                let label = |msg: String| note(format!("Worker {} · {msg}", i + 1));
                super::implement(bin, &tree.path, task, files, &label, String::new(), None).await
            }),
    )
    .await;
    let summary = results
        .iter()
        .enumerate()
        .map(|(i, result)| {
            let text = match result {
                Ok(text) | Err(text) => text,
            };
            format!(
                "Worker {} · {}\n{text}",
                i + 1,
                if result.is_ok() { "verified" } else { "failed" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    if results.iter().any(Result::is_err) {
        return Err(format!("No changes applied.\n{summary}"));
    }
    for tree in &mut trees {
        if let Some(mount) = &mut tree.mount {
            tree.path = mount.checkpoint(note)?;
        }
    }
    let combined = Tree::checkout(cwd, dir.path().join("combined"), &head)?;
    let mut paths = HashSet::new();
    let file = dir.path().join("wave.patch");
    for tree in &trees {
        let names = patch(&tree.path, &head, &file)?;
        for path in names.split(|b| *b == 0).filter(|name| !name.is_empty()) {
            if !paths.insert(path.to_vec()) {
                return Err(format!(
                    "Overlapping edits to {}. Queue separately. No changes applied.",
                    String::from_utf8_lossy(path)
                ));
            }
        }
        git(&combined.path, &["apply", "--index", &file.to_string_lossy()])?;
    }
    for tree in &mut trees {
        if let Some(mount) = &mut tree.mount {
            mount.close()?;
        }
    }
    patch(&combined.path, &head, &file)?;
    note("Independent review · combined changes".into());
    let evidence = match super::review(bin, &combined.path, prompt, files, None).await?.0 {
        Ok(text) => text,
        Err(reason) => {
            super::implement(bin, &combined.path, prompt, files, note, reason, None).await?;
            patch(&combined.path, &head, &file)?;
            let clean = Tree::checkout(cwd, dir.path().join("recheck"), &head)?;
            git(&clean.path, &["apply", "--index", &file.to_string_lossy()])?;
            super::review(bin, &clean.path, prompt, files, None).await?.0?
        }
    };
    if base(cwd)? != head {
        return Err("Project HEAD changed. No changes applied.".into());
    }
    git(cwd, &["apply", &file.to_string_lossy()])?;
    Ok(format!("{summary}\nCombined review · {head}\n{evidence}"))
}
