// voxpocket-worker: holds VoxPocket (a VoxCPM GGUF) loaded and speaks one job
// per line of stdin, for the vidpipe-engine-voxpocket crate.
//
//   voxpocket-worker <model.gguf>
//
// Prints {"event": "ready"} once the model is loaded. Each stdin line is a
// JSON job, {"text", "voice", "clip", "transcript", "audio"}, answered in order
// by {"event": "spoken"} or {"event": "failed", "kind", "details"} on stdout.
// "voice" is a clip of who speaks. "clip" is what the speech carries on from,
// so it's said in the same mood, and "transcript" is what's said in it. Both
// clips can be null: with neither, the voice is a new one.
// It ends when stdin closes.

#include "voxcpm/audio_io.h"
#include "voxcpm/server_common.h"

#include <nlohmann/json.hpp>
#include <sys/sysctl.h>
#include <unistd.h>

#include <algorithm>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <map>
#include <string>

using json = nlohmann::json;
using namespace voxcpm;

static FILE* answers = nullptr;

static void answer(const json& message) {
    std::fputs((message.dump() + "\n").c_str(), answers);
    std::fflush(answers);
}

static void failed(const std::string& kind, const std::string& details) {
    answer({{"event", "failed"}, {"kind", kind}, {"details", details}});
}

// The Mac's performance cores: the others only slow the model down.
static int threads() {
    int cores = 0;
    size_t size = sizeof(cores);
    if (sysctlbyname("hw.perflevel0.physicalcpu", &cores, &size, nullptr, 0) != 0 || cores < 1) {
        return 4;
    }
    return cores;
}

static std::string read_file(const std::string& path) {
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        throw std::runtime_error("Can't read " + path);
    }
    return {std::istreambuf_iterator<char>(in), {}};
}

int main(int argc, char** argv) {
    // Libraries print to stdout. Keep the real one for answers.
    answers = fdopen(dup(1), "w");
    dup2(2, 1);
    if (argc != 2) {
        failed("setup", "usage: voxpocket-worker <model.gguf>");
        return 2;
    }

    VoxCPMServiceCore core(argv[1], BackendType::CPU, threads());
    try {
        core.load();
    } catch (const std::exception& e) {
        failed("setup", std::string("Can't load ") + argv[1] + ": " + e.what());
        return 1;
    }
    answer({{"event", "ready"}});

    // Each clip is encoded once, however many lines it's for.
    std::map<std::string, PromptFeatures> voices;
    std::map<std::string, PromptFeatures> clips;
    std::string line;
    while (std::getline(std::cin, line)) {
        try {
            const json job = json::parse(line);
            SynthesisRequest request;
            request.text = job.at("text").get<std::string>();
            // VoxCPM's own retry stays off. It reuses freed graphs, which can
            // crash, and it counts tokens, so it takes good Khmer for too short.
            // The Dub checks takes itself.
            request.retry_badcase = false;
            // VoxCPM stops a take after 10 s on the CPU, sooner for a long line,
            // which cuts it off. Let a line run as long as its words could need
            // (Khmer is said at 8 characters a second or more, a step is
            // 0.16 s), so one that rambles still stops.
            const auto chars = std::count_if(request.text.begin(), request.text.end(),
                                             [](unsigned char c) { return (c & 0xC0) != 0x80; });
            request.max_decode_steps = std::max(64, static_cast<int>((chars / 8.0 + 2.0) / 0.16));
            request.prompt.patch_size = core.patch_size();
            request.prompt.feat_dim = core.feat_dim();
            const auto given = [&](const char* name) { return job.contains(name) && !job[name].is_null(); };
            const auto sound = [&](const std::string& path) {
                const std::string bytes = read_file(path);
                return decode_audio_from_memory(bytes.data(), bytes.size());
            };
            if (given("clip")) {
                const std::string clip = job["clip"];
                const std::string transcript = job.value("transcript", "");
                const std::string key = clip + "\n" + transcript;
                if (!clips.count(key)) {
                    const DecodedAudio audio = sound(clip);
                    clips[key] = core.encode_prompt_audio("clip", transcript, convert_to_mono(audio),
                                                          audio.sample_rate);
                }
                request.prompt = clips[key];
            }
            if (given("voice")) {
                const std::string voice = job["voice"];
                if (!voices.count(voice)) {
                    const DecodedAudio audio = sound(voice);
                    voices[voice] = core.encode_reference_audio("voice", convert_to_mono(audio), audio.sample_rate);
                }
                const PromptFeatures& who = voices[voice];
                if (!given("clip")) {
                    request.prompt = who;
                }
                request.prompt.reference_feat = who.reference_feat;
                request.prompt.reference_audio_length = who.reference_audio_length;
            }
            const SynthesisResult result = core.synthesize(request);
            const auto wav = encode_audio(AudioResponseFormat::Wav, result.waveform, result.sample_rate);

            // Renamed into place once complete, so a file that exists is whole.
            const std::string audio = job.at("audio");
            const std::string partial = audio + ".part";
            std::ofstream(partial, std::ios::binary).write(reinterpret_cast<const char*>(wav.data()), wav.size());
            std::filesystem::rename(partial, audio);
            answer({{"event", "spoken"}});
        } catch (const std::bad_alloc& e) {
            failed("memory", e.what());
        } catch (const std::exception& e) {
            failed("model", e.what());
        }
    }
    return 0;
}
