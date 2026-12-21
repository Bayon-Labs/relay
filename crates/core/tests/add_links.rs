//! The add-links command, driven through the pipeline core's public API
//! against an in-memory fake Store.

use vidpipe_core::fakes::InMemoryStore;
use vidpipe_core::{Command, Event, JobStatus, Notice, Pipeline, Stage, VideoRef};

fn paste(pipeline: &mut Pipeline<InMemoryStore>, text: &str) -> Vec<Event> {
    pipeline.execute(Command::AddLinks {
        text: text.to_owned(),
    })
}

#[test]
fn pasting_a_tiktok_video_link_adds_a_waiting_job_to_the_queue() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    paste(
        &mut pipeline,
        "https://www.tiktok.com/@someone/video/7412345678901234567",
    );

    let queue = &pipeline.read_model().queue;
    assert_eq!(queue.len(), 1);
    let job = &queue[0];
    assert_eq!(job.video, VideoRef::VideoId("7412345678901234567".into()));
    assert_eq!(
        job.source_url,
        "https://www.tiktok.com/@someone/video/7412345678901234567"
    );
    assert_eq!(job.stage, Stage::Fetch);
    assert_eq!(job.status, JobStatus::Waiting);
}

#[test]
fn pasting_several_links_separated_by_newlines_or_spaces_adds_one_job_each_in_order() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    paste(
        &mut pipeline,
        "Part 1 https://www.tiktok.com/@drama/video/111\n\
         https://www.tiktok.com/@drama/video/222   https://www.tiktok.com/@drama/video/333\r\n",
    );

    let videos: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| j.video.clone())
        .collect();
    assert_eq!(
        videos,
        vec![
            VideoRef::VideoId("111".into()),
            VideoRef::VideoId("222".into()),
            VideoRef::VideoId("333".into()),
        ]
    );
}

#[test]
fn short_links_are_accepted() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    paste(
        &mut pipeline,
        "https://vm.tiktok.com/ZMabc123/ https://vt.tiktok.com/ZSxyz789/ https://www.tiktok.com/t/ZTdef456/",
    );

    let videos: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| j.video.clone())
        .collect();
    assert_eq!(
        videos,
        vec![
            VideoRef::ShortLink("vm.tiktok.com/ZMabc123".into()),
            VideoRef::ShortLink("vt.tiktok.com/ZSxyz789".into()),
            VideoRef::ShortLink("www.tiktok.com/t/ZTdef456".into()),
        ]
    );
}

#[test]
fn links_without_a_scheme_or_wrapped_in_punctuation_or_cjk_text_are_found() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    paste(
        &mut pipeline,
        "看https://www.tiktok.com/@u/video/111，好看！ (https://vm.tiktok.com/ZMabc/) \
         vm.tiktok.com/ZMdef 还有www.tiktok.com/@u/video/222. 「https://www.tiktok.com/@u/video/333」",
    );

    let jobs: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| (j.video.clone(), j.source_url.clone()))
        .collect();
    let id = |id: &str| VideoRef::VideoId(id.into());
    let short = |code: &str| VideoRef::ShortLink(code.into());
    assert_eq!(
        jobs,
        vec![
            (id("111"), "https://www.tiktok.com/@u/video/111".to_owned()),
            (
                short("vm.tiktok.com/ZMabc"),
                "https://vm.tiktok.com/ZMabc/".to_owned()
            ),
            (
                short("vm.tiktok.com/ZMdef"),
                "https://vm.tiktok.com/ZMdef".to_owned()
            ),
            (id("222"), "https://www.tiktok.com/@u/video/222".to_owned()),
            (id("333"), "https://www.tiktok.com/@u/video/333".to_owned()),
        ]
    );
}

#[test]
fn text_with_no_tiktok_link_is_rejected_with_a_short_message() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    let events = paste(
        &mut pipeline,
        "hello https://www.youtube.com/watch?v=abc youtube.com/@someone tiktok.com",
    );

    assert!(pipeline.read_model().queue.is_empty());
    assert_eq!(events, vec![Event::Notice(Notice::NoTikTokLink)]);
    assert_eq!(pipeline.read_model().notices, vec![Notice::NoTikTokLink]);
    assert_eq!(
        Notice::NoTikTokLink.message(),
        "No TikTok or YouTube link found in the pasted text."
    );
}

#[test]
fn short_drama_episode_links_are_rejected_as_not_supported_yet() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();
    let short_drama = "https://www.tiktok.com/@studio/series/7400000000000000001";

    let events = paste(
        &mut pipeline,
        &format!("{short_drama} https://www.tiktok.com/@studio/video/444"),
    );

    let notice = Notice::ShortDramaNotSupported {
        url: short_drama.to_owned(),
    };
    assert_eq!(notice.message(), "Short Drama isn't supported yet");
    assert!(events.contains(&Event::Notice(notice.clone())));
    assert_eq!(pipeline.read_model().notices, vec![notice]);
    let videos: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| j.video.clone())
        .collect();
    assert_eq!(videos, vec![VideoRef::VideoId("444".into())]);
}

#[test]
fn a_paste_of_only_short_drama_links_reports_short_drama_rather_than_no_link() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    let events = paste(
        &mut pipeline,
        "https://www.pinedrama.com/drama/123/episode/4",
    );

    assert!(pipeline.read_model().queue.is_empty());
    assert_eq!(
        events,
        vec![Event::Notice(Notice::ShortDramaNotSupported {
            url: "https://www.pinedrama.com/drama/123/episode/4".into()
        })]
    );
}

#[test]
fn pasting_a_video_already_in_the_queue_warns_and_does_not_add_it_twice() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();
    paste(&mut pipeline, "https://www.tiktok.com/@someone/video/555");

    // Same TikTok video ID, different link shape.
    let again = "https://m.tiktok.com/@someone/video/555?is_from_webapp=1";
    let events = paste(&mut pipeline, again);

    let notice = Notice::AlreadyInQueue {
        url: again.to_owned(),
    };
    assert_eq!(events, vec![Event::Notice(notice.clone())]);
    assert_eq!(pipeline.read_model().notices, vec![notice.clone()]);
    assert_eq!(notice.message(), "This video is already in the Queue.");
    assert_eq!(pipeline.read_model().queue.len(), 1);
}

#[test]
fn the_same_video_twice_in_one_paste_is_added_once_with_a_warning() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    let events = paste(
        &mut pipeline,
        "https://vm.tiktok.com/ZMabc/ https://www.tiktok.com/@a/video/1 https://vm.tiktok.com/ZMabc/",
    );

    let videos: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| j.video.clone())
        .collect();
    assert_eq!(
        videos,
        vec![
            VideoRef::ShortLink("vm.tiktok.com/ZMabc".into()),
            VideoRef::VideoId("1".into()),
        ]
    );
    assert_eq!(
        events.last(),
        Some(&Event::Notice(Notice::AlreadyInQueue {
            url: "https://vm.tiktok.com/ZMabc/".into()
        }))
    );
}

#[test]
fn the_queue_is_restored_when_the_pipeline_is_reopened_on_the_same_store() {
    let store = InMemoryStore::default();
    let mut before = Pipeline::open(store.clone()).unwrap();
    paste(
        &mut before,
        "https://www.tiktok.com/@a/video/1 https://vm.tiktok.com/ZMtwo/",
    );
    let saved_queue = before.read_model().queue.clone();
    drop(before);

    let mut after = Pipeline::open(store).unwrap();

    assert_eq!(after.read_model().queue, saved_queue);
    // Duplicate checks and new Jobs still work against the restored Queue.
    let events = paste(
        &mut after,
        "https://www.tiktok.com/@a/video/1 https://www.tiktok.com/@a/video/3",
    );
    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[0],
        Event::Notice(Notice::AlreadyInQueue { .. })
    ));
    let ids: Vec<_> = after.read_model().queue.iter().map(|j| j.id).collect();
    assert_eq!(ids.len(), 3);
    assert!(
        ids[2] != ids[0] && ids[2] != ids[1],
        "new Job got a fresh id: {ids:?}"
    );
}

#[test]
fn when_the_queue_cannot_be_saved_the_jobs_are_not_added_and_the_owner_is_told_why() {
    let store = InMemoryStore::default();
    store.fail_writes_with("disk I/O error");
    let mut pipeline = Pipeline::open(store).unwrap();

    let events = paste(&mut pipeline, "https://www.tiktok.com/@a/video/1");

    assert!(pipeline.read_model().queue.is_empty());
    let [Event::Failed(failure)] = events.as_slice() else {
        panic!("expected one failure, got {events:?}");
    };
    assert_eq!(failure.title, "Couldn't save the Queue");
    assert!(!failure.cause.is_empty());
    assert!(!failure.action.is_empty());
    assert_eq!(failure.details, "disk I/O error");
    assert_eq!(pipeline.read_model().alerts, vec![failure.clone()]);
}

#[test]
fn when_the_saved_queue_cannot_be_read_opening_fails_in_plain_language() {
    let store = InMemoryStore::default();
    store.fail_reads_with("database disk image is malformed");

    let Err(failure) = Pipeline::open(store) else {
        panic!("expected opening to fail");
    };

    assert_eq!(failure.title, "Couldn't load the Queue");
    assert_eq!(failure.details, "database disk image is malformed");
}

#[test]
fn youtube_links_are_accepted_and_tidied_to_a_watch_link() {
    let mut pipeline = Pipeline::open(InMemoryStore::default()).unwrap();

    paste(
        &mut pipeline,
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL1&t=42s \
         youtu.be/aaaaaaaaaaa?si=x https://m.youtube.com/shorts/bbbbbbbbb-_ \
         youtube.com/watch?v=tooshort",
    );

    let jobs: Vec<_> = pipeline
        .read_model()
        .queue
        .iter()
        .map(|j| (j.video.clone(), j.source_url.clone()))
        .collect();
    let yt = |id: &str| {
        (
            VideoRef::VideoId(id.into()),
            format!("https://www.youtube.com/watch?v={id}"),
        )
    };
    assert_eq!(
        jobs,
        vec![yt("dQw4w9WgXcQ"), yt("aaaaaaaaaaa"), yt("bbbbbbbbb-_")]
    );
}
