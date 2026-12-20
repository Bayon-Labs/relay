use crate::StoreError;
use crate::tools::{FailedStep, Tool, ToolsError, ToolsErrorKind};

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

    /// A tools run failed. Every one of these offers Retry.
    pub(crate) fn tools(tool: Tool, step: &FailedStep, error: ToolsError) -> Self {
        let name = tool.name();
        let reason = match error.kind {
            ToolsErrorKind::Offline => "vidpipe couldn't reach the download server. \
                                        Your internet connection may be down."
                .to_owned(),
            ToolsErrorKind::Download => "The download server returned an error or the \
                                         download was cut short. The server may be busy."
                .to_owned(),
            ToolsErrorKind::Disk => "vidpipe couldn't write to its support folder. \
                                     The disk may be full or unavailable."
                .to_owned(),
            ToolsErrorKind::Broken => format!(
                "The downloaded {name} didn't run. The download may be damaged, \
                 or macOS may have blocked it."
            ),
        };
        let action = match error.kind {
            ToolsErrorKind::Offline => "Check your internet connection, then retry",
            ToolsErrorKind::Disk => "Free up disk space, then retry",
            ToolsErrorKind::Download | ToolsErrorKind::Broken => "Retry",
        };
        let (title, cause) = match step {
            FailedStep::Install => (
                format!("Couldn't install {name}"),
                format!("vidpipe needs {name} to fetch videos. {reason}"),
            ),
            FailedStep::Update { installed } => (
                format!("Couldn't update {name}"),
                format!("{reason} {name} {installed} is still installed and in use."),
            ),
            FailedStep::Check => (
                "Couldn't check for tool updates".to_owned(),
                format!("{reason} The installed {name} still works."),
            ),
        };
        Self {
            title,
            cause,
            action: action.to_owned(),
            details: error.details,
        }
    }
}
