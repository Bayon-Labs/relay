//! The main window: a sidebar, a central workspace, a right-hand panel and a
//! bottom panel, all fixed. It renders the core's read model and turns ⌘V into
//! the add-links command.

use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Paste;
use gpui_component::notification::Notification;
use gpui_component::sidebar::{Sidebar, SidebarMenu, SidebarMenuItem};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, WindowExt as _, h_flex, v_flex};
use vidpipe_core::{Command, Event, Failure, Job, JobStatus, Pipeline, ReadModel, Stage, VideoRef};
use vidpipe_fetcher_ytdlp::tools::ManagedTools;
use vidpipe_store_sqlite::SqliteStore;

use crate::menus::{Minimize, Zoom};
use crate::tools_view::{ToolsWorker, render_tools_progress, render_tools_settings};

mod facebook_settings;

use facebook_settings::FacebookSettings;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Queue,
    History,
    Stats,
    Settings,
}

impl Section {
    const ALL: [Section; 4] = [
        Section::Queue,
        Section::History,
        Section::Stats,
        Section::Settings,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::Queue => "Queue",
            Section::History => "History",
            Section::Stats => "Stats",
            Section::Settings => "Settings",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Section::Queue => IconName::Inbox,
            Section::History => IconName::GalleryVerticalEnd,
            Section::Stats => IconName::ChartPie,
            Section::Settings => IconName::Settings,
        }
    }
}

pub struct Workspace {
    /// The core, or the failure that stopped it opening.
    pipeline: Result<Pipeline<SqliteStore>, Failure>,
    section: Section,
    focus_handle: FocusHandle,
    tools: ToolsWorker,
    facebook_settings: FacebookSettings,
}

impl Workspace {
    pub fn new(
        pipeline: Result<Pipeline<SqliteStore>, Failure>,
        tools: ManagedTools,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        // Keep focus inside the window so ⌘V reaches this view.
        window.focus(&focus_handle, cx);
        let app_id = pipeline
            .as_ref()
            .ok()
            .and_then(|p| p.read_model().facebook.app_id.clone());
        let facebook_settings = FacebookSettings::new(app_id.as_deref(), window, cx);
        let mut this = Self {
            pipeline,
            section: Section::Queue,
            focus_handle,
            tools: ToolsWorker::new(tools),
            facebook_settings,
        };
        // Install missing tools and check for updates on every launch.
        this.send(Command::CheckTools, cx);
        this
    }

    /// Sends a command that needs no window, and starts any tools run it asks
    /// for. Failures land in the log through the read model's alerts.
    pub fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        let Ok(pipeline) = &mut self.pipeline else {
            return;
        };
        for event in pipeline.execute(command) {
            if let Event::ToolsRunRequested(run) = event {
                self.tools.clone().start(run, cx);
            }
        }
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(pipeline) = &mut self.pipeline else {
            return;
        };
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        for event in pipeline.execute(Command::AddLinks { text }) {
            match event {
                Event::Notice(notice) => {
                    window.push_notification(Notification::warning(notice.message()), cx)
                }
                Event::Failed(failure) => window.push_notification(
                    Notification::error(failure.cause.clone()).title(failure.title.clone()),
                    cx,
                ),
                // Tools and Facebook events only follow their own commands.
                _ => {}
            }
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = Section::ALL.map(|section| {
            SidebarMenuItem::new(section.label())
                .icon(section.icon())
                .active(self.section == section)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.section = section;
                    cx.notify();
                }))
        });
        Sidebar::new("sidebar")
            .collapsible(false)
            .w(px(200.))
            .child(SidebarMenu::new().children(items))
    }

    fn render_center(&self, model: Option<&ReadModel>, cx: &mut Context<Self>) -> AnyElement {
        let body = match (self.section, model) {
            (Section::Queue, Some(model)) if !model.queue.is_empty() => v_flex()
                .gap_1()
                .children(model.queue.iter().map(|job| render_job(job, cx)))
                .into_any_element(),
            (Section::Queue, Some(_)) => placeholder("Press ⌘V to paste TikTok links.", cx),
            (Section::Settings, Some(model)) => v_flex()
                .id("settings")
                .size_full()
                .overflow_y_scroll()
                .gap_6()
                .child(self.render_facebook_settings(&model.facebook, cx))
                .child(render_tools_settings(&model.tools, cx))
                .into_any_element(),
            (_, Some(_)) => placeholder("Nothing here yet.", cx),
            (_, None) => placeholder("vidpipe couldn't start. See the log below.", cx),
        };
        panel(self.section.label(), body, cx)
            .flex_1()
            .min_w_0()
            .into_any_element()
    }

    fn render_bottom(&self, cx: &Context<Self>) -> AnyElement {
        let lines: Vec<AnyElement> = match &self.pipeline {
            Ok(pipeline) => {
                let model = pipeline.read_model();
                let alerts = model.alerts.iter().map(|f| failure_line(f, cx));
                let notices = model
                    .notices
                    .iter()
                    .map(|n| log_line(n.message(), cx).into_any_element());
                alerts.chain(notices).collect()
            }
            Err(failure) => vec![failure_line(failure, cx)],
        };
        let log = if lines.is_empty() {
            placeholder("No messages yet.", cx)
        } else {
            v_flex().gap_1().children(lines).into_any_element()
        };
        h_flex()
            .h(px(180.))
            .border_t_1()
            .border_color(cx.theme().border)
            .child(panel("Log", log, cx).flex_1().min_w_0())
            .child(
                panel(
                    "Progress",
                    self.pipeline
                        .as_ref()
                        .ok()
                        .and_then(|p| render_tools_progress(&p.read_model().tools, cx))
                        .unwrap_or_else(|| placeholder("Nothing running.", cx)),
                    cx,
                )
                .w(px(320.))
                .border_l_1()
                .border_color(cx.theme().border),
            )
            .into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.pipeline.as_ref().ok().map(|p| p.read_model());
        let center = self.render_center(model, cx);
        let bottom = self.render_bottom(cx);
        h_flex()
            .id("workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::paste))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Zoom, window, _| window.zoom_window())
            .size_full()
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        h_flex().flex_1().min_h_0().child(center).child(
                            v_flex()
                                .w(px(320.))
                                .h_full()
                                .border_l_1()
                                .border_color(cx.theme().border)
                                .child(
                                    panel("Details", placeholder("Select a Job.", cx), cx).flex_1(),
                                )
                                .child(
                                    panel(
                                        "Post options",
                                        placeholder("Page and schedule appear at Review.", cx),
                                        cx,
                                    )
                                    .flex_1()
                                    .border_t_1()
                                    .border_color(cx.theme().border),
                                ),
                        ),
                    )
                    .child(bottom),
            )
    }
}

fn panel(title: &'static str, body: AnyElement, cx: &Context<Workspace>) -> gpui::Div {
    v_flex()
        .min_h_0()
        .h_full()
        .child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(title),
        )
        .child(div().flex_1().min_h_0().p_3().child(body))
}

fn placeholder(text: &'static str, cx: &Context<Workspace>) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

fn render_job(job: &Job, cx: &Context<Workspace>) -> AnyElement {
    let video: SharedString = match &job.video {
        VideoRef::VideoId(id) => format!("Video {id}").into(),
        VideoRef::ShortLink(code) => format!("Short link {code}").into(),
    };
    let stage = match job.stage {
        Stage::Fetch => "Fetch",
    };
    let status = match job.status {
        JobStatus::Waiting => "Waiting",
    };
    h_flex()
        .justify_between()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(cx.theme().muted)
        .child(
            v_flex().child(div().text_sm().child(video)).child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(job.source_url.clone()),
            ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{stage} · {status}")),
        )
        .into_any_element()
}

fn log_line(text: String, cx: &Context<Workspace>) -> gpui::Div {
    div()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(text)
}

/// A failure in the log: title, cause and action, with the raw error under
/// "Show details".
fn failure_line(failure: &Failure, cx: &Context<Workspace>) -> AnyElement {
    v_flex()
        .child(
            log_line(failure.title.clone(), cx)
                .font_semibold()
                .text_color(cx.theme().danger),
        )
        .child(log_line(
            format!("{} {}.", failure.cause, failure.action),
            cx,
        ))
        .when(!failure.details.is_empty(), |this| {
            this.child(
                log_line(format!("Show details: {}", failure.details), cx)
                    .text_color(cx.theme().muted_foreground),
            )
        })
        .into_any_element()
}
