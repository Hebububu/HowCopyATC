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
    /// Whisper model in GGML format.
    #[arg(long, short = 'm', default_value = "models/ggml-small.en.bin")]
    model: PathBuf,
    /// Run on the CPU even when built with GPU support.
    #[arg(long)]
    cpu: bool,
    /// Hint words for Whisper, e.g. "Air Busan 8011, Gimpo, Jeju, BOPTA".
    #[arg(long)]
    prompt: Option<String>,
    /// Always encode a full 30 s window (slower; try it if short calls come out garbled).
    #[arg(long)]
    full_ctx: bool,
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
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Listen { source, model, gate, out, no_save, record_all, duration, verbose } => {
            listen(source, model, gate, out, no_save, record_all, duration, verbose)
        }
        Cmd::File { paths, model } => file(paths, model),
        Cmd::Levels { source } => levels(source),
    }
}

/// A relative model path is looked up in the current folder first, then in the project
/// folder of the executable (target/release/../..), so the CLI runs from anywhere.
fn find_model(path: &Path) -> PathBuf {
    if path.exists() || path.is_absolute() {
        return path.to_path_buf();
    }
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        for base in [exe_dir.clone(), exe_dir.join("..").join("..")] {
            let candidate = base.join(path);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    path.to_path_buf()
}

fn load_model(m: &ModelArgs) -> Result<Transcriber> {
    let gpu = cfg!(any(feature = "cuda", feature = "vulkan")) && !m.cpu;
    let model = find_model(&m.model);
    eprintln!("loading {} on {} ...", model.display(), if gpu { "GPU" } else { "CPU" });
    let t0 = Instant::now();
    let tr = Transcriber::load(&model, gpu, m.prompt.clone(), !m.full_ctx)?;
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
            // Time from "controller stopped talking" to "text on screen".
            let total = tx.speech_end.elapsed();
            let detect = tx.detected.duration_since(tx.speech_end);
            let audio_ms = (tx.samples.len() as u64 * 1000) / audio::SAMPLE_RATE as u64;
            let suspect = looks_like_hallucination(&tr.text) || tr.no_speech_prob > 0.6 || tr.repeated;

            println!(
                "[{}] {:>5.2}s  {}{}",
                now.format("%H:%M:%S"),
                total.as_secs_f32(),
                if suspect { "(?) " } else { "" },
                if tr.text.is_empty() { "<nothing>" } else { &tr.text }
            );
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
                text: &tr.text,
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

fn file(paths: Vec<PathBuf>, model: ModelArgs) -> Result<()> {
    let mut files = Vec::new();
    for p in paths {
        collect_wavs(&p, &mut files)?;
    }
    files.sort();
    let mut transcriber = load_model(&model)?;
    let _ = transcriber.transcribe(&vec![0.0; audio::SAMPLE_RATE as usize]);

    let mut total_asr = Duration::ZERO;
    for f in &files {
        let samples = audio::read_wav(f)?;
        let tr = transcriber.transcribe(&samples)?;
        total_asr += tr.elapsed;
        let suspect = looks_like_hallucination(&tr.text) || tr.no_speech_prob > 0.6 || tr.repeated;
        println!(
            "{} | {:.1}s audio | asr {} ms | {}{}",
            f.file_name().unwrap_or_default().to_string_lossy(),
            samples.len() as f32 / audio::SAMPLE_RATE as f32,
            tr.elapsed.as_millis(),
            if suspect { "(?) " } else { "" },
            tr.text
        );
    }
    if !files.is_empty() {
        eprintln!("{} files, average asr {} ms", files.len(), total_asr.as_millis() / files.len() as u128);
    }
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
