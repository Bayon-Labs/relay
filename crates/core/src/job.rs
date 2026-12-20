/// Identifies a [`Job`] for its whole life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

/// Which TikTok video a [`Job`] is about.
///
/// A full link carries the TikTok video ID. A short link (vm.tiktok.com and
/// similar) only carries its share code until Fetch resolves it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VideoRef {
    VideoId(String),
    ShortLink(String),
}

/// One step of a [`Job`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Fetch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Waiting,
}

/// One TikTok video's trip from a pasted link to a published Reel or Page Video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: JobId,
    pub video: VideoRef,
    pub source_url: String,
    pub stage: Stage,
    pub status: JobStatus,
}
