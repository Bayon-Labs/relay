//! Queue controls: reordering waiting Jobs, cancelling and removing Jobs,
//! and stepping through Jobs ready for Review, driven through the pipeline
//! core's public API against fakes.

use vidpipe_core::fakes::{FakeFetcher, InMemoryStore};
use vidpipe_core::{
    Command, Event, FetchReport, FetchStep, InstalledTool, JobId, JobStatus, Pipeline, Tool,
    ToolsReport,
};

const A: &str = "https://www.tiktok.com/@owner/video/111";
const B: &str = "https://www.tiktok.com/@owner/video/222";
const C: &str = "https://www.tiktok.com/@owner/video/333";

fn open(store: &InMemoryStore) -> Pipeline<InMemoryStore> {
    Pipeline::open(store.clone()).unwrap()
}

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

fn paste_three(pipeline: &mut Pipeline<InMemoryStore>) {
    pipeline.execute(Command::AddLinks {
        text: format!("{A} {B} {C}"),
    });
}

fn order(pipeline: &Pipeline<InMemoryStore>) -> Vec<JobId> {
    pipeline.read_model().queue.iter().map(|j| j.id).collect()
}

fn saved_order(store: &InMemoryStore) -> Vec<JobId> {
    store.saved_queue().iter().map(|j| j.id).collect()
}

fn fetched(pipeline: &mut Pipeline<InMemoryStore>, id: JobId, video_id: &str) -> Vec<Event> {
    pipeline.execute(Command::RecordFetch(FetchReport {
        job: id,
        step: FetchStep::Fetched(FakeFetcher::video(video_id, "A video")),
    }))
}

#[test]
fn a_waiting_job_moves_to_another_place_in_the_queue_and_stays_there_after_a_relaunch() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);

    let events = pipeline.execute(Command::MoveJob {
        job: JobId(3),
        to: 0,
    });

    assert!(events.contains(&Event::QueueReordered));
    assert_eq!(order(&pipeline), vec![JobId(3), JobId(1), JobId(2)]);
    assert_eq!(saved_order(&store), vec![JobId(3), JobId(1), JobId(2)]);
    assert_eq!(order(&open(&store)), vec![JobId(3), JobId(1), JobId(2)]);
}

#[test]
fn the_job_moved_to_the_front_is_the_next_to_start() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    pipeline.execute(Command::MoveJob {
        job: JobId(3),
        to: 0,
    });

    let events = tools_ready(&mut pipeline);

    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::FetchRequested(request) if request.job == JobId(3)))
    );
}

#[test]
fn keyboard_moves_swap_a_waiting_job_with_its_waiting_neighbour() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);

    pipeline.execute(Command::MoveJobLater(JobId(1)));
    assert_eq!(order(&pipeline), vec![JobId(2), JobId(1), JobId(3)]);

    pipeline.execute(Command::MoveJobEarlier(JobId(3)));
    assert_eq!(order(&pipeline), vec![JobId(2), JobId(3), JobId(1)]);

    let events = pipeline.execute(Command::MoveJobEarlier(JobId(2)));
    assert_eq!(events, vec![], "the first Job can't move earlier");
    assert_eq!(saved_order(&store), vec![JobId(2), JobId(3), JobId(1)]);
}

#[test]
fn only_waiting_jobs_move_and_never_past_a_job_that_is_not_waiting() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    tools_ready(&mut pipeline); // Job 1 is fetching

    let events = pipeline.execute(Command::MoveJob {
        job: JobId(1),
        to: 2,
    });
    assert_eq!(events, vec![], "a running Job doesn't move");
    assert_eq!(order(&pipeline), vec![JobId(1), JobId(2), JobId(3)]);

    pipeline.execute(Command::MoveJobEarlier(JobId(2)));
    assert_eq!(
        order(&pipeline),
        vec![JobId(1), JobId(2), JobId(3)],
        "a waiting Job doesn't jump over a running one"
    );
}

#[test]
fn a_reorder_that_cant_be_saved_is_undone_and_alerts() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    store.fail_writes_with("disk I/O error");

    let events = pipeline.execute(Command::MoveJobLater(JobId(1)));

    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Failed(f) if f.details == "disk I/O error"))
    );
    assert_eq!(order(&pipeline), vec![JobId(1), JobId(2), JobId(3)]);
}

#[test]
fn cancelling_the_running_job_stops_it_and_the_next_one_starts() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    tools_ready(&mut pipeline);

    let events = pipeline.execute(Command::CancelJob(JobId(1)));

    assert!(events.contains(&Event::JobCancelled(JobId(1))));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::FetchRequested(request) if request.job == JobId(2)))
    );
    let job = &pipeline.read_model().queue[0];
    assert_eq!(job.status, JobStatus::Cancelled);
    assert_eq!(store.saved_queue()[0].status, JobStatus::Cancelled);

    // A late report from the cancelled fetch is ignored.
    fetched(&mut pipeline, JobId(1), "111");
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Cancelled);
}

#[test]
fn a_cancelled_job_runs_again_on_retry() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    pipeline.execute(Command::CancelJob(JobId(1)));
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Cancelled);

    let events = tools_ready(&mut pipeline);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::FetchRequested(request) if request.job == JobId(2)))
    );

    pipeline.execute(Command::RetryJob(JobId(1)));
    assert_eq!(pipeline.read_model().queue[0].status, JobStatus::Waiting);
}

#[test]
fn removing_a_job_takes_it_out_of_the_queue_for_good() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);

    let events = pipeline.execute(Command::RemoveJob(JobId(2)));

    assert!(events.contains(&Event::JobRemoved(JobId(2))));
    assert_eq!(order(&pipeline), vec![JobId(1), JobId(3)]);
    assert_eq!(order(&open(&store)), vec![JobId(1), JobId(3)]);
}

#[test]
fn removing_the_running_job_cancels_it_first() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    tools_ready(&mut pipeline);

    let events = pipeline.execute(Command::RemoveJob(JobId(1)));

    assert!(events.contains(&Event::JobCancelled(JobId(1))));
    assert!(events.contains(&Event::JobRemoved(JobId(1))));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::FetchRequested(request) if request.job == JobId(2)))
    );
    assert_eq!(order(&pipeline), vec![JobId(2), JobId(3)]);
}

#[test]
fn a_removed_link_can_be_pasted_again() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    pipeline.execute(Command::RemoveJob(JobId(1)));

    let events = pipeline.execute(Command::AddLinks { text: A.into() });

    assert!(events.contains(&Event::JobAdded(JobId(4))));
}

#[test]
fn stepping_through_review_goes_through_every_job_ready_for_review_in_queue_order() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    tools_ready(&mut pipeline);
    fetched(&mut pipeline, JobId(1), "111");
    fetched(&mut pipeline, JobId(2), "222"); // Job 3 is still fetching
    let model = pipeline.read_model();

    assert_eq!(model.next_for_review(None), Some(JobId(1)));
    assert_eq!(model.next_for_review(Some(JobId(1))), Some(JobId(2)));
    assert_eq!(
        model.next_for_review(Some(JobId(2))),
        Some(JobId(1)),
        "wraps around"
    );
    assert_eq!(model.previous_for_review(Some(JobId(1))), Some(JobId(2)));
    assert_eq!(
        model.next_for_review(Some(JobId(3))),
        Some(JobId(1)),
        "from a Job not at Review, the first one ready"
    );
}

#[test]
fn a_job_at_review_has_nothing_to_cancel() {
    let store = InMemoryStore::default();
    let mut pipeline = open(&store);
    paste_three(&mut pipeline);
    tools_ready(&mut pipeline);
    fetched(&mut pipeline, JobId(1), "111");

    let events = pipeline.execute(Command::CancelJob(JobId(1)));

    assert_eq!(events, vec![]);
    assert_eq!(
        pipeline.read_model().queue[0].status,
        JobStatus::ReadyForReview
    );
}
