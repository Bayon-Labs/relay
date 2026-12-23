//! vidpipe's GPUI app. It renders the pipeline core's read model and sends it
//! commands; all domain behaviour lives in `vidpipe-core`.

mod job_view;
mod menus;
mod player;
mod theme;
mod tools_view;
mod ui;
mod workspace;

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowOptions, px,
    size,
};
use gpui_component::Root;
use vidpipe_core::{Failure, Pipeline, Tool, Transform};
use vidpipe_engine_claude::{ClaudeCode, Hashtags, Translate};
use vidpipe_fetcher_ytdlp::fetch::{FetchStopper, YtDlpFetcher};
use vidpipe_fetcher_ytdlp::tools::ManagedTools;
use vidpipe_library_fs::DiskLibrary;
use vidpipe_notifier_macos::MacNotifier;
use vidpipe_publisher_facebook::GraphPublisher;
use vidpipe_secrets_keychain::KeychainSecrets;
use vidpipe_store_sqlite::SqliteStore;
use vidpipe_transform_dub::Dub;

use crate::job_view::JobWorker;
use crate::workspace::Workspace;

fn main() {
    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(|cx: &mut App| {
            gpui_component::init(cx);
            theme::register_fonts(cx);
            menus::install(cx);
            cx.activate(true);

            // The Transforms each Job runs between Fetch and Review, in order.
            let claude = ClaudeCode::default();
            let tools = ManagedTools::new(support_dir());
            let transforms: Vec<Box<dyn Transform>> = vec![
                Box::new(Dub::new(
                    claude.clone(),
                    vidpipe_engine_voxpocket::home(),
                    tools.path(Tool::Ffmpeg),
                )),
                Box::new(Translate(claude.clone())),
                Box::new(Hashtags(claude.clone())),
            ];
            let names: Vec<String> = transforms.iter().map(|t| t.name().to_owned()).collect();
            let _ = job_view::TRANSFORM_NAMES.set(names.clone());
            let pipeline = open_pipeline().map(|p| {
                p.with_transforms(names)
                    .with_library(DiskLibrary::new(), library_dir())
            });
            let library = pipeline
                .as_ref()
                .map(|p| p.read_model().library.folder.clone())
                .unwrap_or_else(|_| library_dir());
            let stopper = FetchStopper::default();
            let fetcher = YtDlpFetcher::with_tools(&tools, library).with_stopper(stopper.clone());
            let (yt_dlp, ffmpeg) = (tools.path(Tool::YtDlp), tools.path(Tool::Ffmpeg));
            let jobs = JobWorker::new(
                Box::new(fetcher),
                transforms,
                Box::new(GraphPublisher::new()),
            )
            .with_fetch_stopper(stopper.clone())
            .with_fetcher_for(move |folder| {
                Box::new(
                    YtDlpFetcher::new(yt_dlp.clone(), ffmpeg.clone(), folder)
                        .with_stopper(stopper.clone()),
                )
            });
            let options = WindowOptions {
                // Opens in macOS full screen; the green button makes it a window.
                window_bounds: Some(WindowBounds::Fullscreen(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                window_min_size: Some(size(px(960.), px(600.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(theme::APP_NAME.into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.open_window(options, |window, cx| {
                // vidpipe is dark mode only, whatever the system appearance is.
                theme::apply(window, cx);
                let workspace =
                    cx.new(|cx| Workspace::new(pipeline, tools, jobs, claude, window, cx));
                cx.new(|cx| Root::new(workspace, window, cx))
            })
            .detach_and_log_err(cx);
            // vidpipe has one window; closing it quits.
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
}

/// Opens the core on the saved Queue in the app's support directory, with
/// Facebook through the Graph API and secrets in the Keychain.
fn open_pipeline() -> Result<Pipeline<SqliteStore>, Failure> {
    let path = database_path();
    let store =
        SqliteStore::open(&path).map_err(|error| Failure::store_not_opened(&path, error))?;
    Ok(Pipeline::open(store)?
        .with_facebook(GraphPublisher::new(), KeychainSecrets::new())
        .with_notifier(MacNotifier))
}

/// `~/Library/Application Support/vidpipe/vidpipe.sqlite3` on macOS.
fn database_path() -> PathBuf {
    support_dir().join("vidpipe.sqlite3")
}

/// `~/Library/Application Support/vidpipe` on macOS. The managed tools live
/// in its `tools` folder.
fn support_dir() -> PathBuf {
    let dir = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vidpipe");
    // If this fails, opening the database fails too and says why.
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// The default Library: `~/Movies/vidpipe` on macOS. The Owner can choose
/// another in Settings > Library.
fn library_dir() -> PathBuf {
    dirs::video_dir()
        .map(|dir| dir.join("vidpipe"))
        .unwrap_or_else(|| support_dir().join("Library"))
}
