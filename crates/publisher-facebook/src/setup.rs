//! What the Owner sets up on developers.facebook.com, shown in Settings.

use crate::PERMISSIONS;

/// The loopback port the login returns to. Facebook matches redirect URIs
/// exactly (Strict Mode), so the port is fixed.
pub const REDIRECT_PORT: u16 = 47863;

/// The loopback redirect the login returns to.
pub const REDIRECT_URI: &str = "http://localhost:47863/facebook/callback";

/// Step-by-step setup of the Owner's own developer app, for Settings.
pub fn setup_steps() -> Vec<String> {
    vec![
        "Go to developers.facebook.com/apps, log in with the Facebook account that manages \
         your Pages, and click Create App."
            .to_owned(),
        "Choose the use case for managing everything on your Page (Pages API), give the app a \
         name such as \"vidpipe\", and create it. Leave the app in Development mode: you are its \
         admin, so it needs no App Review."
            .to_owned(),
        format!(
            "Under the use case's permissions, add {}.",
            PERMISSIONS.join(", ")
        ),
        format!(
            "Add the Facebook Login product. vidpipe's login returns to {REDIRECT_URI}. \
             Facebook allows localhost redirects on its own while the app is in Development \
             mode; if Facebook Login > Settings > Valid OAuth Redirect URIs accepts it, add it \
             there too and save."
        ),
        "Open App settings > Basic, copy the App ID and the App Secret (click Show), paste them \
         below and click Save. They're kept in your macOS Keychain."
            .to_owned(),
        "Click Connect Facebook, log in in your browser, and allow every permission and Page \
         vidpipe asks for."
            .to_owned(),
    ]
}
