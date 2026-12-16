//! One composer's task. Do not serialize account identity, request text or image bytes.
use super::{File, Path, Value, retainable};
use nexus_client::base::{images::MAX_IMAGE_BYTES, sha256_hex};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

#[derive(Default)]
pub(in crate::tui::wish) struct Task {
    pub(super) account: Option<[u8; 32]>,
    goal: String,
    changes: VecDeque<String>,
    pub(in crate::tui::wish) images: Vec<Value>,
    pub(in crate::tui::wish) reference_wave: u64,
}

#[derive(Clone, PartialEq)]
pub(in crate::tui::wish) struct Vision {
    account: [u8; 32],
    pub(super) model: String,
}

pub(super) async fn probe(bin: &Path, images: bool) -> Result<Vision, String> {
    let (login, catalog) = nexus_workbench::plans::codex_profile(bin.to_owned(), super::plan_env(), images)
        .await
        .map_err(|_| "Cannot confirm the ChatGPT profile. No model request sent.")?;
    let account = &login["account"];
    let user = login["userId"]
        .as_str()
        .or_else(|| account["email"].as_str())
        .filter(|s| !s.is_empty() && account["type"] == "chatgpt")
        .ok_or("Cannot identify the ChatGPT account. Check /plans.")?;
    let account =
        Sha256::digest(serde_json::json!([user, account["workspaceName"], account["planType"]]).to_string()).into();
    let model = if images {
        let selected = std::env::var("SLUICE_WISH_MODEL").ok();
        catalog["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| {
                selected
                    .as_ref()
                    .map_or_else(|| m["isDefault"] == true, |id| m["model"] == *id)
            })
            .filter(|m| {
                m["inputModalities"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == "image"))
            })
            .and_then(|m| m["model"].as_str())
            .ok_or("Cannot confirm image support for this Codex model. No image sent. Check the model and reattach.")?
            .to_owned()
    } else {
        String::new()
    };
    Ok(Vision { account, model })
}

pub(super) async fn check_account(bin: &Path, expected: Option<[u8; 32]>) -> Result<(), String> {
    if let Some(expected) = expected
        && probe(bin, false).await?.account != expected
    {
        return Err("ChatGPT account changed. Stopped before sending task context. Check /status.".into());
    }
    Ok(())
}

impl Task {
    pub(in crate::tui::wish) fn forget_request(&mut self) {
        *self = Self {
            account: self.account,
            ..Self::default()
        };
    }

    pub(super) async fn prepare(
        &mut self,
        bin: &Path,
        request: &str,
        files: &mut [File],
        native: bool,
        note: &dyn Fn(String),
    ) -> Result<String, String> {
        let profile = match probe(bin, !files.is_empty()).await {
            Ok(profile) => profile,
            Err(_) if files.is_empty() && self.account.is_none() => {
                note("Account unknown. No task context retained.".into());
                return Ok(request.to_owned());
            }
            Err(error) => return Err(error),
        };
        if self.account.is_some_and(|account| account != profile.account) {
            return Err("ChatGPT account or workspace changed. Use /new and restate the goal. Nothing sent.".into());
        }
        self.account = Some(profile.account);
        if !files.is_empty() {
            note(format!(
                "{} · {} reference image(s) · /new clears them",
                profile.model,
                files.len()
            ));
            files[0].vision = Some(profile);
        }
        Ok(self.request(request, native))
    }

    fn request(&mut self, request: &str, native: bool) -> String {
        // A new persistent writer cannot inherit temporary requests, even after /persist on.
        let prompt = if native || self.goal.is_empty() {
            request.to_owned()
        } else {
            format!(
                "Same task. Keep applicable constraints. Do not replay prior edits. Earlier goal and refinements (context only): {}\nCurrent request: {request}",
                serde_json::json!([self.goal, self.changes])
            )
        };
        if retainable(request) {
            if self.goal.is_empty() {
                self.goal = request.chars().take(512).collect();
            } else {
                if self.changes.len() == 3 {
                    self.changes.pop_front();
                }
                self.changes.push_back(request.chars().take(256).collect());
            }
        }
        prompt
    }
}

#[test]
fn wish_followups_keep_the_goal_and_recent_constraints_without_replaying_the_transcript() {
    let mut task = Task::default();
    assert_eq!(task.request("调整订单页", false), "调整订单页");
    assert_eq!(task.request("保留字体", true), "保留字体");
    task.request("保留边框", false);
    task.request("按照这个去修改", false);
    let fifth = task.request("再紧一点", false);
    for text in ["调整订单页", "保留字体", "保留边框", "按照这个去修改", "再紧一点"] {
        assert_eq!(fifth.matches(text).count(), 1);
    }
    task.request("secret value", false);
    let next = task.request("换图", false);
    assert!(!next.contains("secret value") && !next.contains("保留字体"));
    assert!(next.contains("调整订单页") && next.contains("再紧一点"));
    assert_eq!(task.request("新请求", true), "新请求");
}

pub(super) fn read(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_IMAGE_BYTES).then_some(bytes)
}

pub(super) fn check(files: &[File]) -> Result<(), String> {
    for file in files {
        if let Some(digest) = &file.digest
            && read(&file.path).is_none_or(|bytes| sha256_hex(&[&bytes]) != *digest)
        {
            return Err("Image lost or changed. Inspect edits and reattach before continuing.".into());
        }
    }
    Ok(())
}

pub(super) fn screenshot(dir: &Path, files: &[File]) -> Option<File> {
    let bytes = read(&dir.join("result.png"))?;
    let digest = sha256_hex(&[&bytes]);
    if files.iter().any(|f| f.digest.as_ref() == Some(&digest)) {
        return None;
    }
    let decoded = super::super::decode_image(&bytes).ok()?;
    let path = dir.join("review.png");
    let mut out = std::fs::File::create_new(&path).ok()?;
    decoded.write_to(&mut out, image::ImageFormat::Png).ok()?;
    drop(out);
    let digest = Some(sha256_hex(&[&read(&path)?]));
    Some(File {
        name: "review.png".into(),
        path,
        digest,
        pdf: false,
        vision: None,
    })
}

pub(super) async fn changes(cwd: &Path) -> String {
    let output = tokio::process::Command::new("git")
        .current_dir(cwd)
        .kill_on_drop(true)
        .args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--stat=96,64,10",
            "HEAD",
            "--",
            ".",
        ])
        .output()
        .await;
    match output {
        Ok(result) if result.status.success() => String::from_utf8_lossy(&result.stdout).chars().take(1024).collect(),
        _ => "No tracked diff available".into(),
    }
}
