//! `cargo run -p vidpipe-transform-dub --example dub -- video.mp4 [instructions]`:
//! dubs one video from the terminal, as the app's Dub Transform would.

use std::path::PathBuf;
use std::time::Instant;

use vidpipe_core::{Language, Stop, Transform, TransformInput};
use vidpipe_engine_claude::ClaudeCode;
use vidpipe_transform_dub::Dub;

fn main() {
    let mut args = std::env::args().skip(1);
    let file = PathBuf::from(args.next().expect("usage: dub <video.mp4> [instructions]"));
    let ffmpeg = dirs::data_dir()
        .expect("a data folder")
        .join("vidpipe/tools/bin/ffmpeg");
    let mut dub = Dub::new(
        ClaudeCode::default(),
        vidpipe_engine_voxpocket::home(),
        ffmpeg,
    );
    let input = TransformInput {
        video_id: file.file_stem().unwrap().to_string_lossy().into_owned(),
        file,
        description: String::new(),
        language: Language::detect(""),
        instructions: args.next().unwrap_or_default(),
    };
    let started = Instant::now();
    let result = dub.run(&input, &Stop::default(), &mut |p| {
        if let Some(percent) = p.percent {
            eprintln!("{:>5.0} s  {percent}%", started.elapsed().as_secs_f64());
        }
    });
    match result {
        Ok(output) => println!(
            "{:?} in {:.0} s",
            output.file,
            started.elapsed().as_secs_f64()
        ),
        Err(e) => eprintln!("{}\n\n{}", e.cause.unwrap_or_default(), e.details),
    }
}
