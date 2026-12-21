//! Installs the real yt-dlp and ffmpeg from their official sources into a
//! temporary directory. Needs the network, so it's ignored by default:
//!
//! ```text
//! cargo test -p vidpipe-fetcher-ytdlp --test real_tools -- --ignored --nocapture
//! ```

use vidpipe_core::{Tool, ToolsManager};
use vidpipe_fetcher_ytdlp::tools::ManagedTools;

#[test]
#[ignore = "downloads the real tools"]
fn the_real_tools_install_and_report_their_versions() {
    let dir = tempfile::tempdir().unwrap();
    let mut tools = ManagedTools::new(dir.path());

    for tool in Tool::ALL {
        let release = tools.latest_release(tool).unwrap();
        let mut last = None;
        let installed = tools
            .install(tool, &release, &mut |d| last = Some(d))
            .unwrap();
        println!(
            "{}: release {release}, version {}, {last:?}",
            tool.name(),
            installed.version
        );
        assert_eq!(tools.installed(tool).unwrap(), Some(installed));
        assert!(tools.path(tool).is_file());
    }
}
