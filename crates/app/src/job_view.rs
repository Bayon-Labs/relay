//! The background tasks that fetch, transform and publish Jobs when the core
//! asks, the Job's line in the bottom Progress panel, and the Review details.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use futures::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::date_picker::{DatePicker, DatePickerState};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use vidpipe_core::{
    Command, DisplayStatus, FetchRequest, Fetcher, HistoryEntry, Job, JobId, JobStatus,
    PageAvailability, PostType, PublishRequest, Publisher, ReadModel, ScheduleWindow, Stage, Stop,
    Transform, TransformProgress, TransformRequest, VideoRef, run_fetch, run_publish,
    run_transform,
};

use vidpipe_fetcher_ytdlp::fetch::FetchStopper;

use crate::theme::{CONTROL_RADIUS, Palette};
use crate::ui;
use crate::workspace::{Workspace, first_offer, local_time};

/// Makes a fetcher that saves into a given Library folder.
type FetcherFor = dyn Fn(PathBuf) -> Box<dyn Fetcher>;

/// Runs fetches, Transforms and publishes off the UI thread. Clones share
/// the workers.
#[derive(Clone)]
pub struct JobWorker {
    fetcher: Arc<Mutex<Box<dyn Fetcher>>>,
    transforms: Arc<Vec<Mutex<Box<dyn Transform>>>>,
    publisher: Arc<Mutex<Box<dyn Publisher>>>,
    /// Makes a fetcher that saves into a given Library folder.
    fetcher_for: Option<Arc<FetcherFor>>,
    /// Stops the running fetch, which is `fetching`'s, when it's cancelled.
    stopper: Option<FetchStopper>,
    fetching: Arc<Mutex<Option<JobId>>>,
    /// The last Transform's Job, and what stops it.
    transforming: Arc<Mutex<Option<(JobId, Stop)>>>,
}

impl JobWorker {
    pub fn new(
        fetcher: Box<dyn Fetcher>,
        transforms: Vec<Box<dyn Transform>>,
        publisher: Box<dyn Publisher>,
    ) -> Self {
        Self {
            fetcher: Arc::new(Mutex::new(fetcher)),
            transforms: Arc::new(transforms.into_iter().map(Mutex::new).collect()),
            publisher: Arc::new(Mutex::new(publisher)),
            fetcher_for: None,
            stopper: None,
            fetching: Arc::default(),
            transforming: Arc::default(),
        }
    }

    /// How to stop a running fetch when its Job is cancelled.
    pub fn with_fetch_stopper(mut self, stopper: FetchStopper) -> Self {
        self.stopper = Some(stopper);
        self
    }

    /// The Job `id` was cancelled: stop its fetch or Transform if one's
    /// running. (A running publish can't be cancelled.)
    pub fn cancel(&self, id: JobId) {
        let transforming = self.transforming.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((job, stop)) = &*transforming
            && *job == id
        {
            stop.store(true, Ordering::Relaxed);
        }
        let fetching = self.fetching.lock().unwrap_or_else(|e| e.into_inner());
        if *fetching == Some(id)
            && let Some(stopper) = &self.stopper
        {
            stopper.stop();
        }
    }

    /// How to make a fetcher for a new Library folder.
    pub fn with_fetcher_for(
        mut self,
        make: impl Fn(PathBuf) -> Box<dyn Fetcher> + 'static,
    ) -> Self {
        self.fetcher_for = Some(Arc::new(make));
        self
    }

    /// Later fetches save into `folder`. A fetch already running finishes
    /// where it started.
    pub fn move_library(&mut self, folder: PathBuf) {
        if let Some(make) = &self.fetcher_for {
            self.fetcher = Arc::new(Mutex::new(make(folder)));
        }
    }

    /// Publishes on a background task, feeding each report back.
    pub fn publish(&self, request: PublishRequest, cx: &mut Context<Workspace>) {
        let publisher = self.publisher.clone();
        let (reports, mut received) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let mut publisher = publisher.lock().unwrap_or_else(|e| e.into_inner());
            run_publish(&mut **publisher, &request, &mut |report| {
                let _ = reports.unbounded_send(report);
            });
        })
        .detach();
        cx.spawn(async move |workspace, cx| {
            while let Some(report) = received.next().await {
                let sent = workspace.update(cx, |workspace, cx| {
                    workspace.send(Command::RecordPublish(report), cx)
                });
                if sent.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Does `request` on a background task, feeding each report back into
    /// the Workspace's pipeline as it happens.
    pub fn fetch(&self, request: FetchRequest, cx: &mut Context<Workspace>) {
        *self.fetching.lock().unwrap_or_else(|e| e.into_inner()) = Some(request.job);
        let fetcher = self.fetcher.clone();
        let (reports, mut received) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let mut fetcher = fetcher.lock().unwrap_or_else(|e| e.into_inner());
            run_fetch(&mut **fetcher, &request, &mut |report| {
                let _ = reports.unbounded_send(report);
            });
        })
        .detach();
        cx.spawn(async move |workspace, cx| {
            while let Some(report) = received.next().await {
                let sent = workspace.update(cx, |workspace, cx| {
                    workspace.send(Command::RecordFetch(report), cx)
                });
                if sent.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Has every Transform forget a removed Job's video, on a background
    /// task: one still running finishes first.
    pub fn forget(&self, video_id: String, cx: &mut Context<Workspace>) {
        let transforms = self.transforms.clone();
        cx.background_spawn(async move {
            for transform in transforms.iter() {
                let mut transform = transform.lock().unwrap_or_else(|e| e.into_inner());
                transform.forget(&video_id);
            }
        })
        .detach();
    }

    /// Runs the Transform `request` names on a background task.
    pub fn transform(&self, request: TransformRequest, cx: &mut Context<Workspace>) {
        let stop = Stop::default();
        *self.transforming.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((request.job, stop.clone()));
        let transforms = self.transforms.clone();
        let (reports, mut received) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let Some(transform) = transforms.get(request.index) else {
                return;
            };
            let mut transform = transform.lock().unwrap_or_else(|e| e.into_inner());
            run_transform(&mut **transform, &request, &stop, &mut |report| {
                let _ = reports.unbounded_send(report);
            });
        })
        .detach();
        cx.spawn(async move |workspace, cx| {
            while let Some(report) = received.next().await {
                let sent = workspace.update(cx, |workspace, cx| {
                    workspace.send(Command::RecordTransform(report), cx)
                });
                if sent.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

/// The Transforms' names, in pipeline order; set once at launch.
pub static TRANSFORM_NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// "Fetch · Downloading" and the like, for the Job's row, as of `now`.
pub fn stage_and_status(job: &Job, now: SystemTime) -> String {
    let stage = match job.stage {
        Stage::Fetch => "Fetch".to_owned(),
        Stage::Transform(index) => TRANSFORM_NAMES
            .get()
            .and_then(|names| names.get(index))
            .cloned()
            .unwrap_or_else(|| format!("Transform {}", index + 1)),
        Stage::Review => "Review".to_owned(),
        Stage::Publish => "Publish".to_owned(),
    };
    let status = match job.display_status(now) {
        DisplayStatus::Waiting => "Waiting".to_owned(),
        DisplayStatus::WaitingToRetry => "Waiting to retry".to_owned(),
        DisplayStatus::WaitingForConnection => "Waiting for connection".to_owned(),
        DisplayStatus::Running => match job.stage {
            Stage::Fetch => match job.download.and_then(|d| d.percent()) {
                Some(percent) => format!("Downloading {percent}%"),
                None => "Downloading".to_owned(),
            },
            Stage::Publish => match job.upload {
                Some(upload) => format!("Uploading {}%", upload.percent()),
                None => "Starting".to_owned(),
            },
            Stage::Transform(_) => match &job.transform_progress {
                Some(p) => transform_status(p, now),
                None => "Running".to_owned(),
            },
            _ => "Running".to_owned(),
        },
        DisplayStatus::ReadyForReview => "Ready for review".to_owned(),
        DisplayStatus::Failed => "Failed".to_owned(),
        DisplayStatus::Scheduled => "Scheduled".to_owned(),
        DisplayStatus::Done => "Done".to_owned(),
        DisplayStatus::Cancelled => "Cancelled".to_owned(),
    };
    format!("{stage} · {status}")
}

/// "Speaking 3 of 9 · 45% · about 4 min left, done around 20:51".
fn transform_status(progress: &TransformProgress, now: SystemTime) -> String {
    let mut parts = vec![
        progress
            .step
            .clone()
            .unwrap_or_else(|| "Running".to_owned()),
    ];
    if let Some(percent) = progress.percent {
        parts.push(format!("{percent}%"));
    }
    if let Some(left) = progress.remaining {
        let minutes = left.as_secs().div_ceil(60);
        let left_text = if left.as_secs() < 60 {
            "under a minute left".to_owned()
        } else {
            format!("about {minutes} min left")
        };
        let done = jiff::Timestamp::try_from(now + left)
            .map(|t| {
                t.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        parts.push(format!("{left_text}, done around {done}"));
    }
    parts.join(" · ")
}

/// A short name for the Job's video.
pub fn video_label(job: &Job) -> SharedString {
    match &job.video {
        VideoRef::VideoId(id) => format!("Video {id}").into(),
        VideoRef::ShortLink(code) => format!("Short link {code}").into(),
    }
}

/// The running Job's line in the bottom Progress panel.
pub fn render_job_progress(job: &Job, now: SystemTime, cx: &Context<Workspace>) -> AnyElement {
    let download = job.download.unwrap_or_default();
    let percent = match job.stage {
        Stage::Publish => job.upload.map(|u| u.percent()),
        Stage::Transform(_) => job.transform_progress.as_ref().and_then(|p| p.percent),
        _ => download.percent(),
    };
    let mut label = match job.stage {
        Stage::Fetch => format!("Downloading {}", video_label(job)),
        Stage::Publish => format!("Publishing {}", video_label(job)),
        _ => format!("{} — {}", video_label(job), stage_and_status(job, now)),
    };
    // The Transform's status already has it.
    if let Some(percent) = percent.filter(|_| !matches!(job.stage, Stage::Transform(_))) {
        label.push_str(&format!(" · {percent}%"));
    }
    if let Some(speed) = download.bytes_per_second {
        label.push_str(&format!(" · {}/s", human_bytes(speed)));
    }
    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .child(match percent {
            Some(percent) => {
                ui::live_meter("job-progress", percent as f32 / 100.0, Palette::white())
                    .into_any_element()
            }
            None => Progress::new("job-progress")
                .loading(true)
                .into_any_element(),
        })
        .into_any_element()
}

/// Queue controls for one Job: move a waiting Job, cancel, retry a
/// cancelled one, remove. The same are on the keyboard (see `menus`).
fn render_job_actions(job: &Job, cx: &Context<Workspace>) -> AnyElement {
    let id = job.id;
    let waiting = job.status == JobStatus::Waiting;
    let publishing = job.stage == Stage::Publish && job.status == JobStatus::Running;
    let button = |name: &'static str, label: &'static str, command: Command| {
        Button::new(name).xsmall().outline().label(label).on_click(
            cx.listener(move |this, _: &ClickEvent, _, cx| this.send(command.clone(), cx)),
        )
    };
    h_flex()
        .gap_1()
        .flex_wrap()
        .when(waiting, |this| {
            this.child(button(
                "move-earlier",
                "Move up",
                Command::MoveJobEarlier(id),
            ))
            .child(button("move-later", "Move down", Command::MoveJobLater(id)))
        })
        .when(
            matches!(job.status, JobStatus::Waiting | JobStatus::Running),
            |this| {
                this.child(
                    button("cancel-job", "Cancel", Command::CancelJob(id)).disabled(publishing),
                )
            },
        )
        .when(job.status == JobStatus::Cancelled, |this| {
            this.child(button("retry-cancelled", "Retry", Command::RetryJob(id)))
        })
        .child(
            Button::new("remove-job")
                .xsmall()
                .outline()
                .label("Remove")
                .disabled(publishing)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.confirm_remove(id, window, cx)
                })),
        )
        .into_any_element()
}

/// The Details panel for one Job. At Review: the preview, the editable
/// Description (`description`); once published, the post link.
pub fn render_job_details(
    job: &Job,
    model: &ReadModel,
    now: SystemTime,
    description: Option<&Entity<TextareaState>>,
    rewrite: Option<AnyElement>,
    preview: Option<Entity<crate::player::InlinePlayer>>,
    cx: &Context<Workspace>,
) -> AnyElement {
    let mut details = v_flex()
        .id("job-details")
        .size_full()
        .overflow_y_scroll()
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(h_flex().child(ui::tag(stage_and_status(job, now), Palette::light_grey())))
                .child(
                    div()
                        .text_xs()
                        .text_color(Palette::muted())
                        .child(ui::linked_text("job-source", job.source_url.clone()))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis(),
                ),
        );
    if let Some(failure) = &job.failure {
        let id = job.id;
        details = details.child(
            v_flex()
                .gap_1()
                .p_2()
                .rounded(CONTROL_RADIUS)
                .border_1()
                .border_color(Palette::bad().opacity(0.45))
                .child(
                    div()
                        .text_sm()
                        .text_color(Palette::bad())
                        .child(failure.title.clone()),
                )
                .child(ui::label(format!("{} {}.", failure.cause, failure.action)))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("retry-job")
                                .xsmall()
                                .outline()
                                .label("Retry")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.send(Command::RetryJob(id), cx)
                                })),
                        )
                        .when(
                            matches!(job.stage, Stage::Transform(_))
                                && job.status == JobStatus::Failed,
                            |this| {
                                this.child(
                                    Button::new("skip-transform")
                                        .xsmall()
                                        .ghost()
                                        .label("Continue without")
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                this.send(Command::SkipTransform(id), cx)
                                            },
                                        )),
                                )
                            },
                        ),
                ),
        );
    }
    details = details.child(render_job_actions(job, cx));
    if let Some(author) = model.other_author(job) {
        details = details.child(
            div()
                .text_xs()
                .text_color(cx.theme().warning)
                .child(format!(
                    "This video is from @{}, not your Channel. You can still publish it.",
                    author.trim_start_matches('@')
                )),
        );
    }
    let Some(info) = &job.info else {
        return details.into_any_element();
    };
    let facts = [
        ("Author", format!("@{}", info.author)),
        ("Duration", format!("{:.1} s", info.duration.as_secs_f64())),
        (
            "Size",
            format!(
                "{} · {}×{} ({:.2})",
                human_bytes(info.size),
                info.width,
                info.height,
                info.aspect_ratio()
            ),
        ),
        ("Language", info.language.name().to_owned()),
    ];
    let id = job.id;
    let description_view = match description.filter(|_| job.reviewable()) {
        Some(state) => Textarea::new(state).into_any_element(),
        None => div()
            .text_sm()
            .p_2()
            .rounded(CONTROL_RADIUS)
            .border_1()
            .border_color(Palette::border())
            .bg(Palette::raised())
            .child(info.description.clone())
            .into_any_element(),
    };
    details
        .when_some(job.post.clone(), |this, post| {
            let page = model
                .target_page(job)
                .map_or_else(|| "your Page".to_owned(), |p| p.name.clone());
            this.child(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(CONTROL_RADIUS)
                    .border_1()
                    .border_color(Palette::good().opacity(0.45))
                    .child(div().text_sm().text_color(Palette::good()).child(
                        if job.is_scheduled(now) {
                            format!(
                                "Scheduled on {page} as a {} for {}",
                                post.post_type.name(),
                                local_time(post.published_at)
                            )
                        } else {
                            format!("Published to {page} as a {}", post.post_type.name())
                        },
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(ui::linked_text("post-link", post.link.clone())),
                    )
                    .child(
                        h_flex().child(
                            Button::new("open-post")
                                .xsmall()
                                .outline()
                                .icon(IconName::ExternalLink)
                                .label("Open post")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.send(Command::OpenPost(id), cx)
                                })),
                        ),
                    ),
            )
        })
        .when_some(preview, |this, player| this.child(player))
        .child(ui::field_label("Description"))
        .child(description_view)
        .children(rewrite)
        .when_some(info.original_description.clone(), |this, original| {
            this.child(ui::field_label("Original"))
                .child(div().text_xs().text_color(Palette::muted()).child(original))
        })
        .child(
            v_flex()
                .gap_1()
                .pt_1()
                .border_t_1()
                .border_color(Palette::border())
                .children(facts.map(|(label, value)| ui::fact(label, value))),
        )
        .into_any_element()
}

/// The Post options at Review: the Page selector (the Default Page
/// preselected), when to publish (now, or a time inside `range`, Facebook's
/// scheduling window) and the Publish button.
pub fn render_publish_controls(
    job: &Job,
    model: &ReadModel,
    range: Option<ScheduleWindow>,
    picker: Option<&Entity<DatePickerState>>,
    cx: &Context<Workspace>,
) -> AnyElement {
    let id = job.id;
    let target = model.target_page(job).map(|p| p.id.clone());
    let busy = model.queue.iter().any(|j| j.status == JobStatus::Running);
    // (label, page, chosen, available) for each Page, in the core's order.
    let choices: Vec<(String, vidpipe_core::PageId, bool, bool)> = model
        .facebook
        .pages
        .iter()
        .map(|page| {
            let default = model.facebook.default_page.as_ref() == Some(&page.id);
            let label = if default {
                format!("{} (Default)", page.name)
            } else {
                page.name.clone()
            };
            let chosen = target.as_ref() == Some(&page.id);
            let available = page.availability == PageAvailability::Available;
            (label, page.id.clone(), chosen, available)
        })
        .collect();
    let chosen_label = choices
        .iter()
        .find(|c| c.2)
        .map_or_else(|| "Choose a Page".to_owned(), |c| c.0.clone());
    let workspace = cx.entity().downgrade();
    let pages = Button::new("page")
        .small()
        .outline()
        .w_full()
        .justify_between()
        .label(chosen_label)
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for (label, page, chosen, available) in choices.clone() {
                let workspace = workspace.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(chosen)
                        .disabled(!available)
                        .on_click(move |_, _, cx| {
                            let page = page.clone();
                            let _ = workspace.update(cx, |this, cx| {
                                this.send(Command::ChoosePage { job: id, page }, cx)
                            });
                        }),
                );
            }
            menu
        });
    let no_pages = model.facebook.pages.is_empty();
    let duplicate = model.duplicate_of(job);
    let plan = job.post_plan();
    let post_type = plan.as_ref().map_or(PostType::Reel, |p| p.post_type);
    let publish = Button::new("publish")
        .primary()
        .icon(IconName::ArrowUp)
        .label(if job.publish_at.is_some() {
            format!("Schedule as {}", post_type.name())
        } else {
            format!("Publish as {}", post_type.name())
        })
        .disabled(target.is_none() || busy || duplicate.is_some())
        .on_click(
            cx.listener(move |this, _: &ClickEvent, _, cx| this.send(Command::Publish(id), cx)),
        );
    v_flex()
        .gap_1()
        .child(ui::field_label("Page"))
        .when(no_pages, |this| {
            this.child(
                div()
                    .text_xs()
                    .child("Connect Facebook in Settings to choose a Page."),
            )
        })
        .when(!no_pages, |this| this.child(pages))
        .child(render_when(job, range, picker, cx))
        .when_some(plan, |this, plan| {
            this.child(
                v_flex()
                    .gap_0p5()
                    .pt_1()
                    .child(ui::field_label("Post as"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(ui::tag(plan.post_type.name(), Palette::white()))
                            .child(ui::label(plan.reason)),
                    ),
            )
        })
        .children(duplicate.map(|earlier| render_duplicate_warning(id, earlier, busy, cx)))
        .child(h_flex().pt_2().child(publish.w_full()))
        .into_any_element()
}

/// When to publish: now, or a date and time Facebook holds the post until.
fn render_when(
    job: &Job,
    range: Option<ScheduleWindow>,
    picker: Option<&Entity<DatePickerState>>,
    cx: &Context<Workspace>,
) -> AnyElement {
    let id = job.id;
    let scheduled = job.publish_at.is_some();
    let now = ui::segment("publish-now", "Publish now", !scheduled).on_click(cx.listener(
        move |this, _: &ClickEvent, _, cx| {
            this.send(Command::SetPublishTime { job: id, at: None }, cx)
        },
    ));
    let later = match range {
        None => ui::segment_disabled("schedule", "Schedule"),
        Some(range) => ui::segment("schedule", "Schedule", scheduled).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                let at = Some(first_offer(&range));
                this.send(Command::SetPublishTime { job: id, at }, cx)
            },
        )),
    };
    v_flex()
        .gap_1()
        .pt_1()
        .child(ui::field_label("When"))
        .child(ui::segmented().child(now).child(later))
        .when(scheduled, |this| {
            this.children(picker.map(|state| DatePicker::new(state).small()))
                .children(range.map(|range| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Facebook allows {} to {}. It's uploaded now and Facebook \
                             publishes it then, so your Mac can be off.",
                            local_time(range.earliest),
                            local_time(range.latest)
                        ))
                }))
        })
        .into_any_element()
}

/// The video is already on the chosen Page: say when, and offer Post anyway.
fn render_duplicate_warning(
    id: JobId,
    earlier: &HistoryEntry,
    busy: bool,
    cx: &Context<Workspace>,
) -> AnyElement {
    v_flex()
        .items_start()
        .gap_1()
        .mt_1()
        .p_2()
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(Palette::warning().opacity(0.5))
        .child(
            div()
                .text_xs()
                .text_color(Palette::warning())
                .child(format!(
                    "Already published to {} on {}. Publishing again makes a second post.",
                    earlier.page_name,
                    crate::workspace::local_time(earlier.post.published_at)
                )),
        )
        .child(
            Button::new("post-anyway")
                .xsmall()
                .outline()
                .label("Post anyway")
                .disabled(busy)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.send(Command::PublishAnyway(id), cx)
                })),
        )
        .into_any_element()
}

fn human_bytes(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    let bytes = bytes as f64;
    if bytes >= MB {
        format!("{:.1} MB", bytes / MB)
    } else {
        format!("{:.0} KB", bytes / 1000.0)
    }
}
