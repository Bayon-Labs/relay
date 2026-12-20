# Facebook login without a backend, using the Owner's own app secret

vidpipe has exactly one user, the **Owner**. So it signs in through the Owner's own Facebook developer app, kept in Development mode, instead of a shared app with a server. In Development mode, the app's own admins need no App Review for `pages_show_list`, `pages_read_engagement` and `pages_manage_posts`. The Owner types the App ID and App Secret into Settings, and they're stored in the macOS Keychain. Login runs in the system browser and returns to a localhost redirect. The app swaps the short-lived token for a long-lived user token, which needs the app secret, and derives Page tokens that don't expire.

## Considered Options

- **A small backend that holds the secret**: this is the standard approach, and it's what vidpipe would need if it ever had other users. It was rejected because it means running a server for a one-person app.
- **Facebook Login for Devices**: it needs no secret. It was rejected because its permissions must be Login-Review-approved, and support for the Page publishing permissions isn't confirmed.
- **OIDC with PKCE**: it needs no secret either. It was rejected for now because it's unconfirmed that it returns a Graph user token that can publish.

## Consequences

Publishing vidpipe to other people means reopening this decision. A shipped binary must never contain a secret.
