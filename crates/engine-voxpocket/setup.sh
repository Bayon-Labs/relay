#!/bin/sh
# Installs VoxPocket for the vidpipe-engine-voxpocket crate: a Python
# environment and the model, about 5 GB. Safe to run again: it picks up where
# it stopped.
set -eu

MODEL=muyleanging/VoxPocket-TTS-Khmer
# Pinned, so an update can't change how the characters sound.
REVISION=7c4390ed1813b56a5b4c36d5ec29ee6d12eccbcb
VOXCPM=2.0.3

case "$(uname)" in
    Darwin) data="$HOME/Library/Application Support" ;;
    *) data="${XDG_DATA_HOME:-$HOME/.local/share}" ;;
esac
home="${VIDPIPE_VOXPOCKET:-$data/vidpipe/voxpocket}"
python="$home/venv/bin/python"
mkdir -p "$home"

if [ ! -x "$python" ]; then
    # macOS's own python3 is too old, so try newer ones by name first.
    if command -v uv >/dev/null; then
        uv venv --seed --python 3.12 "$home/venv"
    else
        found=
        for candidate in python3.12 python3.13 python3.11 python3.10 python3; do
            if "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 10))' 2>/dev/null; then
                found=$candidate
                break
            fi
        done
        if [ -z "$found" ]; then
            echo "VoxPocket needs Python 3.10 or newer. Run: brew install python@3.12" >&2
            exit 1
        fi
        "$found" -m venv "$home/venv"
    fi
fi

echo "Installing the voxcpm library..."
"$python" -m pip install --quiet "voxcpm==$VOXCPM" soundfile

echo "Downloading VoxPocket (3.6 GB)..."
# The repository also holds three older checkpoints of the same size.
"$python" - "$MODEL" "$REVISION" "$home/model" <<'PYTHON'
import sys
from huggingface_hub import snapshot_download

model, revision, folder = sys.argv[1:]
snapshot_download(model, revision=revision, local_dir=folder,
                  ignore_patterns=["checkpoints/*", "images/*"])
PYTHON

echo "VoxPocket is ready in $home"
