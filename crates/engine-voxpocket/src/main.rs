//! `khmer-voice scene.txt`: speaks a script from the terminal.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use vidpipe_engine_voxpocket::{Folders, Progress, Script, VoxPocket};

const USAGE: &str = "\
Speaks a Khmer script with VoxPocket, one WAV per line.

Usage: khmer-voice <script.txt> [options]

  --out <folder>     where the audio goes (default: the script's name, beside it)
  --voices <folder>  the characters' voices (default: <out>/voices). Use the same
                     folder for every part of a series.
  --redo <numbers>   speak these lines again, such as --redo 3,7";

struct Args {
    script: PathBuf,
    folders: Folders,
    redo: Vec<usize>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match parse_args(args).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(args: Vec<String>) -> Result<Args, String> {
    let (mut script, mut out, mut voices, mut redo) = (None, None, None, Vec::new());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or(format!("{arg} needs a value.\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--out" => out = Some(PathBuf::from(value()?)),
            "--voices" => voices = Some(PathBuf::from(value()?)),
            "--redo" => {
                for number in value()?.split(',') {
                    match number.trim().parse::<usize>() {
                        Ok(n) if n > 0 => redo.push(n - 1),
                        _ => return Err(format!("\"{number}\" isn't a line's number.")),
                    }
                }
            }
            _ if arg.starts_with('-') || script.is_some() => {
                return Err(format!("Don't know what to do with {arg}.\n\n{USAGE}"));
            }
            _ => script = Some(PathBuf::from(arg)),
        }
    }
    let script = script.ok_or(USAGE)?;
    let out = out.unwrap_or_else(|| script.with_extension("audio"));
    let voices = voices.unwrap_or_else(|| out.join("voices"));
    Ok(Args {
        script,
        folders: Folders { out, voices },
        redo,
    })
}

fn run(args: Args) -> Result<(), String> {
    let source = std::fs::read_to_string(&args.script)
        .map_err(|e| format!("Couldn't read {}: {e}", args.script.display()))?;
    let script = Script::parse(&source).map_err(|e| e.to_string())?;
    let total = script.lines().len();
    if let Some(index) = args.redo.iter().find(|i| **i >= total) {
        return Err(format!(
            "There's no line {} to redo: the script has {total}.",
            index + 1
        ));
    }
    for warning in script.warnings() {
        eprintln!("Line {}: {}", warning.at, warning.message);
    }

    let engine = VoxPocket::in_folder(&home());
    let (mut started, mut busy) = (Instant::now(), 0.0);
    let mut fresh = Vec::new();
    let spoken = engine
        .speak(&script, &args.folders, &args.redo, &mut |step| match step {
            Progress::Loading => println!("Loading VoxPocket..."),
            Progress::MakingVoice(name) => println!("Making {name}'s voice..."),
            Progress::Speaking { .. } => started = Instant::now(),
            Progress::Spoken { index, reused } => {
                let line = &script.lines()[index];
                let time = if reused {
                    "already spoken".into()
                } else {
                    let seconds = started.elapsed().as_secs_f64();
                    busy += seconds;
                    fresh.push(index);
                    format!("{seconds:.0} s")
                };
                println!("[{}/{total}] {} ({time})", index + 1, line.character);
            }
        })
        .map_err(|e| format!("{}\n\n{}", e.cause, e.details.trim()))?;

    println!("\nSaved in {}", args.folders.out.display());
    let audio: f64 = fresh.iter().map(|i| spoken[*i].seconds).sum();
    if audio > 0.0 {
        println!(
            "{audio:.1} s of audio in {busy:.1} s: {:.1} s of work per second of audio.",
            busy / audio
        );
    }
    Ok(())
}

/// Where `setup.sh` puts VoxPocket: `~/Library/Application Support/vidpipe/voxpocket`
/// on macOS, or `VIDPIPE_VOXPOCKET`.
fn home() -> PathBuf {
    std::env::var_os("VIDPIPE_VOXPOCKET").map_or_else(
        || {
            dirs::data_dir()
                .unwrap_or_else(|| Path::new(".").into())
                .join("vidpipe/voxpocket")
        },
        PathBuf::from,
    )
}
