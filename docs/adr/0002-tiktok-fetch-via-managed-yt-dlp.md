# Fetch from TikTok with a self-managed yt-dlp

TikTok has no official API that returns a creator's own video files on demand. The Display API returns embed links only. The Content Posting API is upload-only. The Data Portability API is a slow bulk export with regional limits. So vidpipe fetches with yt-dlp and ffmpeg, which it downloads, version-checks and updates itself. yt-dlp gets the watermark-free file and the full **Description**. It breaks whenever TikTok changes its site and is usually fixed within days. Every fetch failure is therefore classified and shown in plain language, with a one-click "Update tools & retry". We accept that scraping sits in a terms-of-service grey area, because vidpipe only fetches the **Owner**'s own **Channel**.

## Considered Options

- **A native Rust TikTok scraper**: no maintained crate exists. We'd be re-implementing yt-dlp's extractor and fixing it ourselves every time it breaks.
- **Requiring Homebrew-installed yt-dlp**: it was rejected because the **Owner** would have to manage the tools, and versions would drift.

## Consequences

yt-dlp is called as an external process, and its JSON output is the boundary. The **Short Drama** format isn't supported by yt-dlp, so it needs its own fetch approach when that feature arrives.
