/// A short message for the Owner about something the core did or refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Pasted text held no TikTok link, so nothing was added.
    NoTikTokLink,
    /// A Short Drama episode link was pasted; it wasn't added.
    ShortDramaNotSupported { url: String },
    /// A pasted link is for a video already in the Queue; it wasn't added again.
    AlreadyInQueue { url: String },
}

impl Notice {
    /// The plain-language message shown to the Owner.
    pub fn message(&self) -> String {
        match self {
            Notice::NoTikTokLink => "No TikTok link found in the pasted text.".to_owned(),
            Notice::ShortDramaNotSupported { .. } => "Short Drama isn't supported yet".to_owned(),
            Notice::AlreadyInQueue { .. } => "This video is already in the Queue.".to_owned(),
        }
    }
}
