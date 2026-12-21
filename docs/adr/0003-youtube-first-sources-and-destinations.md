# YouTube first; Sources and Destinations as providers

vidpipe was built for TikTok → Facebook Page. TikTok fetching turned out fragile: some public videos come back with no playable file unless the viewer is logged in, or only through TikTok's mobile app (#17). YouTube fetches reliably through the same managed yt-dlp. So YouTube → Facebook Page is the main path for now, and TikTok is on hold: it keeps working where it works, but gets no new work until #17 is decided.

The long-term shape is any **Source** to any **Destination**: a Source is where a video is fetched from (YouTube, TikTok), a Destination is where it's published (a Facebook Page today). The seams already exist as the core's `Fetcher` and `Publisher` ports. A new Source is a link parser plus a Fetcher; a new Destination is a Publisher plus its connect flow. We don't add a provider registry or plugin layer until a second Destination exists.

## Considered Options

- **Keep TikTok as the only Source and fix login-gated videos first**: rejected for now; it needs the Owner's browser cookies or the mobile API, and either takes design work (#17) before anything ships.
- **Generalise to pluggable providers now**: rejected as speculative. With one Destination, an abstraction would be shaped by guesses.

## Consequences

- The **Channel** check applies to TikTok only; YouTube videos aren't checked.
- "TikTok" in names, copy and failure messages (`Notice::NoTikTokLink`, "TikTok download failed") is now partly wrong and should become Source-neutral as code is touched.
- When a second Destination arrives, revisit ADR-0001: each Destination brings its own sign-in.
