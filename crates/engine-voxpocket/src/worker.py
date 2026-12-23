"""Runs VoxPocket for the vidpipe-engine-voxpocket crate, which embeds this file.

Takes the model's folder as its argument and prints {"event": "ready"} once it's
loaded. Then each line of stdin is a JSON job to speak, answered in order by one
line of JSON on stdout. It ends when stdin closes.
"""

import json
import os
import sys
import traceback

# Libraries print to stdout. Keep the real one for answers and send the rest to
# stderr, at the descriptor level so native code is covered too.
answers = os.fdopen(os.dup(1), "w", encoding="utf-8")
os.dup2(2, 1)


def answer(event, **fields):
    print(json.dumps({"event": event, **fields}), file=answers, flush=True)


def load_clip(path, *_args, **_kwargs):
    """Stands in for torchaudio.load, which needs FFmpeg's shared libraries."""
    import soundfile
    import torch

    samples, rate = soundfile.read(path, dtype="float32", always_2d=True)
    return torch.from_numpy(samples.T.copy()), rate


def main(model_dir):
    import soundfile
    import torchaudio
    from voxcpm.core import VoxCPM

    torchaudio.load = load_clip
    model = VoxCPM.from_pretrained(model_dir, load_denoiser=False, optimize=False)
    answer("ready")

    for line in sys.stdin.buffer:
        job = json.loads(line)
        wav = model.generate(
            text=job["text"],
            prompt_wav_path=job["clip"],
            prompt_text=job["transcript"],
            cfg_value=2.0,
            inference_timesteps=10,
        )
        # Renamed into place once complete, so a file that exists is whole.
        partial = job["audio"] + ".part"
        soundfile.write(partial, wav, model.tts_model.sample_rate, format="WAV", subtype="PCM_16")
        os.replace(partial, job["audio"])
        answer("spoken")


try:
    main(sys.argv[1])
except ImportError:
    answer("failed", kind="setup", details=traceback.format_exc())
except Exception as error:
    memory = isinstance(error, MemoryError) or "out of memory" in str(error).lower()
    answer("failed", kind="memory" if memory else "model", details=traceback.format_exc())
