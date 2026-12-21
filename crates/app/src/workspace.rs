//! The main window: a top bar card (mark, link field, navigation, Facebook
//! chip) over a grid of cards. It renders the core's read model and turns ⌘V,
//! or Enter in the link field, into the add-links command.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState, Paste, TextareaState};
use gpui_component::notification::Notification;
use gpui_component::{Sizable as _, WindowExt as _, h_flex, v_flex};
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
use crate::theme::{GAP, Palette};
use crate::tools_view::{ToolsWorker, render_tools_progress, render_tools_settings};
use crate::ui::{self, placeholder, titled_card};

mod claude_settings;
mod facebook_settings;
mod general_settings;
mod history_view;
mod library_settings;
mod rewrite;
mod schedule_picker;
mod stats_view;

use claude_settings::ClaudeSettings;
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
}

pub struct Workspace {
    /// The core, or the failure that stopped it opening.
    pipeline: Result<Pipeline<SqliteStore>, Failure>,
    section: Section,
    focus_handle: FocusHandle,
    /// The top bar's link field; Enter adds its links like ⌘V does.
    links: Entity<InputState>,
    _links_entered: Subscription,
    tools: ToolsWorker,
    facebook_settings: FacebookSettings,
    general_settings: GeneralSettings,
    claude_settings: ClaudeSettings,
    versions: rewrite::Versions,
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
    /// The inline preview player of the shown Job, once it's fetched.
    preview: Option<(JobId, Entity<crate::player::InlinePlayer>)>,
    /// Failures whose raw details the Owner opened with "Show details".
    shown_details: std::collections::HashSet<u64>,
}

impl Workspace {
    pub fn new(
        pipeline: Result<Pipeline<SqliteStore>, Failure>,
        tools: ManagedTools,
        jobs: JobWorker,
        claude: vidpipe_engine_claude::ClaudeCode,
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
        let claude_settings = ClaudeSettings::new(claude, &settings, window, cx);
        let links =
            cx.new(|cx| InputState::new(window, cx).placeholder("Paste TikTok or YouTube links…"));
        let _links_entered = cx.subscribe_in(
            &links,
            window,
            |this, links, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = links.read(cx).value().to_string();
                    if this.add_links(text, window, cx) {
                        links.update(cx, |links, cx| links.set_value("", window, cx));
                    }
                }
            },
        );
        let mut this = Self {
            pipeline,
            section: Section::Queue,
            focus_handle,
            links,
            _links_entered,
            tools: ToolsWorker::new(tools),
            facebook_settings,
            general_settings,
            claude_settings,
            versions: Default::default(),
            jobs,
            history,
            shown_details: Default::default(),
            stats_period: vidpipe_core::StatsPeriod::default(),
            selected: None,
            description: None,
            schedule: None,
            preview: None,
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
        this.refresh_claude_account(cx);
        // Claude usage on launch and every 5 minutes: /usage is free.
        this.refresh_claude_limits(cx);
        cx.spawn(async move |workspace, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(300))
                    .await;
                let polled = workspace.update(cx, |this, cx| this.refresh_claude_limits(cx));
                if polled.is_err() {
                    break;
                }
            }
        })
        .detach();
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
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.add_links(text, window, cx);
        }
    }

    /// Adds the TikTok links in `text` to the Queue. Says whether anything
    /// was added, so the link field can clear.
    fn add_links(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Ok(pipeline) = &mut self.pipeline else {
            return false;
        };
        let mut added = false;
        for event in pipeline.execute(Command::AddLinks { text }) {
            match event {
                Event::Notice(notice) => {
                    window.push_notification(Notification::warning(notice.message()), cx)
                }
                Event::Failed(failure) => window.push_notification(
                    Notification::error(failure.cause.clone()).title(failure.title.clone()),
                    cx,
                ),
                Event::JobAdded(_) => added = true,
                other => self.start_work(other, cx),
            }
        }
        cx.notify();
        added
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

    /// The top bar card: mark and name, the link field, navigation and the
    /// Facebook chip.
    fn render_top_bar(&self, model: Option<&ReadModel>, cx: &mut Context<Self>) -> AnyElement {
        let tabs = Section::ALL.map(|section| {
            let active = self.section == section;
            div()
                .id(("nav", section as usize))
                .px_3()
                .py_1()
                .text_sm()
                .rounded(crate::theme::CONTROL_RADIUS)
                .border_1()
                .cursor_pointer()
                .when(active, |this| {
                    this.border_color(Palette::white())
                        .text_color(Palette::white())
                })
                .when(!active, |this| {
                    this.border_color(gpui::transparent_black())
                        .text_color(Palette::muted())
                        .hover(|s| s.text_color(Palette::text()))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.section = section;
                    cx.notify();
                }))
                .child(section.label())
        });
        let link_field = div().w(px(340.)).flex_none().child(
            Input::new(&self.links)
                .small()
                .prefix(
                    gpui_component::Icon::new(gpui_component::IconName::Plus)
                        .text_color(Palette::muted()),
                )
                .suffix(ui::key_hint("⌘V")),
        );
        ui::card()
            .flex_none()
            .child(
                h_flex()
                    .h(px(52.))
                    .px_3()
                    .gap_4()
                    .child(
                        h_flex().flex_none().gap_2().child(ui::mark()).child(
                            div()
                                .text_size(px(16.))
                                .text_color(Palette::white())
                                .child(crate::theme::APP_NAME),
                        ),
                    )
                    .child(link_field)
                    .child(h_flex().gap_1().children(tabs))
                    .child(div().flex_1())
                    .child(self.render_claude_button(cx))
                    .child(self.render_account_chip(model, cx)),
            )
            .into_any_element()
    }

    /// The connected Facebook account and Default Page, or Connect Facebook.
    fn render_account_chip(&self, model: Option<&ReadModel>, cx: &mut Context<Self>) -> AnyElement {
        let facebook = model.map(|m| &m.facebook);
        let Some((facebook, account)) = facebook.and_then(|f| Some((f, f.account.as_ref()?)))
        else {
            return Button::new("top-connect-facebook")
                .small()
                .outline()
                .label("Connect Facebook")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.section = Section::Settings;
                    cx.notify();
                }))
                .into_any_element();
        };
        let page = facebook
            .default_page
            .as_ref()
            .and_then(|id| facebook.pages.iter().find(|p| &p.id == id))
            .map_or_else(|| "No Default Page".to_owned(), |p| p.name.clone());
        let initial = account
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        h_flex()
            .id("account-chip")
            .flex_none()
            .gap_2()
            .pl_1()
            .pr_3()
            .py_1()
            .rounded(crate::theme::CONTROL_RADIUS)
            .border_1()
            .border_color(Palette::border())
            .cursor_pointer()
            .hover(|s| s.border_color(Palette::border_strong()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.section = Section::Settings;
                cx.notify();
            }))
            .child(
                div()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .bg(Palette::raised())
                    .border_1()
                    .border_color(Palette::border_strong())
                    .text_sm()
                    .text_color(Palette::white())
                    .child(initial),
            )
            .child(
                v_flex()
                    .child(
                        div()
                            .text_xs()
                            .text_color(Palette::white())
                            .child(account.name.clone()),
                    )
                    .child(ui::label(page)),
            )
            .into_any_element()
    }

    /// The Queue card: one dense row per Job, with its status tag.
    fn render_queue(&self, model: Option<&ReadModel>, cx: &mut Context<Self>) -> AnyElement {
        let body =
            match model {
                Some(model) if !model.queue.is_empty() => {
                    let shown = self.shown_job(model).map(|j| j.id);
                    let now = self.now();
                    v_flex()
                        .id("queue")
                        .size_full()
                        .overflow_y_scroll()
                        .children(model.queue.iter().enumerate().map(|(index, job)| {
                            render_job(job, index, shown == Some(job.id), now, cx)
                        }))
                        .into_any_element()
                }
                Some(_) => placeholder(
                    "Press ⌘V, or paste into the link field, to add TikTok or YouTube links.",
                ),
                None => placeholder("Relay couldn't start. See the log below."),
            };
        let count = model.map_or(0, |m| m.queue.len());
        let review = model.map_or(0, |m| {
            m.queue
                .iter()
                .filter(|j| j.status == JobStatus::ReadyForReview)
                .count()
        });
        let right = h_flex()
            .gap_2()
            .child(ui::label(format!("{count} Jobs")))
            .when(review > 0, |this| {
                this.child(ui::tag(format!("{review} to review"), Palette::white()))
            })
            .into_any_element();
        titled_card("Queue", Some(right), body)
            .flex_1()
            .into_any_element()
    }

    /// The Queue view: banners, the Queue and Log/Progress on the left;
    /// Details and Post options on the right.
    fn render_queue_view(&self, model: Option<&ReadModel>, cx: &mut Context<Self>) -> AnyElement {
        let banners = model.map(|m| m.banners()).unwrap_or_default();
        let editor = self.description.as_ref().map(|(_, state, _)| state);
        let preview = self.preview.as_ref().map(|(_, player)| player.clone());
        let shown = model.and_then(|m| Some((m, self.shown_job(m)?)));
        let details = match shown {
            Some((model, job)) => {
                let rewrite = self.render_rewrite(job, cx);
                render_job_details(job, model, self.now(), editor, rewrite, preview, cx)
            }
            None => placeholder("Select a Job."),
        };
        let details_title = shown.map_or_else(|| "Details".into(), |(_, job)| video_label(job));
        let post_options = match shown {
            Some((model, job)) if job.reviewable() => {
                let range = self
                    .pipeline
                    .as_ref()
                    .ok()
                    .and_then(|p| p.schedule_window(job.id));
                let picker = self.schedule.as_ref().map(|(_, state, _)| state);
                render_publish_controls(job, model, range, picker, cx)
            }
            _ => placeholder("Page and schedule appear at Review."),
        };
        h_flex()
            .flex_1()
            .min_h_0()
            .items_start()
            .gap(GAP)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(GAP)
                    .children(
                        model.and_then(|m| library_settings::render_library_banner(&m.library, cx)),
                    )
                    .children(banners.iter().map(|b| render_banner(b, cx)))
                    .child(self.render_queue(model, cx))
                    .child(self.render_bottom(cx)),
            )
            .child(
                v_flex()
                    .w(px(380.))
                    .flex_none()
                    .h_full()
                    .gap(GAP)
                    .child(
                        titled_card(
                            details_title,
                            None,
                            // Scrolls, so the Description editor stays
                            // reachable when Post options grows.
                            div()
                                .id("details-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .child(details),
                        )
                        .flex_1(),
                    )
                    .child(
                        titled_card("Post options", None, post_options)
                            .flex_none()
                            .min_h(px(250.)),
                    ),
            )
            .into_any_element()
    }

    /// Every other view: one area of cards.
    fn render_section(&self, model: Option<&ReadModel>, cx: &mut Context<Self>) -> AnyElement {
        let Some(model) = model else {
            return self.render_queue_view(None, cx);
        };
        match self.section {
            Section::Queue => self.render_queue_view(Some(model), cx),
            Section::History => self.render_history(model, cx),
            Section::Stats => self.render_stats(model, cx),
            Section::Settings => {
                let general = self.render_general_settings(&model.settings, cx);
                let claude = self.render_claude_settings(&model.settings, cx);
                let facebook = self.render_facebook_settings(&model.facebook, cx);
                let library = library_settings::render_library_settings(&model.library, cx);
                let tools = render_tools_settings(&model.tools, cx);
                div()
                    .id("settings")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        h_flex()
                            .items_start()
                            .gap(GAP)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(GAP)
                                    .child(titled_card("General", None, general))
                                    .child(titled_card("Library", None, library))
                                    .child(titled_card("Tools", None, tools)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(GAP)
                                    .child(titled_card("Facebook", None, facebook))
                                    .child(titled_card("Claude", None, claude)),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    /// The time now by the core's clock.
    fn now(&self) -> std::time::SystemTime {
        self.pipeline
            .as_ref()
            .map_or_else(|_| std::time::SystemTime::now(), |p| p.now())
    }

    /// The Job in the Details panel: the selected one, or the first at Review.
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
            return placeholder("Nothing running.");
        };
        let model = pipeline.read_model();
        let tools = render_tools_progress(&model.tools, cx);
        let job = model
            .queue
            .iter()
            .find(|j| j.status == JobStatus::Running)
            .map(|job| render_job_progress(job, pipeline.now(), cx));
        if tools.is_none() && job.is_none() {
            return placeholder("Nothing running.");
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
                    .map(|n| log_line(n.message()).into_any_element());
                alerts.chain(notices).collect()
            }
            Err(failure) => vec![failure_line(failure, &self.shown_details, cx)],
        };
        let count = lines.len();
        let log = if lines.is_empty() {
            placeholder("No messages yet.")
        } else {
            div()
                .id("log-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(v_flex().gap_2().children(lines))
                .into_any_element()
        };
        h_flex()
            .flex_none()
            .h(px(180.))
            .gap(GAP)
            .child(
                titled_card(
                    "Log",
                    Some(
                        ui::label(if count == 1 {
                            "1 message".to_owned()
                        } else {
                            format!("{count} messages")
                        })
                        .into_any_element(),
                    ),
                    log,
                )
                .flex_1()
                .h_full(),
            )
            .child(
                titled_card("Progress", None, self.render_progress(cx))
                    .w(px(320.))
                    .flex_none()
                    .h_full(),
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

impl Workspace {
    /// Keeps a preview player for the shown Job once it has a file; a new
    /// Job gets a new player (dropping the old one stops it).
    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .pipeline
            .as_ref()
            .ok()
            .and_then(|p| self.shown_job(p.read_model()))
            .and_then(|job| Some((job.id, job.info.clone()?)));
        let Some((id, info)) = shown else {
            self.preview = None;
            return;
        };
        if matches!(&self.preview, Some((showing, _)) if *showing == id) {
            return;
        }
        // The poster is shown at the video's own shape, letterboxed in black.
        let ratio = match info.aspect_ratio() {
            r if r > 0.0 => r.min(1.2) as f32,
            _ => 9. / 16.,
        };
        let player = cx.new(|_| crate::player::InlinePlayer::new(info.file, info.poster, ratio));
        self.preview = Some((id, player));
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_description_editor(window, cx);
        self.sync_schedule_picker(window, cx);
        self.sync_preview(cx);
        let model = self.pipeline.as_ref().ok().map(|p| p.read_model());
        let top = self.render_top_bar(model, cx);
        let body = self.render_section(model, cx);
        v_flex()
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
            .bg(Palette::canvas())
            .text_color(Palette::text())
            .p(GAP)
            .gap(GAP)
            .child(top)
            .child(body)
    }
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

/// A banner card above the Queue for every Job that failed one way, with
/// its primary action.
fn render_banner(banner: &Banner, cx: &Context<Workspace>) -> AnyElement {
    let id = banner.jobs[0].0;
    let action = banner.action;
    let button = action.label().map(|label| {
        let jobs = banner.jobs.clone();
        Button::new(("banner-action", id))
            .small()
            .outline()
            .label(label)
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
    banner_card(
        Palette::bad(),
        banner.title(),
        format!("{} {}.", banner.failure.cause, banner.failure.action),
        button.map(|b| b.into_any_element()),
    )
}

/// A banner: a card with a coloured outline, a status dot, the title in
/// that colour, the explanation in muted text and an action on the right.
pub fn banner_card(
    color: gpui::Hsla,
    title: impl Into<gpui::SharedString>,
    text: impl Into<gpui::SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    ui::card()
        .flex_none()
        .border_color(color.opacity(0.45))
        .child(
            h_flex()
                .justify_between()
                .gap_3()
                .px_3()
                .py_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_3()
                        .child(div().flex_none().size(px(8.)).rounded(px(1.)).bg(color))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(crate::theme::TITLE_SIZE)
                                        .text_color(color)
                                        .child(title.into()),
                                )
                                .child(ui::label(text)),
                        ),
                )
                .children(action),
        )
        .into_any_element()
}

/// A waiting Job being dragged to a new place in the Queue.
#[derive(Clone)]
struct DraggedJob {
    id: JobId,
    label: gpui::SharedString,
}

impl Render for DraggedJob {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(crate::theme::CONTROL_RADIUS)
            .bg(Palette::raised())
            .border_1()
            .border_color(Palette::white())
            .text_sm()
            .text_color(Palette::white())
            .opacity(0.9)
            .child(self.label.clone())
    }
}

/// The colour of a Job's status tag: white for the Owner's turn, green for
/// done, red for failed, muted for the rest.
fn status_color(job: &Job, now: std::time::SystemTime) -> gpui::Hsla {
    use vidpipe_core::DisplayStatus;
    match job.display_status(now) {
        DisplayStatus::ReadyForReview | DisplayStatus::Running => Palette::white(),
        DisplayStatus::Done | DisplayStatus::Scheduled => Palette::good(),
        DisplayStatus::Failed => Palette::bad(),
        DisplayStatus::WaitingForConnection | DisplayStatus::WaitingToRetry => Palette::warning(),
        DisplayStatus::Waiting | DisplayStatus::Cancelled => Palette::muted(),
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
        .drag_over::<DraggedJob>(|style, _, _, _| style.border_t_2().border_color(Palette::white()))
        .on_drop(cx.listener(move |this, dragged: &DraggedJob, _, cx| {
            this.send(
                Command::MoveJob {
                    job: dragged.id,
                    to: index,
                },
                cx,
            )
        }))
        .gap_3()
        .px_2()
        .py(px(7.))
        .border_b_1()
        .border_color(Palette::border())
        .when(shown, |this| this.bg(Palette::raised()))
        .when(!shown, |this| this.hover(|s| s.bg(Palette::hover())))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.selected = Some(id);
            cx.notify();
        }))
        .child(
            div()
                .flex_none()
                .w(px(2.))
                .h(px(16.))
                .when(shown, |this| this.bg(Palette::white())),
        )
        .child(
            div()
                .flex_none()
                .w(px(20.))
                .text_xs()
                .text_color(Palette::muted())
                .child(format!("{:02}", index + 1)),
        )
        .child(
            div()
                .flex_none()
                .w(px(200.))
                .text_sm()
                .text_color(if shown {
                    Palette::white()
                } else {
                    Palette::text()
                })
                .child(video_label(job)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_xs()
                .text_color(Palette::muted())
                .child(job.source_url.clone()),
        )
        .child(ui::tag(stage_and_status(job, now), status_color(job, now)))
        .into_any_element()
}

fn log_line(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_xs()
        .text_color(Palette::text())
        .child(text.into())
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
        .gap_0p5()
        .child(
            h_flex()
                .gap_2()
                .child(ui::tag("ERR", Palette::bad()))
                .child(log_line(failure.title.clone()).text_color(Palette::bad())),
        )
        .child(
            div()
                .text_xs()
                .text_color(Palette::muted())
                .child(ui::linked_text(
                    ("failure-text", key),
                    format!("{} {}.", failure.cause, failure.action),
                )),
        )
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
                    log_line(failure.details.clone())
                        .p_2()
                        .rounded(crate::theme::CONTROL_RADIUS)
                        .bg(Palette::raised())
                        .text_color(Palette::muted()),
                )
            })
        })
        .into_any_element()
}
