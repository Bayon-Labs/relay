//! Settings > Library: the Library folder, its size cap and current usage,
//! and the over-cap banner with its confirm-first cleanup.
//!
//! It renders the core's Library read model and sends Library commands. The
//! one thing it does itself is the system folder picker.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, ParentElement as _, PathPromptOptions,
    Styled as _, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use vidpipe_core::{CleanupPlan, Command, LIBRARY_CAPS, LibraryModel, human_size};

use super::Workspace;

/// Where a Library control is, to keep element IDs apart.
const SETTINGS: usize = 0;
const BANNER: usize = 1;

impl Workspace {
    /// Asks for a folder with the system picker, then makes it the Library.
    fn choose_library_folder(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use as Library".into()),
        });
        cx.spawn(async move |workspace, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.send(Command::SetLibraryFolder { folder }, cx)
            });
        })
        .detach();
    }
}

pub fn render_library_settings(library: &LibraryModel, cx: &Context<Workspace>) -> AnyElement {
    let caps = LIBRARY_CAPS.iter().map(|&cap| {
        let button = Button::new(("library-cap", cap)).label(human_size(cap));
        let button = if library.cap == cap {
            button.primary()
        } else {
            button
        };
        button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.send(Command::SetLibraryCap { bytes: cap }, cx)
        }))
    });
    v_flex()
        .gap_2()
        .max_w(px(560.))
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Library"),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "Downloaded videos are kept here after publishing. When the Library \
                     goes over its size cap, vidpipe offers to delete the oldest published \
                     videos. Videos that aren't published yet are never deleted.",
                ),
        )
        .child(
            h_flex()
                .gap_2()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .min_w_0()
                        .child(library.folder.display().to_string()),
                )
                .child(Button::new("choose-library").label("Change…").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.choose_library_folder(cx)),
                )),
        )
        .child(render_usage(library, cx))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Size cap"),
        )
        .child(h_flex().gap_1().children(caps))
        .when(library.over_cap() && library.cleanup.is_none(), |this| {
            this.child(h_flex().child(clean_up_button(SETTINGS, cx)))
        })
        .when_some(library.cleanup.as_ref(), |this, plan| {
            this.child(render_confirmation(plan, SETTINGS, cx))
        })
        .into_any_element()
}

/// "Uses 4.2 GB of 10.0 GB", with a bar that turns red over the cap.
fn render_usage(library: &LibraryModel, cx: &Context<Workspace>) -> AnyElement {
    let Some(usage) = library.usage else {
        return div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child("Measuring…")
            .into_any_element();
    };
    let over = library.over_cap();
    let fill = if library.cap == 0 {
        1.0
    } else {
        (usage as f32 / library.cap as f32).min(1.0)
    };
    let color = if over {
        cx.theme().danger
    } else {
        cx.theme().primary
    };
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .when(over, |this| this.text_color(cx.theme().danger))
                .child(format!(
                    "Uses {} of {}",
                    human_size(usage),
                    human_size(library.cap)
                )),
        )
        .child(
            div()
                .h(px(6.))
                .w_full()
                .rounded_full()
                .bg(cx.theme().muted)
                .child(div().h_full().w(relative(fill)).rounded_full().bg(color)),
        )
        .into_any_element()
}

/// A banner across the top of the Queue while the Library is over its cap.
pub fn render_library_banner(
    library: &LibraryModel,
    cx: &Context<Workspace>,
) -> Option<AnyElement> {
    if !library.over_cap() && library.cleanup.is_none() {
        return None;
    }
    let body = match &library.cleanup {
        Some(plan) => render_confirmation(plan, BANNER, cx),
        None => h_flex()
            .justify_between()
            .gap_3()
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().warning)
                            .child("The Library is over its size cap"),
                    )
                    .child(div().text_xs().child(format!(
                        "It uses {} of its {} cap. Clean up the oldest published videos, \
                         or raise the cap in Settings.",
                        human_size(library.usage.unwrap_or_default()),
                        human_size(library.cap)
                    ))),
            )
            .child(clean_up_button(BANNER, cx))
            .into_any_element(),
    };
    Some(
        div()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().warning)
            .bg(cx.theme().warning.opacity(0.12))
            .child(body)
            .into_any_element(),
    )
}

fn clean_up_button(place: usize, cx: &Context<Workspace>) -> Button {
    Button::new(("clean-up-library", place))
        .warning()
        .label("Clean up…")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(Command::CleanUpLibrary, cx)))
}

/// Asks the Owner to confirm the cleanup before anything is deleted.
fn render_confirmation(plan: &CleanupPlan, place: usize, cx: &Context<Workspace>) -> AnyElement {
    let jobs = match plan.jobs() {
        1 => "1 published video".to_owned(),
        n => format!("{n} published videos"),
    };
    h_flex()
        .justify_between()
        .gap_3()
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(format!("Delete the oldest {jobs}?")),
                )
                .child(div().text_xs().child(format!(
                    "This frees {}. They stay on Facebook and in History; only the \
                     downloaded files are deleted. Unpublished videos are kept.",
                    human_size(plan.bytes())
                ))),
        )
        .child(
            h_flex()
                .gap_1()
                .child(
                    Button::new(("cancel-cleanup", place))
                        .label("Cancel")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.send(Command::CancelCleanup, cx)
                        })),
                )
                .child(
                    Button::new(("confirm-cleanup", place))
                        .danger()
                        .label("Delete")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.send(Command::ConfirmCleanup, cx)
                        })),
                ),
        )
        .into_any_element()
}
