//! The main window: a sidebar, a central workspace, a right-hand panel and a
//! bottom panel, all fixed. It renders the core's read model and turns ⌘V into
//! the add-links command.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, Paste, TextareaState};
use gpui_component::notification::Notification;
use gpui_component::sidebar::{Sidebar, SidebarMenu, SidebarMenuItem};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use std::time::Duration;

use gpui_component::button::{Button, ButtonVariants as _};
use vidpipe_core::{
    Banner, BannerAction, Command, Event, Failure, Job, JobId, JobStatus, Pipeline, ReadModel,
};
use vidpipe_fetcher_ytdlp::connection::is_online;
use vidpipe_fetcher_ytdlp::tools::ManagedTools;
use vidpipe_store_sqlite::SqliteStore;

use crate::job_view::{
    JobWorker, render_job_details, render_job_progress, render_publish_controls, stage_and_status,
    video_label,
};
use crate::menus::{
    CancelJob, Minimize, MoveJobDown, MoveJobUp, NextForReview, PreviousForReview, RemoveJob,
    WORKSPACE, Zoom,
};
use crate::tools_view::{ToolsWorker, render_tools_progress, render_tools_settings};

mod facebook_settings;
mod general_settings;
mod history_view;
mod library_settings;
mod schedule_picker;
mod stats_view;

use facebook_settings::FacebookSettings;
use general_settings::GeneralSettings;
use history_view::HistoryView;
pub use history_view::local_time;
use schedule_picker::SchedulePicker;
pub use schedule_picker::first_offer;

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
    general_settings: GeneralSettings,
    jobs: JobWorker,
    history: HistoryView,
    /// The Stats view's buckets: day, week or month.
    stats_period: vidpipe_core::StatsPeriod,
    /// The Job shown in the Details panel. Without one, the first Job at
    /// Review is shown.
    selected: Option<JobId>,
    /// The Description editor of the Job at Review in the Details panel.
    description: Option<(JobId, Entity<TextareaState>, Subscription)>,
    /// The date and time picker of the scheduled Job at Review.
    schedule: Option<SchedulePicker>,
    /// Failures whose raw details the Owner opened with "Show details".
    shown_details: std::collections::HashSet<u64>,
}

impl Workspace {
    pub fn new(
        pipeline: Result<Pipeline<SqliteStore>, Failure>,
        tools: ManagedTools,
        jobs: JobWorker,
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
        let settings = pipeline
            .as_ref()
            .map(|p| p.read_model().settings.clone())
            .unwrap_or_default();
        let general_settings = GeneralSettings::new(&settings, window, cx);
        let history = HistoryView::new(window, cx);
        let mut this = Self {
            pipeline,
            section: Section::Queue,
            focus_handle,
            tools: ToolsWorker::new(tools),
            facebook_settings,
            general_settings,
            jobs,
            history,
            shown_details: Default::default(),
            stats_period: vidpipe_core::StatsPeriod::default(),
            selected: None,
            description: None,
            schedule: None,
        };
        // Redraw every minute so scheduled posts turn published on time.
        cx.spawn(async move |workspace, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if workspace.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Install missing tools and check for updates on every launch.
        this.send(Command::CheckTools, cx);
        // Measure the Library against its size cap on every launch.
        this.send(Command::CheckLibrary, cx);
        this
    }

    /// Sends a command that needs no window, and starts any background work
    /// it asks for. Failures land in the log through the read model's alerts.
    pub fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        let Ok(pipeline) = &mut self.pipeline else {
            return;
        };
        for event in pipeline.execute(command) {
            self.start_work(event, cx);
        }
        cx.notify();
    }

    /// Starts the background work an Event asks for, if any.
    fn start_work(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::ToolsRunRequested(run) => self.tools.clone().start(run, cx),
            Event::FetchRequested(request) => self.jobs.fetch(request, cx),
            Event::TransformRequested(request) => self.jobs.transform(request, cx),
            Event::ConnectionLost => watch_connection(cx),
            Event::PublishRequested(request) => self.jobs.publish(request, cx),
            Event::OpenBrowser { url } => cx.open_url(&url),
            Event::LibraryFolderChanged(folder) => self.jobs.move_library(folder),
            Event::RetryLater { at } => retry_at(at, cx),
            Event::JobCancelled(id) => self.jobs.cancel(id),
            Event::JobRemoved(id) if self.selected == Some(id) => self.selected = None,
            _ => {}
        }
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
                other => self.start_work(other, cx),
            }
        }
        cx.notify();
    }

    /// The Job the Queue shortcuts act on: the one in the Details panel.
    fn shortcut_target(&self) -> Option<JobId> {
        let model = self.pipeline.as_ref().ok()?.read_model();
        self.shown_job(model).map(|j| j.id)
    }

    fn step_review(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Ok(pipeline) = &self.pipeline else {
            return;
        };
        let model = pipeline.read_model();
        let current = self.shortcut_target();
        let next = if forward {
            model.next_for_review(current)
        } else {
            model.previous_for_review(current)
        };
        if let Some(id) = next {
            self.selected = Some(id);
            self.section = Section::Queue;
            cx.notify();
        }
    }

    fn on_job_shortcut(&mut self, make: fn(JobId) -> Command, cx: &mut Context<Self>) {
        if let Some(id) = self.shortcut_target() {
            self.send(make(id), cx);
        }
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
        let body =
            match (self.section, model) {
                (Section::Queue, Some(model)) if !model.queue.is_empty() => {
                    let shown = self.shown_job(model).map(|j| j.id);
                    let now = self.now();
                    v_flex()
                        .id("queue")
                        .size_full()
                        .overflow_y_scroll()
                        .gap_1()
                        .children(model.queue.iter().enumerate().map(|(index, job)| {
                            render_job(job, index, shown == Some(job.id), now, cx)
                        }))
                        .into_any_element()
                }
                (Section::History, Some(model)) => self.render_history(model, cx),
                (Section::Stats, Some(model)) => self.render_stats(model, cx),
                (Section::Queue, Some(_)) => placeholder("Press ⌘V to paste TikTok links.", cx),
                (Section::Settings, Some(model)) => v_flex()
                    .id("settings")
                    .size_full()
                    .overflow_y_scroll()
                    .gap_6()
                    .child(self.render_general_settings(&model.settings, cx))
                    .child(self.render_facebook_settings(&model.facebook, cx))
                    .child(library_settings::render_library_settings(
                        &model.library,
                        cx,
                    ))
                    .child(render_tools_settings(&model.tools, cx))
                    .into_any_element(),
                (_, None) => placeholder("vidpipe couldn't start. See the log below.", cx),
            };
        let banners = match (self.section, model) {
            (Section::Queue, Some(model)) => model.banners(),
            _ => Vec::new(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(model.and_then(|m| library_settings::render_library_banner(&m.library, cx)))
            .children(banners.iter().map(|b| render_banner(b, cx)))
            .child(panel(self.section.label(), body, cx).flex_1())
            .into_any_element()
    }

    /// The Job in the Details panel: the selected one, or the first at Review.
    /// The time now by the core's clock.
    fn now(&self) -> std::time::SystemTime {
        self.pipeline
            .as_ref()
            .map_or_else(|_| std::time::SystemTime::now(), |p| p.now())
    }

    fn shown_job<'a>(&self, model: &'a ReadModel) -> Option<&'a Job> {
        self.selected
            .and_then(|id| model.queue.iter().find(|j| j.id == id))
            .or_else(|| {
                model
                    .queue
                    .iter()
                    .find(|j| j.status == JobStatus::ReadyForReview)
            })
    }

    fn render_progress(&self, cx: &Context<Self>) -> AnyElement {
        let Ok(pipeline) = &self.pipeline else {
            return placeholder("Nothing running.", cx);
        };
        let model = pipeline.read_model();
        let tools = render_tools_progress(&model.tools, cx);
        let job = model
            .queue
            .iter()
            .find(|j| j.status == JobStatus::Running)
            .map(|job| render_job_progress(job, pipeline.now(), cx));
        if tools.is_none() && job.is_none() {
            return placeholder("Nothing running.", cx);
        }
        v_flex()
            .gap_2()
            .children(tools)
            .children(job)
            .into_any_element()
    }

    fn render_bottom(&self, cx: &Context<Self>) -> AnyElement {
        let lines: Vec<AnyElement> = match &self.pipeline {
            Ok(pipeline) => {
                let model = pipeline.read_model();
                let alerts = model
                    .alerts
                    .iter()
                    .map(|f| failure_line(f, &self.shown_details, cx));
                let notices = model
                    .notices
                    .iter()
                    .map(|n| log_line(n.message(), cx).into_any_element());
                alerts.chain(notices).collect()
            }
            Err(failure) => vec![failure_line(failure, &self.shown_details, cx)],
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
                panel("Progress", self.render_progress(cx), cx)
                    .w(px(320.))
                    .border_l_1()
                    .border_color(cx.theme().border),
            )
            .into_any_element()
    }
}

impl Workspace {
    /// Keeps a Description editor for the shown Job while it's at Review.
    /// Every edit is sent to the core, which saves it.
    fn sync_description_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .pipeline
            .as_ref()
            .ok()
            .and_then(|p| self.shown_job(p.read_model()))
            .filter(|job| job.reviewable())
            .and_then(|job| Some((job.id, job.info.as_ref()?.description.clone())));
        let Some((id, text)) = shown else {
            self.description = None;
            return;
        };
        if matches!(&self.description, Some((editing, _, _)) if *editing == id) {
            return;
        }
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .default_value(text)
        });
        let subscription = cx.subscribe_in(
            &state,
            window,
            move |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let description = state.read(cx).value().to_string();
                    this.send(
                        Command::EditDescription {
                            job: id,
                            description,
                        },
                        cx,
                    );
                }
            },
        );
        self.description = Some((id, state, subscription));
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_description_editor(window, cx);
        self.sync_schedule_picker(window, cx);
        let model = self.pipeline.as_ref().ok().map(|p| p.read_model());
        let center = self.render_center(model, cx);
        let editor = self.description.as_ref().map(|(_, state, _)| state);
        let details = match model.and_then(|m| Some((m, self.shown_job(m)?))) {
            Some((model, job)) => render_job_details(job, model, self.now(), editor, cx),
            None => placeholder("Select a Job.", cx),
        };
        let post_options = match model.and_then(|m| Some((m, self.shown_job(m)?))) {
            Some((model, job)) if job.reviewable() => {
                let range = self
                    .pipeline
                    .as_ref()
                    .ok()
                    .and_then(|p| p.schedule_window(job.id));
                let picker = self.schedule.as_ref().map(|(_, state, _)| state);
                render_publish_controls(job, model, range, picker, cx)
            }
            _ => placeholder("Page and schedule appear at Review.", cx),
        };
        let bottom = self.render_bottom(cx);
        h_flex()
            .id("workspace")
            .key_context(WORKSPACE)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &NextForReview, _, cx| this.step_review(true, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousForReview, _, cx| this.step_review(false, cx)),
            )
            .on_action(cx.listener(|this, _: &MoveJobUp, _, cx| {
                this.on_job_shortcut(Command::MoveJobEarlier, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveJobDown, _, cx| {
                this.on_job_shortcut(Command::MoveJobLater, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelJob, _, cx| {
                this.on_job_shortcut(Command::CancelJob, cx)
            }))
            .on_action(cx.listener(|this, _: &RemoveJob, _, cx| {
                this.on_job_shortcut(Command::RemoveJob, cx)
            }))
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
                                    panel(
                                        "Details",
                                        // Scrolls, so the Description editor stays
                                        // reachable when Post options grows.
                                        div()
                                            .id("details-scroll")
                                            .size_full()
                                            .overflow_y_scroll()
                                            .child(details)
                                            .into_any_element(),
                                        cx,
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    panel("Post options", post_options, cx)
                                        .h_auto()
                                        .min_h(px(250.))
                                        .flex_none()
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
        .child(div().flex_1().min_h_0().p_3().overflow_hidden().child(body))
}

fn placeholder(text: &'static str, cx: &Context<Workspace>) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// Checks the connection every few seconds until it's back, then tells the
/// pipeline so waiting Jobs carry on.
fn watch_connection(cx: &mut Context<Workspace>) {
    cx.spawn(async move |workspace, cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            if cx.background_executor().spawn(async { is_online() }).await {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.send(Command::ConnectionRestored, cx)
                });
                break;
            }
        }
    })
    .detach();
}

/// Sends [`Command::RetryDue`] at `at`, so a rate-limited publish retries.
fn retry_at(at: std::time::SystemTime, cx: &mut Context<Workspace>) {
    let wait = at
        .duration_since(std::time::SystemTime::now())
        .unwrap_or_default();
    cx.spawn(async move |workspace, cx| {
        cx.background_executor().timer(wait).await;
        let _ = workspace.update(cx, |workspace, cx| workspace.send(Command::RetryDue, cx));
    })
    .detach();
}

/// A banner across the top of the Queue for every Job that failed one way,
/// with its primary action.
fn render_banner(banner: &Banner, cx: &Context<Workspace>) -> AnyElement {
    let id = banner.jobs[0].0;
    let action = banner.action;
    let button = action.label().map(|label| {
        let jobs = banner.jobs.clone();
        Button::new(("banner-action", id))
            .label(label)
            .when(action != BannerAction::Retry, |b| b.danger())
            .on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| match action {
                    BannerAction::None => {}
                    // Settings has the Connect Facebook button; once connected,
                    // the Jobs retry by themselves.
                    BannerAction::ConnectFacebook | BannerAction::ReconnectFacebook => {
                        this.section = Section::Settings;
                        cx.notify();
                    }
                    BannerAction::UpdateToolsAndRetry => {
                        this.send(Command::UpdateToolsAndRetry, cx)
                    }
                    BannerAction::Retry => {
                        for &job in &jobs {
                            this.send(Command::RetryJob(job), cx);
                        }
                    }
                }),
            )
    });
    h_flex()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().danger)
        .bg(cx.theme().danger.opacity(0.12))
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(cx.theme().danger)
                        .child(banner.title()),
                )
                .child(div().text_xs().child(format!(
                    "{} {}.",
                    banner.failure.cause, banner.failure.action
                ))),
        )
        .children(button)
        .into_any_element()
}

/// A waiting Job being dragged to a new place in the Queue.
#[derive(Clone)]
struct DraggedJob {
    id: JobId,
    label: gpui::SharedString,
}

impl Render for DraggedJob {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().accent)
            .text_sm()
            .opacity(0.9)
            .child(self.label.clone())
    }
}

fn render_job(
    job: &Job,
    index: usize,
    shown: bool,
    now: std::time::SystemTime,
    cx: &Context<Workspace>,
) -> AnyElement {
    let id = job.id;
    let failed = job.status == JobStatus::Failed;
    let waiting = job.status == JobStatus::Waiting;
    let dragged = DraggedJob {
        id,
        label: video_label(job),
    };
    h_flex()
        .id(("job", job.id.0))
        .when(waiting, |this| {
            this.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        })
        // Dropping a waiting Job here puts it in this Job's place.
        .drag_over::<DraggedJob>(|style, _, _, cx| {
            style.border_t_2().border_color(cx.theme().primary)
        })
        .on_drop(cx.listener(move |this, dragged: &DraggedJob, _, cx| {
            this.send(
                Command::MoveJob {
                    job: dragged.id,
                    to: index,
                },
                cx,
            )
        }))
        .justify_between()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(if shown {
            cx.theme().accent
        } else {
            cx.theme().muted
        })
        .when(failed, |this| {
            this.border_l_4()
                .border_color(cx.theme().danger)
                .bg(cx.theme().danger.opacity(0.12))
        })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.selected = Some(id);
            cx.notify();
        }))
        .child(
            v_flex()
                .min_w_0()
                .child(div().text_sm().child(video_label(job)))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(job.source_url.clone()),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(if failed {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                })
                .child(stage_and_status(job, now)),
        )
        .into_any_element()
}

fn log_line(text: String, cx: &Context<Workspace>) -> gpui::Div {
    div()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(text)
}

/// A failure in the log: title, cause and action, with the raw error behind
/// a "Show details" toggle. `shown` holds the failures whose details are open.
fn failure_line(
    failure: &Failure,
    shown: &std::collections::HashSet<u64>,
    cx: &Context<Workspace>,
) -> AnyElement {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    failure.hash(&mut hasher);
    let key = hasher.finish();
    let open = shown.contains(&key);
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
                h_flex().child(
                    Button::new(("show-details", key))
                        .xsmall()
                        .ghost()
                        .label(if open { "Hide details" } else { "Show details" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.shown_details.remove(&key) {
                                this.shown_details.insert(key);
                            }
                            cx.notify();
                        })),
                ),
            )
            .when(open, |this| {
                this.child(
                    log_line(failure.details.clone(), cx).text_color(cx.theme().muted_foreground),
                )
            })
        })
        .into_any_element()
}
