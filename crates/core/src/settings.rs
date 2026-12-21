/// The Owner's settings that aren't about Facebook or the Library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The Owner's TikTok handle, without the `@`. A video from another
    /// author gives a warning; `None` means no check.
    pub channel: Option<String>,
    /// Whether macOS notifications fire when a Job is ready for Review, is
    /// published or fails.
    pub notifications: bool,
    /// The names of the Transforms the Owner turned off. New Jobs skip them.
    pub transforms_off: Vec<String>,
    /// The Owner's Instructions for each Transform, by name: extra guidance
    /// it follows on every Job. A Transform without any has no entry.
    pub instructions: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            channel: None,
            notifications: true,
            transforms_off: Vec::new(),
            instructions: Default::default(),
        }
    }
}

impl Settings {
    /// A handle as the Owner typed it, tidied: no `@`, no spaces, lower case
    /// (TikTok handles aren't case-sensitive). Empty means none.
    pub fn handle(input: &str) -> Option<String> {
        let handle = input.trim().trim_start_matches('@').trim().to_lowercase();
        (!handle.is_empty()).then_some(handle)
    }

    /// The video's author if a Channel is set and the author isn't it.
    pub fn other_author<'a>(&self, author: &'a str) -> Option<&'a str> {
        let channel = self.channel.as_deref()?;
        let theirs = Self::handle(author)?;
        (theirs != channel).then_some(author)
    }
}
