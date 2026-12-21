/// A short message for the Owner about something the core did or refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Pasted text held no TikTok link, so nothing was added.
    NoTikTokLink,
    /// A Short Drama episode link was pasted; it wasn't added.
    ShortDramaNotSupported { url: String },
    /// A pasted link is for a video already in the Queue; it wasn't added again.
    AlreadyInQueue { url: String },
    /// The Owner cancelled the Facebook login.
    FacebookLoginCancelled,
    /// The Default Page can't be published to any more, so it was cleared.
    DefaultPageUnavailable { page_name: String },
    /// Facebook refused a Reel because the Page reached its daily Reel
    /// limit, so the Job posts as a Page Video instead.
    ReelLimitReached { page_name: String },
    /// A fetched video was posted by someone other than the Owner's Channel.
    /// It's a warning: the Job carries on.
    NotFromChannel { author: String, channel: String },
    /// The Owner tried to cancel a Job while it's publishing.
    PublishCantBeCancelled,
}

impl Notice {
    /// The plain-language message shown to the Owner.
    pub fn message(&self) -> String {
        match self {
            Notice::NoTikTokLink => {
                "No TikTok or YouTube link found in the pasted text.".to_owned()
            }
            Notice::ShortDramaNotSupported { .. } => "Short Drama isn't supported yet".to_owned(),
            Notice::AlreadyInQueue { .. } => "This video is already in the Queue.".to_owned(),
            Notice::FacebookLoginCancelled => "Facebook login was cancelled.".to_owned(),
            Notice::DefaultPageUnavailable { page_name } => format!(
                "{page_name} can't be published to any more, so it's no longer the Default Page."
            ),
            Notice::ReelLimitReached { page_name } => format!(
                "{page_name} has reached Facebook's limit of {} Reels a day, so this video is \
                 being posted as a Page Video instead.",
                crate::REEL_DAILY_LIMIT
            ),
            Notice::NotFromChannel { author, channel } => format!(
                "This video is from @{author}, not your Channel @{channel}. You can still \
                 publish it if you have the rights to it."
            ),
            Notice::PublishCantBeCancelled => "This Job is publishing and can't be cancelled \
                 now: Facebook may already have the video. Wait for it to finish."
                .to_owned(),
        }
    }
}
