//! The background tasks that fetch and transform Jobs when the core asks,
//! the Job's line in the bottom Progress panel, and the Review details.

use std::sync::{Arc, Mutex};

use futures::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use vidpipe_core::{
    Command, FetchRequest, Fetcher, Job, JobStatus, Stage, Transform, TransformRequest, VideoRef,
    run_fetch, run_transform,
};

use crate::workspace::Workspace;

/// Runs fetches and Transforms off the UI thread. Clones share the workers.
#[derive(Clone)]
pub struct JobWorker {
    fetcher: Arc<Mutex<Box<dyn Fetcher>>>,
    transforms: Arc<Vec<Mutex<Box<dyn Transform>>>>,
}

impl JobWorker {
    pub fn new(fetcher: Box<dyn Fetcher>, transforms: Vec<Box<dyn Transform>>) -> Self {
        Self {
            fetcher: Arc::new(Mutex::new(fetcher)),
            transforms: Arc::new(transforms.into_iter().map(Mutex::new).collect()),
        }
    }

    /// Does `request` on a background task, feeding each report back into
    /// the Workspace's pipeline as it happens.
    pub fn fetch(&self, request: FetchRequest, cx: &mut Context<Workspace>) {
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
    };
    let status = match (job.stage, job.status) {
        (_, JobStatus::Waiting) if job.failure.is_some() => "Waiting for connection".to_owned(),
        (_, JobStatus::Waiting) => "Waiting".to_owned(),
        (Stage::Fetch, JobStatus::Running) => match job.download.and_then(|d| d.percent()) {
            Some(percent) => format!("Downloading {percent}%"),
            None => "Downloading".to_owned(),
        },
        (_, JobStatus::Running) => "Running".to_owned(),
        (_, JobStatus::ReadyForReview) => "Ready for review".to_owned(),
        (_, JobStatus::Failed) => "Failed".to_owned(),
    };
    format!("{stage} · {status}")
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
    let percent = download.percent();
    let mut label = match job.stage {
        Stage::Fetch => format!("Downloading {}", video_label(job)),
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

/// The Details panel for one Job. At Review: the preview, the Description and
/// what Fetch recorded.
pub fn render_job_details(job: &Job, cx: &Context<Workspace>) -> AnyElement {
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
    details
        .child(preview)
        .child(h_flex().child(play))
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child("Description"),
        )
        .child(
            div()
                .text_sm()
                .p_2()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(info.description.clone()),
        )
        .children(facts.map(|(label, value)| {
            h_flex()
                .justify_between()
                .text_xs()
                .child(div().text_color(cx.theme().muted_foreground).child(label))
                .child(value)
        }))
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
