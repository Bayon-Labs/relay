//! macOS notifications adapter for the vidpipe core's [`Notifier`] port.
//!
//! Each notification is delivered on its own thread, so the pipeline never
//! waits for macOS. The first one makes macOS ask the Owner for permission.
//! When vidpipe runs as a bundled app the notifications are its own;
//! otherwise (`cargo run`) macOS shows them as Finder's. On other systems
//! nothing is shown, so the rest of vidpipe still builds and tests.

use vidpipe_core::{Notification, Notifier};

/// The app name whose bundle identifier notifications are sent as.
pub const APP_NAME: &str = "vidpipe";

#[derive(Debug, Default, Clone, Copy)]
pub struct MacNotifier;

impl Notifier for MacNotifier {
    fn notify(&mut self, notification: &Notification) {
        let notification = notification.clone();
        let spawned = std::thread::Builder::new()
            .name("vidpipe-notification".into())
            .spawn(move || deliver(&notification));
        if let Err(error) = spawned {
            eprintln!("vidpipe: couldn't show a notification: {error}");
        }
    }
}

#[cfg(target_os = "macos")]
fn deliver(notification: &Notification) {
    use std::sync::Once;

    static APPLICATION: Once = Once::new();
    APPLICATION.call_once(|| {
        let bundle = mac_notification_sys::get_bundle_identifier_or_default(APP_NAME);
        // Fails only if already set, which the Once rules out.
        let _ = mac_notification_sys::set_application(&bundle);
    });
    // Best effort: the Queue shows the same news.
    if let Err(error) =
        mac_notification_sys::send_notification(&notification.title, None, &notification.body, None)
    {
        eprintln!("vidpipe: couldn't show a notification: {error}");
    }
}

#[cfg(not(target_os = "macos"))]
fn deliver(_: &Notification) {}
