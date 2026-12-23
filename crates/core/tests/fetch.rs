//! Jobs running Fetch → Transforms → Review one at a time, driven through the
//! pipeline core's public API against fakes.

use std::time::Duration;

use vidpipe_core::fakes::{FakeFetcher, FakeTransform, InMemoryStore};
use vidpipe_core::{
    Banner, Command, Event, FetchErrorKind, FetchProgress, FetchReport, FetchRequest, FetchStep,
    InstalledTool, JobId, JobStatus, Language, Notice, Pipeline, Stage, Stop, Tool, ToolsReport,
    ToolsRun, Transform, VideoRef, run_fetch, run_transform,
};

const FIRST: &str = "https://www.tiktok.com/@owner/video/111";
const SECOND: &str = "https://www.tiktok.com/@owner/video/222";

fn open(store: &InMemoryStore) -> Pipeline<InMemoryStore> {
    Pipeline::open(store.clone()).unwrap()
}

/// Records a finished tools run with both tools installed.
fn tools_ready(pipeline: &mut Pipeline<InMemoryStore>) -> Vec<Event> {
    let mut events = Vec::new();
    for tool in Tool::ALL {
        let installed = InstalledTool {
            version: "1".into(),
            release: "1".into(),
        };
        events.extend(pipeline.execute(Command::RecordTools(ToolsReport::Found {
            tool,
            installed: Some(installed),
            latest: Some("1".into()),
        })));
    }
    events.extend(pipeline.execute(Command::RecordTools(ToolsReport::Finished)));
    events
}

fn paste(pipeline: &mut Pipeline<InMemoryStore>, text: &str) -> Vec<Event> {
    pipeline.execute(Command::AddLinks { text: text.into() })
}

fn fetches(events: &[Event]) -> Vec<FetchRequest> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::FetchRequested(request) => Some(request.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn once_the_tools_are_ready_the_first_waiting_job_starts_fetching() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);

    let before = paste(&mut pipeline, &format!("{FIRST} {SECOND}"));
    assert_eq!(
        fetches(&before),
        vec![],
        "no fetch before the tools are ready"
    );

    let events = tools_ready(&mut pipeline);

    assert_eq!(
        fetches(&events),
        vec![FetchRequest {
            job: JobId(1),
            url: FIRST.into(),
        }]
    );
    let queue = &pipeline.read_model().queue;
    assert_eq!(
        (queue[0].stage, queue[0].status),
        (Stage::Fetch, JobStatus::Running)
    );
    assert_eq!(
        (queue[1].stage, queue[1].status),
        (Stage::Fetch, JobStatus::Waiting)
    );
}

/// Does every fetch and Transform the events ask for, the way the app does,
/// until nothing more is asked. Returns all the Events.
fn drive(
    pipeline: &mut Pipeline<InMemoryStore>,
    fetcher: &mut FakeFetcher,
    transforms: &mut [FakeTransform],
    mut pending: Vec<Event>,
) -> Vec<Event> {
    let mut all = Vec::new();
    while !pending.is_empty() {
        let mut next = Vec::new();
        for event in &pending {
            match event {
                Event::FetchRequested(request) => {
                    let mut reports = Vec::new();
                    run_fetch(fetcher, request, &mut |r| reports.push(r));
                    for report in reports {
                        next.extend(pipeline.execute(Command::RecordFetch(report)));
                    }
                }
                Event::TransformRequested(request) => {
                    let mut reports = Vec::new();
                    let transform: &mut dyn Transform = &mut transforms[request.index];
                    run_transform(transform, request, &Stop::default(), &mut |r| {
                        reports.push(r)
                    });
                    for report in reports {
                        next.extend(pipeline.execute(Command::RecordTransform(report)));
                    }
                }
                _ => {}
            }
        }
        all.append(&mut pending);
        pending = next;
    }
    all
}

#[test]
fn a_fetched_job_records_its_metadata_and_stops_at_review() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(
        FIRST,
        FakeFetcher::video("111", "Part 1 of the story #drama #fyp"),
    );
    paste(&mut pipeline, FIRST);

    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut [], ready);

    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.stage, Stage::Review);
    assert_eq!(job.status, JobStatus::ReadyForReview);
    assert!(events.contains(&Event::ReadyForReview(JobId(1))));
    let info = job.info.as_ref().expect("fetched info");
    assert_eq!(info.video_id, "111");
    assert_eq!(info.author, "owner");
    assert_eq!(info.description, "Part 1 of the story #drama #fyp");
    assert_eq!(info.duration, Duration::from_secs(42));
    assert_eq!((info.width, info.height), (1080, 1920));
    assert_eq!(info.aspect_ratio(), 0.5625);
    assert_eq!(info.size, 1_000_000);
    assert_eq!(info.language, Language::English);
    assert_eq!(info.file.to_str(), Some("/library/111.mp4"));
    assert_eq!(job.download, None);
}

#[test]
fn a_chinese_description_records_the_language_as_chinese() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(
        FIRST,
        FakeFetcher::video("111", "霸道总裁爱上我 第1集 #短剧 #fyp"),
    );
    paste(&mut pipeline, FIRST);

    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut [], ready);

    let info = pipeline.read_model().queue[0].info.clone().unwrap();
    assert_eq!(info.language, Language::Chinese);
}

#[test]
fn language_detection_looks_for_chinese_characters() {
    assert_eq!(Language::detect("我爱你 #love"), Language::Chinese);
    assert_eq!(Language::detect("繁體中文"), Language::Chinese);
    assert_eq!(Language::detect("I love you ❤️ #fyp"), Language::English);
    assert_eq!(Language::detect(""), Language::English);
    // Japanese mixes in kana; it isn't Chinese.
    assert_eq!(Language::detect("今日はいい天気"), Language::English);
}

#[test]
fn jobs_are_fetched_one_at_a_time_in_queue_order() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste(&mut pipeline, &format!("{FIRST}\n{SECOND}"));
    let first = tools_ready(&mut pipeline);
    assert_eq!(fetches(&first).len(), 1);

    // While the first is downloading, nothing else starts.
    let progress = pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(1),
        step: FetchStep::Progress(FetchProgress::default()),
    }));
    let pasted = paste(&mut pipeline, "https://www.tiktok.com/@owner/video/333");
    assert_eq!(fetches(&progress), vec![]);
    assert_eq!(fetches(&pasted), vec![]);

    let done = pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(1),
        step: FetchStep::Fetched(FakeFetcher::video("111", "one")),
    }));

    assert_eq!(
        fetches(&done),
        vec![FetchRequest {
            job: JobId(2),
            url: SECOND.into(),
        }]
    );
}

#[test]
fn every_job_is_fetched_in_queue_order_even_while_earlier_ones_wait_at_review() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    let third = "https://www.tiktok.com/@owner/video/333";
    for (url, id) in [(FIRST, "111"), (SECOND, "222"), (third, "333")] {
        fetcher.succeed(url, FakeFetcher::video(id, id));
    }
    paste(&mut pipeline, &format!("{FIRST} {SECOND} {third}"));

    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut [], ready);

    assert_eq!(fetcher.fetched(), vec![FIRST, SECOND, third]);
    assert!(
        pipeline
            .read_model()
            .queue
            .iter()
            .all(|j| j.status == JobStatus::ReadyForReview)
    );
}

#[test]
fn download_progress_shows_as_a_percentage_with_speed() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste(&mut pipeline, FIRST);
    tools_ready(&mut pipeline);

    let events = pipeline.execute(Command::RecordFetch(FetchReport {
        job: JobId(1),
        step: FetchStep::Progress(FetchProgress {
            received: 300,
            total: Some(1200),
            bytes_per_second: Some(2_500_000),
        }),
    }));

    assert!(events.contains(&Event::JobChanged(JobId(1))));
    let download = pipeline.read_model().queue[0].download.unwrap();
    assert_eq!(download.percent(), Some(25));
    assert_eq!(download.bytes_per_second, Some(2_500_000));
    assert_eq!(
        store.saved_queue()[0].download,
        None,
        "progress isn't saved"
    );
}

#[test]
fn a_short_link_job_is_known_by_its_video_id_after_fetch() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    let short = "https://vm.tiktok.com/ZMabc/";
    fetcher.succeed(short, FakeFetcher::video("777", "short"));
    paste(&mut pipeline, short);

    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut [], ready);

    assert_eq!(
        pipeline.read_model().queue[0].video,
        VideoRef::VideoId("777".into())
    );
}

#[test]
fn a_short_link_that_resolves_to_a_video_already_in_the_queue_is_dropped_with_a_notice() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    let full = "https://www.tiktok.com/@owner/video/777";
    let short = "https://vm.tiktok.com/ZMabc/";
    fetcher.succeed(full, FakeFetcher::video("777", "full"));
    fetcher.succeed(short, FakeFetcher::video("777", "short"));
    paste(&mut pipeline, &format!("{full} {short}"));

    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut [], ready);

    let notice = Notice::AlreadyInQueue { url: short.into() };
    assert!(events.contains(&Event::Notice(notice)), "{events:?}");
    let queue = &pipeline.read_model().queue;
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0].source_url, full);
    assert_eq!(
        store.saved_queue().len(),
        1,
        "removed from the saved Queue too"
    );
}

#[test]
fn transforms_run_in_order_between_fetch_and_review() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Translate", "Hashtags"]);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [
        FakeTransform::new("Translate"),
        FakeTransform::new("Hashtags"),
    ];
    paste(&mut pipeline, FIRST);

    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut transforms, ready);

    let requested: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::FetchRequested(_) => Some("fetch".to_owned()),
            Event::TransformRequested(r) => Some(format!("transform {}", r.index)),
            Event::ReadyForReview(_) => Some("review".to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(requested, ["fetch", "transform 0", "transform 1", "review"]);
    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.stage, Stage::Review);
    assert_eq!(
        job.info.as_ref().unwrap().description,
        "hello [Translate] [Hashtags]"
    );
}

#[test]
fn a_running_transform_shows_its_step_and_progress_until_it_is_done() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Dub"]);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    // Only the fetch; the Dub is run here, a report at a time.
    let fetch = ready
        .iter()
        .find_map(|e| match e {
            Event::FetchRequested(r) => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    let mut events = Vec::new();
    run_fetch(&mut fetcher, &fetch, &mut |r| {
        events.extend(pipeline.execute(Command::RecordFetch(r)))
    });
    let request = events
        .iter()
        .find_map(|e| match e {
            Event::TransformRequested(r) => Some(r.clone()),
            _ => None,
        })
        .unwrap();

    let mut reports = Vec::new();
    run_transform(
        &mut FakeTransform::new("Dub"),
        &request,
        &Stop::default(),
        &mut |r| reports.push(r),
    );
    let done = reports.pop().unwrap();
    for report in reports {
        let events = pipeline.execute(Command::RecordTransform(report));
        assert!(events.contains(&Event::JobChanged(request.job)));
    }
    let progress = pipeline.read_model().queue[0]
        .transform_progress
        .clone()
        .unwrap();
    assert_eq!(
        (progress.step.as_deref(), progress.percent),
        (Some("Halfway"), Some(50))
    );

    pipeline.execute(Command::RecordTransform(done));
    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.stage, Stage::Review);
    assert_eq!(job.transform_progress, None, "gone once it's done");
}

#[test]
fn a_job_waits_at_a_transform_until_it_is_ready() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Dub", "Translate"]);
    pipeline.execute(Command::SetTransformReady {
        name: "Dub".into(),
        ready: false,
    });
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [FakeTransform::new("Dub"), FakeTransform::new("Translate")];
    paste(&mut pipeline, FIRST);

    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut transforms, ready);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::TransformRequested(_)))
    );
    let job = &pipeline.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Transform(0), JobStatus::Waiting)
    );

    let ready = pipeline.execute(Command::SetTransformReady {
        name: "Dub".into(),
        ready: true,
    });
    drive(&mut pipeline, &mut fetcher, &mut transforms, ready);
    assert_eq!(pipeline.read_model().queue[0].stage, Stage::Review);
}

#[test]
fn with_no_transforms_a_job_goes_straight_from_fetch_to_review() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    paste(&mut pipeline, FIRST);

    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut [], ready);

    assert!(pipeline.transforms().is_empty());
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::TransformRequested(_)))
    );
    assert_eq!(pipeline.read_model().queue[0].stage, Stage::Review);
}

#[test]
fn quitting_mid_fetch_and_relaunching_fetches_the_job_again() {
    let store = InMemoryStore::default();
    {
        let mut pipeline = open(&store);
        paste(&mut pipeline, &format!("{FIRST} {SECOND}"));
        tools_ready(&mut pipeline);
        pipeline.execute(Command::RecordFetch(FetchReport {
            job: JobId(1),
            step: FetchStep::Progress(FetchProgress::default()),
        }));
        // Quit.
    }

    let mut relaunched = open(&store);
    let job = &relaunched.read_model().queue[0];
    assert_eq!((job.stage, job.status), (Stage::Fetch, JobStatus::Waiting));
    let events = tools_ready(&mut relaunched);

    assert_eq!(
        fetches(&events),
        vec![FetchRequest {
            job: JobId(1),
            url: FIRST.into(),
        }]
    );
}

#[test]
fn relaunching_resumes_from_the_last_finished_stage() {
    let store = InMemoryStore::default();
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    {
        let mut pipeline = open(&store).with_transforms(["Translate"]);
        paste(&mut pipeline, FIRST);
        let ready = tools_ready(&mut pipeline);
        // Fetch, but quit before the Transform reports back.
        for event in ready {
            if let Event::FetchRequested(request) = event {
                let mut reports = Vec::new();
                run_fetch(&mut fetcher, &request, &mut |r| reports.push(r));
                for report in reports {
                    pipeline.execute(Command::RecordFetch(report));
                }
            }
        }
        assert_eq!(pipeline.read_model().queue[0].stage, Stage::Transform(0));
    }

    let mut relaunched = open(&store).with_transforms(["Translate"]);
    let job = relaunched.read_model().queue[0].clone();
    assert_eq!(
        (job.stage, job.status),
        (Stage::Transform(0), JobStatus::Waiting)
    );
    assert_eq!(job.info.as_ref().unwrap().video_id, "111");
    let ready = tools_ready(&mut relaunched);
    let mut transforms = [FakeTransform::new("Translate")];
    drive(&mut relaunched, &mut fetcher, &mut transforms, ready);

    assert_eq!(fetcher.fetched(), vec![FIRST], "Fetch isn't repeated");
    assert_eq!(relaunched.read_model().queue[0].stage, Stage::Review);
}

#[test]
fn a_job_at_review_is_still_at_review_after_relaunch() {
    let store = InMemoryStore::default();
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    {
        let mut pipeline = open(&store);
        paste(&mut pipeline, FIRST);
        let ready = tools_ready(&mut pipeline);
        drive(&mut pipeline, &mut fetcher, &mut [], ready);
    }

    let mut relaunched = open(&store);
    let events = tools_ready(&mut relaunched);

    let job = &relaunched.read_model().queue[0];
    assert_eq!(
        (job.stage, job.status),
        (Stage::Review, JobStatus::ReadyForReview)
    );
    assert_eq!(fetches(&events), vec![]);
}

#[test]
fn a_failed_fetch_is_explained_and_the_queue_moves_on() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.fail(
        FIRST,
        FetchErrorKind::ToolBroken,
        "ERROR: [TikTok] 111: Unable to extract webpage video data",
    );
    fetcher.succeed(SECOND, FakeFetcher::video("222", "two"));
    paste(&mut pipeline, &format!("{FIRST} {SECOND}"));

    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut [], ready);

    let queue = &pipeline.read_model().queue;
    assert_eq!(queue[0].status, JobStatus::Failed);
    let failure = queue[0].failure.clone().unwrap();
    assert_eq!(failure.title, "TikTok download failed");
    assert!(failure.cause.contains("TikTok may have changed its site"));
    assert_eq!(
        failure.details,
        "ERROR: [TikTok] 111: Unable to extract webpage video data"
    );
    assert!(events.contains(&Event::Failed(failure.clone())));
    assert_eq!(pipeline.read_model().alerts, vec![failure]);
    assert_eq!(queue[1].status, JobStatus::ReadyForReview);
}

#[test]
fn retrying_a_failed_job_runs_its_failed_stage_again() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.fail(FIRST, FetchErrorKind::Unknown, "disk full");
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut [], ready);
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));

    let retried = pipeline.execute(Command::RetryJob(JobId(1)));
    drive(&mut pipeline, &mut fetcher, &mut [], retried);

    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::ReadyForReview);
    assert_eq!(job.failure, None);
    assert_eq!(fetcher.fetched(), vec![FIRST, FIRST]);
}

#[test]
fn fetch_waits_while_the_tools_are_being_updated() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    tools_ready(&mut pipeline);
    pipeline.execute(Command::UpdateTools);

    let pasted = paste(&mut pipeline, FIRST);
    assert_eq!(fetches(&pasted), vec![]);
    let finished = pipeline.execute(Command::RecordTools(ToolsReport::Finished));

    assert_eq!(fetches(&finished).len(), 1);
}

#[test]
fn a_stage_change_that_cant_be_saved_raises_an_alert() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste(&mut pipeline, FIRST);
    store.fail_writes_with("disk I/O error");

    let events = tools_ready(&mut pipeline);

    let failure = pipeline.read_model().alerts[0].clone();
    assert_eq!(failure.title, "Couldn't save a Job's progress");
    assert_eq!(failure.details, "disk I/O error");
    assert!(events.contains(&Event::Failed(failure)));
}

const THIRD: &str = "https://www.tiktok.com/@owner/video/333";

#[test]
fn each_fetch_failure_category_has_its_own_title_cause_and_action() {
    let cases = [
        (
            FetchErrorKind::ToolBroken,
            "TikTok download failed",
            "TikTok may have changed its site.",
            "Update tools & retry",
        ),
        (
            FetchErrorKind::Unavailable,
            "This video isn't available",
            "The video may be private or deleted, or TikTok may be blocking it.",
            "Open the link in your browser to check it, then retry",
        ),
        (
            FetchErrorKind::UnsupportedLink,
            "Relay can't download this link",
            "It doesn't lead to a single TikTok video. It may be a profile, a sound or a photo post.",
            "Paste a link to a TikTok video instead",
        ),
        (
            FetchErrorKind::Unknown,
            "Couldn't fetch the video",
            "Something unexpected went wrong while downloading it.",
            "Retry. If it keeps happening, check Show details",
        ),
    ];
    for (kind, title, cause, action) in cases {
        let store = InMemoryStore::default();
        let mut pipeline = open(&store);
        let mut fetcher = FakeFetcher::default();
        fetcher.fail(FIRST, kind, "raw yt-dlp output");
        paste(&mut pipeline, FIRST);
        let ready = tools_ready(&mut pipeline);
        drive(&mut pipeline, &mut fetcher, &mut [], ready);

        let job = &pipeline.read_model().queue[0];
        assert_eq!(job.status, JobStatus::Failed, "{kind:?}");
        let failure = job.failure.clone().unwrap();
        assert_eq!(
            (
                failure.title.as_str(),
                failure.cause.as_str(),
                failure.action.as_str()
            ),
            (title, cause, action),
            "{kind:?}"
        );
        assert_eq!(failure.details, "raw yt-dlp output");
        assert_eq!(pipeline.read_model().alerts, vec![failure], "{kind:?}");
    }
}

#[test]
fn jobs_failing_the_same_way_share_one_banner() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.fail(FIRST, FetchErrorKind::ToolBroken, "Unable to extract 111");
    fetcher.fail(SECOND, FetchErrorKind::Unavailable, "This video is private");
    fetcher.fail(THIRD, FetchErrorKind::ToolBroken, "Unable to extract 333");
    paste(&mut pipeline, &format!("{FIRST} {SECOND} {THIRD}"));
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut [], ready);

    let banners = pipeline.read_model().banners();
    assert_eq!(banners.len(), 2);
    let tool = &banners[0];
    assert_eq!(tool.kind, Some(FetchErrorKind::ToolBroken));
    assert_eq!(tool.jobs, vec![JobId(1), JobId(3)]);
    assert_eq!(tool.title(), "TikTok download failed (2 Jobs)");
    assert_eq!(tool.failure.action, "Update tools & retry");
    let private = &banners[1];
    assert_eq!(private.kind, Some(FetchErrorKind::Unavailable));
    assert_eq!(private.jobs, vec![JobId(2)]);
    assert_eq!(private.title(), "This video isn't available");

    pipeline.execute(Command::RetryJob(JobId(2)));
    let banners: Vec<Banner> = pipeline.read_model().banners();
    assert_eq!(banners.len(), 1);
    assert_eq!(banners[0].kind, Some(FetchErrorKind::ToolBroken));
}

#[test]
fn update_tools_and_retry_updates_the_tools_then_fetches_the_affected_jobs_again() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.fail(FIRST, FetchErrorKind::ToolBroken, "Unable to extract 111");
    fetcher.fail(SECOND, FetchErrorKind::Unavailable, "This video is private");
    fetcher.fail(THIRD, FetchErrorKind::ToolBroken, "Unable to extract 333");
    paste(&mut pipeline, &format!("{FIRST} {SECOND} {THIRD}"));
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut [], ready);
    fetcher.succeed(FIRST, FakeFetcher::video("111", "one"));
    fetcher.succeed(THIRD, FakeFetcher::video("333", "three"));

    let pressed = pipeline.execute(Command::UpdateToolsAndRetry);
    assert!(pressed.contains(&Event::ToolsRunRequested(ToolsRun::Update)));
    assert_eq!(fetches(&pressed), vec![], "fetch waits for the update");
    let updated = pipeline.execute(Command::RecordTools(ToolsReport::Finished));
    drive(&mut pipeline, &mut fetcher, &mut [], updated);

    let statuses: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| j.status)
        .collect();
    assert_eq!(
        statuses,
        vec![
            JobStatus::ReadyForReview,
            JobStatus::Failed,
            JobStatus::ReadyForReview
        ]
    );
    assert_eq!(fetcher.fetched(), vec![FIRST, SECOND, THIRD, FIRST, THIRD]);
}

#[test]
fn offline_jobs_wait_and_resume_by_themselves_when_the_connection_returns() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    let mut fetcher = FakeFetcher::default();
    fetcher.fail(
        FIRST,
        FetchErrorKind::Offline,
        "nodename nor servname provided",
    );
    fetcher.succeed(SECOND, FakeFetcher::video("222", "two"));
    paste(&mut pipeline, &format!("{FIRST} {SECOND}"));
    let ready = tools_ready(&mut pipeline);

    let events = drive(&mut pipeline, &mut fetcher, &mut [], ready);

    let model = pipeline.read_model();
    assert!(model.offline);
    assert!(events.contains(&Event::ConnectionLost));
    assert_eq!(
        fetcher.fetched(),
        vec![FIRST],
        "nothing else is fetched while offline"
    );
    let job = &model.queue[0];
    assert_eq!(job.status, JobStatus::Waiting);
    let failure = job.failure.clone().unwrap();
    assert_eq!(failure.title, "You're offline");
    assert_eq!(
        failure.action,
        "Check your internet connection. Waiting Jobs carry on by themselves when it's back"
    );
    assert_eq!(model.banners()[0].kind, Some(FetchErrorKind::Offline));

    fetcher.succeed(FIRST, FakeFetcher::video("111", "one"));
    let restored = pipeline.execute(Command::ConnectionRestored);
    drive(&mut pipeline, &mut fetcher, &mut [], restored);

    let model = pipeline.read_model();
    assert!(!model.offline);
    assert!(model.banners().is_empty());
    assert!(
        model
            .queue
            .iter()
            .all(|j| j.status == JobStatus::ReadyForReview)
    );
    assert_eq!(fetcher.fetched(), vec![FIRST, FIRST, SECOND]);
}

#[test]
fn retrying_a_failed_transform_does_not_fetch_again() {
    let store = InMemoryStore::default();
    let mut pipeline = Pipeline::open(store.clone())
        .unwrap()
        .with_transforms(["Subtitles"]);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [FakeTransform::new("Subtitles")];
    transforms[0].fail_with("whisper crashed");
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut transforms, ready);
    assert_eq!(pipeline.read_model().queue[0].stage, Stage::Transform(0));
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Failed);

    transforms[0] = FakeTransform::new("Subtitles");
    let retried = pipeline.execute(Command::RetryJob(JobId(1)));
    drive(&mut pipeline, &mut fetcher, &mut transforms, retried);

    assert_eq!(
        pipeline.read_model().queue[0].status,
        JobStatus::ReadyForReview
    );
    assert_eq!(fetcher.fetched(), vec![FIRST], "Fetch isn't redone");
}

#[test]
fn review_keeps_the_fetched_description_once_a_transform_changes_it() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Translate", "Hashtags"]);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [
        FakeTransform::new("Translate"),
        FakeTransform::new("Hashtags"),
    ];
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut transforms, ready);

    let info = pipeline.read_model().queue[0].info.clone().unwrap();
    assert_eq!(info.description, "hello [Translate] [Hashtags]");
    assert_eq!(info.original_description.as_deref(), Some("hello"));
}

#[test]
fn continue_without_skips_a_failed_transform_and_runs_the_next() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Translate", "Hashtags"]);
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [
        FakeTransform::new("Translate"),
        FakeTransform::new("Hashtags"),
    ];
    transforms[0].fail_with("claude: command not found");
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut transforms, ready);
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Failed);

    let skipped = pipeline.execute(Command::SkipTransform(JobId(1)));
    drive(&mut pipeline, &mut fetcher, &mut transforms, skipped);

    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::ReadyForReview);
    assert_eq!(job.failure, None);
    assert_eq!(job.info.as_ref().unwrap().description, "hello [Hashtags]");
}

#[test]
fn a_transform_turned_off_is_skipped() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Translate", "Hashtags"]);
    pipeline.execute(Command::SetTransformEnabled {
        name: "Translate".into(),
        enabled: false,
    });
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [
        FakeTransform::new("Translate"),
        FakeTransform::new("Hashtags"),
    ];
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    drive(&mut pipeline, &mut fetcher, &mut transforms, ready);

    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.info.as_ref().unwrap().description, "hello [Hashtags]");
    assert_eq!(
        open(&store).read_model().settings.transforms_off,
        ["Translate"],
        "saved"
    );

    pipeline.execute(Command::SetTransformEnabled {
        name: "Translate".into(),
        enabled: true,
    });
    assert!(pipeline.read_model().settings.transforms_off.is_empty());
}

#[test]
fn a_transform_gets_the_owners_instructions_for_it() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store).with_transforms(["Translate", "Hashtags"]);
    pipeline.execute(Command::SetTransformInstructions {
        name: "Hashtags".into(),
        instructions: "  Always include #ខ្មែរ  ".into(),
    });
    let mut fetcher = FakeFetcher::default();
    fetcher.succeed(FIRST, FakeFetcher::video("111", "hello"));
    let mut transforms = [
        FakeTransform::new("Translate"),
        FakeTransform::new("Hashtags"),
    ];
    paste(&mut pipeline, FIRST);
    let ready = tools_ready(&mut pipeline);
    let events = drive(&mut pipeline, &mut fetcher, &mut transforms, ready);

    let instructions: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::TransformRequested(r) => Some(r.input.instructions.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(instructions, ["", "Always include #ខ្មែរ"]);
    assert_eq!(
        open(&store).read_model().settings.instructions["Hashtags"],
        "Always include #ខ្មែរ",
        "saved"
    );

    pipeline.execute(Command::SetTransformInstructions {
        name: "Hashtags".into(),
        instructions: " ".into(),
    });
    assert!(pipeline.read_model().settings.instructions.is_empty());
}
