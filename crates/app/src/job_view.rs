//! The background tasks that fetch, transform and publish Jobs when the core
//! asks, the Job's line in the bottom Progress panel, and the Review details.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::date_picker::{DatePicker, DatePickerState};
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::progress::Progress;
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _,
    h_flex, v_flex,
};
use vidpipe_core::{
    Command, FetchRequest, Fetcher, HistoryEntry, Job, JobId, JobStatus, PageAvailability,
    PostType, PublishRequest, Publisher, ReadModel, ScheduleWindow, Stage, Transform,
    TransformRequest, VideoRef, run_fetch, run_publish, run_transform,
};

use vidpipe_fetcher_ytdlp::fetch::FetchStopper;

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
        }
    }

    /// How to stop a running fetch when its Job is cancelled.
    pub fn with_fetch_stopper(mut self, stopper: FetchStopper) -> Self {
        self.stopper = Some(stopper);
        self
    }

    /// The Job `id` was cancelled: stop its fetch if it's running. (A
    /// running publish can't be cancelled, and v1 has no Transforms.)
    pub fn cancel(&self, id: JobId) {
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

    /// Runs the Transform `request` names on a background task.
    pub fn transform(&self, request: TransformRequest, cx: &mut Context<Workspace>) {
        let transforms = self.transforms.clone();
        let (reports, mut received) = futures::channel::mpsc::unbounded();
        cx.background_spawn(async move {
            let Some(transform) = transforms.get(request.index) else {
                return;
            };
            let mut transform = transform.lock().unwrap_or_else(|e| e.into_inner());
            run_transform(&mut **transform, &request, &mut |report| {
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

/// "Fetch · Downloading" and the like, for the Job's row.
pub fn stage_and_status(job: &Job) -> String {
    let stage = match job.stage {
        Stage::Fetch => "Fetch".to_owned(),
        Stage::Transform(index) => format!("Transform {}", index + 1),
        Stage::Review => "Review".to_owned(),
        Stage::Publish => "Publish".to_owned(),
    };
    let status = match (job.stage, job.status) {
        (_, JobStatus::Waiting) if job.retry_at.is_some() => "Waiting to retry".to_owned(),
        (_, JobStatus::Waiting) if job.failure.is_some() => "Waiting for connection".to_owned(),
        (_, JobStatus::Waiting) => "Waiting".to_owned(),
        (Stage::Fetch, JobStatus::Running) => match job.download.and_then(|d| d.percent()) {
            Some(percent) => format!("Downloading {percent}%"),
            None => "Downloading".to_owned(),
        },
        (Stage::Publish, JobStatus::Running) => match job.upload {
            Some(upload) => format!("Uploading {}%", upload.percent()),
            None => "Starting".to_owned(),
        },
        (_, JobStatus::Running) => "Running".to_owned(),
        (_, JobStatus::ReadyForReview) => "Ready for review".to_owned(),
        (_, JobStatus::Failed) => "Failed".to_owned(),
        (_, JobStatus::Published) if is_scheduled(job) => "Scheduled".to_owned(),
        (_, JobStatus::Published) => "Done".to_owned(),
        (_, JobStatus::Cancelled) => "Cancelled".to_owned(),
    };
    format!("{stage} · {status}")
}

/// Facebook holds the Job's post and hasn't published it yet.
fn is_scheduled(job: &Job) -> bool {
    job.post
        .as_ref()
        .is_some_and(|p| p.scheduled && p.published_at > std::time::SystemTime::now())
}

/// A short name for the Job's video.
pub fn video_label(job: &Job) -> SharedString {
    match &job.video {
        VideoRef::VideoId(id) => format!("Video {id}").into(),
        VideoRef::ShortLink(code) => format!("Short link {code}").into(),
    }
}

/// The running Job's line in the bottom Progress panel.
pub fn render_job_progress(job: &Job, cx: &Context<Workspace>) -> AnyElement {
    let download = job.download.unwrap_or_default();
    let percent = match job.stage {
        Stage::Publish => job.upload.map(|u| u.percent()),
        _ => download.percent(),
    };
    let mut label = match job.stage {
        Stage::Fetch => format!("Downloading {}", video_label(job)),
        Stage::Publish => format!("Publishing {}", video_label(job)),
        _ => format!("{} — {}", video_label(job), stage_and_status(job)),
    };
    if let Some(percent) = percent {
        label.push_str(&format!(" · {percent}%"));
    }
    if let Some(speed) = download.bytes_per_second {
        label.push_str(&format!(" · {}/s", human_bytes(speed)));
    }
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .child(
            Progress::new("job-progress")
                .loading(percent.is_none())
                .value(percent.unwrap_or(0) as f32),
        )
        .into_any_element()
}

/// Whether the Owner can still edit the Job and press Publish: at Review, or
/// after a failed publish.
pub fn reviewable(job: &Job) -> bool {
    (job.stage == Stage::Review && job.status == JobStatus::ReadyForReview)
        || (job.stage == Stage::Publish
            && job.status == JobStatus::Failed
            && job.uploaded.is_none())
}

/// Queue controls for one Job: move a waiting Job, cancel, retry a
/// cancelled one, remove. The same are on the keyboard (see `menus`).
fn render_job_actions(job: &Job, cx: &Context<Workspace>) -> AnyElement {
    let id = job.id;
    let waiting = job.status == JobStatus::Waiting;
    let publishing = job.stage == Stage::Publish && job.status == JobStatus::Running;
    let button = |name: &'static str, label: &'static str, command: Command| {
        Button::new(name).small().label(label).on_click(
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
            button("remove-job", "Remove", Command::RemoveJob(id))
                .danger()
                .disabled(publishing),
        )
        .into_any_element()
}

/// The Details panel for one Job. At Review: the preview, the editable
/// Description (`description`); once published, the post link.
pub fn render_job_details(
    job: &Job,
    model: &ReadModel,
    description: Option<&Entity<TextareaState>>,
    cx: &Context<Workspace>,
) -> AnyElement {
    let mut details = v_flex()
        .id("job-details")
        .size_full()
        .overflow_y_scroll()
        .gap_2()
        .child(div().text_sm().font_semibold().child(video_label(job)))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(stage_and_status(job)),
        );
    if let Some(failure) = &job.failure {
        let id = job.id;
        details =
            details.child(
                v_flex()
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
                        h_flex().child(Button::new("retry-job").label("Retry").on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.send(Command::RetryJob(id), cx)
                            }),
                        )),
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
    // The poster is shown at the video's own shape, letterboxed in black.
    let poster_ratio = match info.aspect_ratio() {
        r if r > 0.0 => r.min(1.2) as f32,
        _ => 9. / 16.,
    };
    let file = info.file.clone();
    let preview = h_flex()
        .justify_center()
        .id("preview")
        .w_full()
        .h(px(240.))
        .flex_none()
        .rounded_md()
        .overflow_hidden()
        .bg(gpui::black())
        .cursor_pointer()
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_with_system(&file)))
        .when_some(info.poster.clone(), |this, poster| {
            this.child(
                img(poster)
                    .h(px(240.))
                    .w(px(240. * poster_ratio))
                    .object_fit(ObjectFit::Contain),
            )
        });
    let file = info.file.clone();
    let play = Button::new("play-preview")
        .primary()
        .icon(IconName::Play)
        .label("Play preview")
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_with_system(&file)));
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
    let description_view = match description.filter(|_| reviewable(job)) {
        Some(state) => Textarea::new(state).into_any_element(),
        None => div()
            .text_sm()
            .p_2()
            .rounded_md()
            .bg(cx.theme().muted)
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
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(div().text_sm().font_semibold().child(if is_scheduled(job) {
                        format!(
                            "Scheduled on {page} as a {} for {}",
                            post.post_type.name(),
                            local_time(post.published_at)
                        )
                    } else {
                        format!("Published to {page} as a {}", post.post_type.name())
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(post.link.clone()),
                    )
                    .child(
                        h_flex().child(
                            Button::new("open-post")
                                .icon(IconName::ExternalLink)
                                .label("Open post")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.send(Command::OpenPost(id), cx)
                                })),
                        ),
                    ),
            )
        })
        .child(preview)
        .child(h_flex().child(play))
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child("Description"),
        )
        .child(description_view)
        .children(facts.map(|(label, value)| {
            h_flex()
                .justify_between()
                .text_xs()
                .child(div().text_color(cx.theme().muted_foreground).child(label))
                .child(value)
        }))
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
    let pages = model
        .facebook
        .pages
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let page_id = page.id.clone();
            let default = model.facebook.default_page.as_ref() == Some(&page.id);
            let label = if default {
                format!("{} (Default)", page.name)
            } else {
                page.name.clone()
            };
            Button::new(("page", index))
                .label(label)
                .selected(target.as_ref() == Some(&page.id))
                .disabled(page.availability != PageAvailability::Available)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.send(
                        Command::ChoosePage {
                            job: id,
                            page: page_id.clone(),
                        },
                        cx,
                    )
                }))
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
        .child(
            h_flex()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child("Page"),
                )
                .child(publish),
        )
        .when(no_pages, |this| {
            this.child(
                div()
                    .text_xs()
                    .child("Connect Facebook in Settings to choose a Page."),
            )
        })
        .child(h_flex().flex_wrap().gap_1().children(pages))
        .child(render_when(job, range, picker, cx))
        .when_some(plan, |this, plan| {
            this.child(
                v_flex()
                    .gap_0p5()
                    .pt_1()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child("Post as"),
                    )
                    .child(div().text_sm().child(plan.post_type.name()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(plan.reason),
                    ),
            )
        })
        .children(duplicate.map(|earlier| render_duplicate_warning(id, earlier, busy, cx)))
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
    let now = Button::new("publish-now")
        .small()
        .label("Publish now")
        .selected(!scheduled)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.send(Command::SetPublishTime { job: id, at: None }, cx)
        }));
    let later = Button::new("schedule")
        .small()
        .icon(IconName::Calendar)
        .label("Schedule")
        .selected(scheduled)
        .disabled(range.is_none())
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if let Some(range) = range {
                let at = Some(first_offer(&range));
                this.send(Command::SetPublishTime { job: id, at }, cx)
            }
        }));
    v_flex()
        .gap_1()
        .pt_1()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child("When"),
        )
        .child(h_flex().gap_1().child(now).child(later))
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
        .px_2()
        .py_1()
        .rounded_md()
        .bg(cx.theme().warning.opacity(0.15))
        .child(div().text_xs().child(format!(
            "Already published to {} on {}. Publishing again makes a second post.",
            earlier.page_name,
            crate::workspace::local_time(earlier.post.published_at)
        )))
        .child(
            Button::new("post-anyway")
                .warning()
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
