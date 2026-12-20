//! Looking through History, and spotting duplicates: the same TikTok video
//! published to the same Page again.

use std::collections::HashSet;
use std::time::SystemTime;

use crate::{HistoryEntry, Job, PageId, ReadModel};

/// How a History entry turned out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryStatus {
    /// Published to its Page.
    Published,
    /// Published to a Page that already had the same video: the Owner
    /// pressed Post anyway.
    PostedAgain,
    /// Uploaded and held by Facebook until its time, which hasn't come yet.
    Scheduled,
}

impl HistoryStatus {
    pub const ALL: [HistoryStatus; 3] = [
        HistoryStatus::Published,
        HistoryStatus::PostedAgain,
        HistoryStatus::Scheduled,
    ];

    pub fn name(self) -> &'static str {
        match self {
            HistoryStatus::Published => "Published",
            HistoryStatus::PostedAgain => "Posted again",
            HistoryStatus::Scheduled => "Scheduled",
        }
    }
}

/// What the Owner is looking for in History. Empty fields match everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryFilter {
    /// Matched, ignoring case, against the TikTok video ID and link, the
    /// Page name, the post type and the post link.
    pub text: String,
    pub page: Option<PageId>,
    /// Published at or after this time.
    pub since: Option<SystemTime>,
    /// Published at or before this time.
    pub until: Option<SystemTime>,
    pub status: Option<HistoryStatus>,
}

/// One row of the History view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow<'a> {
    pub entry: &'a HistoryEntry,
    pub status: HistoryStatus,
}

impl HistoryFilter {
    fn matches(&self, row: &HistoryRow) -> bool {
        let entry = row.entry;
        let published = entry.post.published_at;
        let text = self.text.trim().to_lowercase();
        let text_matches = text.is_empty()
            || [
                entry.video_id.as_str(),
                entry.source_url.as_str(),
                entry.page_name.as_str(),
                entry.post.post_type.name(),
                entry.post.link.as_str(),
            ]
            .iter()
            .any(|field| field.to_lowercase().contains(&text));
        text_matches
            && self.page.as_ref().is_none_or(|page| entry.page == *page)
            && self.since.is_none_or(|since| published >= since)
            && self.until.is_none_or(|until| published <= until)
            && self.status.is_none_or(|status| row.status == status)
    }
}

impl ReadModel {
    /// History entries matching `filter`, newest first, as of now.
    pub fn find_history(&self, filter: &HistoryFilter) -> Vec<HistoryRow<'_>> {
        self.find_history_at(filter, SystemTime::now())
    }

    /// History entries matching `filter`, newest first, as of `now`: a
    /// scheduled post is Scheduled until its time.
    pub fn find_history_at(&self, filter: &HistoryFilter, now: SystemTime) -> Vec<HistoryRow<'_>> {
        let mut posted = HashSet::new();
        let mut rows: Vec<HistoryRow> = self
            .history
            .iter()
            .map(|entry| {
                let first = posted.insert((entry.video_id.as_str(), entry.page.0.as_str()));
                let status = if entry.post.scheduled && entry.post.published_at > now {
                    HistoryStatus::Scheduled
                } else if first {
                    HistoryStatus::Published
                } else {
                    HistoryStatus::PostedAgain
                };
                HistoryRow { entry, status }
            })
            .filter(|row| filter.matches(row))
            .collect();
        rows.reverse();
        rows
    }

    /// The latest History entry for `job`'s TikTok video on the Page it
    /// publishes to, if there is one: publishing it would post a duplicate.
    pub fn duplicate_of(&self, job: &Job) -> Option<&HistoryEntry> {
        let video_id = &job.info.as_ref()?.video_id;
        let page = job.page.as_ref().or(self.facebook.default_page.as_ref())?;
        self.history
            .iter()
            .rev()
            .find(|e| e.job != job.id && e.video_id == *video_id && e.page == *page)
    }
}
