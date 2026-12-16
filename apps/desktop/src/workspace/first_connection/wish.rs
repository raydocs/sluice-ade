//! Desktop owns a draft and the latest receipt. The CLI owns the project lock and queue.
mod launch;
mod pipe;
mod receipts;

use crate::{
    attachments,
    palette::{Palette, ThemeChoice},
    tokens,
};
use futures::StreamExt;
use gpui_kit::component::{
    h_flex,
    input::{InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use nexus_desktop_composer::{ComposerEvent, ComposerFrame};
use pipe::{Event, Input};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc::SyncSender},
};

struct Comparison {
    reference: (u64, Arc<Image>),
    wave: u64,
    render: Arc<Image>,
}

pub(in crate::workspace) struct Wish {
    project: String,
    path: PathBuf,
    _connection: Task<()>,
    frame: ComposerFrame,
    expected: Entity<InputState>,
    _subscription: Subscription,
    input: SyncSender<Input>,
    task: Option<String>,
    active: Option<u64>,
    finished: u64,
    latest: u64,
    pending: Option<(String, Option<attachments::Attachment>)>,
    other_draft: Option<(String, Option<attachments::Attachment>)>,
    draft: Option<attachments::Attachment>,
    paste_id: u64,
    paste_note: Option<&'static str>,
    reference: Option<(u64, Arc<Image>)>,
    comparison: Option<Comparison>,
    prompt: String,
    status: String,
    summary: String,
    diff: Option<(String, Task<()>)>,
    details: String,
    expanded: bool,
    recovery: Option<serde_json::Value>,
    save_next: bool,
    failed: bool,
    receipts: receipts::Receipts,
}

impl EventEmitter<()> for Wish {}

#[cfg(test)]
use core::prelude::v1::test;

#[cfg(test)]
#[gpui_kit::test]
fn disconnect_keeps_unconfirmed_screenshot_and_newer_draft(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|window, cx| Wish::new(PathBuf::new(), window, cx));
    view.update_in(cx, |view, window, cx| {
        let image = attachments::Attachment {
            id: 1,
            name: "reference.png".into(),
            bytes: Arc::new(vec![9, 4]),
            media_type: Some("image/png"),
            thumbnail: None,
            artifact: None,
        };
        view.pending = Some(("First".into(), Some(image)));
        view.frame
            .text
            .update(cx, |state, cx| state.set_value("Next", window, cx));
        view.disconnect("Lost connection".into(), window, cx);
        assert_eq!(view.frame.text.read(cx).value().as_ref(), "Next");
        view.swap_drafts(window, cx);
        assert_eq!(view.frame.text.read(cx).value().as_ref(), "First");
        assert_eq!(view.draft.as_ref().unwrap().bytes.as_slice(), [9, 4]);
        view.swap_drafts(window, cx);
        assert_eq!(view.frame.text.read(cx).value().as_ref(), "Next");
        assert!(view.draft.is_none());
    });
}

impl Wish {
    pub(super) fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Describe a change or paste a screenshot")
                .submit_on_enter(true)
                .auto_grow(2, 6)
        });
        let search = cx.new(|cx| InputState::new(window, cx));
        let frame = ComposerFrame::new(&cx.entity(), Self::composer, text, search, window, cx);
        let subscription = cx.subscribe_in(&frame.model, window, |this, _, event, window, cx| {
            if matches!(event, ComposerEvent::Send { .. }) {
                this.send(window, cx);
            }
        });
        let project = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (input, connection) = Self::connect(path.clone(), window, cx);
        Self {
            frame,
            expected: cx.new(|cx| InputState::new(window, cx).placeholder("Expected result for the reviewer")),
            _subscription: subscription,
            project,
            path,
            _connection: connection,
            input,
            task: None,
            active: None,
            finished: 0,
            latest: 0,
            pending: None,
            other_draft: None,
            draft: None,
            paste_id: 0,
            paste_note: None,
            reference: None,
            comparison: None,
            prompt: String::new(),
            status: "Connecting…".into(),
            summary: String::new(),
            diff: None,
            details: String::new(),
            expanded: false,
            recovery: None,
            save_next: false,
            failed: false,
            receipts: Default::default(),
        }
    }

    pub(super) fn focus(&self, cx: &App) -> FocusHandle {
        self.frame.text.focus_handle(cx)
    }

    fn connect(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> (SyncSender<Input>, Task<()>) {
        let (input, mut stream) = pipe::open(path);
        let connection = cx.spawn_in(window, async move |this, cx| {
            while let Some(message) = stream.next().await {
                if this
                    .update_in(cx, |view, window, cx| {
                        match message {
                            Ok(event) => view.event(event, window, cx),
                            Err(error) if view.task.is_some() || view.status == "Connecting…" => {
                                view.disconnect(error, window, cx)
                            }
                            _ => {}
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        (input, connection)
    }

    fn restore_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending.take() {
            self.other_draft = Some(pending);
            if self.frame.text.read(cx).value().is_empty() && self.draft.is_none() && self.paste_note.is_none() {
                self.swap_drafts(window, cx);
            }
        }
    }

    fn swap_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, image)) = self.other_draft.take() else {
            return;
        };
        let current = self.frame.text.read(cx).value().to_string();
        if !current.is_empty() || self.draft.is_some() {
            self.other_draft = Some((current, self.draft.take()));
        }
        self.frame
            .text
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.draft = image;
        cx.notify();
    }

    fn disconnect(&mut self, reason: String, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_pending(window, cx);
        self.task = None;
        self.diff = None;
        self.active = None;
        self.save_next = false;
        self.failed = false;
        self.reference = None;
        self.details.clear();
        self.expanded = false;
        self.recovery = None;
        self.receipts = Default::default();
        self.comparison = None;
        self.summary.clear();
        self.status = reason;
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = &self.task else { return };
        let text = self.frame.text.read(cx).value().to_string();
        if self.recovery.is_some()
            || self.other_draft.is_some()
            || self.pending.is_some()
            || self.paste_note.is_some()
            || text.trim().is_empty()
        {
            return;
        }
        if self
            .input
            .try_send(Input::Send(
                task.clone(),
                text.clone(),
                self.draft.as_ref().map(|a| a.bytes.clone()),
                std::mem::take(&mut self.save_next),
                self.failed.then_some(self.finished),
            ))
            .is_err()
        {
            self.disconnect(
                "Wish disconnected. Check the project before retrying.".into(),
                window,
                cx,
            );
        } else {
            self.pending = Some((text, self.draft.take()));
            self.frame.text.update(cx, |state, cx| state.set_value("", window, cx));
            window.focus(&self.focus(cx), cx);
        }
        cx.notify();
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let Event {
            task,
            wave,
            kind,
            data,
            render,
        } = event;
        let message = || data.as_str().unwrap_or_default().to_string();
        if matches!(kind.as_str(), "ready" | "paused" | "accepted" | "resumed" | "started") {
            self.diff = None;
        }
        if kind == "blocked" && (self.task.is_none() || self.task.as_ref() == Some(&task) && wave > self.finished) {
            self.disconnect(message(), window, cx);
            return;
        }
        if matches!(kind.as_str(), "ready" | "paused")
            && self.active.is_none()
            && (self.task.is_none() || self.task.as_ref() == Some(&task) && self.finished == wave)
        {
            window.focus(&self.focus(cx), cx);
            self.task = Some(task);
            self.finished = wave;
            self.latest = wave;
            self.recovery = None;
            self.summary.clear();
            if kind == "paused" {
                self.summary = data["changes"].as_str().unwrap_or_default().into();
                self.reference = None;
                self.prompt = format!("Paused · Wave {wave}");
                self.status = if data["review"] == true {
                    "Writer finished. Review only checks local changes. It does not send your draft or images."
                } else if data["interrupted"] == true {
                    "Write outcome unknown. Check running processes and edits before acknowledging. Nothing was resent."
                } else {
                    "Only the next waiting wish will run, with your ChatGPT login."
                }
                .into();
                self.recovery = Some(data);
                return;
            }
            self.prompt.clear();
            self.status = if data["expired"] == true && self.draft.is_some() {
                "Previous reference expired. Send your draft with the new reference when ready."
            } else if data["expired"] == true {
                "Reference expired. Paste it again with your goal, or send /new."
            } else {
                "Ready · Enter sends a wish. Send another while it runs to queue it."
            }
            .into();
            return;
        }
        if self.task.as_ref() != Some(&task) {
            return;
        }
        match kind.as_str() {
            "resumed" if self.recovery.is_some() && wave == self.finished + 1 => {
                self.failed = false;
                if data["remaining"] != true {
                    self.recovery = None;
                }
                self.latest = wave;
                self.active = Some(wave);
                self.prompt = data["text"].as_str().unwrap_or_default().to_owned();
                self.status = format!("Wave {wave} · Working…");
                self.summary.clear();
                self.details.clear();
                self.receipts = Default::default();
                self.expanded = false;
            }
            "evidence" if wave == self.finished && self.active.is_none() => self.receipts.page = data,
            "rejected" => {
                self.restore_pending(window, cx);
                if self.recovery.is_none() {
                    self.status = message();
                }
            }
            "accepted" if wave == self.latest + 1 => {
                self.expected.update(cx, |state, cx| state.set_value("", window, cx));
                let Some((text, image)) = self.pending.take() else {
                    return;
                };
                self.latest = wave;
                self.failed = false;
                if text.trim() == "/new" {
                    self.comparison = None;
                }
                self.prompt = text;
                self.summary.clear();
                self.details.clear();
                self.expanded = false;
                self.receipts = Default::default();
                if let Some(image) = image {
                    self.reference = attachments::full_size(&image).map(|full| (wave, full.image));
                }
                if data["reference"].is_null() {
                    self.reference = None;
                }
                if data["queued"] == true {
                    self.status = format!(
                        "Wave {wave} queued · Wave {} is still running",
                        self.active.unwrap_or_default()
                    );
                } else {
                    self.active = Some(wave);
                    self.status = format!("Wave {wave} · Working…");
                }
            }
            "started" if wave == self.finished + 1 && wave <= self.latest && self.active.is_none() => {
                self.active = Some(wave);
                self.status = if wave == self.latest {
                    format!("Wave {wave} · Working…")
                } else {
                    format!("Wave {wave} running · Wave {} queued", self.latest)
                };
            }
            "progress" if self.active == Some(wave) && wave == self.latest => {
                self.status = message();
                if self.details.len() < 8192 {
                    self.details.push_str(&self.status);
                    self.details.push('\n');
                }
            }
            "complete" if self.active == Some(wave) => {
                self.active = None;
                self.save_next = false;
                self.finished = wave;
                if let (Some(reference), Some(image)) = (&self.reference, &render)
                    && data["reference"] == reference.0
                {
                    self.comparison = Some(Comparison {
                        reference: reference.clone(),
                        wave,
                        render: image.clone(),
                    });
                }
                if wave != self.latest {
                    return;
                }
                if data["reference"].as_u64() != self.reference.as_ref().map(|r| r.0) {
                    self.disconnect(
                        "Reference mismatch. Inspect the project before continuing.".into(),
                        window,
                        cx,
                    );
                    return;
                }
                self.status = if data["review_only"].is_object() {
                    let state = &data["review_only"];
                    self.recovery = (state["count"] != 0).then(|| state.clone());
                    format!("Wave {wave} · Independent checks passed · No rewrite")
                } else if self.reference.is_some() && render.is_none() {
                    format!("Wave {wave} · Visual result unverified")
                } else if data["review"].as_str().is_some_and(|text| !text.is_empty()) {
                    format!("Wave {wave} · Independent checks passed")
                } else {
                    format!("Wave {wave} · Complete")
                };
                self.details.push_str(data["review"].as_str().unwrap_or_default());
                self.receipts.index = data["receipts"].clone();
                self.summary = format!(
                    "{}\n{}",
                    data["changes"].as_str().unwrap_or_default(),
                    data["summary"].as_str().unwrap_or_default()
                );
            }
            "failed" if self.active == Some(wave) => {
                self.active = None;
                self.save_next = false;
                self.latest = wave;
                self.finished = wave;
                self.failed = true;
                self.receipts.index = data["receipts"].clone();
                self.prompt = format!("Wave {wave} stopped");
                self.summary = data["changes"].as_str().unwrap_or_default().into();
                self.reference = None;
                let state = &data["recovery"];
                self.recovery = (state["interrupted"] == true || state["count"] != 0).then(|| state.clone());
                let reason = data["reason"].as_str().unwrap_or("Execution failed.");
                self.details.push_str(reason);
                self.status = if state["review"] == true {
                    "Writer finished. Review unverified. Retry review without rewriting or sending your draft.".into()
                } else if state["interrupted"] == true {
                    "Write outcome unknown. Check processes and edits before acknowledging. Nothing was resent.".into()
                } else if state["expired"] == true {
                    format!("{reason}\nReattach the reference or send /new. Nothing was resent.")
                } else {
                    format!("{reason}\nNothing was resent.")
                };
                window.focus(&self.focus(cx), cx);
            }
            _ => {}
        }
    }

    fn paste(&mut self, files: Vec<attachments::Incoming>, cx: &mut Context<Self>) {
        self.paste_id += 1;
        let id = self.paste_id;
        self.paste_note = Some("Reading screenshot…");
        self.draft = None;
        cx.notify();
        if files.len() != 1
            || files[0].size > 5 * 1024 * 1024
            || !matches!(files[0].source, attachments::Source::Bytes(_))
        {
            self.paste_note = Some("Paste one screenshot up to 5 MiB. No file paths.");
            return;
        }
        let prepared = cx
            .background_executor()
            .spawn(async move { attachments::prepare(files) });
        cx.spawn(async move |this, cx| {
            let mut result = prepared.await;
            let _ = this.update(cx, |this, cx| {
                if this.paste_id != id {
                    return;
                }
                if result.images.len() == 1
                    && result.files.is_empty()
                    && result.errors.is_empty()
                    && result.image_problem.is_none()
                {
                    this.draft = result.images.pop();
                    this.paste_note = None;
                } else {
                    this.paste_note = Some("Paste one valid screenshot before sending.");
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn composer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::for_choice(ThemeChoice::saved(), window.appearance());
        let view = cx.weak_entity();
        v_flex()
            .w_full()
            .gap_2()
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .rounded(px(tokens::radius::COMPOSER))
            .p(px(tokens::COMPOSER_PADDING))
            .when_some(self.paste_note, |body, note| {
                body.child(
                    h_flex().gap_2().child(note).child(
                        div()
                            .id("clear-paste")
                            .cursor_pointer()
                            .child("Dismiss")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.paste_id += 1;
                                this.paste_note = None;
                                cx.notify();
                            })),
                    ),
                )
            })
            .children(self.draft.as_ref().and_then(|d| d.thumbnail.clone()).map(|image| {
                h_flex()
                    .gap_2()
                    .child(
                        img(ImageSource::Image(image))
                            .size(px(56.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child("New reference")
                    .child(
                        div()
                            .id("remove-reference")
                            .cursor_pointer()
                            .text_color(p.muted)
                            .child("Remove")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.draft = None;
                                cx.notify();
                            })),
                    )
            }))
            .child(
                Textarea::new(&self.frame.text)
                    .appearance(false)
                    .on_paste(move |item, _, cx| {
                        let pasted = attachments::pasted(item);
                        if !pasted.files.is_empty() {
                            let _ = view.update(cx, |this, cx| this.paste(pasted.files, cx));
                        }
                        pasted.take
                    }),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_color(p.muted)
                            .child("Codex · ChatGPT login · No API fallback"),
                    )
                    .when(
                        self.active.is_some() && self.reference.is_none() && self.draft.is_none(),
                        |row| {
                            row.child(
                                div()
                                    .id("save-next")
                                    .cursor_pointer()
                                    .text_color(p.muted)
                                    .child(if self.save_next {
                                        "☑ Save next queued text locally"
                                    } else {
                                        "☐ Save next queued text locally"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_next = !this.save_next;
                                        cx.notify();
                                    })),
                            )
                        },
                    )
                    .when(
                        self.recovery.is_some() || self.task.is_none() || self.other_draft.is_some(),
                        |row| row.child(div().text_color(p.muted).child("Draft only · Sending paused")),
                    )
                    .when(
                        self.recovery.is_none() && self.task.is_some() && self.other_draft.is_none(),
                        |row| {
                            row.child(
                                div()
                                    .id("wish-send")
                                    .rounded_full()
                                    .px_4()
                                    .py_2()
                                    .bg(p.primary)
                                    .text_color(p.primary_foreground)
                                    .cursor_pointer()
                                    .child(if self.active.is_some() { "Queue" } else { "Send" })
                                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                            )
                        },
                    ),
            )
            .into_any_element()
    }
}

impl Render for Wish {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_choice(ThemeChoice::saved(), window.appearance());
        let comparison = self
            .comparison
            .as_ref()
            .filter(|c| self.failed || c.wave == self.latest);
        let reference = comparison.map(|c| &c.reference).or(self.reference.as_ref());
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .cursor_pointer()
                .rounded(px(tokens::radius::CONTROL))
                .px_2()
                .py_1()
                .text_color(p.muted)
                .hover(move |style| style.bg(p.hover))
                .child(label)
        };
        let preview = |label: String, image: Arc<Image>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div().text_color(p.muted).child(label))
                .child(
                    img(ImageSource::Image(image))
                        .w_full()
                        .h(px(176.))
                        .object_fit(ObjectFit::Contain),
                )
        };
        v_flex().size_full().items_center().p_6().child(
            v_flex()
                .w_full()
                .h_full()
                .max_w(px(740.))
                .gap_4()
                .child(
                    h_flex()
                        .justify_between()
                        .child(format!("Sluice Wish  /  {}", self.project))
                        .when(self.active.is_none(), |row| {
                            row.child(action("wish-close", "Close").on_click(cx.listener(|_, _, _, cx| cx.emit(()))))
                        })
                        .when_some(self.active, |row, wave| {
                            row.child(action("wish-stop", "Stop").on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(task) = &this.task
                                    && this.input.try_send(Input::Stop(task.clone(), wave)).is_ok()
                                {
                                    this.status = format!("Stopping wave {wave}…");
                                    cx.notify();
                                }
                            })))
                        }),
                )
                .child(
                    v_flex()
                        .id("wish-receipt")
                        .overflow_y_scroll()
                        .flex_1()
                        .min_h_0()
                        .gap_4()
                        .pt_6()
                        .child(
                            div()
                                .text_size(px(22.))
                                .text_color(p.strong)
                                .child(if self.prompt.is_empty() {
                                    "What would you like to change?".to_string()
                                } else {
                                    self.prompt.clone()
                                }),
                        )
                        .child(div().text_color(p.muted).child(self.status.clone()))
                        .when(self.task.is_none() && self.status != "Connecting…", |body| {
                            body.child(
                                action("wish-reconnect", "Reconnect without resending").on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.status = "Connecting…".into();
                                        (this.input, this._connection) = Self::connect(this.path.clone(), window, cx);
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .child(self.summary.clone())
                        .when(
                            self.active.is_none()
                                && (!self.summary.is_empty() || self.task.is_none() && self.latest > 0),
                            |body| {
                                body.child(
                                    action(
                                        "wish-diff",
                                        if self.diff.is_some() {
                                            "Hide diff"
                                        } else {
                                            "Show local diff"
                                        },
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_diff(cx))),
                                )
                                .when_some(self.diff.as_ref(), |body, (text, _)| body.child(text.clone()))
                            },
                        )
                        .when_some(
                            self.recovery.as_ref().filter(|_| self.active.is_none()),
                            |body, state| body.child(self.recovery_controls(state, p, cx)),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .gap_4()
                                .children(
                                    reference.map(|(wave, image)| {
                                        preview(format!("Reference · Wave {wave}"), image.clone())
                                    }),
                                )
                                .children(comparison.map(|c| {
                                    let label = if self.failed {
                                        "Previous review · Not current"
                                    } else {
                                        "Review"
                                    };
                                    preview(format!("{label} · Wave {}", c.wave), c.render.clone())
                                })),
                        )
                        .when(!self.details.is_empty() || self.receipts.index.is_array(), |body| {
                            body.child(
                                action(
                                    "wish-details",
                                    if self.expanded { "Hide details" } else { "Show details" },
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.expanded = !this.expanded;
                                    cx.notify();
                                })),
                            )
                        })
                        .when(self.expanded, |body| {
                            body.child(self.command_receipts(p, cx))
                                .child(div().text_color(p.muted).child(self.details.clone()))
                        }),
                )
                .when_some(self.other_draft.as_ref(), |body, (text, image)| {
                    let label = if image.is_some() {
                        "Other draft + image"
                    } else {
                        "Other draft"
                    };
                    body.child(
                        v_flex()
                            .child(div().truncate().child(format!("{label}: {text}")))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child("Check the queue before sending.")
                                    .when(self.paste_note.is_none(), |row| {
                                        row.child(
                                            action("swap-drafts", "Switch drafts").on_click(
                                                cx.listener(|this, _, window, cx| this.swap_drafts(window, cx)),
                                            ),
                                        )
                                    })
                                    .child(action("discard-other", "Discard other draft").on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.other_draft = None;
                                            cx.notify();
                                        },
                                    ))),
                            ),
                    )
                })
                .child(self.frame.element()),
        )
    }
}
