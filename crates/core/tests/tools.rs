//! The tools (yt-dlp and ffmpeg) status in the read model, driven through the
//! pipeline core's public API against a fake tools manager.

use vidpipe_core::fakes::{FakeToolsManager, InMemoryStore};
use vidpipe_core::{
    Command, Download, Event, InstalledTool, Pipeline, Tool, ToolActivity, ToolsErrorKind,
    ToolsReport, run_tools,
};

/// Sends `command`, and does any tools run it asks for the way the app does:
/// on a worker, feeding every report back into the pipeline. Returns all the
/// Events, including those from the reports.
fn send(
    pipeline: &mut Pipeline<InMemoryStore>,
    tools: &mut FakeToolsManager,
    command: Command,
) -> Vec<Event> {
    let mut events = pipeline.execute(command);
    let runs: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolsRunRequested(run) => Some(*run),
            _ => None,
        })
        .collect();
    for run in runs {
        let mut reports = Vec::new();
        run_tools(tools, run, &mut |report| reports.push(report));
        for report in reports {
            events.extend(pipeline.execute(Command::RecordTools(report)));
        }
    }
    events
}

fn installed(version: &str) -> InstalledTool {
    InstalledTool {
        version: version.into(),
        release: version.into(),
    }
}

fn open() -> Pipeline<InMemoryStore> {
    Pipeline::open(InMemoryStore::default()).unwrap()
}

#[test]
fn before_any_check_both_tools_are_listed_as_not_installed() {
    let pipeline = open();

    let tools = &pipeline.read_model().tools;
    let listed: Vec<_> = tools.tools.iter().map(|t| t.tool).collect();
    assert_eq!(listed, vec![Tool::YtDlp, Tool::Ffmpeg]);
    assert!(tools.tools.iter().all(|t| t.installed.is_none()));
    assert!(!tools.ready());
    assert_eq!(Tool::YtDlp.name(), "yt-dlp");
    assert_eq!(Tool::Ffmpeg.name(), "ffmpeg");
}

#[test]
fn first_launch_installs_both_tools_and_records_their_versions() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");

    send(&mut pipeline, &mut tools, Command::CheckTools);

    assert_eq!(
        tools.installs(),
        vec![
            (Tool::YtDlp, "2026.12.12".to_owned()),
            (Tool::Ffmpeg, "8.0.1".to_owned())
        ]
    );
    let status = &pipeline.read_model().tools;
    assert_eq!(
        status.tool(Tool::YtDlp).installed,
        Some(installed("2026.12.12"))
    );
    assert_eq!(
        status.tool(Tool::Ffmpeg).installed,
        Some(installed("8.0.1"))
    );
    assert!(status.ready());
    assert!(!status.is_running());
    assert!(
        status
            .tools
            .iter()
            .all(|t| t.activity == ToolActivity::Idle)
    );
    assert!(pipeline.read_model().alerts.is_empty());
}

#[test]
fn install_progress_shows_in_the_read_model_while_downloading() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");
    pipeline.execute(Command::CheckTools);
    assert!(pipeline.read_model().tools.is_running());

    let mut reports = Vec::new();
    run_tools(&mut tools, vidpipe_core::ToolsRun::Launch, &mut |r| {
        reports.push(r)
    });
    let first_download = reports
        .iter()
        .position(|r| {
            matches!(
                r,
                ToolsReport::Downloading {
                    tool: Tool::YtDlp,
                    ..
                }
            )
        })
        .expect("a download report for yt-dlp");
    for report in reports.drain(..=first_download) {
        pipeline.execute(Command::RecordTools(report));
    }

    let yt_dlp = pipeline.read_model().tools.tool(Tool::YtDlp).clone();
    assert_eq!(
        yt_dlp.activity,
        ToolActivity::Downloading(Download {
            received: 50,
            total: Some(100)
        })
    );
    assert_eq!(yt_dlp.activity.percent(), Some(50));
    assert!(pipeline.read_model().tools.is_running());
}

#[test]
fn launch_with_tools_up_to_date_installs_nothing() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.preinstall(Tool::YtDlp, installed("2026.12.12"));
    tools.preinstall(Tool::Ffmpeg, installed("8.0.1"));
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");

    send(&mut pipeline, &mut tools, Command::CheckTools);

    assert!(tools.installs().is_empty());
    let status = &pipeline.read_model().tools;
    assert!(status.ready());
    assert!(!status.updates_available());
    assert_eq!(
        status.tool(Tool::Ffmpeg).installed,
        Some(installed("8.0.1"))
    );
}

#[test]
fn launch_finds_an_update_but_leaves_installing_it_to_the_owner() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.preinstall(Tool::YtDlp, installed("2026.11.01"));
    tools.preinstall(Tool::Ffmpeg, installed("8.0.1"));
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");

    send(&mut pipeline, &mut tools, Command::CheckTools);

    assert!(tools.installs().is_empty());
    let status = &pipeline.read_model().tools;
    let yt_dlp = status.tool(Tool::YtDlp);
    assert_eq!(yt_dlp.latest.as_deref(), Some("2026.12.12"));
    assert!(yt_dlp.update_available());
    assert!(!status.tool(Tool::Ffmpeg).update_available());
    assert!(status.updates_available());
}

#[test]
fn update_tools_installs_newer_releases_only() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.preinstall(Tool::YtDlp, installed("2026.11.01"));
    tools.preinstall(Tool::Ffmpeg, installed("8.0.1"));
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");

    send(&mut pipeline, &mut tools, Command::UpdateTools);

    assert_eq!(
        tools.installs(),
        vec![(Tool::YtDlp, "2026.12.12".to_owned())]
    );
    let status = &pipeline.read_model().tools;
    assert_eq!(
        status.tool(Tool::YtDlp).installed,
        Some(installed("2026.12.12"))
    );
    assert!(!status.updates_available());
}

#[test]
fn a_second_request_while_tools_are_running_is_ignored() {
    let mut pipeline = open();

    let first = pipeline.execute(Command::CheckTools);
    let second = pipeline.execute(Command::UpdateTools);

    assert_eq!(
        first,
        vec![Event::ToolsRunRequested(vidpipe_core::ToolsRun::Launch)]
    );
    assert!(second.is_empty());
}

#[test]
fn a_failed_first_install_explains_itself_and_retry_installs_it() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");
    tools.fail_downloads_with(
        Tool::Ffmpeg,
        ToolsErrorKind::Offline,
        "dns error: failed to lookup address",
    );

    let events = send(&mut pipeline, &mut tools, Command::CheckTools);

    let failures: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Failed(f) => Some(f.clone()),
            _ => None,
        })
        .collect();
    let [failure] = failures.as_slice() else {
        panic!("expected one failure, got {events:?}");
    };
    assert_eq!(failure.title, "Couldn't install ffmpeg");
    assert!(failure.cause.contains("internet"), "{}", failure.cause);
    assert!(failure.action.contains("retry"), "{}", failure.action);
    assert_eq!(failure.details, "dns error: failed to lookup address");
    let status = &pipeline.read_model().tools;
    assert_eq!(status.failure.as_ref(), Some(failure));
    assert!(status.can_retry());
    assert!(!status.ready());
    assert_eq!(
        status.tool(Tool::YtDlp).installed,
        Some(installed("2026.12.12"))
    );
    assert_eq!(pipeline.read_model().alerts, vec![failure.clone()]);

    tools.stop_failing(Tool::Ffmpeg);
    send(&mut pipeline, &mut tools, Command::RetryTools);

    let status = &pipeline.read_model().tools;
    assert!(status.ready());
    assert_eq!(status.failure, None);
    assert!(!status.can_retry());
}

#[test]
fn a_failed_update_keeps_the_installed_version_and_says_so() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.preinstall(Tool::YtDlp, installed("2026.11.01"));
    tools.preinstall(Tool::Ffmpeg, installed("8.0.1"));
    tools.publish(Tool::YtDlp, "2026.12.12");
    tools.publish(Tool::Ffmpeg, "8.0.1");
    tools.fail_downloads_with(
        Tool::YtDlp,
        ToolsErrorKind::Broken,
        "yt-dlp --version exited with signal 9",
    );

    send(&mut pipeline, &mut tools, Command::UpdateTools);

    let status = &pipeline.read_model().tools;
    let failure = status.failure.clone().expect("a failure");
    assert_eq!(failure.title, "Couldn't update yt-dlp");
    assert!(failure.cause.contains("2026.11.01"), "{}", failure.cause);
    assert_eq!(
        status.tool(Tool::YtDlp).installed,
        Some(installed("2026.11.01"))
    );
    assert!(status.ready());
    assert!(status.can_retry());
}

#[test]
fn an_update_check_that_cannot_reach_the_server_says_the_tools_still_work() {
    let mut pipeline = open();
    let mut tools = FakeToolsManager::default();
    tools.preinstall(Tool::YtDlp, installed("2026.11.01"));
    tools.preinstall(Tool::Ffmpeg, installed("8.0.1"));
    tools.fail_checks_with(Tool::YtDlp, ToolsErrorKind::Offline, "connection refused");
    tools.publish(Tool::Ffmpeg, "8.0.1");

    send(&mut pipeline, &mut tools, Command::CheckTools);

    let status = &pipeline.read_model().tools;
    let failure = status.failure.clone().expect("a failure");
    assert_eq!(failure.title, "Couldn't check for tool updates");
    assert_eq!(failure.details, "connection refused");
    assert!(status.ready());
    assert_eq!(status.tool(Tool::YtDlp).latest, None);
    assert!(status.can_retry());
}

#[test]
fn every_kind_of_tools_failure_has_a_plain_language_cause() {
    let mut causes = Vec::new();
    for kind in [
        ToolsErrorKind::Offline,
        ToolsErrorKind::Download,
        ToolsErrorKind::Disk,
        ToolsErrorKind::Broken,
    ] {
        let mut pipeline = open();
        let mut tools = FakeToolsManager::default();
        tools.publish(Tool::YtDlp, "2026.12.12");
        tools.publish(Tool::Ffmpeg, "8.0.1");
        tools.fail_downloads_with(Tool::YtDlp, kind, "raw");
        send(&mut pipeline, &mut tools, Command::CheckTools);
        let failure = pipeline.read_model().tools.failure.clone().unwrap();
        assert!(!failure.action.is_empty());
        causes.push(failure.cause);
    }
    causes.dedup();
    assert_eq!(causes.len(), 4, "each kind gets its own cause: {causes:?}");
}
