//! macOS notifications adapter for the vidpipe core's [`Notifier`] port.
//!
//! Each notification is delivered on its own thread, so the pipeline never
//! waits for macOS. The first one makes macOS ask the Owner for permission.
//! When vidpipe runs as a bundled app the notifications are its own;
//! otherwise (`cargo run`) macOS shows them as Finder's. On other systems
//! nothing is shown, so the rest of vidpipe still builds and tests.

use vidpipe_core::{Notification, Notifier};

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
        // Not `get_bundle_identifier_or_default("Relay")`: it asks AppleScript
        // for the app named Relay, and when none is installed macOS pops up a
        // "Where is Relay?" app picker.
        let bundle = own_bundle_identifier().unwrap_or_else(|| "com.apple.Finder".into());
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

/// The bundle identifier from the Info.plist of the `.app` vidpipe runs in,
/// or `None` when it isn't bundled (`cargo run`).
#[cfg(target_os = "macos")]
fn own_bundle_identifier() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let info = app_bundle(&exe)?.join("Contents/Info");
    let output = std::process::Command::new("defaults")
        .arg("read")
        .arg(info)
        .arg("CFBundleIdentifier")
        .output()
        .ok()?;
    let id = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !id.is_empty()).then_some(id)
}

/// The `.app` folder holding `exe`, if it sits in one's `Contents/MacOS`.
fn app_bundle(exe: &std::path::Path) -> Option<&std::path::Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.ends_with("MacOS")
        && contents.ends_with("Contents")
        && app.extension().is_some_and(|e| e == "app"))
    .then_some(app)
}

#[cfg(test)]
mod tests {
    use super::app_bundle;
    use std::path::Path;

    #[test]
    fn only_a_binary_inside_an_app_bundle_has_one() {
        assert_eq!(
            app_bundle(Path::new("/Applications/Relay.app/Contents/MacOS/vidpipe")),
            Some(Path::new("/Applications/Relay.app"))
        );
        assert_eq!(app_bundle(Path::new("/repo/target/debug/vidpipe")), None);
    }
}
