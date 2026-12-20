//! Stats: numbers about the pipeline itself. They're computed from recorded
//! [`StatsEvent`]s every time they're asked for, never kept as counters.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};

use crate::{FetchErrorKind, JobId, PostType, PublisherErrorKind, ReadModel};

/// Something that happened in the pipeline, recorded when it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsEvent {
    pub at: SystemTime,
    pub kind: StatsEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatsEventKind {
    /// A Job finished Fetch; `download` is how long Fetch took.
    Fetched { job: JobId, download: Duration },
    /// A Job is on its Page; `upload` is how long publishing took.
    Published {
        job: JobId,
        post_type: PostType,
        upload: Duration,
    },
    /// A Job's post was uploaded for Facebook to publish later. It's
    /// recorded after its `Published` event, which counts as published only
    /// once the scheduled time (kept in History) has passed.
    Scheduled { job: JobId },
    /// A Job's Stage failed.
    Failed {
        job: JobId,
        category: FailureCategory,
    },
    /// The Library was measured and its disk use had changed.
    LibraryMeasured { bytes: u64 },
}

/// What kind of failure a Job's Stage ran into, for grouping in Stats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FailureCategory {
    ToolBroken,
    VideoUnavailable,
    UnsupportedLink,
    FetchOther,
    Transform,
    FacebookUnreachable,
    FacebookLogin,
    PermissionMissing,
    RateLimited,
    ReelLimitReached,
    FacebookOther,
    /// Facebook refused the video itself.
    VideoRejected,
    /// Publishing couldn't start: no Page, no connection or no token.
    PublishNotReady,
}

impl FailureCategory {
    pub const ALL: [FailureCategory; 13] = [
        FailureCategory::ToolBroken,
        FailureCategory::VideoUnavailable,
        FailureCategory::UnsupportedLink,
        FailureCategory::FetchOther,
        FailureCategory::Transform,
        FailureCategory::FacebookUnreachable,
        FailureCategory::FacebookLogin,
        FailureCategory::PermissionMissing,
        FailureCategory::RateLimited,
        FailureCategory::ReelLimitReached,
        FailureCategory::FacebookOther,
        FailureCategory::VideoRejected,
        FailureCategory::PublishNotReady,
    ];

    /// The plain-language name the Stats view shows.
    pub fn name(self) -> &'static str {
        match self {
            FailureCategory::ToolBroken => "Download tool broke",
            FailureCategory::VideoUnavailable => "Video unavailable",
            FailureCategory::UnsupportedLink => "Not a single video",
            FailureCategory::FetchOther => "Other download error",
            FailureCategory::Transform => "Transform failed",
            FailureCategory::FacebookUnreachable => "Couldn't reach Facebook",
            FailureCategory::FacebookLogin => "Facebook login expired",
            FailureCategory::PermissionMissing => "Facebook permission missing",
            FailureCategory::RateLimited => "Facebook rate limit",
            FailureCategory::ReelLimitReached => "Daily Reel limit",
            FailureCategory::FacebookOther => "Other Facebook error",
            FailureCategory::VideoRejected => "Video rejected by Facebook",
            FailureCategory::PublishNotReady => "Not ready to publish",
        }
    }

    /// A stable code, for saving.
    pub fn code(self) -> &'static str {
        match self {
            FailureCategory::ToolBroken => "tool_broken",
            FailureCategory::VideoUnavailable => "video_unavailable",
            FailureCategory::UnsupportedLink => "unsupported_link",
            FailureCategory::FetchOther => "fetch_other",
            FailureCategory::Transform => "transform",
            FailureCategory::FacebookUnreachable => "facebook_unreachable",
            FailureCategory::FacebookLogin => "facebook_login",
            FailureCategory::PermissionMissing => "permission_missing",
            FailureCategory::RateLimited => "rate_limited",
            FailureCategory::ReelLimitReached => "reel_limit_reached",
            FailureCategory::FacebookOther => "facebook_other",
            FailureCategory::VideoRejected => "video_rejected",
            FailureCategory::PublishNotReady => "publish_not_ready",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.code() == code)
    }

    pub(crate) fn of_fetch(kind: FetchErrorKind) -> Self {
        match kind {
            FetchErrorKind::ToolBroken => FailureCategory::ToolBroken,
            FetchErrorKind::Unavailable => FailureCategory::VideoUnavailable,
            FetchErrorKind::UnsupportedLink => FailureCategory::UnsupportedLink,
            FetchErrorKind::Offline | FetchErrorKind::Unknown => FailureCategory::FetchOther,
        }
    }

    pub(crate) fn of_publish(kind: PublisherErrorKind) -> Self {
        match kind {
            PublisherErrorKind::Network => FailureCategory::FacebookUnreachable,
            PublisherErrorKind::InvalidApp | PublisherErrorKind::InvalidToken => {
                FailureCategory::FacebookLogin
            }
            PublisherErrorKind::PermissionMissing => FailureCategory::PermissionMissing,
            PublisherErrorKind::RateLimited => FailureCategory::RateLimited,
            PublisherErrorKind::ReelLimitReached => FailureCategory::ReelLimitReached,
            PublisherErrorKind::VideoRejected => FailureCategory::VideoRejected,
            PublisherErrorKind::Other => FailureCategory::FacebookOther,
        }
    }
}

/// How long each bucket of [`Stats::buckets`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsPeriod {
    #[default]
    Day,
    /// Monday to Sunday.
    Week,
    Month,
}

impl StatsPeriod {
    pub const ALL: [StatsPeriod; 3] = [StatsPeriod::Day, StatsPeriod::Week, StatsPeriod::Month];

    pub fn name(self) -> &'static str {
        match self {
            StatsPeriod::Day => "Day",
            StatsPeriod::Week => "Week",
            StatsPeriod::Month => "Month",
        }
    }

    /// The first day of the period `day` is in.
    fn start(self, day: Date) -> Date {
        match self {
            StatsPeriod::Day => day,
            StatsPeriod::Week => {
                let back = i64::from(day.weekday().to_monday_zero_offset());
                day.checked_sub(back.days()).unwrap_or(day)
            }
            StatsPeriod::Month => day.first_of_month(),
        }
    }

    fn next(self, start: Date) -> Option<Date> {
        let span = match self {
            StatsPeriod::Day => 1.day(),
            StatsPeriod::Week => 1.week(),
            StatsPeriod::Month => 1.month(),
        };
        start.checked_add(span).ok()
    }
}

/// The counts for one day, week or month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatsBucket {
    /// The bucket's first day, in the Owner's time zone.
    pub start: Date,
    /// Jobs that finished Fetch.
    pub processed: usize,
    pub reels: usize,
    pub page_videos: usize,
    pub scheduled: usize,
    /// Stage failures.
    pub failed: usize,
}

impl StatsBucket {
    fn new(start: Date) -> Self {
        Self {
            start,
            processed: 0,
            reels: 0,
            page_videos: 0,
            scheduled: 0,
            failed: 0,
        }
    }

    /// Reels and Page Videos.
    pub fn published(&self) -> usize {
        self.reels + self.page_videos
    }
}

/// How often one kind of failure happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailureCount {
    pub category: FailureCategory,
    pub count: usize,
}

/// The Library's disk use at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LibraryUsagePoint {
    pub at: SystemTime,
    pub bytes: u64,
}

/// Everything the Stats view shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stats {
    /// One per period from the first recorded event's to the last's, empty
    /// periods included, oldest first.
    pub buckets: Vec<StatsBucket>,
    pub average_download: Option<Duration>,
    pub average_upload: Option<Duration>,
    /// Most common first.
    pub failures: Vec<FailureCount>,
    /// Oldest first.
    pub library_usage: Vec<LibraryUsagePoint>,
}

impl Stats {
    /// Aggregates `events` into buckets of `period` in time zone `tz`, as of
    /// `now`. A Job in `scheduled` is published at that time, so it counts
    /// then, and not before.
    pub fn compute(
        events: &[StatsEvent],
        period: StatsPeriod,
        tz: &TimeZone,
        now: SystemTime,
        scheduled: &HashMap<JobId, SystemTime>,
    ) -> Self {
        let mut stats = Stats::default();
        let bucket_of = |at: SystemTime| -> Option<Date> {
            let timestamp = Timestamp::try_from(at).ok()?;
            Some(period.start(tz.to_datetime(timestamp).date()))
        };
        let mut counts: HashMap<Date, StatsBucket> = HashMap::new();
        let mut downloads = Vec::new();
        let mut uploads = Vec::new();
        let mut failures: HashMap<FailureCategory, usize> = HashMap::new();
        for event in events {
            let mut at = event.at;
            if let StatsEventKind::Published { job, .. } = &event.kind
                && let Some(&time) = scheduled.get(job)
            {
                if time > now {
                    continue;
                }
                at = time;
            }
            let Some(start) = bucket_of(at) else {
                continue;
            };
            let bucket = counts
                .entry(start)
                .or_insert_with(|| StatsBucket::new(start));
            match &event.kind {
                StatsEventKind::Fetched { download, .. } => {
                    bucket.processed += 1;
                    downloads.push(*download);
                }
                StatsEventKind::Published {
                    post_type, upload, ..
                } => {
                    match post_type {
                        PostType::Reel => bucket.reels += 1,
                        PostType::PageVideo => bucket.page_videos += 1,
                    }
                    uploads.push(*upload);
                }
                StatsEventKind::Scheduled { .. } => bucket.scheduled += 1,
                StatsEventKind::Failed { category, .. } => {
                    bucket.failed += 1;
                    *failures.entry(*category).or_default() += 1;
                }
                StatsEventKind::LibraryMeasured { bytes } => {
                    stats.library_usage.push(LibraryUsagePoint {
                        at: event.at,
                        bytes: *bytes,
                    });
                }
            }
        }
        if let (Some(&first), Some(&last)) = (counts.keys().min(), counts.keys().max()) {
            let mut start = first;
            while start <= last {
                stats.buckets.push(
                    counts
                        .get(&start)
                        .copied()
                        .unwrap_or_else(|| StatsBucket::new(start)),
                );
                match period.next(start) {
                    Some(next) => start = next,
                    None => break,
                }
            }
        }
        stats.average_download = average(&downloads);
        stats.average_upload = average(&uploads);
        stats.failures = failures
            .into_iter()
            .map(|(category, count)| FailureCount { category, count })
            .collect();
        stats
            .failures
            .sort_by(|a, b| b.count.cmp(&a.count).then(a.category.cmp(&b.category)));
        stats.library_usage.sort_by_key(|p| p.at);
        stats
    }
}

fn average(durations: &[Duration]) -> Option<Duration> {
    let count = u32::try_from(durations.len()).ok().filter(|&n| n > 0)?;
    Some(durations.iter().sum::<Duration>() / count)
}

impl ReadModel {
    /// Stats from every recorded event, in buckets of `period` in the
    /// Owner's time zone `tz`.
    /// A scheduled post counts as published once its time has passed `now`.
    pub fn stats(&self, period: StatsPeriod, tz: &TimeZone, now: SystemTime) -> Stats {
        let scheduled = self
            .history
            .iter()
            .filter(|e| e.post.scheduled)
            .map(|e| (e.job, e.post.published_at))
            .collect();
        Stats::compute(&self.stats_events, period, tz, now, &scheduled)
    }
}
