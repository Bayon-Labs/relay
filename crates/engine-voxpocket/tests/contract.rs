//! VoxPocket against a fake `voxpocket-worker` and writes
//! a one-second WAV for every job.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use tempfile::TempDir;
use vidpipe_engine_voxpocket::{
    Clip, EngineError, Folders, Progress, Script, SpokenLine, VoxPocket,
};

const READY: &str = r#"echo '{"event":"ready"}'"#;
const SCENE: &str = "@dara = A young man\n@sophy = A young woman\n\
                     dara (angry): មួយ\nsophy: ពីរ\ndara: បី\n";

struct Setup {
    dir: TempDir,
    engine: VoxPocket,
}

impl Setup {
    /// A fake that speaks every job, and logs each one to `jobs`.
    fn new() -> Self {
        let speak = format!(
            r#"{READY}
while IFS= read -r job; do
  printf '%s\n' "$job" >> "$dir/jobs"
  audio=$(printf '%s' "$job" | sed 's/.*"audio":"\([^"]*\)".*/\1/')
  cp "$dir/second.wav" "$audio"
  # Every take differs, as the model's do.
  wc -l < "$dir/jobs" >> "$audio"
  echo '{{"event":"spoken"}}'
done"#
        );
        Self::running(&speak)
    }

    /// A fake that runs `body` (sh), with `$dir` set.
    fn running(body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let worker = dir.path().join("voxpocket-worker");
        std::fs::write(
            &worker,
            format!("#!/bin/sh\ndir='{}'\n{body}\n", dir.path().display()),
        )
        .unwrap();
        std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("second.wav"), one_second()).unwrap();
        std::fs::write(dir.path().join("model.gguf"), "").unwrap();
        let engine = VoxPocket::new(worker, dir.path().join("model.gguf"));
        Self { dir, engine }
    }

    fn folders(&self) -> Folders {
        Folders {
            out: self.path("out"),
            voices: self.path("voices"),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn try_speak(&self, script: &str, redo: &[usize]) -> Result<Vec<SpokenLine>, EngineError> {
        let script = Script::parse(script).unwrap();
        self.engine
            .speak(&script, &self.folders(), redo, &mut |_| {})
    }

    /// Speaks, and returns the jobs the worker got for it.
    fn jobs(&self, script: &str, redo: &[usize]) -> Vec<serde_json::Value> {
        let _ = std::fs::remove_file(self.path("jobs"));
        self.try_speak(script, redo).unwrap();
        std::fs::read_to_string(self.path("jobs"))
            .unwrap_or_default()
            .lines()
            .map(|job| serde_json::from_str(job).unwrap())
            .collect()
    }

    fn texts(&self, script: &str, redo: &[usize]) -> Vec<String> {
        self.jobs(script, redo)
            .iter()
            .map(|job| job["text"].as_str().unwrap().to_owned())
            .collect()
    }

    fn cause(&self) -> String {
        self.try_speak(SCENE, &[]).unwrap_err().cause
    }
}

/// 16-bit mono at 8 kHz, with a chunk before the audio.
fn one_second() -> Vec<u8> {
    let mut wav = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(8_000u32.to_le_bytes());
    wav.extend(16_000u32.to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend(16_000u32.to_le_bytes());
    wav.resize(wav.len() + 16_000, 0);
    wav
}

#[test]
fn each_characters_lines_are_cloned_from_one_clip() {
    let setup = Setup::new();
    let jobs = setup.jobs(SCENE, &[]);

    assert_eq!(jobs.len(), 5, "two voices, three lines");
    let text = |i: usize| jobs[i]["text"].as_str().unwrap();
    assert!(text(0).starts_with("(A young man)"));
    assert!(text(1).starts_with("(A young woman)"));
    assert!(jobs[0]["clip"].is_null() && jobs[0]["transcript"].is_null());
    assert_eq!([text(2), text(3), text(4)], ["(angry)មួយ", "ពីរ", "បី"]);
    let clip = |name: &str| setup.path("voices").join(name).display().to_string();
    assert_eq!(jobs[2]["clip"], clip("dara.wav"));
    assert_eq!(jobs[3]["clip"], clip("sophy.wav"));
    assert_eq!(jobs[4]["clip"], clip("dara.wav"));
    // What the clip says is what the model was told it says.
    assert_eq!(
        text(0),
        format!("(A young man){}", jobs[2]["transcript"].as_str().unwrap())
    );
}

#[test]
fn a_line_can_be_said_like_a_recording() {
    let setup = Setup::new();
    setup.try_speak(SCENE, &[]).unwrap();
    let shout = setup.path("shout.wav");
    let speak = || {
        let _ = std::fs::remove_file(setup.path("jobs"));
        let like = Clip {
            audio: shout.clone(),
            words: "Two!".into(),
        };
        let script = Script::parse(SCENE).unwrap().like([None, Some(like)]);
        let folders = setup.folders();
        setup
            .engine
            .speak(&script, &folders, &[], &mut |_| {})
            .unwrap();
        std::fs::read_to_string(setup.path("jobs")).unwrap_or_default()
    };

    std::fs::write(&shout, "a").unwrap();
    let job: serde_json::Value = serde_json::from_str(&speak()).unwrap();
    assert_eq!(job["text"], "ពីរ");
    let voice = setup.path("voices").join("sophy.wav");
    assert_eq!(job["voice"], voice.display().to_string());
    assert_eq!(job["clip"], shout.display().to_string());
    assert_eq!(job["transcript"], "Two!");

    assert_eq!(speak(), "", "it's kept like any take");
    std::fs::write(&shout, "b").unwrap();
    assert_ne!(speak(), "", "another recording is another take");
}

#[test]
fn lines_are_numbered_and_listed_with_their_length() {
    let setup = Setup::new();
    let spoken = setup.try_speak(SCENE, &[]).unwrap();

    let files: Vec<&str> = spoken.iter().map(|l| l.file.as_str()).collect();
    assert_eq!(files, ["001-dara.wav", "002-sophy.wav", "003-dara.wav"]);
    assert!(files.iter().all(|f| setup.path("out").join(f).is_file()));
    assert!(spoken.iter().all(|l| l.seconds == 1.0));
    let listed = std::fs::read(setup.path("out/lines.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<SpokenLine>>(&listed).unwrap(),
        spoken
    );
}

#[test]
fn nothing_is_spoken_twice() {
    let setup = Setup::new();
    setup.jobs(SCENE, &[]);
    let mut steps = Vec::new();
    let script = Script::parse(SCENE).unwrap();
    setup
        .engine
        .speak(&script, &setup.folders(), &[], &mut |p| steps.push(p))
        .unwrap();
    assert_eq!(
        steps,
        [0, 1, 2].map(|index| Progress::Spoken {
            index,
            reused: true
        }),
        "the model isn't even loaded"
    );
}

#[test]
fn only_what_changed_is_spoken_again() {
    let setup = Setup::new();
    setup.jobs(SCENE, &[]);

    let inserted = SCENE.replace("dara (angry)", "sophy: ថ្មី\ndara (angry)");
    assert_eq!(setup.texts(&inserted, &[]), ["ថ្មី"], "later lines move");
    let restyled = SCENE.replace("(angry)", "(sad)");
    assert_eq!(setup.texts(&restyled, &[]), ["(sad)មួយ"]);
    let revoiced = SCENE.replace("A young woman", "An old woman");
    let texts = setup.texts(&revoiced, &[]);
    assert!(texts[0].starts_with("(An old woman)"));
    assert_eq!(texts[1..], ["ពីរ"], "only sophy's lines");
}

#[test]
fn a_line_can_be_redone() {
    let setup = Setup::new();
    setup.jobs(SCENE, &[]);
    let file = setup.path("out/002-sophy.wav");
    let before = std::fs::read(&file).unwrap();

    assert_eq!(setup.texts(SCENE, &[1]), ["ពីរ"]);

    assert_ne!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn cut_lines_lose_their_file_but_other_files_stay() {
    let setup = Setup::new();
    setup.jobs(SCENE, &[]);
    std::fs::write(setup.path("out/notes.wav"), "mine").unwrap();

    setup.jobs(&SCENE.replace("dara: បី\n", ""), &[]);

    assert!(!setup.path("out/003-dara.wav").exists());
    assert!(setup.path("out/002-sophy.wav").exists());
    assert!(setup.path("out/notes.wav").exists());
}

#[test]
fn the_owners_own_clip_is_used_and_never_overwritten() {
    let setup = Setup::new();
    setup.jobs(SCENE, &[]);
    let clip = setup.path("voices/dara.wav");
    std::fs::write(&clip, "my recording").unwrap();
    std::fs::write(setup.path("voices/dara.txt"), "ពាក្យខ្ញុំ\n").unwrap();

    let jobs = setup.jobs(&SCENE.replace("A young man", "An old man"), &[]);

    assert_eq!(jobs.len(), 2, "dara's two lines, no new voice");
    assert!(jobs.iter().all(|j| j["transcript"] == "ពាក្យខ្ញុំ"));
    assert_eq!(std::fs::read(&clip).unwrap(), b"my recording");
}

#[test]
fn a_clip_without_its_words_is_explained() {
    let setup = Setup::new();
    std::fs::create_dir(setup.path("voices")).unwrap();
    std::fs::write(setup.path("voices/dara.wav"), "my recording").unwrap();
    assert!(setup.cause().contains("dara.txt"));
}

#[test]
fn lines_finished_before_a_failure_are_kept() {
    // Speaks both voices and one line, then fails.
    let setup = Setup::new();
    let worker = setup.path("voxpocket-worker");
    let works = std::fs::read_to_string(&worker).unwrap();
    let fails = works.replace(
        "  audio=",
        "  [ $(wc -l < \"$dir/jobs\") -gt 3 ] && \
         echo '{\"event\":\"failed\",\"kind\":\"model\",\"details\":\"boom\"}' && exit\n  audio=",
    );
    std::fs::write(&worker, fails).unwrap();
    let error = setup.try_speak(SCENE, &[]).unwrap_err();
    assert_eq!(error.details, "boom");

    std::fs::write(&worker, works).unwrap();
    assert_eq!(setup.texts(SCENE, &[]), ["ពីរ", "បី"]);
}

#[test]
fn not_being_set_up_says_how_to_fix_it() {
    let mut setup = Setup::new();
    let model = setup.path("model.gguf");
    setup.engine = VoxPocket::new(setup.path("missing"), &model);
    assert!(setup.cause().contains("make voice-setup"), "no worker");
    setup.engine = VoxPocket::new(setup.path("voxpocket-worker"), setup.path("missing"));
    assert!(setup.cause().contains("make voice-setup"), "no model");

    let unloadable =
        Setup::running(r#"echo '{"event":"failed","kind":"setup","details":"bad GGUF"}'"#);
    assert!(unloadable.cause().contains("make voice-setup"));
}

#[test]
fn running_out_of_memory_is_explained() {
    let setup = Setup::running(r#"echo '{"event":"failed","kind":"memory","details":"MPS"}'"#);
    assert!(setup.cause().contains("out of memory"));
}

#[test]
fn a_crash_keeps_what_was_printed() {
    let setup = Setup::running("echo 'Segmentation fault' >&2; exit 139");
    let error = setup.try_speak(SCENE, &[]).unwrap_err();
    assert!(error.cause.contains("stopped unexpectedly"));
    assert!(!error.cause.contains("memory"));
    assert!(error.details.contains("Segmentation fault"), "{error:?}");
}

#[test]
fn being_killed_by_macos_is_put_down_to_memory() {
    let setup = Setup::running("kill -9 $$");
    assert!(setup.cause().contains("out of memory"));
}

#[test]
fn stopping_it_ends_the_worker_at_once() {
    let setup = Setup::running(&format!("{READY}\nread -r job\nexec sleep 30"));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let engine = setup.engine.clone().with_stop(&stop);
    let script = Script::parse(SCENE).unwrap();
    let started = std::time::Instant::now();
    std::thread::scope(|s| {
        let speaking = s.spawn(|| engine.speak(&script, &setup.folders(), &[], &mut |_| {}));
        std::thread::sleep(Duration::from_millis(300));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(speaking.join().unwrap().is_err());
    });
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_hang_is_stopped() {
    let mut setup = Setup::running("exec sleep 60");
    setup.engine = setup.engine.with_timeout(Duration::from_millis(200));
    assert!(setup.cause().contains("no answer"));
}
