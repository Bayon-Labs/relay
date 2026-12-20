//! Settings → Tools, the tools line in the bottom Progress panel, and the
//! background task that does a tools run when the core asks for one.

use std::sync::{Arc, Mutex};

use futures::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, IntoElement, ParentElement as _,
    SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use vidpipe_core::{Command, ToolActivity, ToolStatus, ToolsRun, ToolsStatus, run_tools};
use vidpipe_fetcher_ytdlp::tools::ManagedTools;

use crate::workspace::Workspace;

/// Runs tools runs off the UI thread. Clones share the one manager.
#[derive(Clone)]
pub struct ToolsWorker {
    manager: Arc<Mutex<ManagedTools>>,
}

impl ToolsWorker {
    pub fn new(manager: ManagedTools) -> Self {
        Self {
            manager: Arc::new(Mutex::new(manager)),
        }
    }

    /// Does `run` on a background task, feeding each report back into the
    /// Workspace's pipeline as it happens.
    pub fn start(&self, run: ToolsRun, cx: &mut Context<Workspace>) {
        let manager = self.manager.clone();
        let (reports, mut received) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let mut manager = manager.lock().unwrap_or_else(|e| e.into_inner());
            run_tools(&mut *manager, run, &mut |report| {
                let _ = reports.unbounded_send(report);
            });
        })
        .detach();
        cx.spawn(async move |workspace, cx| {
            while let Some(report) = received.next().await {
                let sent = workspace.update(cx, |workspace, cx| {
                    workspace.send(Command::RecordTools(report), cx)
                });
                if sent.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Settings → Tools: each tool's installed version, and Update tools.
pub fn render_tools_settings(status: &ToolsStatus, cx: &Context<Workspace>) -> AnyElement {
    let update = Button::new("update-tools")
        .primary()
        .label(if status.is_running() {
            "Updating…"
        } else {
            "Update tools"
        })
        .loading(status.is_running())
        .disabled(status.is_running())
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(Command::UpdateTools, cx)));
    v_flex()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child("Tools"),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("vidpipe downloads and updates its own copies of these tools."),
        )
        .children(status.tools.iter().map(|tool| render_tool_row(tool, cx)))
        .when_some(status.failure.as_ref(), |this, failure| {
            this.child(
                v_flex()
                    .max_w(px(560.))
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().danger)
                            .child(failure.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .child(format!("{} {}.", failure.cause, failure.action)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("Show details: {}", failure.details)),
                    ),
            )
        })
        .child(
            h_flex()
                .gap_2()
                .child(update)
                .when(status.can_retry(), |this| this.child(retry_button(cx))),
        )
        .into_any_element()
}

fn render_tool_row(tool: &ToolStatus, cx: &Context<Workspace>) -> AnyElement {
    let version: SharedString = match &tool.installed {
        Some(installed) => installed.version.clone().into(),
        None => "Not installed".into(),
    };
    let note: Option<SharedString> = match (tool.activity, &tool.installed) {
        (ToolActivity::Checking, _) => Some("Checking…".into()),
        (ToolActivity::Downloading(_), _) => Some(match tool.activity.percent() {
            Some(percent) => format!("Downloading… {percent}%").into(),
            None => "Downloading…".into(),
        }),
        (ToolActivity::Idle, Some(_)) if tool.update_available() => Some(
            format!(
                "Update available: {}",
                tool.latest.as_deref().unwrap_or_default()
            )
            .into(),
        ),
        (ToolActivity::Idle, Some(_)) if tool.latest.is_some() => Some("Up to date".into()),
        _ => None,
    };
    h_flex()
        .w(px(420.))
        .justify_between()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(cx.theme().muted)
        .child(div().text_sm().child(tool.tool.name()))
        .child(
            h_flex()
                .gap_3()
                .when_some(note, |this, note| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    )
                })
                .child(div().text_sm().child(version)),
        )
        .into_any_element()
}

fn retry_button(cx: &Context<Workspace>) -> Button {
    Button::new("retry-tools")
        .label("Retry")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(Command::RetryTools, cx)))
}

/// The tools line for the bottom Progress panel, while a run is going or
/// after one failed.
pub fn render_tools_progress(status: &ToolsStatus, cx: &Context<Workspace>) -> Option<AnyElement> {
    if !status.is_running() {
        return status.can_retry().then(|| {
            v_flex()
                .gap_1()
                .child(
                    div().text_xs().text_color(cx.theme().danger).child(
                        status
                            .failure
                            .as_ref()
                            .map(|f| f.title.clone())
                            .unwrap_or_default(),
                    ),
                )
                .child(h_flex().child(retry_button(cx)))
                .into_any_element()
        });
    }
    let busy = status
        .tools
        .iter()
        .find(|t| t.activity != ToolActivity::Idle);
    let (label, percent) = match busy {
        Some(tool) => match tool.activity {
            ToolActivity::Downloading(_) => (
                format!("Installing {}", tool.tool.name()),
                tool.activity.percent(),
            ),
            _ => (format!("Checking {}", tool.tool.name()), None),
        },
        None => ("Checking tools".to_owned(), None),
    };
    Some(
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(match percent {
                        Some(percent) => format!("{label}… {percent}%"),
                        None => format!("{label}…"),
                    }),
            )
            .child(
                Progress::new("tools-progress")
                    .loading(percent.is_none())
                    .value(percent.unwrap_or(0) as f32),
            )
            .into_any_element(),
    )
}
