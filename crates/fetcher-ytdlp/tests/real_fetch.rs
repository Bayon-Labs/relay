//! Real fetches from TikTok and YouTube with real yt-dlp (network; ignored by default).
//!
//! `VIDPIPE_YT_DLP` and `VIDPIPE_FFMPEG` point at the tools (defaults: on PATH).
//! Run with `cargo test -p vidpipe-fetcher-ytdlp --test real_fetch -- --ignored`.

use vidpipe_core::Fetcher;
use vidpipe_fetcher_ytdlp::fetch::YtDlpFetcher;

#[test]
#[ignore = "downloads from TikTok"]
fn a_public_tiktok_video_is_fetched_into_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let yt_dlp = std::env::var("VIDPIPE_YT_DLP").unwrap_or_else(|_| "yt-dlp".into());
    let ffmpeg = std::env::var("VIDPIPE_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    let mut fetcher = YtDlpFetcher::new(yt_dlp, ffmpeg, dir.path());
    let mut reports = 0;

    let video = fetcher
        .fetch(
            "https://www.tiktok.com/@scout2015/video/6718335390845095173",
            &mut |_| reports += 1,
        )
        .unwrap();

    assert_eq!(video.video_id, "6718335390845095173");
    assert!(video.description.contains("#foryoupage"));
    assert!(video.size > 0 && video.file.exists());
    assert!(video.poster.is_some_and(|p| p.exists()));
    assert!(reports > 0);
}

#[test]
#[ignore = "downloads from YouTube"]
fn a_public_youtube_video_is_fetched_into_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let yt_dlp = std::env::var("VIDPIPE_YT_DLP").unwrap_or_else(|_| "yt-dlp".into());
    let ffmpeg = std::env::var("VIDPIPE_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    let mut fetcher = YtDlpFetcher::new(yt_dlp, ffmpeg, dir.path());

    let video = fetcher
        .fetch("https://www.youtube.com/watch?v=jNQXAC9IVRw", &mut |_| {})
        .unwrap();

    assert_eq!(video.video_id, "jNQXAC9IVRw");
    assert!(video.description.starts_with("Me at the zoo"));
    assert!(video.size > 0 && video.file.exists());
    assert!(video.file.extension().is_some_and(|e| e == "mp4"));
}
