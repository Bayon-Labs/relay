//! Whether a Job's video can be a Reel, or must be a Page Video.
//!
//! The limits are Meta's Reels video specifications, from "Reels Publishing
//! API" (<https://developers.facebook.com/docs/video-api/guides/reels-publishing/>,
//! checked 2026-12-20, page updated Jul 30, 2026): file type .mp4, aspect
//! ratio 9 x 16, minimum resolution 540 x 960 pixels, duration 3 to 90
//! seconds, and at most 30 API-published Reels per Page in a 24-hour moving
//! period. Frame rate (24 to 60 fps) isn't checked: Fetch doesn't report it.

use std::time::Duration;

use crate::{PostType, VideoInfo};

/// The shortest Reel, in seconds.
pub const REEL_MIN_SECONDS: u64 = 3;
/// The longest Reel, in seconds.
pub const REEL_MAX_SECONDS: u64 = 90;
/// The smallest Reel frame, width by height.
pub const REEL_MIN_SIZE: (u32, u32) = (540, 960);
/// How many Reels a Page may publish through the API in 24 hours.
pub const REEL_DAILY_LIMIT: u32 = 30;

/// 9:16, and how far from it a video may be (TikTok sometimes crops a
/// pixel or two, as in 1080×1918).
const REEL_ASPECT: f64 = 9.0 / 16.0;
const ASPECT_TOLERANCE: f64 = 0.01;

/// How a Job will be posted, and why, as Review shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostPlan {
    pub post_type: PostType,
    /// One plain sentence for the Owner.
    pub reason: String,
}

/// Decides how `info` is posted. `reel_limit_reached` is set once Facebook
/// refused the Job as a Reel because its Page reached the daily limit.
pub(crate) fn plan_post(info: &VideoInfo, reel_limit_reached: bool) -> PostPlan {
    let page_video = |reason: String| PostPlan {
        post_type: PostType::PageVideo,
        reason,
    };
    if reel_limit_reached {
        return page_video(format!(
            "Facebook refused it as a Reel: the Page has reached its limit of \
             {REEL_DAILY_LIMIT} Reels a day."
        ));
    }
    let extension = info
        .file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_uppercase();
    if extension != "MP4" {
        let kind = if extension.is_empty() {
            "an unknown kind of".to_owned()
        } else {
            format!("a {extension}")
        };
        return page_video(format!("Reels must be MP4 files, and this is {kind} file."));
    }
    let (width, height) = (info.width, info.height);
    if (info.aspect_ratio() - REEL_ASPECT).abs() > ASPECT_TOLERANCE {
        return page_video(format!(
            "Reels must be vertical (9:16), and this video is {width}×{height}."
        ));
    }
    let (min_width, min_height) = REEL_MIN_SIZE;
    if width < min_width || height < min_height {
        return page_video(format!(
            "Reels must be at least {min_width}×{min_height}, and this video is \
             {width}×{height}."
        ));
    }
    let seconds = info.duration.as_secs_f64();
    if seconds < REEL_MIN_SECONDS as f64 || seconds > REEL_MAX_SECONDS as f64 {
        return page_video(format!(
            "Reels must be {REEL_MIN_SECONDS} to {REEL_MAX_SECONDS} seconds long, and this \
             video is {}.",
            length(info.duration)
        ));
    }
    PostPlan {
        post_type: PostType::Reel,
        reason: format!("A vertical 9:16 MP4, {} long.", length(info.duration)),
    }
}

/// "42 seconds", or "2 min 5 s".
fn length(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("{seconds} seconds"),
        _ => format!("{} min {} s", seconds / 60, seconds % 60),
    }
}
