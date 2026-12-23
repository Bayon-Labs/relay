#!/bin/zsh
# Builds the native tools the Dub runs, into target/native/bin, for
# bundle-macos.sh to put in Relay.app beside vidpipe:
#
#   voxpocket-worker                        speaks Khmer (VoxCPM.cpp + worker.cpp)
#   whisper-cli                             hears the speech (whisper.cpp)
#   silero-vad.bin                          tells speech from silence, for Whisper
#   sherpa-onnx-offline-source-separation   splits speech from music (sherpa-onnx),
#   libonnxruntime.*.dylib                  with the library it needs
#
# Needs cmake (`brew install cmake`). Each is pinned; a tool already built at
# its pin is skipped, so running this again is quick.
set -euo pipefail
cd "${0:A:h}/.."

VOXCPM=e5b89534e379c79b923c9969b79c3858d140bedb   # bluryar/VoxCPM.cpp
WHISPER=v1.9.6                                       # ggml-org/whisper.cpp
SHERPA=v2.0.4                                        # k2-fsa/sherpa-onnx
SHERPA_TAR=sherpa-onnx-$SHERPA-onnxruntime-1.24.4-osx-arm64-shared
SHERPA_SHA=340930c173acd73b330bc04128064e9fb9a2ec585728cb0e5c707f1013d9a4c9

out=target/native
bin=$out/bin
mkdir -p "$bin" "$out/src"
command -v cmake >/dev/null || { echo "cmake is needed: brew install cmake" >&2; exit 1; }

# A checkout of $2 at $3 in $out/src/$1.
checkout() {
  local dir=$out/src/$1
  if [[ ! -d $dir/.git ]]; then
    git clone --quiet "$2" "$dir"
  fi
  if [[ $(git -C "$dir" rev-parse HEAD) != $(git -C "$dir" rev-parse "$3^{commit}" 2>/dev/null) ]]; then
    git -C "$dir" fetch --quiet --tags origin
    git -C "$dir" checkout --quiet --force "$3"
  fi
}

built() { [[ -x $bin/$1 && $(cat "$bin/$1.pin" 2>/dev/null) == "$2" ]]; }

# Every Apple Silicon Mac, not only this one; no GPU, which can stall the screen.
portable=(-DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF -DGGML_METAL=OFF -DBUILD_SHARED_LIBS=OFF)

pin="$VOXCPM $(cat native/worker.cpp native/voxcpm.patch | shasum -a 256 | cut -c1-16)"
if ! built voxpocket-worker "$pin"; then
  checkout voxcpm https://github.com/bluryar/VoxCPM.cpp "$VOXCPM"
  src=$out/src/voxcpm
  git -C "$src" checkout --quiet src
  git -C "$src" apply "$PWD/native/voxcpm.patch"
  cp native/worker.cpp "$src/examples/voxpocket_worker.cpp"
  grep -q voxpocket-worker "$src/examples/CMakeLists.txt" || cat >>"$src/examples/CMakeLists.txt" <<'EOF'
add_executable(voxpocket-worker voxpocket_worker.cpp)
target_link_libraries(voxpocket-worker PRIVATE voxcpm)
EOF
  cmake -S "$src" -B "$src/build" "${portable[@]}" -DGGML_LLAMAFILE=ON -DVOXCPM_NATIVE=OFF -DVOXCPM_BUILD_TESTS=OFF \
    -DVOXCPM_BUILD_BENCHMARK=OFF -DVOXCPM_ENABLE_MP3=OFF -DVOXCPM_ENABLE_OPUS=OFF >/dev/null
  cmake --build "$src/build" --target voxpocket-worker -j >/dev/null
  cp "$src/build/examples/voxpocket-worker" "$bin/"
  echo "$pin" >"$bin/voxpocket-worker.pin"
fi

pin="$WHISPER, exact word times"
if ! built whisper-cli "$pin"; then
  checkout whisper https://github.com/ggml-org/whisper.cpp "$WHISPER"
  src=$out/src/whisper
  # With silence skipped, whisper-cli writes when each word was said on the
  # shortened clock, and only guesses it. Write the exact time (-dtw), on the
  # video's clock.
  git -C "$src" checkout --quiet src/whisper.cpp examples/cli/cli.cpp
  sed -i '' -E 's/const int64_t t0 = (state->result_all\[i_segment\]\.tokens\[i_token\])\.t0;/const auto \& tok = \1; const int64_t t0 = tok.t_dtw > -1 ? tok.t_dtw : tok.t0;/' \
    "$src/src/whisper.cpp"
  sed -i '' -E 's/auto (tok|tok_next) = whisper_full_get_token_data\(ctx, i, j\);/& \1.t0 = whisper_full_get_token_t0(ctx, i, j); \1.t1 = whisper_full_get_token_t1(ctx, i, j);/' \
    "$src/examples/cli/cli.cpp"
  [[ $(grep -c 'tok.t_dtw > -1' "$src/src/whisper.cpp") == 1 ]]
  [[ $(grep -c 'whisper_full_get_token_t0(ctx, i, j)' "$src/examples/cli/cli.cpp") == 2 ]]
  # Whisper is light enough for the CPU; Accelerate makes it quick.
  cmake -S "$src" -B "$src/build" "${portable[@]}" -DWHISPER_BUILD_TESTS=OFF -DWHISPER_SDL2=OFF >/dev/null
  cmake --build "$src/build" --target whisper-cli -j >/dev/null
  cp "$src/build/bin/whisper-cli" "$bin/"
  # Whisper's own copy of the detector, which its tests use.
  cp "$src/models/for-tests-silero-v6.2.0-ggml.bin" "$bin/silero-vad.bin"
  echo "$pin" >"$bin/whisper-cli.pin"
fi

if ! built sherpa-onnx-offline-source-separation "$SHERPA"; then
  tar=$out/src/$SHERPA_TAR.tar.bz2
  curl -fsSL -o "$tar" "https://github.com/k2-fsa/sherpa-onnx/releases/download/$SHERPA/$SHERPA_TAR.tar.bz2"
  echo "$SHERPA_SHA  $tar" | shasum -a 256 -c --quiet
  tar -xjf "$tar" -C "$out/src"
  cp "$out/src/$SHERPA_TAR/bin/sherpa-onnx-offline-source-separation" "$out/src/$SHERPA_TAR"/lib/libonnxruntime.1.*.dylib "$bin/"
  echo "$SHERPA" >"$bin/sherpa-onnx-offline-source-separation.pin"
fi
echo "$bin"
