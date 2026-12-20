//! vidpipe pipeline core.
//!
//! Owns all domain behaviour and knows nothing about UI. The app sends
//! [`Command`]s to a [`Pipeline`], gets [`Event`]s back, and renders the
//! [`ReadModel`]. The outside world is reached only through ports such as
//! [`Store`], [`Secrets`] and [`Publisher`].

mod facebook;
mod failure;
pub mod fakes;
mod job;
mod link;
mod notice;
mod pipeline;
mod publisher;
mod secrets;
mod store;
mod tools;

pub use facebook::{
    FacebookAccount, FacebookModel, FacebookRecord, Page, PageAvailability, PageId,
};
pub use failure::Failure;
pub use job::{Job, JobId, JobStatus, Stage, VideoRef};
pub use notice::Notice;
pub use pipeline::{Command, Event, Pipeline, ReadModel};
pub use publisher::{
    FacebookApp, ListedPage, LoginRequest, PageToken, Publisher, PublisherError,
    PublisherErrorKind, UserToken,
};
pub use secrets::{SecretKey, Secrets, SecretsError};
pub use store::{Store, StoreError};
pub use tools::{
    Download, FailedStep, InstalledTool, Tool, ToolActivity, ToolStatus, ToolsError,
    ToolsErrorKind, ToolsManager, ToolsReport, ToolsRun, ToolsStatus, run_tools,
};
