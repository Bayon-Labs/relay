# Relay

A macOS app that re-publishes your videos to the Facebook Pages you manage. Paste links; each becomes a **Job** in the **Queue** that goes Fetch → Review → Publish, ending as a **Reel**, or as a **Page Video** when it doesn't meet the Reel limits. You can publish now or schedule, and Relay keeps a **History** with duplicate warnings, a size-capped **Library** of the downloads, and **Stats**.

The project codename is vidpipe: crates, the binary and data paths still use that name. Terms are defined in [GLOSSARY.md](GLOSSARY.md).

## Status

- **Sources**: YouTube (watch, `youtu.be`, Shorts). TikTok works for most public videos but is on hold; see [ADR-0003](docs/adr/0003-youtube-first-sources-and-destinations.md) and [#17](https://github.com/Bayon-Labs/relay/issues/17).
- **Destinations**: Facebook Pages.

## Requirements

- macOS 13 or later.
- Rust, via rustup. `rust-toolchain.toml` pins the version and rustup installs it on first build.
- Xcode. Either install its Metal toolchain once (`xcodebuild -downloadComponent MetalToolchain`), or build with `--features gpui_platform/runtime_shaders` as below, which compiles the shaders when the app starts.
- Your own Facebook developer app ([ADR-0001](docs/adr/0001-facebook-login-without-a-backend.md)). **Settings → Facebook** walks you through it.

Relay downloads and updates its own yt-dlp and ffmpeg ([ADR-0002](docs/adr/0002-tiktok-fetch-via-managed-yt-dlp.md)).

## Run

```bash
make run       # debug build, wrapped in Relay.app, then started
make install   # release build, installed as /Applications/Relay.app
make test      # every test
make lint      # clippy and rustfmt
```

`make help` lists them all. Both `run` and `install` wrap the binary in `Relay.app` with [bundle-macos.sh](crates/app/macos/bundle-macos.sh), which gives it its name, icon and notifications, and a stable signature for the Keychain.

`bundle-macos.sh` signs with your first "Apple Development" certificate, or `RELAY_SIGN_IDENTITY` if set. Unsigned builds work too, but macOS asks for your Keychain password after every rebuild.

Data lives in `~/Library/Application Support/vidpipe`; downloads go to `~/Movies/vidpipe` by default.

## Test

Real downloads from TikTok and YouTube are ignored by default:

```bash
cargo test -p vidpipe-fetcher-ytdlp --test real_fetch -- --ignored
```

A real Translate call through your Claude Code login is ignored too:

```bash
cargo test -p vidpipe-engine-claude --test contract -- --ignored
```

## Layout

- `crates/core`: all domain behaviour, no UI. Commands in, a read model and events out; the outside world only through port traits (Store, Fetcher, Publisher, Secrets, LibraryFiles, Clock, Notifier).
- `crates/store-sqlite`, `fetcher-ytdlp`, `publisher-facebook`, `secrets-keychain`, `library-fs`, `notifier-macos`: one adapter per port.
- `crates/engine-claude`: Claude Code as a CLI Agent Engine, running the Translate and Hashtags Transforms with `claude -p`, and reading your Claude 5-hour and weekly usage.
- `crates/app`: the GPUI app, which renders the read model and sends commands. `crates/app/macos` holds the bundling script and the icon.
- `docs/adr`: decisions. `docs/agents`: conventions for coding agents.
