//! Laying the Khmer speech over the video's own sound.

use std::path::Path;

use crate::hear::{levels, voice};
use crate::{DubLine, Take, wav};

/// How loud each actor usually is: about -14 LUFS, as videos online are.
const LOUDNESS: f64 = 0.23;
/// How much softer than usual a whisper may be, and louder a shout.
const SOFTEST: f64 = 0.5;
const LOUDEST: f64 = 1.4;
/// The most a take is turned up.
const MOST_GAIN: f64 = 4.0;
/// Seconds before and after an original line in which its voice is never
/// heard: the edges of its words.
const EDGES: (f64, f64) = (0.15, 0.25);

/// Mixes the video (input 0) with its background (1) and the [`speech`] (2),
/// which is at half volume. The background is lowered, and lowered more under
/// speech. So does the original voice (3) lower it, but that's never heard: a
/// trace of it is left in the background, which would show where the Khmer is
/// shorter.
pub(crate) const FILTER: &str = "[2:a]volume=2,asplit=2[v1][v2];\
     [v1][3:a]amix=inputs=2:normalize=0:duration=longest,apad[key];\
     [1:a]volume=0.45[bg];\
     [bg][key]sidechaincompress=threshold=0.02:ratio=6:attack=15:release=350[duck];\
     [duck][v2]amix=inputs=2:normalize=0:duration=first,alimiter=limit=0.89:level=false[out]";

/// All that's said, at half volume so that nothing clips: each line's take at
/// its start, as loud next to the actor's others as the original was. And
/// between the lines, what the actors do without words, such as a laugh or a
/// gasp, from `original`, their own voices.
pub(crate) fn speech(
    original: &[i16],
    rate: u32,
    lines: &[DubLine],
    takes: &[Take],
    starts: &[f64],
) -> Vec<i16> {
    let at = |t: f64| ((t.max(0.0) * f64::from(rate)) as usize).min(original.len());
    let loud: Vec<f64> = lines
        .iter()
        .map(|l| loudness(&original[at(l.start)..at(l.end)], rate))
        .collect();
    let mut speech = vec![0.0; original.len()];
    for (i, (take, &start)) in takes.iter().zip(starts).enumerate() {
        let (sound, sound_rate) = read(&take.file);
        let within = |t: f64| ((t * f64::from(sound_rate)) as usize).min(sound.len());
        let sound = &sound[within(take.from)..within(take.to)];
        let theirs = lines
            .iter()
            .zip(&loud)
            .filter(|(l, _)| l.who == lines[i].who);
        let usual = usual(theirs.map(|(_, &loud)| loud));
        let target = LOUDNESS * (loud[i] / usual).clamp(SOFTEST, LOUDEST);
        let gain = (target / loudness(sound, sound_rate).max(1e-6)).min(MOST_GAIN);
        add(&mut speech[at(start)..], sound, gain, (sound_rate, rate));
    }
    for (from, to) in voice(original, rate) {
        let dubbed = lines
            .iter()
            .zip(takes.iter().zip(starts))
            .any(|(l, (t, &s))| {
                from < l.end + EDGES.1 && to > l.start - EDGES.0 || from < s + t.seconds() && to > s
            });
        if !dubbed {
            let (from, to) = (at(from - 0.05), at(to + 0.1));
            add(&mut speech[from..], &original[from..to], 1.0, (rate, rate));
        }
    }
    speech.iter().map(|s| (s / 2.0) as i16).collect()
}

fn read(path: &Path) -> (Vec<i16>, u32) {
    wav::read(path).unwrap_or((Vec::new(), 1))
}

/// Adds `sound`, of one rate, to `speech`, of another, without a click at
/// either end.
fn add(speech: &mut [f64], sound: &[i16], gain: f64, (from, to): (u32, u32)) {
    let step = f64::from(from) / f64::from(to);
    let fade = f64::from(from) * 0.01;
    for (i, out) in speech.iter_mut().enumerate() {
        let i = (i as f64 * step) as usize;
        let Some(&sample) = sound.get(i) else { break };
        let edge = (i.min(sound.len() - 1 - i) as f64 / fade).min(1.0);
        *out += f64::from(sample) * gain * edge;
    }
}

/// The middle one of `loud`, how loud each line of an actor is.
pub(crate) fn usual(loud: impl Iterator<Item = f64>) -> f64 {
    let mut loud: Vec<f64> = loud.collect();
    loud.sort_by(f64::total_cmp);
    loud.get(loud.len() / 2).map_or(1e-6, |l| l.max(1e-6))
}

/// How loud `samples` sound, from 0 to 1: the power of their 20 ms frames,
/// less those 10 dB under it, which are pauses.
pub(crate) fn loudness(samples: &[i16], rate: u32) -> f64 {
    let mut powers: Vec<f64> = levels(samples, rate).iter().map(|l| l * l).collect();
    let mean = |p: &[f64]| p.iter().sum::<f64>() / p.len().max(1) as f64;
    let least = mean(&powers) * 0.1;
    powers.retain(|&p| p > least);
    mean(&powers).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 8000;

    /// A tone this loud (0 to 1) at these times, over `seconds`.
    fn tones(seconds: f64, heard: &[(f64, f64, f64)]) -> Vec<i16> {
        (0..(seconds * f64::from(RATE)) as usize)
            .map(|i| i as f64 / f64::from(RATE))
            .map(|t| {
                let loud = heard.iter().find(|h| (h.0..h.1).contains(&t));
                let wave = (t * 200.0 * std::f64::consts::TAU).sin() * 32767.0;
                (loud.map_or(0.0, |h| h.2) * std::f64::consts::SQRT_2 * wave) as i16
            })
            .collect()
    }

    #[test]
    fn lines_keep_their_feeling_and_wordless_sounds_stay() {
        let dir = tempfile::tempdir().unwrap();
        // Two lines, the second whispered, and a laugh after them. Another
        // actor has one past the end, as a rounded time can be.
        let original = tones(9.0, &[(1.0, 2.0, 0.1), (4.0, 5.0, 0.03), (7.0, 7.5, 0.05)]);
        let line = |who: &str, start: f64| DubLine {
            start,
            end: start + 1.0,
            slot: 2.0,
            who: who.into(),
            character: who.into(),
            text: String::new(),
            like: (start + 1.0, String::new()),
            khmer: String::new(),
        };
        let take = |name: &str, loud: f64| {
            let file = dir.path().join(name);
            // Half a second of silence first.
            wav::write(&file, &tones(2.0, &[(0.5, 2.0, loud)]), RATE).unwrap();
            Take {
                file,
                from: 0.5,
                to: 2.0,
                badness: 0.0,
            }
        };
        let takes = [take("a.wav", 0.4), take("b.wav", 0.2), take("c.wav", 0.4)];
        let lines = [line("Mom", 1.0), line("Mom", 4.0), line("Dad", 20.0)];

        let speech = speech(&original, RATE, &lines, &takes, &[1.0, 4.0, 20.0]);

        assert_eq!(speech.len(), original.len());
        let heard = |from: f64, to: f64, loud: f64| {
            let at = |t: f64| (t * f64::from(RATE)) as usize;
            let level = loudness(&speech[at(from)..at(to)], RATE) * 2.0;
            assert!((level - loud).abs() < 0.01, "{from} to {to}: {level}");
        };
        heard(0.0, 0.9, 0.0);
        // At the usual loudness, without the silence in the take.
        heard(1.1, 2.4, LOUDNESS);
        heard(2.6, 3.9, 0.0);
        // A whisper stays softer, but is heard.
        heard(4.1, 5.4, LOUDNESS * SOFTEST);
        // The laugh, as it was.
        heard(7.1, 7.4, 0.05);
    }
}
