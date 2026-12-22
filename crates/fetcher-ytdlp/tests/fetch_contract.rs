//! Contract tests for the yt-dlp Fetcher: yt-dlp's JSON metadata and progress
//! output are the boundary (ADR-0002).
//!
//! Fixtures in `tests/fixtures/`:
//! - `tiktok_english.json`: recorded with `yt-dlp -J -f <FORMAT>` (yt-dlp
//!   2026.12.12) from a public TikTok video, with signed URLs, cookies,
//!   headers, thumbnails and account IDs stripped.
//! - `tiktok_chinese_handbuilt.json`, `tiktok_watermarked_handbuilt.json`:
//!   hand-built from the recorded one (no public Chinese video could be
//!   listed from the build container).
//! - `progress_stdout.txt`: recorded yt-dlp stdout with vidpipe's progress
//!   template, from a local download.
//! - `errors/*_recorded.txt`: yt-dlp 2026.12.12 stderr from real failed
//!   fetches (a made-up video ID, and a link that isn't a URL).
//! - `errors/*_handbuilt.txt`: errors that can't be triggered from the build
//!   container (offline, a broken extractor, private videos), worded as
//!   yt-dlp's source raises them.

use std::path::Path;
use std::time::Duration;

use vidpipe_core::{FetchErrorKind, FetchProgress, Fetcher, Language};
use vidpipe_fetcher_ytdlp::fetch::{
    FORMAT, FetchStopper, VideoMetadata, YtDlpFetcher, classify_error, parse_progress,
};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

#[test]
fn recorded_tiktok_json_parses_into_the_expected_metadata() {
    let metadata = VideoMetadata::parse(&fixture("tiktok_english.json")).unwrap();

    assert_eq!(
        metadata,
        VideoMetadata {
            video_id: "6718335390845095173".into(),
            author: "scout2015".into(),
            description: "Scramble up ur name & I’ll try to guess it😍❤️ #foryoupage #petsoftiktok #aesthetic"
                .into(),
            title: "Scramble up ur name & I’ll try to guess it😍❤️ #foryoupage #petsoftikt...".into(),
            duration: Duration::from_secs(10),
            width: 720,
            height: 1280,
            size: Some(1_542_130),
            ext: "mp4".into(),
        }
    );
    assert_eq!(Language::detect(&metadata.description), Language::English);
}

#[test]
fn a_chinese_description_is_captured_in_full_and_detected_as_chinese() {
    let metadata = VideoMetadata::parse(&fixture("tiktok_chinese_handbuilt.json")).unwrap();

    assert_eq!(
        metadata.description,
        "霸道总裁爱上我 第1集 她终于知道了真相 #短剧 #霸道总裁 #fyp"
    );
    assert_eq!(metadata.author, "example_drama");
    assert_eq!(metadata.duration, Duration::from_secs(61));
    assert_eq!((metadata.width, metadata.height), (1080, 1920));
    assert_eq!(metadata.size, None);
    assert_eq!(Language::detect(&metadata.description), Language::Chinese);
}

#[test]
fn a_watermarked_format_is_refused() {
    let error = VideoMetadata::parse(&fixture("tiktok_watermarked_handbuilt.json")).unwrap_err();

    assert!(error.details.contains("watermark"), "{}", error.details);
}

#[test]
fn the_format_selector_excludes_watermarked_downloads() {
    // TikTok's own "Download video" format carries a "watermarked" note in
    // yt-dlp; `!*=?` keeps formats whose note doesn't contain it, or has none.
    assert_eq!(
        FORMAT,
        "bv*[vcodec^=avc1][height<=1920]+ba[ext=m4a]/b[format_note!*=?watermark]"
    );
}

#[test]
fn not_json_is_an_error_with_the_raw_text_kept() {
    let error = VideoMetadata::parse("WARNING: something").unwrap_err();

    assert!(
        error.details.contains("WARNING: something"),
        "{}",
        error.details
    );
}

#[test]
fn recorded_progress_lines_parse_into_bytes_and_speed() {
    let progress: Vec<FetchProgress> = fixture("progress_stdout.txt")
        .lines()
        .filter_map(parse_progress)
        .collect();

    assert_eq!(progress.len(), 8);
    assert_eq!(
        progress[0],
        FetchProgress {
            received: 1024,
            total: Some(3_000_000),
            bytes_per_second: None,
        }
    );
    assert_eq!(
        progress[3],
        FetchProgress {
            received: 15360,
            total: Some(3_000_000),
            bytes_per_second: Some(13_059_904),
        }
    );
    assert_eq!(progress[7].percent(), Some(8));
}

#[test]
fn a_progress_line_with_only_an_estimated_size_uses_the_estimate() {
    assert_eq!(
        parse_progress("vidpipe-progress 500 NA 1000.5 NA"),
        Some(FetchProgress {
            received: 500,
            total: Some(1000),
            bytes_per_second: None,
        })
    );
    assert_eq!(parse_progress("[download] Destination: x.mp4"), None);
}

#[cfg(unix)]
mod with_a_fake_yt_dlp {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A shell script standing in for yt-dlp: it records its arguments,
    /// writes `info` where `--print-to-file` says, prints two progress lines,
    /// and writes a small video file at the `-o` template.
    fn fake_yt_dlp(dir: &Path, info: &str, exit: i32) -> std::path::PathBuf {
        let info_path = dir.join("fake-info.json");
        std::fs::write(&info_path, info).unwrap();
        let script = format!(
            r#"#!/bin/sh
case " $* " in
  # The captions, fetched after the video.
  *" --skip-download "*) printf '%s\n' "$@" > "{dir}/captions-args.txt"; exit 0 ;;
esac
printf '%s\n' "$@" > "{dir}/args.txt"
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    --print-to-file) info_to="$3"; shift 3 ;;
    *) shift ;;
  esac
done
cp "{info}" "$info_to"
echo "[download] Destination: somewhere"
echo "vidpipe-progress 5 10 NA 2.5"
echo "vidpipe-progress 10 10 NA 5.0"
if [ {exit} -ne 0 ]; then
  echo "ERROR: [TikTok] 1: Unable to extract webpage video data" >&2
  exit {exit}
fi
file=$(echo "$out" | sed -e "s/%(id)s/$(sed -n 's/.*"id": "\([0-9]*\)".*/\1/p' "{info}" | head -1)/" -e 's/%(ext)s/mp4/')
printf 'not really a video' > "$file"
"#,
            dir = dir.display(),
            info = info_path.display(),
        );
        let path = dir.join("yt-dlp");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn a_fetch_saves_the_video_into_the_library_and_reports_progress() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("Library");
        let yt_dlp = fake_yt_dlp(dir.path(), &fixture("tiktok_english.json"), 0);
        let mut fetcher = YtDlpFetcher::new(yt_dlp, dir.path().join("no-ffmpeg"), &library);
        let mut progress = Vec::new();

        let video = fetcher
            .fetch(
                "https://www.tiktok.com/@scout2015/video/6718335390845095173",
                &mut |p| progress.push(p),
            )
            .unwrap();

        assert_eq!(video.video_id, "6718335390845095173");
        assert_eq!(video.file, library.join("6718335390845095173.mp4"));
        assert!(video.file.exists());
        assert_eq!(
            video.size,
            "not really a video".len() as u64,
            "size is the file's"
        );
        assert_eq!(video.poster, None, "no ffmpeg, so no poster");
        assert_eq!(
            progress.last(),
            Some(&FetchProgress {
                received: 10,
                total: Some(10),
                bytes_per_second: Some(5),
            })
        );
        let args = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        let after = |flag: &str| args[args.iter().position(|a| *a == flag).unwrap() + 1];
        assert_eq!(after("-f"), FORMAT);
        assert!(args.contains(&"--no-playlist"));
        assert_eq!(
            args.last(),
            Some(&"https://www.tiktok.com/@scout2015/video/6718335390845095173")
        );
        // Then its captions, beside it, for the Dub.
        let captions = std::fs::read_to_string(dir.path().join("captions-args.txt")).unwrap();
        assert!(captions.contains("--write-auto-subs\n"));
        assert!(captions.contains(&format!("{}\n", library.join("%(id)s.%(ext)s").display())));
        assert!(captions.ends_with("6718335390845095173\n"));
    }

    #[test]
    fn a_failed_yt_dlp_run_keeps_its_error_output_for_show_details() {
        let dir = tempfile::tempdir().unwrap();
        let yt_dlp = fake_yt_dlp(dir.path(), &fixture("tiktok_english.json"), 1);
        let mut fetcher = YtDlpFetcher::new(
            yt_dlp,
            dir.path().join("no-ffmpeg"),
            dir.path().join("Library"),
        );

        let error = fetcher
            .fetch("https://www.tiktok.com/@a/video/1", &mut |_| {})
            .unwrap_err();

        assert!(
            error
                .details
                .contains("ERROR: [TikTok] 1: Unable to extract webpage video data"),
            "{}",
            error.details
        );
    }

    #[test]
    fn a_stopped_fetch_ends_at_once_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let yt_dlp = dir.path().join("yt-dlp");
        std::fs::write(
            &yt_dlp,
            "#!/bin/sh\necho 'vidpipe-progress 1 10 NA 1.0'\nexec sleep 30\n",
        )
        .unwrap();
        std::fs::set_permissions(&yt_dlp, std::fs::Permissions::from_mode(0o755)).unwrap();
        let stopper = FetchStopper::default();
        let mut fetcher = YtDlpFetcher::new(
            yt_dlp,
            dir.path().join("no-ffmpeg"),
            dir.path().join("Library"),
        )
        .with_stopper(stopper.clone());
        let started = std::time::Instant::now();

        let error = fetcher
            .fetch("https://www.tiktok.com/@a/video/1", &mut |_| stopper.stop())
            .unwrap_err();

        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(error.details.contains("yt-dlp exited"), "{}", error.details);
    }

    #[test]
    fn a_missing_yt_dlp_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let mut fetcher = YtDlpFetcher::new(
            dir.path().join("missing"),
            dir.path().join("no-ffmpeg"),
            dir.path().join("Library"),
        );

        let error = fetcher
            .fetch("https://www.tiktok.com/@a/video/1", &mut |_| {})
            .unwrap_err();

        assert!(error.details.contains("yt-dlp"), "{}", error.details);
    }
}

#[test]
fn yt_dlp_error_outputs_map_to_their_fetch_failure_categories() {
    let cases = [
        (
            "unavailable_ip_blocked_recorded.txt",
            FetchErrorKind::Unavailable,
        ),
        (
            "unavailable_private_handbuilt.txt",
            FetchErrorKind::Unavailable,
        ),
        (
            "unavailable_status_handbuilt.txt",
            FetchErrorKind::Unavailable,
        ),
        (
            "unsupported_not_a_url_recorded.txt",
            FetchErrorKind::UnsupportedLink,
        ),
        (
            "unsupported_url_handbuilt.txt",
            FetchErrorKind::UnsupportedLink,
        ),
        ("offline_dns_macos_handbuilt.txt", FetchErrorKind::Offline),
        (
            "offline_network_down_handbuilt.txt",
            FetchErrorKind::Offline,
        ),
        (
            "offline_mid_download_handbuilt.txt",
            FetchErrorKind::Offline,
        ),
        (
            "tool_broken_extract_handbuilt.txt",
            FetchErrorKind::ToolBroken,
        ),
        (
            "tool_broken_format_handbuilt.txt",
            FetchErrorKind::ToolBroken,
        ),
        ("unknown_disk_full_handbuilt.txt", FetchErrorKind::Unknown),
    ];
    for (name, kind) in cases {
        let output = fixture(&format!("errors/{name}"));
        assert_eq!(classify_error(&output), kind, "{name}");
    }
}

#[test]
fn a_yt_dlp_that_wont_run_is_a_broken_tool_with_the_raw_error_kept() {
    let mut fetcher = YtDlpFetcher::new(
        "/nonexistent/yt-dlp",
        "/nonexistent/ffmpeg",
        std::env::temp_dir().join("vidpipe-contract-missing-tool"),
    );
    let error = fetcher
        .fetch("https://www.tiktok.com/@owner/video/111", &mut |_| {})
        .unwrap_err();
    assert_eq!(error.kind, FetchErrorKind::ToolBroken);
    assert!(
        error.details.contains("/nonexistent/yt-dlp"),
        "{}",
        error.details
    );
}

#[test]
fn a_youtube_description_starts_with_the_title() {
    // Trimmed from `yt-dlp -J -f <FORMAT>` on a YouTube video: a merged
    // H.264 + AAC format, with the title and description as separate fields.
    let json = r#"{"id": "aqz-KE-bpKQ", "extractor_key": "Youtube",
        "title": "Big Buck Bunny", "description": "The 4K version.",
        "uploader": "Blender", "duration": 634, "width": 1920, "height": 1080,
        "filesize_approx": 312976782, "ext": "mp4",
        "format_id": "299+258", "format_note": "1080p60+high"}"#;

    let metadata = VideoMetadata::parse(json).unwrap();

    assert_eq!(metadata.video_id, "aqz-KE-bpKQ");
    assert_eq!(metadata.description, "Big Buck Bunny\n\nThe 4K version.");
    assert_eq!(metadata.ext, "mp4");
}
