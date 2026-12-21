//! Scheduled publishing: the window of times Facebook accepts for a
//! scheduled post, and the clock the Pipeline checks it against.
//!
//! Facebook holds a scheduled post and publishes it itself, so the Mac can be
//! off. Its limits, from Meta's docs (checked 2026-12-20):
//! - Reels, `POST /{page-id}/video_reels` with `video_state=SCHEDULED`: the
//!   `scheduled_publish_time` "must be greater than 10 minutes from the
//!   current time and within 29 days of the current date"
//!   (<https://developers.facebook.com/docs/video-api/guides/reels-publishing>).
//! - Page Videos, `POST /{page-id}/videos` with `published=false`: the
//!   `scheduled_publish_time` "should be between 10 mins and 6 months from
//!   the time of publishing the video"
//!   (<https://developers.facebook.com/docs/graph-api/reference/page/videos/>).

use std::time::{Duration, SystemTime};

use crate::PostType;

/// Tells the time. [`SystemClock`] in the app; a fake in tests.
pub trait Clock: Send {
    fn now(&self) -> SystemTime;
}

/// The Mac's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// Facebook's minimum lead time for a scheduled post.
pub const FACEBOOK_MIN_LEAD: Duration = Duration::from_secs(10 * 60);
/// Time vidpipe allows for the upload on top of Facebook's minimum: Facebook
/// checks the time when the upload finishes, not when the Owner picks it.
pub const UPLOAD_ALLOWANCE: Duration = Duration::from_secs(5 * 60);
/// How far ahead a Reel can be scheduled.
pub const REEL_MAX_LEAD: Duration = Duration::from_secs(29 * 24 * 60 * 60);
/// How far ahead a Page Video can be scheduled: Facebook says 6 months,
/// counted here as 180 days to stay inside it.
pub const PAGE_VIDEO_MAX_LEAD: Duration = Duration::from_secs(180 * 24 * 60 * 60);

/// The times a post can be scheduled for, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleWindow {
    pub earliest: SystemTime,
    pub latest: SystemTime,
}

/// Why a time is outside the [`ScheduleWindow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleProblem {
    TooSoon,
    TooLate,
}

impl ScheduleWindow {
    /// The window for a post of `post_type` scheduled at `now`.
    pub fn for_post(post_type: PostType, now: SystemTime) -> Self {
        let max = match post_type {
            PostType::Reel => REEL_MAX_LEAD,
            PostType::PageVideo => PAGE_VIDEO_MAX_LEAD,
        };
        Self {
            earliest: now + FACEBOOK_MIN_LEAD + UPLOAD_ALLOWANCE,
            latest: now + max,
        }
    }

    pub fn check(&self, at: SystemTime) -> Result<(), ScheduleProblem> {
        if at < self.earliest {
            Err(ScheduleProblem::TooSoon)
        } else if at > self.latest {
            Err(ScheduleProblem::TooLate)
        } else {
            Ok(())
        }
    }

    pub fn contains(&self, at: SystemTime) -> bool {
        self.check(at).is_ok()
    }
}
