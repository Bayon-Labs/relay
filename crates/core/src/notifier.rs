use crate::JobId;

/// Shows the Owner a system notification. Implemented with macOS
/// notifications by the app, and by [`crate::fakes::FakeNotifier`] in tests.
///
/// Showing one is best effort: a notification that can't be shown (the Owner
/// denied permission, say) is dropped, since the Queue shows the same news.
pub trait Notifier: Send {
    fn notify(&mut self, notification: &Notification);
}

/// What a notification is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    ReadyForReview,
    Published,
    Failed,
}

/// A notification about one Job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub kind: NotificationKind,
    pub job: JobId,
    pub title: String,
    pub body: String,
}

/// Notifies nobody: the Pipeline's notifier until one is attached.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&mut self, _: &Notification) {}
}
