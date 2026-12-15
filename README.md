# HowCopyATC

Live transcription of VATSIM ATC transmissions, so you can check what the controller said before you read it back.

> "How copy?" — radio shorthand for "how do you read me?"

**Status:** early prototype (CLI, Windows only). Not for real-world aviation use.

## How it works

1. Captures audio with WASAPI loopback, either from one program (`--process vPilot`) or from the whole PC. Windows converts it to 16 kHz mono, which is what Whisper wants.
2. A level gate splits the stream into single transmissions. It follows the background noise (10th percentile of the last 5 s), so speech must be `--margin-db` above the noise and never below `--threshold-db`. A transmission ends after `--hangover-ms` of quiet.
3. Each transmission goes to [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (via `whisper-rs`), tuned for speed: greedy decoding, English only, no timestamps, an encoder window sized to the audio instead of a fixed 30 s, and a token cap sized to the audio so repetition loops stop early. Repeated phrases are collapsed afterwards.
4. The text is printed with its latency, and every transmission is saved as a WAV plus a JSONL log line for offline tuning.

## Build

Requirements:

- Rust (MSVC toolchain) and Visual Studio Build Tools with the C++ workload
- CMake (the copy that ships with Visual Studio Build Tools works)
- libclang, used to generate the whisper.cpp bindings. The smallest way to get it is `pip install --user libclang`.

```powershell
$env:PATH += ";C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"
$env:LIBCLANG_PATH = (python -c "import clang, os; print(os.path.join(os.path.dirname(clang.__file__), 'native'))")
cargo build --release
```

`.cargo/config.toml` sets the MSVC optimization flags for whisper.cpp. Without them it builds unoptimized and runs about 14x slower.

### GPU

`--features cuda` builds the CUDA backend. It needs the CUDA Toolkit; RTX 50-series cards need 12.8 or later. `--features vulkan` needs the Vulkan SDK.

## Models

Put a GGML Whisper model in `models/` (ignored by git). The default is `models/ggml-small.en.bin`:

```powershell
curl.exe -L -o models/ggml-small.en.bin https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin
```

## Usage

```powershell
# Live: only vPilot's audio, with hint words for your flight (-v adds the latency breakdown)
.\target\release\howcopyatc.exe listen --process vPilot --prompt "Air Busan 8011, Gimpo, Jeju" -v

# Testing with LiveATC in Chrome: record the whole stream for 10 minutes to find missed calls
.\target\release\howcopyatc.exe listen --process chrome --record-all --duration 600

# See audio levels to pick --threshold-db
.\target\release\howcopyatc.exe levels --process vPilot

# Re-run saved recordings, e.g. to compare models or settings
.\target\release\howcopyatc.exe file recordings\20261216-000551 --model models\ggml-medium.en.bin
```

Each transmission prints one line: `[time] seconds-from-end-of-speech-to-text  text`. `(?)` marks text that was cleaned of a repetition loop or looks invented.

Recordings and logs go to `recordings/<session>/` (`session.wav` with `--record-all`; each log line has the transmission's `offset_s` in it). They contain other people's voices: keep them local.

### Tuning knobs

| Flag | Default | Effect |
|---|---|---|
| `--threshold-db` | -45 | Lowest level that can count as speech (silent lines) |
| `--margin-db` | 8 | How far above the background noise speech must be |
| `--hangover-ms` | 300 | Quiet time that ends a transmission. Lower is faster; too low splits sentences |
| `--start-ms` | 60 | Loud time needed to start a transmission |
| `--preroll-ms` | 300 | Audio kept from before the start |
| `--min-speech-ms` | 250 | Shorter bursts are ignored |
| `--prompt` | none | Hint words (callsign, airports, fixes) |
| `--full-ctx` | off | Encode a full 30 s window (slower) |
| `--cpu` | off | Run on the CPU in a GPU build |

## Prototype measurements

LiveATC (JFK Tower), 10 minutes, 49 transmissions, CPU, ggml-small.en:

| | Median | 90th percentile |
|---|---|---|
| End of speech → text on screen | 0.75 s | 0.95 s |
| Whisper time per transmission (after the repetition fix) | 0.46 s average | |

Synthetic speech, CPU, ggml-small.en:

| Setting | Average Whisper time for a 5–10 s call |
|---|---|
| Unoptimized whisper.cpp build | ~36 s |
| `/O2` + AVX2 | ~2.5 s |
| `/O2` + AVX2 + encoder window sized to the audio | ~0.75 s |

Accuracy has not been measured against a reference yet. Numbers and fixed phrases come out well; callsigns are weak. See [TODOS.md](TODOS.md).
