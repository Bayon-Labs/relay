//! Settings > Claude: the Transforms Claude Code runs, each switched on or
//! off with the Owner's Instructions for it, the Claude account in use, and
//! its usage limits (5-hour and weekly) with a refresh button.
//!
//! The switches send settings commands to the core. The limits come from the
//! Claude Code Engine: every Transform call updates them, and Refresh makes
//! one tiny call to read them now.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::popover::Popover;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use vidpipe_core::{Command, Settings};
use vidpipe_engine_claude::{ClaudeCode, HASHTAGS, Resets, TRANSLATE, Window as UsageWindow};
use vidpipe_transform_dub::DUB;

use super::Workspace;
use super::history_view::local_time;
use crate::theme::Palette;
use crate::ui;

/// The Claude Code Engine, the Instructions fields, and the state of a
/// Refresh.
pub struct ClaudeSettings {
    pub(super) claude: ClaudeCode,
    /// One Instructions field per Transform, in [`TRANSFORMS`] order.
    instructions: Vec<Entity<TextareaState>>,
    /// The account Claude Code is logged in to, as the Owner reads it.
    account: Option<String>,
    checking: bool,
    /// Why the last Refresh failed.
    error: Option<String>,
}

impl ClaudeSettings {
    pub fn new(
        claude: ClaudeCode,
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let instructions = TRANSFORMS
            .iter()
            .map(|(name, _)| {
                let saved = settings
                    .instructions
                    .get(*name)
                    .cloned()
                    .unwrap_or_default();
                cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(2, 6)
                        .placeholder(match *name {
                            TRANSLATE => {
                                "Instructions, e.g. playful tone, keep brand names in English"
                            }
                            DUB => "Instructions, e.g. keep character names as they are",
                            _ => "Instructions, e.g. always include #ខ្មែរ",
                        })
                        .default_value(saved)
                })
            })
            .collect();
        Self {
            claude,
            instructions,
            account: None,
            checking: false,
            error: None,
        }
    }
}

const TRANSFORMS: [(&str, &str); 3] = [
    (
        DUB,
        "Replace the speech with Khmer speech, keeping the music (needs the voice models in Settings → Tools)",
    ),
    (
        TRANSLATE,
        "Translate the Description into Khmer, dropping the video's own hashtags",
    ),
    (
        HASHTAGS,
        "Add about 5 Khmer and English hashtags at the end of the Description",
    ),
];

impl Workspace {
    /// Reads which account Claude Code is logged in to.
    pub(super) fn refresh_claude_account(&mut self, cx: &mut Context<Self>) {
        let claude = self.claude_settings.claude.clone();
        let read = cx.background_spawn(async move { claude.account() });
        cx.spawn(async move |workspace, cx| {
            let label = match read.await {
                Ok(account) => account.label(),
                Err(error) => error.cause,
            };
            let _ = workspace.update(cx, |this, cx| {
                this.claude_settings.account = Some(label);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_claude_limits(&mut self, cx: &mut Context<Self>) {
        self.refresh_claude_account(cx);
        if self.claude_settings.checking {
            return;
        }
        self.claude_settings.checking = true;
        self.claude_settings.error = None;
        cx.notify();
        let claude = self.claude_settings.claude.clone();
        let check = cx.background_spawn(async move { claude.check_limits() });
        cx.spawn(async move |workspace, cx| {
            let result = check.await;
            let _ = workspace.update(cx, |this, cx| {
                this.claude_settings.checking = false;
                this.claude_settings.error = result.err().map(|e| e.cause);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_claude_settings(
        &self,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let state = &self.claude_settings;
        let transforms =
            TRANSFORMS
                .iter()
                .zip(&state.instructions)
                .map(|((name, what), field)| {
                    let name = *name;
                    let field = field.clone();
                    let saved = settings.instructions.get(name).cloned().unwrap_or_default();
                    let changed = field.read(cx).value().trim() != saved;
                    v_flex()
                        .gap_1()
                        .child(
                            Switch::new(name)
                                .checked(!settings.transforms_off.iter().any(|n| n == name))
                                .label(format!("{name}: {what}"))
                                .on_click(cx.listener(move |this, enabled: &bool, _, cx| {
                                    this.send(
                                        Command::SetTransformEnabled {
                                            name: name.to_owned(),
                                            enabled: *enabled,
                                        },
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .pl_8()
                                .items_start()
                                .child(div().flex_1().child(Textarea::new(&field)))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "save-instructions-{name}"
                                    )))
                                    .small()
                                    .outline()
                                    .label(if changed { "Save" } else { "Saved" })
                                    .disabled(!changed)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let instructions = field.read(cx).value().to_string();
                                        this.send(
                                            Command::SetTransformInstructions {
                                                name: name.to_owned(),
                                                instructions,
                                            },
                                            cx,
                                        )
                                    })),
                                ),
                        )
                });
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(ui::field_label("Transforms"))
                    .children(transforms)
                    .child(div().text_xs().text_color(muted).child(
                        "Run by Claude Code on this Mac; the Dub also by Local Models. A switch or Instructions apply to \
                         Jobs that haven't reached that Transform yet.",
                    )),
            )
            .child(self.render_claude_usage("settings", cx))
            .into_any_element()
    }

    /// The account Claude Code uses and its usage limits, with Refresh. In
    /// Settings and in the top bar's Claude popover; `place` keeps their
    /// element IDs apart.
    pub(super) fn render_claude_usage(&self, place: &str, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let state = &self.claude_settings;
        let account = state
            .account
            .clone()
            .unwrap_or_else(|| "Checking…".to_owned());
        let limits = state.claude.limits();
        let refresh = Button::new(SharedString::from(format!("refresh-claude-{place}")))
            .xsmall()
            .ghost()
            .icon(IconName::Redo)
            .label(if state.checking {
                "Checking…"
            } else {
                "Refresh"
            })
            .disabled(state.checking)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh_claude_limits(cx)));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(ui::field_label("Usage limits"))
                    .child(refresh),
            )
            .child(ui::fact("Account", account))
            .when_some(limits.clone(), |this, limits| {
                this.child(render_window("5-hour", &limits.five_hour))
                    .child(render_window("Weekly", &limits.seven_day))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Checked {}", local_time(limits.checked_at))),
                    )
            })
            .when(limits.is_none(), |this| {
                this.child(
                    div().text_xs().text_color(muted).child(
                        "Not checked yet. Refresh reads Claude Code's /usage, which is free.",
                    ),
                )
            })
            .when_some(state.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(Palette::bad()).child(error))
            })
            .child(div().text_xs().text_color(muted).child(
                "This is the account the claude command in Terminal is logged in \
                 to. To switch, run claude auth login.",
            ))
            .into_any_element()
    }

    /// The top bar's Claude button: this week's usage at a glance, and the
    /// full usage panel in a popover.
    pub(super) fn render_claude_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = match self.claude_settings.claude.limits() {
            Some(l) => format!(
                "Claude  {:.0}% · {:.0}%",
                l.five_hour.used_percent, l.seven_day.used_percent
            ),
            None => "Claude".to_owned(),
        };
        Popover::new("claude-usage")
            .anchor(gpui::Anchor::TopRight)
            .trigger(
                Button::new("claude-usage-button")
                    .small()
                    .ghost()
                    .label(label),
            )
            .child(
                div()
                    .w(px(320.))
                    .child(self.render_claude_usage("top-bar", cx)),
            )
            .into_any_element()
    }
}

fn render_window(name: &'static str, window: &UsageWindow) -> impl IntoElement {
    let used = window.used_percent;
    let color = if used >= 90.0 {
        Palette::bad()
    } else {
        Palette::white()
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .text_xs()
                .child(format!("{name}: {used:.0}% used"))
                .child(div().text_color(Palette::muted()).child(format!(
                    "resets {}",
                    match &window.resets {
                        Resets::At(at) => local_time(*at),
                        Resets::Text(text) => text.clone(),
                    }
                ))),
        )
        .child(ui::meter((used / 100.0) as f32, color))
}
