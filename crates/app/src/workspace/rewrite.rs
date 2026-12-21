//! Rewrite at Review: under the Description, Undo, Redo and Rewrite. Rewrite
//! opens a dialog where the Owner tells Claude how to change the text ("make
//! it shorter", "keep the names in English"), reads the result, and Accepts
//! it or not. An accepted rewrite replaces the Description as an edit would;
//! Undo and Redo step through the accepted rewrites.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use vidpipe_core::{Command, Job, JobId};
use vidpipe_engine_claude::ClaudeCode;

use super::Workspace;
use crate::theme::{CONTROL_RADIUS, Palette};
use crate::ui;

/// The Descriptions to go back or forward to, per Job, through accepted
/// rewrites. Kept while the app runs.
#[derive(Default)]
pub struct Versions(HashMap<JobId, (Vec<String>, Vec<String>)>);

impl Versions {
    fn can_undo(&self, job: JobId) -> bool {
        self.0.get(&job).is_some_and(|(undo, _)| !undo.is_empty())
    }

    fn can_redo(&self, job: JobId) -> bool {
        self.0.get(&job).is_some_and(|(_, redo)| !redo.is_empty())
    }
}

impl Workspace {
    /// The Description in the editor of the Job at Review.
    fn editing(&self, job: JobId, cx: &Context<Self>) -> Option<String> {
        match &self.description {
            Some((editing, editor, _)) if *editing == job => {
                Some(editor.read(cx).value().to_string())
            }
            _ => None,
        }
    }

    /// Replaces a Job's Description at Review and rebuilds the editor
    /// around the new text.
    fn set_description(&mut self, job: JobId, description: String, cx: &mut Context<Self>) {
        self.send(Command::EditDescription { job, description }, cx);
        if matches!(&self.description, Some((editing, _, _)) if *editing == job) {
            self.description = None;
        }
        cx.notify();
    }

    /// The Owner accepted a rewrite of `before` into `after`.
    fn accept_rewrite(
        &mut self,
        job: JobId,
        before: String,
        after: String,
        cx: &mut Context<Self>,
    ) {
        let (undo, redo) = self.versions.0.entry(job).or_default();
        undo.push(before);
        redo.clear();
        self.set_description(job, after, cx);
    }

    fn step_rewrite(&mut self, job: JobId, back: bool, cx: &mut Context<Self>) {
        let Some(current) = self.editing(job, cx) else {
            return;
        };
        let (undo, redo) = self.versions.0.entry(job).or_default();
        let (from, to) = if back { (undo, redo) } else { (redo, undo) };
        let Some(text) = from.pop() else {
            return;
        };
        to.push(current);
        self.set_description(job, text, cx);
    }

    fn open_rewrite(&mut self, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.editing(job, cx) else {
            return;
        };
        let claude = self.claude_settings.claude.clone();
        let workspace = cx.entity().downgrade();
        let dialog = cx.new(|cx| RewriteDialog::new(job, current, claude, workspace, window, cx));
        dialog
            .read(cx)
            .instruction
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        window.open_dialog(cx, move |d, _, _| {
            d.title("Rewrite the Description")
                .width(px(640.))
                .child(dialog.clone())
        });
    }

    /// Undo, Redo and Rewrite under the Description editor, at Review.
    pub(super) fn render_rewrite(&self, job: &Job, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !job.reviewable() {
            return None;
        }
        let id = job.id;
        Some(
            h_flex()
                .gap_1()
                .child(
                    Button::new("undo-rewrite")
                        .xsmall()
                        .ghost()
                        .label("Undo")
                        .disabled(!self.versions.can_undo(id))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.step_rewrite(id, true, cx)
                        })),
                )
                .child(
                    Button::new("redo-rewrite")
                        .xsmall()
                        .ghost()
                        .label("Redo")
                        .disabled(!self.versions.can_redo(id))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.step_rewrite(id, false, cx)
                        })),
                )
                .child(
                    Button::new("open-rewrite")
                        .xsmall()
                        .outline()
                        .label("Rewrite…")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.open_rewrite(id, window, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

/// The dialog: the instruction box, Rewrite, the result, Accept.
struct RewriteDialog {
    job: JobId,
    /// The Description when the dialog opened; every rewrite starts from it.
    current: String,
    instruction: Entity<TextareaState>,
    _entered: Subscription,
    claude: ClaudeCode,
    workspace: WeakEntity<Workspace>,
    running: bool,
    result: Option<String>,
    error: Option<String>,
}

impl RewriteDialog {
    fn new(
        job: JobId,
        current: String,
        claude: ClaudeCode,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let instruction = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(4, 10).placeholder(
                "How should Claude change it? e.g. shorter and funnier, keep the names in English",
            )
        });
        let _entered = cx.subscribe_in(
            &instruction,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.rewrite(cx);
                }
            },
        );
        Self {
            job,
            current,
            instruction,
            _entered,
            claude,
            workspace,
            running: false,
            result: None,
            error: None,
        }
    }

    fn rewrite(&mut self, cx: &mut Context<Self>) {
        let instruction = self.instruction.read(cx).value().trim().to_owned();
        if instruction.is_empty() || self.running {
            return;
        }
        self.running = true;
        self.error = None;
        cx.notify();
        let (claude, text) = (self.claude.clone(), self.current.clone());
        let call = cx.background_spawn(async move { claude.rewrite(&text, &instruction) });
        cx.spawn(async move |dialog, cx| {
            let result = call.await;
            let _ = dialog.update(cx, |this, cx| {
                this.running = false;
                match result {
                    Ok(text) => this.result = Some(text),
                    Err(error) => this.error = Some(error.cause),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for RewriteDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text_box = |id: &'static str, text: String, color| {
            div()
                .id(id)
                .max_h(px(180.))
                .overflow_y_scroll()
                .p_2()
                .rounded(CONTROL_RADIUS)
                .border_1()
                .border_color(Palette::border())
                .bg(Palette::raised())
                .text_sm()
                .text_color(color)
                .child(text)
        };
        let result = self.result.clone();
        v_flex()
            .gap_2()
            .child(ui::field_label("Now"))
            .child(text_box(
                "rewrite-now",
                self.current.clone(),
                Palette::muted(),
            ))
            .child(ui::field_label("Instruction"))
            .child(Textarea::new(&self.instruction))
            .child(
                h_flex()
                    .justify_between()
                    .child(ui::label(
                        "⌘Enter rewrites. Try again as often as you like.",
                    ))
                    .child(
                        Button::new("run-rewrite")
                            .small()
                            .outline()
                            .label(match (self.running, result.is_some()) {
                                (true, _) => "Rewriting…",
                                (false, true) => "Rewrite again",
                                (false, false) => "Rewrite",
                            })
                            .disabled(self.running)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.rewrite(cx))),
                    ),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(ui::label(error).text_color(Palette::bad()))
            })
            .when_some(result.clone(), |this, result| {
                this.child(ui::field_label("Result")).child(text_box(
                    "rewrite-result",
                    result,
                    Palette::white(),
                ))
            })
            .child(
                h_flex()
                    .pt_2()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-rewrite")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("accept-rewrite")
                            .small()
                            .primary()
                            .label("Accept")
                            .disabled(result.is_none() || self.running)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                let Some(after) = this.result.clone() else {
                                    return;
                                };
                                let (job, before) = (this.job, this.current.clone());
                                let _ = this
                                    .workspace
                                    .update(cx, |ws, cx| ws.accept_rewrite(job, before, after, cx));
                                window.close_dialog(cx);
                            })),
                    ),
            )
    }
}
