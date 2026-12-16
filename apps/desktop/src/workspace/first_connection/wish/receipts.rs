use super::*;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Receipts {
    pub index: Value,
    pub page: Value,
}

impl Wish {
    pub(super) fn toggle_diff(&mut self, cx: &mut Context<Self>) {
        if self.diff.take().is_none() {
            let path = self.path.clone();
            let read = cx.background_executor().spawn(async move {
                match nexus_workbench::git::patch_since(&path, "HEAD", 8192) {
                    Ok((patch, truncated)) => {
                        let note = if truncated { " · Truncated" } else { "" };
                        format!("Tracked changes since HEAD · Includes other edits{note}\n{patch}")
                    }
                    Err(_) => "Diff unavailable. Check Git access and the current commit.".into(),
                }
            });
            let task = cx.spawn(async move |this, cx| {
                let text = read.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some((diff, _)) = &mut this.diff {
                        *diff = text;
                        cx.notify();
                    }
                });
            });
            self.diff = Some(("Reading local changes…".into(), task));
        }
        cx.notify();
    }

    pub(super) fn recovery_controls(&self, state: &Value, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let waiting = state["waiting"].as_u64();
        let wave = self.finished;
        let button = |action: &'static str, label: &'static str| {
            let version = state["version"].as_str().map(str::to_owned);
            div()
                .id(action)
                .cursor_pointer()
                .rounded_full()
                .px_4()
                .py_2()
                .bg(p.raised)
                .hover(move |s| s.bg(p.hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(task) = &this.task else { return };
                    let request = if action == "verify" {
                        let expected = this.expected.read(cx).value().to_string();
                        if expected.trim().is_empty() || expected.len() > 32_768 {
                            this.status = "Enter the expected result for review (up to 32 KiB). Nothing sent.".into();
                            cx.notify();
                            return;
                        }
                        Input::Verify(task.clone(), wave, waiting, expected)
                    } else {
                        Input::Recover(task.clone(), wave, action, waiting, version.clone())
                    };
                    if this.input.try_send(request).is_err() {
                        this.status = "Cannot reach Wish. Close and reopen to check the queue.".into();
                        cx.notify();
                    }
                }))
        };
        v_flex()
            .gap_3()
            .when(state["interrupted"] == true, |body| {
                body.child(
                    state["checks"]
                        .as_str()
                        .unwrap_or("Independent checks unknown")
                        .to_owned(),
                )
            })
            .when(state["review"] == true, |body| {
                body.child(gpui_kit::component::input::Input::new(&self.expected))
                    .child(button("verify", "Continue review only"))
            })
            .when(state["incomplete"] == true, |body| {
                body.child("Cannot verify files. Check Git access and the 256 MiB limit for untracked files.")
            })
            .when_some(state["version"].as_str(), |body, version| {
                body.child(format!(
                    "Workspace changed. Inspect git status and git diff before accepting {version}."
                ))
            })
            .when_some(waiting, |body, n| {
                body.child(format!("{} waiting · Next #{n}", state["count"])).child(
                    state["text"]
                        .as_str()
                        .unwrap_or("Text or attachments not saved. Remove this item and re-enter it.")
                        .to_owned(),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .when(state["interrupted"] == true, |row| {
                        row.child(button(
                            "acknowledge",
                            if state["review"] == true {
                                "Skip review · unverified"
                            } else {
                                "Acknowledge without retry"
                            },
                        ))
                    })
                    .when(state["version"].is_string(), |row| {
                        row.child(button("accept", "Accept inspected edits"))
                    })
                    .when(state["incomplete"] == true, |row| {
                        row.child(button("recheck", "Check again"))
                    })
                    .when(
                        state["incomplete"] != true
                            && state["version"].is_null()
                            && state["interrupted"] == false
                            && state["text"].is_string(),
                        |row| row.child(button("resume", "Continue next wish")),
                    )
                    .when(waiting.is_some(), |row| row.child(button("remove", "Remove next wish"))),
            )
            .into_any_element()
    }

    pub(super) fn command_receipts(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut body = v_flex().gap_2();
        let Some(items) = self.receipts.index.as_array().filter(|v| !v.is_empty()) else {
            return body.into_any_element();
        };
        body = body.child(
            div()
                .text_color(p.muted)
                .child("Local output · May contain sensitive information"),
        );
        for item in items {
            let Some(id) = item["id"].as_u64() else { continue };
            let pages = item["pages"].as_u64().unwrap_or(1);
            let page = &self.receipts.page;
            let current = page["page"].as_u64().unwrap_or(1);
            let wave = self.finished;
            let link = |key: &'static str, label: String, target: u64| {
                div()
                    .id((key, id as usize))
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .hover(move |s| s.bg(p.hover))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(task) = &this.task
                            && this
                                .input
                                .try_send(Input::Evidence(task.clone(), wave, id, target))
                                .is_err()
                        {
                            this.status = "Cannot load local output.".into();
                            cx.notify();
                        }
                    }))
            };
            body = body.child(
                h_flex()
                    .gap_2()
                    .child(link(
                        "receipt",
                        item["label"].as_str().unwrap_or_default().to_owned(),
                        1,
                    ))
                    .when(pages > 1, |row| row.child(link("tail", "Last page".into(), pages)))
                    .when(page["id"] == id && current > 1, |row| {
                        row.child(link("previous", "Previous".into(), current - 1))
                    })
                    .when(page["id"] == id && current < pages, |row| {
                        row.child(link("next", "Next".into(), current + 1))
                    }),
            );
            if page["id"] == id {
                body = body.child(
                    div()
                        .bg(p.raised)
                        .p_2()
                        .child(page["text"].as_str().unwrap_or_default().to_owned()),
                );
            }
        }
        body.into_any_element()
    }
}
