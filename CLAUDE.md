# vidpipe

## Agent skills

### Issue tracker

Issues live in GitHub Issues on `Bayon-Labs/relay`, managed with the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default labels: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

## Development

Rust workspace (toolchain pinned in `rust-toolchain.toml`; GPUI needs a recent stable):

```
crates/
  core/          vidpipe-core: pipeline core. All domain behaviour, no UI, no GPUI.
                 Commands in (`Pipeline::execute`), read model + events out.
                 Talks to the world only through port traits (`Store`, ...);
                 in-memory fakes live in `vidpipe_core::fakes`.
  store-sqlite/  vidpipe-store-sqlite: SQLite adapter for the `Store` port.
  publisher-facebook/  vidpipe-publisher-facebook: Graph API adapter for the `Publisher`
                 port, plus the loopback redirect the Facebook login returns to.
  secrets-keychain/  vidpipe-secrets-keychain: macOS Keychain adapter for the `Secrets`
                 port (every call fails off macOS).
  notifier-macos/  vidpipe-notifier-macos: macOS notifications adapter for the `Notifier`
                 port (shows nothing off macOS).
  engine-claude/  vidpipe-engine-claude: Claude Code (`claude -p`) as a CLI Agent Engine:
                 the Translate and Hashtags Transforms, and the Owner's usage limits.
                 Contract tests run a fake `claude` printing recorded stream-json.
  engine-voxpocket/  vidpipe-engine-voxpocket: VoxPocket as a Local Model Engine: speaks a
                 Khmer script, one WAV per line, through `voxpocket-worker` (native/), and
                 downloads the Dub's models. `khmer-voice` runs it from the terminal.
                 Contract tests run a fake worker.
  transform-dub/  vidpipe-transform-dub: the Dub Transform. Hears the speech (whisper.cpp,
                 sherpa-onnx's separator), casts and translates with Claude Code, speaks
                 each line in its actor's cloned voice, rewords long lines, mixes over the music.
  app/           vidpipe-app: thin GPUI app (binary `vidpipe`). Renders the read model,
                 sends commands. No domain logic.
```

Later adapters go in sibling crates named after their port: `crates/fetcher-ytdlp`
(yt-dlp/ffmpeg and the tools manager), `crates/publisher-facebook` (Graph API),
`crates/secrets-keychain` (macOS Keychain). Each implements a trait defined in `core`.

- Typecheck: `cargo check --workspace`
- Test everything: `cargo test --workspace`
- One test file: `cargo test -p vidpipe-core --test add_links`
- Real tool downloads (network, ignored by default): `cargo test -p vidpipe-fetcher-ytdlp --test real_tools -- --ignored`
- Real TikTok fetch (network, ignored by default; `VIDPIPE_YT_DLP`/`VIDPIPE_FFMPEG` name the tools):
  `cargo test -p vidpipe-fetcher-ytdlp --test real_fetch -- --ignored`
- Lint: `cargo clippy --workspace --all-targets` and `cargo fmt --all`
- Run the app (macOS): `cargo run -p vidpipe-app`
- The Dub's native tools (VoxCPM.cpp worker, whisper.cpp, sherpa-onnx): `make native`, which
  `make run`/`make install` do first; needs `brew install cmake`. Built into `target/native/bin`
  and bundled beside `vidpipe` in Relay.app.
- Speak a Khmer script: `make voice-setup` once (a 1.7 GB download), then `make voice SCRIPT=scene.txt`

Tests drive the core's public API against fakes; adapters get contract tests
(`crates/store-sqlite/tests/`, `crates/publisher-facebook/tests/` against a local
fake Graph API, and `crates/fetcher-ytdlp/tests/fetch_contract.rs` on recorded yt-dlp JSON
and error output in `tests/fixtures/`). The real-Keychain test is ignored by default; on a Mac run
`cargo test -p vidpipe-secrets-keychain -- --ignored`. GPUI views aren't unit-tested.
On Linux, building the app crate needs `libxkbcommon-dev` and `libxkbcommon-x11-dev`.
