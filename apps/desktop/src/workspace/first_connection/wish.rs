//! Desktop owns a draft and the latest receipt. The CLI owns the project lock and queue.
mod pipe;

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

pub(in crate::workspace) struct Wish {
    project: String,
    frame: ComposerFrame,
    _subscription: Subscription,
    input: SyncSender<Input>,
    task: Option<String>,
    active: Option<u64>,
    finished: u64,
    latest: u64,
    pending: Option<(String, Option<attachments::Attachment>)>,
    draft: Option<attachments::Attachment>,
    paste_id: u64,
    paste_note: Option<&'static str>,
    reference: Option<(u64, Arc<Image>)>,
    render: Option<Arc<Image>>,
    prompt: String,
    status: String,
    summary: String,
    details: String,
    expanded: bool,
}

impl EventEmitter<()> for Wish {}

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
        let (input, mut stream) = pipe::open(path);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(message) = stream.next().await {
                if this
                    .update_in(cx, |view, window, cx| {
                        match message {
                            Ok(event) => view.event(event, window, cx),
                            Err(error) if view.task.is_some() || view.status == "Connecting…" => {
                                view.disconnect(error)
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
        })
        .detach();
        Self {
            frame,
            _subscription: subscription,
            project,
            input,
            task: None,
            active: None,
            finished: 0,
            latest: 0,
            pending: None,
            draft: None,
            paste_id: 0,
            paste_note: None,
            reference: None,
            render: None,
            prompt: String::new(),
            status: "Connecting…".into(),
            summary: String::new(),
            details: String::new(),
            expanded: false,
        }
    }

    pub(super) fn focus(&self, cx: &App) -> FocusHandle {
        self.frame.text.focus_handle(cx)
    }

    fn disconnect(&mut self, reason: String) {
        self.task = None;
        self.active = None;
        self.pending = None;
        self.render = None;
        self.summary.clear();
        self.status = reason;
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = &self.task else { return };
        let text = self.frame.text.read(cx).value().to_string();
        if self.pending.is_some() || self.paste_note.is_some() || text.trim().is_empty() {
            return;
        }
        if self
            .input
            .try_send(Input::Send(
                task.clone(),
                text.clone(),
                self.draft.as_ref().map(|a| a.bytes.clone()),
            ))
            .is_err()
        {
            self.disconnect("Wish disconnected. Check the project before retrying.".into());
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
        if kind == "blocked" && (self.task.is_none() || self.task.as_ref() == Some(&task) && wave > self.finished) {
            self.disconnect(message());
            return;
        }
        if kind == "ready" && self.task.is_none() {
            window.focus(&self.focus(cx), cx);
            self.task = Some(task);
            self.finished = wave;
            self.latest = wave;
            self.status = if data["expired"] == true {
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
            "rejected" => {
                if let Some((text, image)) = self.pending.take() {
                    if self.frame.text.read(cx).value().is_empty() {
                        self.frame
                            .text
                            .update(cx, |state, cx| state.set_value(text, window, cx));
                    }
                    if self.draft.is_none() {
                        self.draft = image;
                    }
                }
                self.status = message();
            }
            "accepted" if wave == self.latest + 1 => {
                let Some((text, image)) = self.pending.take() else {
                    return;
                };
                self.latest = wave;
                self.prompt = text;
                self.render = None;
                self.summary.clear();
                self.details.clear();
                self.expanded = false;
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
                self.finished = wave;
                if wave != self.latest {
                    return;
                }
                if data["reference"].as_u64() != self.reference.as_ref().map(|r| r.0) {
                    self.disconnect("Reference mismatch. Inspect the project before continuing.".into());
                    return;
                }
                self.status = if self.reference.is_some() && render.is_none() {
                    format!("Wave {wave} · Visual result unverified")
                } else if data["review"].as_str().is_some_and(|text| !text.is_empty()) {
                    format!("Wave {wave} · Independent checks passed")
                } else {
                    format!("Wave {wave} · Complete")
                };
                self.details.push_str(data["review"].as_str().unwrap_or_default());
                self.summary = data["summary"].as_str().unwrap_or_default().into();
                self.render = render;
            }
            "failed" if self.active == Some(wave) => self.disconnect(format!(
                "{}\nCheck sluice wish /status. Waiting work was not replayed.",
                message()
            )),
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
                    .child(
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
                    ),
            )
            .into_any_element()
    }
}

impl Render for Wish {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_choice(ThemeChoice::saved(), window.appearance());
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
                        .child(
                            h_flex()
                                .w_full()
                                .gap_4()
                                .children(
                                    self.reference.as_ref().map(|(wave, image)| {
                                        preview(format!("Reference · Wave {wave}"), image.clone())
                                    }),
                                )
                                .children(
                                    self.render
                                        .clone()
                                        .map(|image| preview(format!("Review · Wave {}", self.latest), image)),
                                ),
                        )
                        .child(self.summary.clone())
                        .when(!self.details.is_empty(), |body| {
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
                            body.child(div().text_color(p.muted).child(self.details.clone()))
                        }),
                )
                .when(self.task.is_some(), |body| body.child(self.frame.element())),
        )
    }
}
