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

### GPU (CUDA)

Tested with CUDA Toolkit 13.5 on an RTX 5070 (RTX 50-series cards need 12.8 or later). Build into a separate folder so the CPU build stays:

```powershell
$env:CUDA_PATH_V13_5 = "C:\Program Files\NVIDIA GPU Computing Toolkit\CUDA\v13.5"   # set by the installer; needed in shells opened before it
$env:CMAKE_CUDA_ARCHITECTURES = "120"   # RTX 50-series only; much faster to compile than all architectures
cargo build --release --features cuda --target-dir target/cuda
.\target\cuda\release\howcopyatc.exe listen --process vPilot -m turbo
```

CUDA 13 keeps its DLLs in `bin\x64`; the installer adds that folder to the system PATH, so open a new terminal after installing. `--features vulkan` needs the Vulkan SDK instead.

## Models

Put a GGML Whisper model in `models/` (ignored by git). The default is `models/ggml-small.en.bin`:

```powershell
curl.exe -L -o models/ggml-small.en.bin https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin
```

## Usage

Pick a model with `-m`:

| `-m` | Model | GPU latency (Gimpo VATSIM test) |
|---|---|---|
| `turbo` | ATC turbo US v3 (`models/ggml-atc-turbo-us-v3.bin`) | ~170 ms (full window) |
| `large` (GPU default) | ATC large-v3, jacktol (`models/whisper-large-v3-finetuned-for-ATC-ggml.bin`) | ~490 ms (full window) |
| `small` (CPU default) | stock small.en (`models/ggml-small.en.bin`) | ~95 ms (CPU ~440 ms) |

Any other value is taken as a path to a GGML file.

```powershell
# Live: only vPilot's audio, with hint words for your flight (-v adds the latency breakdown)
.\target\release\howcopyatc.exe listen --process vPilot --prompt "Air Busan 8011, Gimpo, Jeju" -v

# Testing with LiveATC in Chrome: record the whole stream for 10 minutes to find missed calls
.\target\release\howcopyatc.exe listen --process chrome --record-all --duration 600

# See audio levels to pick --threshold-db
.\target\release\howcopyatc.exe levels --process vPilot

# Recompute read-back items and callsigns from saved results, without Whisper (seconds)
.\target\release\howcopyatc.exe rescore results.jsonl rescored.jsonl
python tools\callsign_stats.py rescored.jsonl

# Re-run saved recordings, e.g. to compare models or settings
.\target\release\howcopyatc.exe file recordings\20261216-000551 --model models\ggml-medium.en.bin
```

Each transmission prints one line: `[time] seconds-from-end-of-speech-to-text  text`. `(?)` marks text that was cleaned of a repetition loop or looks invented.

Read-back items found in the text follow on a second line, in one format, with `(check)` on impossible values:

```
[00:24:56]  0.63s  Air Busan 8011, runway three two left, climb five thousand feet, squawk two three four one
                   >> RWY 32L | ALT 5000 | SQK 2341
```

Items: squawk, flight level, altitude, heading, speed, runway (including misheard sides like "three four light"), frequency, QNH/altimeter, ATIS letter, and the taxi clearance: holding point, route (`via Papa 3, Alpha` -> `VIA P3 A`), hold short, runway crossing (`src/atc.rs`).

The transcript itself is shown in lowercase with spoken numbers as digits, and every item in CAPITALS and colour (`src/display.rs`): your own callsign white on red, other callsigns yellow, runway and taxi green, squawk magenta, frequency/QNH/ATIS cyan, FL/altitude/heading/speed blue, impossible values underlined. `--no-color` turns colour off.

### Callsigns

Whisper gets the flight number right far more often than the airline name ("AUSHANA / ASIAN AIR / AUSTRIAN 8951" were all Asiana 8951), so callsigns are resolved by number first (`src/callsign.rs`):

1. `--callsign ABL8011` (or `"Air Busan 8011"`): your own number marks the line `*** YOU ABL8011 (Air Busan 8011) ***`, whatever the airline name came out as.
2. A table of ICAO airline codes and telephonies, with sound-alike matching and aliases seen on Korean VATSIM audio; Korean carriers win close calls.
3. Session memory: numbers heard with a clear airline name vote for it, so a garbled name later still resolves.
4. Optional: `--vatsim` (with `--airport`) adds the VATSIM pilots flying to/from those airports (public data feed, refreshed every minute); `--known AAR8951,KAL123` adds a fixed list.

### Airports

`--airport RKSS,RKPC` (departure first) loads the airports from `data/airports.txt` (OurAirports, public domain):

- Their **runways** correct misheard ones, preferring the runway heard most this session: "THREE THREE" at Gimpo becomes `RWY 32R [fixed]`. If only the side is unclear it shows `RWY 32 (check)`.
- Their **station names** go into the default Whisper hint.

`[fixed]` marks a callsign whose airline name was corrected.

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
| `--short-ctx` | off | Encode only the audio length (faster, less accurate, loops more with a hint) |
| `--no-prompt` | off | No Whisper hint. The default hint is built from `--airport`, Korean airlines and standard phrases, without numbers |
| `--beam` | 1 | Beam search width |
| `--bandpass` / `--normalize` / `--fallback` | off | Radio-band filter / loudness normalization / temperature fallback (no gain on the Gimpo test) |
| `--cpu` | off | Run on the CPU in a GPU build |

## Accuracy on hand-checked VATSIM audio

64 Gimpo Tower transmissions checked by ear (`recordings/gimpo-eval`, local only), scored with `tools/score_eval.py` on read-back items and callsigns. Hint and full window are now the default:

| Setting (large) | Read-back items recall | precision | Callsign recall | precision | Whisper time |
|---|---|---|---|---|---|
| short window, no hint (old default) | 60.5% | 72.2% | 34.4% | 52.4% | 333 ms |
| full window + hint (new default) | 65.1% | 68.3% | 65.6% | 75.0% | 490 ms |

The best turbo setting reached 42% / 60% on items and 19% / 43% on callsigns: on Korean VATSIM audio large is clearly better.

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
