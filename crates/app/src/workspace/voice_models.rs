//! The voice models the Dub needs (VoxPocket, Whisper and a separator), in
//! Settings → Tools: installed from the app, and the Dub held until they are.

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, IntoElement, ParentElement as _, Styled as _,
    div, prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use vidpipe_core::Command;
use vidpipe_engine_voxpocket::{EngineError, InstallProgress};
use vidpipe_transform_dub::DUB;

use super::Workspace;

pub struct VoiceModels {
    home: PathBuf,
    installed: bool,
    /// The install in progress, once it has said how far it's got.
    installing: Option<Option<InstallProgress>>,
    error: Option<EngineError>,
}

impl VoiceModels {
    pub fn new() -> Self {
        let home = vidpipe_engine_voxpocket::home();
        Self {
            installed: vidpipe_engine_voxpocket::installed(&home),
            home,
            installing: None,
            error: None,
        }
    }
}

impl Workspace {
    /// Tells the core whether the Dub can run, so Jobs wait at it until it can.
    pub(super) fn send_dub_ready(&mut self, cx: &mut Context<Self>) {
        let ready = self.voice_models.installed;
        self.send(
            Command::SetTransformReady {
                name: DUB.to_owned(),
                ready,
            },
            cx,
        );
    }

    fn install_voice_models(&mut self, cx: &mut Context<Self>) {
        if self.voice_models.installing.is_some() {
            return;
        }
        self.voice_models.installing = Some(None);
        self.voice_models.error = None;
        cx.notify();
        let home = self.voice_models.home.clone();
        let (steps, mut received) = futures::channel::mpsc::unbounded();
        let install = cx.background_spawn(async move {
            vidpipe_engine_voxpocket::install(&home, &mut |step| {
                let _ = steps.unbounded_send(step);
            })
        });
        cx.spawn(async move |workspace, cx| {
            while let Some(step) = received.next().await {
                let shown = workspace.update(cx, |this, cx| {
                    this.voice_models.installing = Some(Some(step));
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
            let result = install.await;
            let _ = workspace.update(cx, |this, cx| {
                this.voice_models.installing = None;
                this.voice_models.installed = result.is_ok();
                this.voice_models.error = result.err();
                this.send_dub_ready(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_voice_models(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.voice_models;
        let muted = cx.theme().muted_foreground;
        let status = match (&state.installing, state.installed) {
            (Some(_), _) => "Installing…",
            (None, true) => "Installed",
            (None, false) => "Not installed",
        };
        let note = state.installing.as_ref().map(|progress| match progress {
            Some(p) => (
                format!(
                    "{} · {:.2} of {:.2} GB · {}%",
                    p.step.trim_end_matches("..."),
                    p.bytes as f64 / 1e9,
                    vidpipe_engine_voxpocket::INSTALL_BYTES as f64 / 1e9,
                    p.percent()
                ),
                Some(p.percent()),
            ),
            None => ("Starting…".to_owned(), None),
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .px_2()
                    .py_1p5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_sm()
                            .text_color(crate::theme::Palette::white())
                            .child("Voice models (for the Dub)"),
                    )
                    .child(crate::ui::tag(status, crate::theme::Palette::light_grey())),
            )
            .when_some(note, |this, (note, percent)| {
                this.child(div().text_xs().text_color(muted).child(note))
                    .child(match percent {
                        Some(percent) => crate::ui::live_meter(
                            "voice-models-progress",
                            percent as f32 / 100.0,
                            crate::theme::Palette::white(),
                        )
                        .into_any_element(),
                        None => Progress::new("voice-models-progress")
                            .loading(true)
                            .into_any_element(),
                    })
            })
            .when_some(state.error.as_ref(), |this, error| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error.cause.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("Show details: {}", error.details.trim())),
                )
            })
            .when(!state.installed, |this| {
                this.child(div().text_xs().text_color(muted).child(
                    "A 1.7 GB download. Jobs wait at the Dub until these are installed; \
                         turn the Dub off in Settings → Claude to skip it.",
                ))
                .child(
                    h_flex().child(
                        Button::new("install-voice-models")
                            .small()
                            .primary()
                            .label(if state.error.is_some() {
                                "Retry install"
                            } else {
                                "Install voice models"
                            })
                            .loading(state.installing.is_some())
                            .disabled(state.installing.is_some())
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.install_voice_models(cx)
                            })),
                    ),
                )
            })
            .into_any_element()
    }
}
