//! VoxPocket as a Local Model Engine: speaks a Khmer [`Script`], one WAV per
//! line, with a separate voice for each character.
//!
//! The model runs in a background process (`voxpocket-worker`, built from
//! `native/worker.cpp`) that only knows how to speak one text into one file. What to speak, and what's already
//! spoken, is decided here.
//!
//! ```text
//! out/
//!   001-dara.wav      the lines, numbered in script order
//!   lines.json        each line's file, words and length in seconds
//!   takes/            every take, named by a hash of all that went into it,
//!                     so an unchanged line is never spoken twice
//! voices/
//!   dara.wav          the clip all of dara's lines are cloned from
//!   dara.txt          exactly what's said in the clip
//!   dara.json         the description Relay made the clip from
//! ```
//!
//! The Owner can put their own `dara.wav` and `dara.txt` in the voices folder;
//! Relay never overwrites a clip it didn't make.

mod install;
mod script;
mod wav;
mod worker;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use install::{INSTALL_BYTES, InstallProgress, MODELS, Model, install, installed};
pub use script::{Character, Clip, Line, Script, ScriptError, Warning};
use worker::{Job, Worker};

/// How long loading the model, or one line, may take. A slow Mac needs a few
/// minutes for a long line; this only catches a hang.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// What a new character says once, for their lines to be cloned from. The
/// model wants a clip of about 4 to 9 seconds.
const CLIP_TEXT: &str = "សួស្តីបងប្អូនទាំងអស់គ្នា ថ្ងៃនេះខ្ញុំមានរឿងមួយចង់ប្រាប់អ្នក។";

/// Why speaking failed: a plain-language cause for the Owner, and the raw
/// error for "Show details".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError {
    pub cause: String,
    pub details: String,
}

pub(crate) fn not_set_up(details: String) -> EngineError {
    EngineError {
        cause: "VoxPocket isn't set up. Install the voice models in Settings → Tools, or run `make voice-setup`.".into(),
        details,
    }
}

/// What's happening while a script is spoken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// The model is loading, which takes a while. Skipped when every line is
    /// already spoken.
    Loading,
    /// This character's voice is being made.
    MakingVoice(String),
    /// The line at `index` is being spoken.
    Speaking { index: usize },
    /// The line at `index` is ready. `reused` if it was spoken before.
    Spoken { index: usize, reused: bool },
}

/// One finished line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpokenLine {
    /// The WAV's name in the output folder.
    pub file: String,
    pub character: String,
    pub style: Option<String>,
    pub text: String,
    pub seconds: f64,
}

/// Where a script's audio goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub out: PathBuf,
    /// Shared between scripts, so a character sounds the same in every part of
    /// a series.
    pub voices: PathBuf,
}

/// Where the voice models are installed: `~/Library/Application Support/vidpipe/voxpocket`
/// on macOS, or `VIDPIPE_VOXPOCKET`.
pub fn home() -> PathBuf {
    std::env::var_os("VIDPIPE_VOXPOCKET").map_or_else(
        || {
            dirs::data_dir()
                .unwrap_or_else(|| Path::new(".").into())
                .join("vidpipe/voxpocket")
        },
        PathBuf::from,
    )
}

/// A native tool from `native/build.sh`, or the data one needs: in Relay.app,
/// beside the running binary or in `Resources`; in `target/native/bin` when run
/// with cargo.
pub fn native(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    ["", "../Resources"]
        .iter()
        .filter_map(|folder| Some(exe.parent()?.join(folder).join(name)))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/native/bin")
                .join(name)
        })
}

/// Runs VoxPocket.
#[derive(Debug, Clone)]
pub struct VoxPocket {
    pub(crate) worker: PathBuf,
    pub(crate) model: PathBuf,
    pub(crate) timeout: Duration,
    pub(crate) stop: Arc<AtomicBool>,
}

impl VoxPocket {
    /// VoxPocket as [`install`] puts it in `folder`.
    pub fn in_folder(folder: &Path) -> Self {
        Self::new(native("voxpocket-worker"), folder.join("voxpocket.gguf"))
    }

    pub fn new(worker: impl Into<PathBuf>, model: impl Into<PathBuf>) -> Self {
        Self {
            worker: worker.into(),
            model: model.into(),
            timeout: TIMEOUT,
            stop: Arc::default(),
        }
    }

    /// Gives up speaking once `stop` turns true.
    pub fn with_stop(mut self, stop: &Arc<AtomicBool>) -> Self {
        self.stop = stop.clone();
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Speaks every line of `script` that isn't spoken yet. `redo` holds the
    /// indexes of lines to speak again even so. Blocks until done.
    ///
    /// Finished lines are kept if it fails or is stopped part-way.
    pub fn speak(
        &self,
        script: &Script,
        folders: &Folders,
        redo: &[usize],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Vec<SpokenLine>, EngineError> {
        let takes = folders.out.join("takes");
        for folder in [&takes, &folders.voices] {
            std::fs::create_dir_all(folder).map_err(|e| disk(folder, e))?;
        }
        let mut worker = LazyWorker {
            engine: self,
            running: None,
        };

        let mut voices = HashMap::new();
        for character in script.characters() {
            // One who says nothing here doesn't need a voice yet.
            if script.lines().iter().any(|l| l.character == character.name) {
                let voice = self.voice(character, folders, &mut worker, progress)?;
                voices.insert(character.name.as_str(), voice);
            }
        }

        let mut spoken = Vec::new();
        let mut redone = Vec::new();
        for (index, line) in script.lines().iter().enumerate() {
            let voice = &voices[line.character.as_str()];
            let text = styled(line.style.as_deref(), &line.text);
            let take = takes.join(format!("{}.wav", take_name(voice, &text, &line.like)?));
            // The same words said twice share a take, so redo it only once.
            let redo = redo.contains(&index) && !redone.contains(&take);
            let reused = take.is_file() && !redo;
            if !reused {
                let worker = worker.get(progress)?;
                progress(Progress::Speaking { index });
                worker.speak(&match &line.like {
                    None => Job {
                        text: &text,
                        voice: None,
                        clip: Some(&voice.clip),
                        transcript: Some(&voice.transcript),
                        audio: &take,
                    },
                    Some(like) => Job {
                        text: &text,
                        voice: Some(&voice.clip),
                        clip: Some(&like.audio),
                        transcript: Some(&like.words),
                        audio: &take,
                    },
                })?;
                redone.push(take.clone());
            }
            let file = format!("{:03}-{}.wav", index + 1, line.character);
            let path = folders.out.join(&file);
            std::fs::copy(&take, &path).map_err(|e| disk(&path, e))?;
            spoken.push(SpokenLine {
                file,
                character: line.character.clone(),
                style: line.style.clone(),
                text: line.text.clone(),
                seconds: wav::seconds(&take).map_err(|e| disk(&take, e))?,
            });
            progress(Progress::Spoken { index, reused });
        }
        finish(&folders.out, &spoken)?;
        Ok(spoken)
    }

    /// The character's clip, made now if there's none or its description has
    /// changed.
    fn voice(
        &self,
        character: &Character,
        folders: &Folders,
        worker: &mut LazyWorker,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Voice, EngineError> {
        let path = |ending: &str| folders.voices.join(format!("{}.{ending}", character.name));
        let (clip, transcript, made) = (path("wav"), path("txt"), path("json"));

        let existing = match std::fs::read(&clip) {
            Ok(audio) => Some(hash(&[&audio])),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(disk(&clip, e)),
        };
        let current = existing.is_some_and(|clip_hash| {
            std::fs::read(&made)
                .ok()
                .and_then(|json| serde_json::from_slice::<Made>(&json).ok())
                // A clip Relay didn't make is the Owner's, whatever the
                // description says.
                .is_none_or(|made| made.clip != clip_hash || made.voice == character.voice)
        });
        if !current {
            let worker = worker.get(progress)?;
            progress(Progress::MakingVoice(character.name.clone()));
            // The clip goes in last: a clip without the other two files would
            // pass for the Owner's own if this were interrupted.
            let unfinished = path("new.wav");
            worker.speak(&Job {
                text: &styled(Some(&character.voice), CLIP_TEXT),
                voice: None,
                clip: None,
                transcript: None,
                audio: &unfinished,
            })?;
            let audio = std::fs::read(&unfinished).map_err(|e| disk(&unfinished, e))?;
            std::fs::write(&transcript, format!("{CLIP_TEXT}\n"))
                .map_err(|e| disk(&transcript, e))?;
            write_json(
                &made,
                &Made {
                    voice: character.voice.clone(),
                    clip: hash(&[&audio]),
                },
            )?;
            std::fs::rename(&unfinished, &clip).map_err(|e| disk(&clip, e))?;
        }

        let audio = std::fs::read(&clip).map_err(|e| disk(&clip, e))?;
        let words = std::fs::read_to_string(&transcript).unwrap_or_default();
        let words = words.trim();
        if words.is_empty() {
            return Err(EngineError {
                cause: format!(
                    "{} needs the exact words said in {}. Write them in that file, then try again.",
                    transcript.display(),
                    clip.display()
                ),
                details: "The clip has no transcript.".into(),
            });
        }
        Ok(Voice {
            hash: hash(&[&audio, words.as_bytes()]),
            clip,
            transcript: words.into(),
        })
    }
}

/// Starts the worker only when something needs speaking, as loading the model
/// is slow.
struct LazyWorker<'a> {
    engine: &'a VoxPocket,
    running: Option<Worker>,
}

impl LazyWorker<'_> {
    fn get(&mut self, progress: &mut dyn FnMut(Progress)) -> Result<&mut Worker, EngineError> {
        if self.running.is_none() {
            progress(Progress::Loading);
            self.running = Some(Worker::start(self.engine)?);
        }
        Ok(self.running.as_mut().expect("just started"))
    }
}

/// A character's voice, ready to clone.
struct Voice {
    clip: PathBuf,
    transcript: String,
    /// Of the clip and its transcript.
    hash: String,
}

/// How Relay made a clip.
#[derive(Serialize, Deserialize)]
struct Made {
    voice: String,
    /// The clip's hash, which tells a clip Relay made from the Owner's own.
    clip: String,
}

/// The model takes a style or a voice in brackets before the words.
fn styled(note: Option<&str>, text: &str) -> String {
    note.map(|note| format!("({note})")).unwrap_or_default() + text
}

/// A take's name goes by all that makes it sound as it does.
fn take_name(voice: &Voice, text: &str, like: &Option<Clip>) -> Result<String, EngineError> {
    let (voice, text) = (voice.hash.as_bytes(), text.as_bytes());
    Ok(match like {
        None => hash(&[voice, text]),
        Some(Clip { audio, words }) => {
            let sound = std::fs::read(audio).map_err(|e| disk(audio, e))?;
            hash(&[voice, text, &sound, words.as_bytes()])
        }
    })
}

/// FNV-1a. It names files, so unlike the standard library's hasher it has to
/// give the same answer in every version.
fn hash(parts: &[&[u8]]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        // Each part's length keeps ("ab", "c") apart from ("a", "bc").
        for byte in (part.len() as u64).to_le_bytes().iter().chain(*part) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// Writes `lines.json`, and deletes the numbered files the last run listed
/// that this one doesn't have, such as after a line is cut.
fn finish(out: &Path, spoken: &[SpokenLine]) -> Result<(), EngineError> {
    let manifest = out.join("lines.json");
    let before: Vec<SpokenLine> = std::fs::read(&manifest)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default();
    write_json(&manifest, &spoken)?;
    for old in before {
        let is_name = Path::new(&old.file).file_name() == Some(old.file.as_ref());
        if is_name && !spoken.iter().any(|line| line.file == old.file) {
            // It may have been deleted already.
            let _ = std::fs::remove_file(out.join(&old.file));
        }
    }
    Ok(())
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), EngineError> {
    let json = serde_json::to_vec_pretty(value).map_err(|e| disk(path, e.into()))?;
    std::fs::write(path, json).map_err(|e| disk(path, e))
}

fn disk(path: &Path, error: io::Error) -> EngineError {
    EngineError {
        cause: format!("Couldn't use {}.", path.display()),
        details: error.to_string(),
    }
}
