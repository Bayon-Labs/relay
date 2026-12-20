//! vidpipe pipeline core.
//!
//! Owns all domain behaviour and knows nothing about UI. The app sends
//! [`Command`]s to a [`Pipeline`], gets [`Event`]s back, and renders the
//! [`ReadModel`]. The outside world is reached only through ports such as
//! [`Store`].

mod failure;
pub mod fakes;
mod job;
mod link;
mod notice;
mod pipeline;
mod store;
mod tools;

pub use failure::Failure;
pub use job::{Job, JobId, JobStatus, Stage, VideoRef};
pub use notice::Notice;
pub use pipeline::{Command, Event, Pipeline, ReadModel};
pub use store::{Store, StoreError};
pub use tools::{
    Download, FailedStep, InstalledTool, Tool, ToolActivity, ToolStatus, ToolsError,
    ToolsErrorKind, ToolsManager, ToolsReport, ToolsRun, ToolsStatus, run_tools,
};
