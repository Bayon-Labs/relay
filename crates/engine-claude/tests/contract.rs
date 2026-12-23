//! The Claude Code Engine against a fake `claude` that prints recorded
//! stream-json output from `tests/fixtures/`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use vidpipe_core::{Language, Stop, Transform, TransformInput, TransformOutput};
use vidpipe_engine_claude::{ClaudeCode, Hashtags, Resets, Translate};

/// A fake `claude` in `dir` that runs `body` (sh).
fn fake(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("claude");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn printing(dir: &Path, fixture: &str) -> PathBuf {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    fake(dir, &format!("cat > /dev/null; cat '{}'", file.display()))
}

fn input(description: &str) -> TransformInput {
    TransformInput {
        video_id: "111".into(),
        file: PathBuf::from("/tmp/111.mp4"),
        description: description.into(),
        language: Language::Chinese,
        instructions: String::new(),
    }
}

fn run(transform: &mut dyn Transform, description: &str) -> Result<TransformOutput, String> {
    transform
        .run(&input(description), &Stop::default(), &mut |_| {})
        .map_err(|e| e.cause.unwrap_or(e.details))
}

#[test]
fn translate_returns_the_reply_and_records_the_usage_limits() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(printing(dir.path(), "translate.jsonl"));
    assert_eq!(claude.limits(), None);

    let out = run(&mut Translate(claude.clone()), "今天天气很好 #fyp").unwrap();

    assert_eq!(
        out.description.as_deref(),
        Some("ថ្ងៃនេះអាកាសធាតុល្អណាស់ ចូរយើងទៅសួនកំសាន្តទៅ!")
    );
    let limits = claude.limits().expect("limits recorded");
    assert_eq!(limits.five_hour.used_percent, 0.0);
    assert!((limits.seven_day.used_percent - 74.0).abs() < 1e-9);
    assert_eq!(
        limits.seven_day.resets,
        Resets::At(UNIX_EPOCH + Duration::from_secs(1_797_951_600))
    );
}

#[test]
fn hashtags_go_on_a_new_line_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let line =
        r##"{"type":"result","is_error":false,"result":"#កំប្លែង #funny #cambodia #ខ្មែរ #viral"}"##;
    let claude = ClaudeCode::new(fake(dir.path(), &format!("cat > /dev/null; echo '{line}'")));

    let out = run(&mut Hashtags(claude), "សួស្តី\n").unwrap();

    assert_eq!(
        out.description.as_deref(),
        Some("សួស្តី\n\n#កំប្លែង #funny #cambodia #ខ្មែរ #viral")
    );
}

#[test]
fn the_description_is_sent_on_stdin() {
    let dir = tempfile::tempdir().unwrap();
    // Echoes its stdin back as the result.
    let body =
        r#"text=$(cat); printf '{"type":"result","is_error":false,"result":"%s"}\n' "$text""#;
    let claude = ClaudeCode::new(fake(dir.path(), body));

    let out = run(&mut Translate(claude), "hello there").unwrap();

    assert_eq!(out.description.as_deref(), Some("hello there"));
}

#[test]
fn a_missing_claude_says_to_install_it() {
    let claude = ClaudeCode::new("/nonexistent/claude");
    let cause = run(&mut Translate(claude), "hi").unwrap_err();
    assert!(cause.contains("isn't installed"), "{cause}");
}

#[test]
fn not_logged_in_says_to_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(printing(dir.path(), "not_logged_in.jsonl"));
    let cause = run(&mut Translate(claude), "hi").unwrap_err();
    assert!(cause.contains("isn't logged in"), "{cause}");
}

#[test]
fn a_call_that_runs_too_long_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let claude =
        ClaudeCode::new(fake(dir.path(), "sleep 30")).with_timeout(Duration::from_millis(300));
    let cause = run(&mut Translate(claude), "hi").unwrap_err();
    assert!(cause.contains("took longer"), "{cause}");
}

#[test]
fn cancelling_ends_a_call_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let stop = Stop::default();
    let claude = ClaudeCode::new(fake(dir.path(), "exec sleep 30")).with_stop(&stop);
    let started = std::time::Instant::now();
    std::thread::scope(|s| {
        let asking = s.spawn(|| claude.ask("system", "hi"));
        std::thread::sleep(Duration::from_millis(200));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(asking.join().unwrap().is_err());
    });
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn pictures_are_shown_to_the_model_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let body = format!(
        r#"cat > {d}/said; echo "$@" > {d}/args; echo '{{"type":"result","is_error":false,"result":"ok"}}'"#
    );
    let claude = ClaudeCode::new(fake(dir.path(), &body)).with_model("opus");

    // More than a pipe holds.
    let picture = vec![7; 200_000];
    let said = claude.ask_showing("system", "Who?", &[("Line 0:".into(), picture)]);

    assert_eq!(said.unwrap(), "ok");
    let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
    assert!(args.contains("--input-format stream-json"), "{args}");
    assert!(args.contains("--model opus"), "{args}");
    let said = std::fs::read(dir.path().join("said")).unwrap();
    let said: serde_json::Value = serde_json::from_slice(&said).unwrap();
    let content = &said["message"]["content"];
    assert_eq!(content[0]["text"], "Who?");
    assert_eq!(content[1]["text"], "Line 0:");
    assert_eq!(content[2]["source"]["media_type"], "image/jpeg");
    let data = content[2]["source"]["data"].as_str().unwrap();
    assert!(data.starts_with("BwcH") && data.len() > 200_000);
}

#[test]
fn no_answer_is_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(fake(dir.path(), "cat > /dev/null; exit 1"));
    assert!(run(&mut Translate(claude), "hi").is_err());
}

#[test]
fn checking_the_limits_reads_the_usage_report() {
    let dir = tempfile::tempdir().unwrap();
    let claude = ClaudeCode::new(printing(dir.path(), "usage.jsonl"));
    let limits = claude.check_limits().unwrap();
    assert_eq!(limits.five_hour.used_percent, 62.0);
    assert_eq!(limits.seven_day.used_percent, 45.0);
    assert_eq!(Some(limits), claude.limits());
}

/// A real call to the installed Claude Code. Uses a little of the Owner's
/// 5-hour window.
#[test]
#[ignore = "calls the real Claude Code"]
fn a_real_translation() {
    let claude = ClaudeCode::default();
    let out = run(
        &mut Translate(claude.clone()),
        "今天天气很好，我们去公园吧！#fyp",
    )
    .unwrap();
    let text = out.description.unwrap();
    assert!(
        text.chars().any(|c| ('\u{1780}'..='\u{17FF}').contains(&c)),
        "{text}"
    );
    assert!(!text.contains('#'), "{text}");
    assert!(claude.limits().is_some());
}

#[test]
fn a_rewrite_sends_the_text_and_returns_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    // Echoes its stdin back, upper-cased, as the result.
    let body = r#"text=$(cat | tr a-z A-Z); printf '{"type":"result","is_error":false,"result":"%s"}\n' "$text""#;
    let claude = ClaudeCode::new(fake(dir.path(), body));
    assert_eq!(claude.rewrite("hello", "shout it").unwrap(), "HELLO");
}

#[test]
fn the_instructions_reach_claude_in_the_system_prompt() {
    let dir = tempfile::tempdir().unwrap();
    // Replies with every argument, so the test can see the system prompt.
    let body = r#"cat > /dev/null; args=$(printf '%s ' "$@" | tr '\n"' '  '); printf '{"type":"result","is_error":false,"result":"%s"}\n' "$args""#;
    let claude = ClaudeCode::new(fake(dir.path(), body));
    let mut input = input("hi");
    input.instructions = "Playful tone".into();
    let out = Translate(claude)
        .run(&input, &Stop::default(), &mut |_| {})
        .unwrap();
    assert!(out.description.unwrap().contains("Playful tone"));
}

/// The installed Claude Code's real `/usage`. Free: no model call.
#[test]
#[ignore = "runs the real Claude Code"]
fn a_real_usage_check() {
    let limits = ClaudeCode::default().check_limits().unwrap();
    assert!((0.0..=100.0).contains(&limits.seven_day.used_percent));
}
