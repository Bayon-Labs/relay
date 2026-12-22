#!/bin/zsh
# Builds the native tools the Dub runs, into target/native/bin, for
# bundle-macos.sh to put in Relay.app beside vidpipe:
#
#   voxpocket-worker                        speaks Khmer (VoxCPM.cpp + worker.cpp)
#   whisper-cli                             hears the speech (whisper.cpp)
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

pin="$VOXCPM $(shasum -a 256 native/worker.cpp | cut -c1-16)"
if ! built voxpocket-worker "$pin"; then
  checkout voxcpm https://github.com/bluryar/VoxCPM.cpp "$VOXCPM"
  src=$out/src/voxcpm
  cp native/worker.cpp "$src/examples/voxpocket_worker.cpp"
  grep -q voxpocket-worker "$src/examples/CMakeLists.txt" || cat >>"$src/examples/CMakeLists.txt" <<'EOF'
add_executable(voxpocket-worker voxpocket_worker.cpp)
target_link_libraries(voxpocket-worker PRIVATE voxcpm)
EOF
  cmake -S "$src" -B "$src/build" "${portable[@]}" -DVOXCPM_NATIVE=OFF -DVOXCPM_BUILD_TESTS=OFF \
    -DVOXCPM_BUILD_BENCHMARK=OFF -DVOXCPM_ENABLE_MP3=OFF -DVOXCPM_ENABLE_OPUS=OFF >/dev/null
  cmake --build "$src/build" --target voxpocket-worker -j >/dev/null
  cp "$src/build/examples/voxpocket-worker" "$bin/"
  echo "$pin" >"$bin/voxpocket-worker.pin"
fi

if ! built whisper-cli "$WHISPER"; then
  checkout whisper https://github.com/ggml-org/whisper.cpp "$WHISPER"
  src=$out/src/whisper
  # Whisper is light enough for the CPU; Accelerate makes it quick.
  cmake -S "$src" -B "$src/build" "${portable[@]}" -DWHISPER_BUILD_TESTS=OFF -DWHISPER_SDL2=OFF >/dev/null
  cmake --build "$src/build" --target whisper-cli -j >/dev/null
  cp "$src/build/bin/whisper-cli" "$bin/"
  echo "$WHISPER" >"$bin/whisper-cli.pin"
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
