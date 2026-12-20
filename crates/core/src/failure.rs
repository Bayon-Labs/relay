use crate::StoreError;

/// A failure the Owner can see: a plain-language title, the likely cause and
/// the primary action, with the raw error kept for "Show details".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub title: String,
    pub cause: String,
    pub action: String,
    /// The raw technical error, shown only under "Show details".
    pub details: String,
}

impl Failure {
    pub(crate) fn queue_not_loaded(error: StoreError) -> Self {
        Self {
            title: "Couldn't load the Queue".into(),
            cause: "vidpipe's saved data couldn't be read. The file may be damaged, \
                    or the disk may be full or unavailable."
                .into(),
            action: "Quit and reopen vidpipe".into(),
            details: error.details,
        }
    }

    pub(crate) fn queue_not_saved(error: StoreError) -> Self {
        Self {
            title: "Couldn't save the Queue".into(),
            cause: "The links weren't added because vidpipe couldn't write its saved data. \
                    The disk may be full or unavailable."
                .into(),
            action: "Free up disk space, then paste the links again".into(),
            details: error.details,
        }
    }
}
