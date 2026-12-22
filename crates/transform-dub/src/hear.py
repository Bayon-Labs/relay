"""Hears a video's speech for the vidpipe-transform-dub crate, which embeds this file.

Takes the job's folder and VoxPocket's folder. Reads audio.wav from the job's
folder and writes there:

  voice.wav       the speech alone
  background.wav  everything else: music and effects
  heard.json      {"language": "ja", "lines": [{"start", "end", "text", "pitch"}]}

Times are in seconds. "pitch" is the speaker's typical pitch in Hz, 0 if unclear.
On failure it prints {"kind": "setup" | "memory" | "model", "details": ...} to
stdout and exits with 1.
"""

import json
import os
import sys
import traceback

# Libraries print to stdout; keep it for the failure answer only.
answers = os.fdopen(os.dup(1), "w", encoding="utf-8")
os.dup2(2, 1)


def separate(job, home):
    import numpy as np
    import sherpa_onnx
    import soundfile

    config = sherpa_onnx.OfflineSourceSeparationConfig(
        model=sherpa_onnx.OfflineSourceSeparationModelConfig(
            uvr=sherpa_onnx.OfflineSourceSeparationUvrModelConfig(
                model=os.path.join(home, "separator.onnx")
            ),
            num_threads=4,
        )
    )
    samples, rate = soundfile.read(os.path.join(job, "audio.wav"), dtype="float32", always_2d=True)
    out = sherpa_onnx.OfflineSourceSeparation(config).process(
        sample_rate=rate, samples=np.ascontiguousarray(samples.T)
    )
    for stem, name in zip(out.stems, ["voice", "background"]):
        soundfile.write(os.path.join(job, f"{name}.wav"), np.array(stem.data).T, out.sample_rate)


def pitch(samples, rate):
    """The median pitch of the voiced 40 ms frames, by autocorrelation."""
    import numpy as np

    size, low, high = int(rate * 0.04), int(rate / 400), int(rate / 70)
    found = []
    for at in range(0, len(samples) - size, size):
        frame = samples[at : at + size] - samples[at : at + size].mean()
        if np.sqrt((frame**2).mean()) < 0.02:
            continue
        corr = np.correlate(frame, frame, "full")[size - 1 :]
        lag = low + int(np.argmax(corr[low:high]))
        if corr[lag] > 0.3 * corr[0]:
            found.append(rate / lag)
    return round(float(np.median(found)), 1) if found else 0.0


def transcribe(job, home):
    import mlx_whisper
    import soundfile

    voice = os.path.join(job, "voice.wav")
    heard = mlx_whisper.transcribe(
        voice, path_or_hf_repo=os.path.join(home, "whisper"), word_timestamps=True
    )
    samples, rate = soundfile.read(voice, dtype="float32", always_2d=True)
    mono = samples.mean(axis=1)
    lines = []
    for segment in heard["segments"]:
        words = segment.get("words") or []
        start = words[0]["start"] if words else segment["start"]
        end = words[-1]["end"] if words else segment["end"]
        text = segment["text"].strip()
        if text and end - start >= 0.3:
            lines.append({
                "start": round(start, 2),
                "end": round(end, 2),
                "text": text,
                "pitch": pitch(mono[int(start * rate) : int(end * rate)], rate),
            })
    return {"language": heard.get("language") or "", "lines": lines}


def main(job, home):
    separate(job, home)
    heard = transcribe(job, home)
    partial = os.path.join(job, "heard.json.part")
    with open(partial, "w", encoding="utf-8") as file:
        json.dump(heard, file, ensure_ascii=False, indent=1)
    os.replace(partial, os.path.join(job, "heard.json"))


def fail(kind):
    print(json.dumps({"kind": kind, "details": traceback.format_exc()}), file=answers, flush=True)
    sys.exit(1)


try:
    main(sys.argv[1], sys.argv[2])
except ImportError:
    fail("setup")
except Exception as error:
    memory = isinstance(error, MemoryError) or "out of memory" in str(error).lower()
    fail("memory" if memory else "model")
