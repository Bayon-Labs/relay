//! Transforms: the ordered Stages between Fetch and Review that adapt a
//! Job's video or Description for the Page's audience. The list is empty in
//! v1; this is the interface future Transforms (dub, translation, hashtags,
//! Cover) plug into.
//!
//! A [`Transform`] is only "inputs in, outputs out". It doesn't say where its
//! work happens: a future Engine (a Local Model or a CLI Agent) lives inside
//! the implementation. The Pipeline asks for a Transform with
//! [`crate::Event::TransformRequested`], the app runs it with
//! [`run_transform`] on a background task, and feeds every
//! [`TransformReport`] back with [`crate::Command::RecordTransform`].

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::{JobId, Language};

/// Turned true when a Transform's Job is cancelled. Clones share it.
pub type Stop = Arc<AtomicBool>;

/// What a Transform works on: the Job's video and Description as they stand
/// after Fetch and any earlier Transforms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformInput {
    pub video_id: String,
    pub file: PathBuf,
    pub description: String,
    pub language: Language,
    /// The Owner's Instructions for this Transform; empty if none.
    pub instructions: String,
}

/// What a Transform changed. `None` keeps the input as it was.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransformOutput {
    /// A new video file, such as a dubbed copy.
    pub file: Option<PathBuf>,
    /// A new Description, such as a translation.
    pub description: Option<String>,
}

/// How far a Transform has got: the step it's on, such as "Speaking 3 of
/// 9", and a whole percentage of all of it, each when it can tell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransformProgress {
    pub step: Option<String>,
    pub percent: Option<u8>,
    /// About how long until it's done.
    pub remaining: Option<std::time::Duration>,
}

/// A Transform failure, carrying the raw error for "Show details".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformError {
    /// Why it failed, in plain language, when the Transform can tell.
    pub cause: Option<String>,
    pub details: String,
}

impl TransformError {
    pub fn new(details: impl Into<String>) -> Self {
        Self {
            cause: None,
            details: details.into(),
        }
    }

    /// Adds the plain-language cause the Owner sees.
    pub fn with_cause(mut self, cause: impl Into<String>) -> Self {
        self.cause = Some(cause.into());
        self
    }
}

/// One Transform Stage. Its position in the list given to
/// [`crate::Pipeline::with_transforms`] is its order.
pub trait Transform: Send {
    /// The Transform's name as the Owner sees it, such as "Khmer dub".
    fn name(&self) -> &str;
    /// Deletes anything it keeps for `video_id`, whose Job was removed.
    /// Runs on a background task.
    fn forget(&mut self, _video_id: &str) {}
    /// Does the work. Blocks until done, or soon after `stop` turns true, when
    /// what it returns is ignored; runs on a background task.
    fn run(
        &mut self,
        input: &TransformInput,
        stop: &Stop,
        progress: &mut dyn FnMut(TransformProgress),
    ) -> Result<TransformOutput, TransformError>;
}

/// The Pipeline asks for the Transform at `index` to run on this Job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformRequest {
    pub job: JobId,
    pub index: usize,
    pub input: TransformInput,
}

/// One step of a Transform, fed back with [`crate::Command::RecordTransform`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformReport {
    pub job: JobId,
    pub index: usize,
    pub step: TransformStep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformStep {
    Progress(TransformProgress),
    Done(TransformOutput),
    Failed(TransformError),
}

/// Runs one Transform, reporting each step.
pub fn run_transform(
    transform: &mut dyn Transform,
    request: &TransformRequest,
    stop: &Stop,
    report: &mut dyn FnMut(TransformReport),
) {
    let (job, index) = (request.job, request.index);
    let result = transform.run(&request.input, stop, &mut |progress| {
        report(TransformReport {
            job,
            index,
            step: TransformStep::Progress(progress),
        })
    });
    let step = match result {
        Ok(output) => TransformStep::Done(output),
        Err(error) => TransformStep::Failed(error),
    };
    report(TransformReport { job, index, step });
}
