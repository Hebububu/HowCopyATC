mod airport;
mod atc;
mod callsign;
mod display;
mod phrase;
mod audio;
mod segmenter;
mod transcribe;

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::Local;
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use segmenter::{Event, Segmenter, SegmenterConfig, Transmission};
use transcribe::{Transcriber, looks_like_hallucination};

#[derive(Parser)]
#[command(name = "howcopyatc", version, about = "Live transcription of VATSIM ATC transmissions (prototype)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Capture live audio, split it into transmissions and transcribe each one.
    Listen {
        #[command(flatten)]
        source: SourceArgs,
        #[command(flatten)]
        model: ModelArgs,
        #[command(flatten)]
        gate: GateArgs,
        /// Folder for recordings (WAV) and the session log (JSONL).
        #[arg(long, default_value = "recordings")]
        out: PathBuf,
        /// Do not save WAV files (the log is still written).
        #[arg(long)]
        no_save: bool,
        /// Also record the whole stream to session.wav, to find missed transmissions.
        #[arg(long)]
        record_all: bool,
        /// Stop after this many seconds.
        #[arg(long)]
        duration: Option<u64>,
        /// Also show the latency breakdown (end detection + Whisper) for each transmission.
        #[arg(long, short = 'v')]
        verbose: bool,
    },
    /// Transcribe WAV files (16 kHz), e.g. saved recordings, to compare models and settings.
    File {
        /// WAV files or folders containing WAV files.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[command(flatten)]
        model: ModelArgs,
        /// Also write one JSON line per file (text, timing, read-back items) to this path.
        #[arg(long)]
        jsonl: Option<PathBuf>,
    },
    /// Recompute read-back items and callsigns from a `file --jsonl` result, without Whisper.
    /// For tuning the text rules in seconds instead of re-transcribing.
    Rescore {
        /// Input JSONL from `file --jsonl`.
        input: PathBuf,
        /// Output JSONL with the new slots and callsigns.
        output: PathBuf,
        #[command(flatten)]
        model: ModelArgs,
    },
    /// Split a long recording into transmissions the same way `listen` does, one WAV each.
    Segment {
        /// 16 kHz WAV, e.g. a session.wav or a converted stream recording.
        input: PathBuf,
        /// Folder for the transmission WAVs and segments.jsonl.
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        gate: GateArgs,
    },
    /// Show the live audio level in dBFS, to choose --threshold-db.
    Levels {
        #[command(flatten)]
        source: SourceArgs,
    },
}

#[derive(Args)]
struct SourceArgs {
    /// Capture only this program, e.g. vPilot. Default: everything the PC plays.
    #[arg(long, short = 'p')]
    process: Option<String>,
    /// Capture only this process id.
    #[arg(long, conflicts_with = "process")]
    pid: Option<u32>,
}

#[derive(Args)]
struct ModelArgs {
    /// Model: `turbo` (ATC turbo US v3, fast), `large` (ATC large-v3, most read-back items),
    /// `small` (stock small.en), or a path to any GGML file.
    /// Default: `large` in a GPU build (best on the Gimpo VATSIM test), `small` in a CPU build.
    #[arg(long, short = 'm')]
    model: Option<String>,
    /// Run on the CPU even when built with GPU support.
    #[arg(long)]
    cpu: bool,
    /// Your callsign, e.g. ABL8011 or "Air Busan 8011": calls to you are marked *** YOU ***
    /// even when the airline name comes out wrong, as long as the number is right.
    #[arg(long)]
    callsign: Option<String>,
    /// Airports of the flight (ICAO, comma-separated), e.g. RKSS,RKPC: their runways correct
    /// misheard ones ("33" -> 32R at Gimpo) and their names go into the Whisper hint.
    #[arg(long, value_delimiter = ',')]
    airport: Vec<String>,
    /// Also use the VATSIM pilots flying to/from --airport to correct callsigns
    /// (downloads the public VATSIM data feed every minute).
    #[arg(long)]
    vatsim: bool,
    /// Callsigns known to be around (comma-separated), e.g. AAR8951,KAL123. For offline tests.
    #[arg(long, value_delimiter = ',')]
    known: Vec<String>,
    /// Show Whisper's text as is, without restoring standard phrases and station names.
    #[arg(long)]
    raw: bool,
    /// Plain text output (items are still in CAPITALS).
    #[arg(long)]
    no_color: bool,
    /// Hint sentence for Whisper. Default: built from --airport, Korean airlines and standard
    /// phrases, without numbers (numbers in a hint get copied into the text).
    #[arg(long)]
    prompt: Option<String>,
    /// No hint at all.
    #[arg(long)]
    no_prompt: bool,
    /// Encode only the audio length instead of a full 30 s window: faster, but less accurate
    /// and loops more with a hint.
    #[arg(long)]
    short_ctx: bool,
    /// Beam search width (1 = greedy, fastest). 4-5 is usually more accurate and slower.
    #[arg(long, default_value_t = 1)]
    beam: usize,
    /// Let Whisper re-decode unreliable results at a higher temperature (slower on bad audio).
    #[arg(long)]
    fallback: bool,
    /// Filter audio to the radio voice band (300-3400 Hz) before recognition.
    #[arg(long)]
    bandpass: bool,
    /// Bring every transmission to the same loudness before recognition.
    #[arg(long)]
    normalize: bool,
}

#[derive(Args)]
struct GateArgs {
    /// Lowest level that can count as speech (used when the line is silent).
    #[arg(long, default_value_t = -45.0, allow_hyphen_values = true)]
    threshold_db: f32,
    /// How far above the background noise speech must be.
    #[arg(long, default_value_t = 8.0)]
    margin_db: f32,
    /// Loud audio needed before a transmission starts.
    #[arg(long, default_value_t = 60)]
    start_ms: u32,
    /// Quiet time that ends a transmission. Lower is faster, too low splits sentences.
    #[arg(long, default_value_t = 300)]
    hangover_ms: u32,
    /// Audio kept from before the start, so the first syllable is not cut.
    #[arg(long, default_value_t = 300)]
    preroll_ms: u32,
    /// Shorter bursts are ignored as clicks or noise.
    #[arg(long, default_value_t = 250)]
    min_speech_ms: u32,
    /// Longer transmissions are cut here.
    #[arg(long, default_value_t = 30_000)]
    max_segment_ms: u32,
}

impl From<&GateArgs> for SegmenterConfig {
    fn from(g: &GateArgs) -> Self {
        Self {
            threshold_db: g.threshold_db,
            margin_db: g.margin_db,
            start_ms: g.start_ms,
            hangover_ms: g.hangover_ms,
            preroll_ms: g.preroll_ms,
            min_speech_ms: g.min_speech_ms,
            max_segment_ms: g.max_segment_ms,
        }
    }
}

#[derive(Serialize)]
struct LogEntry<'a> {
    time: String,
    wav: Option<String>,
    audio_ms: u64,
    /// Where the transmission starts in session.wav (only meaningful with --record-all).
    offset_s: f32,
    /// Controller stopped talking -> end detected.
    detect_ms: u64,
    /// Time spent in Whisper.
    asr_ms: u64,
    /// Controller stopped talking -> text on screen.
    total_ms: u64,
    peak_db: f32,
    gate_db: f32,
    no_speech_prob: f32,
    suspect: bool,
    text: &'a str,
    /// Whisper's output before phrase correction.
    raw_text: &'a str,
    phrase_fixes: &'a [phrase::Fix],
    /// Read-back items found in the text.
    slots: &'a [atc::Slot],
    callsigns: &'a [callsign::Hit],
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Listen { source, model, gate, out, no_save, record_all, duration, verbose } => {
            listen(source, model, gate, out, no_save, record_all, duration, verbose)
        }
        Cmd::File { paths, model, jsonl } => file(paths, model, jsonl),
        Cmd::Segment { input, out, gate } => segment(input, out, gate),
        Cmd::Rescore { input, output, model } => rescore(input, output, model),
        Cmd::Levels { source } => levels(source),
    }
}

const GPU_BUILD: bool = cfg!(any(feature = "cuda", feature = "vulkan"));

/// Short names for the models compared on the Gimpo VATSIM recording (see TODOS.md).
fn model_alias(name: &str) -> Option<&'static str> {
    match name.to_lowercase().as_str() {
        "turbo" => Some("models/ggml-atc-turbo-us-v3.bin"),
        "large" => Some("models/whisper-large-v3-finetuned-for-ATC-ggml.bin"),
        "small" => Some("models/ggml-small.en.bin"),
        _ => None,
    }
}

/// A relative model path is looked up in the current folder first, then in the folders above
/// the executable (target/release, target/cuda/release), so the CLI runs from anywhere.
fn find_model(path: &Path) -> PathBuf {
    if path.exists() || path.is_absolute() {
        return path.to_path_buf();
    }
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        for base in exe_dir.ancestors().take(5) {
            let candidate = base.join(path);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    path.to_path_buf()
}

fn airports(m: &ModelArgs) -> Vec<airport::Airport> {
    m.airport
        .iter()
        .filter_map(|code| {
            let a = airport::Airport::lookup(code);
            if a.is_none() {
                eprintln!("unknown airport {code} (not in data/airports.txt)");
            }
            a
        })
        .collect()
}

fn runway_fixer(m: &ModelArgs) -> airport::RunwayFixer {
    let ap = airports(m);
    for a in &ap {
        eprintln!("airport {} ({}): runways {}", a.icao, a.station(), a.runways.join(" "));
    }
    airport::RunwayFixer::new(&ap)
}

/// The default hint: station names, Korean airlines and standard phrases, no numbers.
/// Measured on the Gimpo test: callsign recall 34% -> 66% with a full 30 s window.
fn default_prompt(m: &ModelArgs) -> Option<String> {
    if m.no_prompt {
        return None;
    }
    if let Some(p) = &m.prompt {
        return Some(p.clone());
    }
    let ap = airports(m);
    let mut parts: Vec<String> = Vec::new();
    if let Some(dep) = ap.first() {
        let st = dep.station();
        parts.push(format!("{st} Tower, {st} Ground"));
    }
    parts.push("Asiana, Korean Air, Jeju Air, Jin Air, Air Busan, Air Seoul, Eastar Jet".into());
    if let Some(dest) = ap.get(1) {
        parts.push(format!("cleared to {}", dest.station()));
    }
    parts.push("taxi to holding point via Papa, line up and wait, cleared for takeoff, readback correct.".into());
    Some(parts.join(", "))
}

fn build_resolver(m: &ModelArgs) -> Result<callsign::Resolver> {
    let own = match &m.callsign {
        Some(c) => Some(
            callsign::Known::parse(c)
                .ok_or_else(|| anyhow::anyhow!("--callsign '{c}': use ICAO like ABL8011, or a known airline name and number"))?,
        ),
        None => None,
    };
    let known = m.known.iter().filter_map(|k| callsign::Known::parse(k)).collect();
    let resolver = callsign::Resolver::new(own, known);
    if m.vatsim && !m.airport.is_empty() {
        callsign::spawn_vatsim_feed(m.airport.clone(), resolver.others());
    }
    Ok(resolver)
}

/// Standard phrases and station names restored (unless --raw); the raw text stays in the log.
fn tidy(m: &ModelArgs, raw: &str) -> (String, Vec<phrase::Fix>) {
    if m.raw { (raw.to_string(), Vec::new()) } else { phrase::correct(raw) }
}

fn load_model(m: &ModelArgs) -> Result<Transcriber> {
    let gpu = GPU_BUILD && !m.cpu;
    let name = m.model.clone().unwrap_or_else(|| if GPU_BUILD { "large" } else { "small" }.to_string());
    let path = model_alias(&name).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&name));
    let model = find_model(&path);
    if !model.exists() {
        anyhow::bail!("model not found: {} (aliases: turbo, large, small)", model.display());
    }
    eprintln!("loading {} on {} ...", model.display(), if gpu { "GPU" } else { "CPU" });
    if let Some(p) = default_prompt(m) {
        eprintln!("hint: {p}");
    }
    let t0 = Instant::now();
    let opts = transcribe::Decode {
        prompt: default_prompt(m),
        short_ctx: m.short_ctx,
        beam: m.beam,
        fallback: m.fallback,
        bandpass: m.bandpass,
        normalize: m.normalize,
    };
    let tr = Transcriber::load(&model, gpu, opts)?;
    eprintln!("model ready in {:.1}s", t0.elapsed().as_secs_f32());
    Ok(tr)
}

fn ctrlc_flag() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let _ = ctrlc::set_handler(move || s.store(true, Ordering::Relaxed));
    stop
}

fn listen(
    source: SourceArgs,
    model: ModelArgs,
    gate: GateArgs,
    out: PathBuf,
    no_save: bool,
    record_all: bool,
    duration: Option<u64>,
    verbose: bool,
) -> Result<()> {
    let src = audio::resolve_source(source.process.as_deref(), source.pid)?;
    let resolver = build_resolver(&model)?;
    let runways = runway_fixer(&model);
    let raw_mode = model.raw;
    let color = display::color_enabled(model.no_color);
    let mut transcriber = load_model(&model)?;

    // Warm up so the first real transmission does not pay for lazy initialization.
    let _ = transcriber.transcribe(&vec![0.0; audio::SAMPLE_RATE as usize]);

    let session = Local::now().format("%Y%m%d-%H%M%S").to_string();
    let session_dir = out.join(&session);
    std::fs::create_dir_all(&session_dir)?;
    let log_path = session_dir.join("session.jsonl");
    let mut full_wav = if record_all {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: audio::SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        Some(hound::WavWriter::create(session_dir.join("session.wav"), spec)?)
    } else {
        None
    };

    // Whisper runs on its own thread so capture and end-of-speech detection never wait on it.
    let (seg_tx, seg_rx) = mpsc::channel::<Transmission>();
    let worker = thread::spawn(move || -> Result<()> {
        let mut log = OpenOptions::new().create(true).append(true).open(&log_path)?;
        for tx in seg_rx {
            let now = Local::now();
            let tr = transcriber.transcribe(&tx.samples)?;
            let (text, fixes) = if raw_mode { (tr.text.clone(), Vec::new()) } else { phrase::correct(&tr.text) };
            // Time from "controller stopped talking" to "text on screen".
            let total = tx.speech_end.elapsed();
            let detect = tx.detected.duration_since(tx.speech_end);
            let audio_ms = (tx.samples.len() as u64 * 1000) / audio::SAMPLE_RATE as u64;
            let suspect = looks_like_hallucination(&tr.text) || tr.no_speech_prob > 0.6 || tr.repeated;
            let norm = atc::normalize(&text);
            let mut slots = atc::extract_normalized(&norm);
            runways.fix(&mut slots);
            let calls = resolver.resolve(&norm);

            println!(
                "[{}] {:>5.2}s  {}{}",
                now.format("%H:%M:%S"),
                total.as_secs_f32(),
                if suspect { "(?) " } else { "" },
                if text.is_empty() { "<nothing>".to_string() } else { display::text(&norm, &slots, &calls, color) }
            );
            if !slots.is_empty() || !calls.is_empty() {
                // Indented under the text, after "[hh:mm:ss] x.xxs  ".
                println!("{:19}>> {}", "", display::line(&calls, &slots, color));
            }
            if verbose {
                eprintln!(
                    "                  audio {:.1}s | end detect {} ms + whisper {} ms",
                    audio_ms as f32 / 1000.0,
                    detect.as_millis(),
                    tr.elapsed.as_millis(),
                );
            }

            // Saving happens after printing so it never delays the text.
            let wav = if no_save {
                None
            } else {
                let p = session_dir.join(format!("{}.wav", now.format("%H%M%S_%3f")));
                audio::write_wav(&p, &tx.samples)?;
                Some(p)
            };

            let entry = LogEntry {
                time: now.to_rfc3339(),
                wav: wav.map(|p| p.display().to_string()),
                audio_ms,
                offset_s: tx.start_sample as f32 / audio::SAMPLE_RATE as f32,
                detect_ms: detect.as_millis() as u64,
                asr_ms: tr.elapsed.as_millis() as u64,
                total_ms: total.as_millis() as u64,
                peak_db: tx.peak_db,
                gate_db: tx.gate_db,
                no_speech_prob: tr.no_speech_prob,
                suspect,
                text: &text,
                raw_text: &tr.text,
                phrase_fixes: &fixes,
                slots: &slots,
                callsigns: &calls,
            };
            writeln!(log, "{}", serde_json::to_string(&entry)?)?;
        }
        Ok(())
    });

    let stop = ctrlc_flag();
    let (audio_tx, audio_rx) = mpsc::channel::<Vec<f32>>();
    let capture = audio::start_capture(src.clone(), audio_tx, stop.clone());
    eprintln!("listening to {}", src.describe());
    eprintln!("saving to {}", out.join(&session).display());
    eprintln!("Ctrl+C to stop. Each line: [time] seconds from end of speech to text, then the text.");
    eprintln!();

    let mut seg = Segmenter::new((&gate).into());
    let handle = |ev: Event| match ev {
        Event::Started => eprint!("  >> receiving...\r"),
        Event::Discarded => eprint!("                  \r"),
        Event::Ended(t) => {
            eprint!("                  \r");
            let _ = seg_tx.send(t);
        }
    };

    let started = Instant::now();
    let limit = duration.map(Duration::from_secs);
    while !stop.load(Ordering::Relaxed) && limit.is_none_or(|l| started.elapsed() < l) {
        match audio_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => {
                if let Some(w) = full_wav.as_mut() {
                    for &s in &chunk {
                        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
                    }
                }
                for ev in seg.push(&chunk, Instant::now()) {
                    handle(ev);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if let Some(ev) = seg.tick(Instant::now()) {
            handle(ev);
        }
    }

    stop.store(true, Ordering::Relaxed);
    if let Some(w) = full_wav {
        w.finalize()?;
    }
    drop(seg_tx);
    if let Ok(Err(e)) = capture.join() {
        eprintln!("capture error: {e:#}");
    }
    if let Ok(Err(e)) = worker.join() {
        eprintln!("transcription error: {e:#}");
    }
    Ok(())
}

#[derive(Serialize)]
struct FileResult<'a> {
    file: String,
    audio_ms: u64,
    asr_ms: u64,
    suspect: bool,
    text: &'a str,
    raw_text: &'a str,
    phrase_fixes: &'a [phrase::Fix],
    slots: &'a [atc::Slot],
    callsigns: &'a [callsign::Hit],
}

fn file(paths: Vec<PathBuf>, model: ModelArgs, jsonl: Option<PathBuf>) -> Result<()> {
    let mut out = match &jsonl {
        Some(p) => Some(std::fs::File::create(p)?),
        None => None,
    };
    let mut files = Vec::new();
    for p in paths {
        collect_wavs(&p, &mut files)?;
    }
    files.sort();
    let resolver = build_resolver(&model)?;
    let runways = runway_fixer(&model);
    let color = display::color_enabled(model.no_color);
    let mut transcriber = load_model(&model)?;
    let _ = transcriber.transcribe(&vec![0.0; audio::SAMPLE_RATE as usize]);

    let mut total_asr = Duration::ZERO;
    for f in &files {
        let samples = audio::read_wav(f)?;
        let tr = transcriber.transcribe(&samples)?;
        let (text, fixes) = tidy(&model, &tr.text);
        total_asr += tr.elapsed;
        let suspect = looks_like_hallucination(&tr.text) || tr.no_speech_prob > 0.6 || tr.repeated;
        let norm = atc::normalize(&text);
        let mut slots = atc::extract_normalized(&norm);
        runways.fix(&mut slots);
        let calls = resolver.resolve(&norm);
        println!(
            "{} | {:.1}s audio | asr {} ms | {}{}",
            f.file_name().unwrap_or_default().to_string_lossy(),
            samples.len() as f32 / audio::SAMPLE_RATE as f32,
            tr.elapsed.as_millis(),
            if suspect { "(?) " } else { "" },
            display::text(&norm, &slots, &calls, color)
        );
        if !slots.is_empty() || !calls.is_empty() {
            println!("    >> {}", display::line(&calls, &slots, color));
        }
        if let Some(o) = out.as_mut() {
            let r = FileResult {
                file: f.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                audio_ms: samples.len() as u64 * 1000 / audio::SAMPLE_RATE as u64,
                asr_ms: tr.elapsed.as_millis() as u64,
                suspect,
                text: &text,
                raw_text: &tr.text,
                phrase_fixes: &fixes,
                slots: &slots,
                callsigns: &calls,
            };
            writeln!(o, "{}", serde_json::to_string(&r)?)?;
        }
    }
    if !files.is_empty() {
        eprintln!("{} files, average asr {} ms", files.len(), total_asr.as_millis() / files.len() as u128);
    }
    Ok(())
}

fn rescore(input: PathBuf, output: PathBuf, model: ModelArgs) -> Result<()> {
    let resolver = build_resolver(&model)?;
    let runways = runway_fixer(&model);
    let mut out = std::fs::File::create(&output)?;
    let mut n = 0;
    for line in std::fs::read_to_string(&input)?.lines().filter(|l| !l.trim().is_empty()) {
        let mut v: serde_json::Value = serde_json::from_str(line)?;
        let raw = v.get("raw_text").or_else(|| v.get("text")).and_then(|t| t.as_str()).unwrap_or("").to_string();
        let (text, fixes) = tidy(&model, &raw);
        v["raw_text"] = raw.into();
        v["text"] = text.clone().into();
        v["phrase_fixes"] = serde_json::to_value(&fixes)?;
        let mut slots = atc::extract(&text);
        runways.fix(&mut slots);
        v["slots"] = serde_json::to_value(&slots)?;
        v["callsigns"] = serde_json::to_value(resolver.resolve(&atc::normalize(&text)))?;
        writeln!(out, "{v}")?;
        n += 1;
    }
    eprintln!("rescored {n} lines -> {}", output.display());
    Ok(())
}

fn segment(input: PathBuf, out: PathBuf, gate: GateArgs) -> Result<()> {
    let samples = audio::read_wav(&input)?;
    std::fs::create_dir_all(&out)?;
    let mut index = std::fs::File::create(out.join("segments.jsonl"))?;
    let mut seg = Segmenter::new((&gate).into());
    let now = Instant::now(); // timing is irrelevant offline
    let mut count = 0;
    let mut save = |ev: Event| -> Result<()> {
        if let Event::Ended(t) = ev {
            let offset_ms = t.start_sample * 1000 / audio::SAMPLE_RATE as u64;
            let name = format!("{offset_ms:08}ms.wav");
            audio::write_wav(&out.join(&name), &t.samples)?;
            let line = serde_json::json!({
                "file": name,
                "offset_s": offset_ms as f32 / 1000.0,
                "audio_ms": t.samples.len() as u64 * 1000 / audio::SAMPLE_RATE as u64,
                "gate_db": t.gate_db,
            });
            writeln!(index, "{line}")?;
            count += 1;
        }
        Ok(())
    };
    for chunk in samples.chunks(1600) {
        for ev in seg.push(chunk, now) {
            save(ev)?;
        }
    }
    if let Some(ev) = seg.flush(now) {
        save(ev)?;
    }
    eprintln!(
        "{count} transmissions from {:.0}s of audio -> {}",
        samples.len() as f32 / audio::SAMPLE_RATE as f32,
        out.display()
    );
    Ok(())
}

fn collect_wavs(p: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if p.is_dir() {
        for e in std::fs::read_dir(p)? {
            collect_wavs(&e?.path(), out)?;
        }
    } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"))
        && !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("session.wav"))
    {
        out.push(p.to_path_buf());
    }
    Ok(())
}

fn levels(source: SourceArgs) -> Result<()> {
    let src = audio::resolve_source(source.process.as_deref(), source.pid)?;
    let stop = ctrlc_flag();
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let capture = audio::start_capture(src.clone(), tx, stop.clone());
    eprintln!("levels for {} - Ctrl+C to stop", src.describe());

    let mut window: Vec<f32> = Vec::new();
    let mut peak = -100.0f32;
    let mut noise = segmenter::NoiseFloor::new();
    let mut last_print = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(50)) {
            for frame in chunk.chunks(320) {
                let db = audio::rms_dbfs(frame);
                peak = peak.max(db);
                noise.update(db);
            }
            window.extend(chunk);
        }
        if last_print.elapsed() >= Duration::from_millis(200) {
            let db = audio::rms_dbfs(&window);
            let bar = ((db + 80.0).clamp(0.0, 80.0) / 2.0) as usize;
            eprint!(
                "\r{:>6.1} dBFS (peak {:>6.1}, noise {:>6.1}) |{:<40}|",
                db,
                peak,
                noise.floor(),
                "#".repeat(bar)
            );
            let _ = std::io::stderr().flush();
            window.clear();
            last_print = Instant::now();
        }
    }
    eprintln!();
    stop.store(true, Ordering::Relaxed);
    drop(rx);
    let _ = capture.join();
    Ok(())
}
