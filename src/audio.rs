//! Audio capture through WASAPI loopback.
//!
//! Windows converts the stream to 16 kHz mono f32 for us (`autoconvert`), which is
//! exactly what Whisper expects, so no resampler is needed here.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result, anyhow, bail};
use sysinfo::{ProcessRefreshKind, RefreshKind, System};
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

pub const SAMPLE_RATE: u32 = 16_000;

/// Where to capture audio from.
#[derive(Debug, Clone)]
pub enum Source {
    /// Everything the default output device plays.
    System,
    /// Only one process (and its children), e.g. vPilot.
    Process { pid: u32, name: String },
}

impl Source {
    pub fn describe(&self) -> String {
        match self {
            Source::System => "system output (all apps)".to_string(),
            Source::Process { pid, name } => format!("process {name} (pid {pid})"),
        }
    }
}

/// Resolve `--process` / `--pid` into a capture source.
pub fn resolve_source(process: Option<&str>, pid: Option<u32>) -> Result<Source> {
    if let Some(pid) = pid {
        return Ok(Source::Process { pid, name: format!("pid {pid}") });
    }
    let Some(wanted) = process else {
        return Ok(Source::System);
    };
    let wanted_lc = wanted.to_lowercase();
    let wanted_exe = if wanted_lc.ends_with(".exe") { wanted_lc.clone() } else { format!("{wanted_lc}.exe") };

    let sys = System::new_with_specifics(
        RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing()),
    )
    .map_err(|e| anyhow!("could not list processes: {e:?}"))?;

    let matches: Vec<_> = sys
        .processes()
        .values()
        .filter(|p| {
            let n = p.name().to_string_lossy().to_lowercase();
            n == wanted_lc || n == wanted_exe
        })
        .collect();

    // Prefer the top-most matching process so the whole tree is captured.
    let pick = matches
        .iter()
        .find(|p| p.parent().is_none_or(|pp| !matches.iter().any(|m| m.pid() == pp)))
        .or(matches.first())
        .ok_or_else(|| anyhow!("no running process named '{wanted}'. Is it started?"))?;

    Ok(Source::Process { pid: pick.pid().as_u32(), name: pick.name().to_string_lossy().into_owned() })
}

/// Start capturing on a background thread. Chunks of 16 kHz mono samples are sent to `tx`.
pub fn start_capture(source: Source, tx: Sender<Vec<f32>>, stop: Arc<AtomicBool>) -> JoinHandle<Result<()>> {
    thread::Builder::new()
        .name("capture".into())
        .spawn(move || capture_loop(source, tx, stop))
        .expect("spawn capture thread")
}

fn capture_loop(source: Source, tx: Sender<Vec<f32>>, stop: Arc<AtomicBool>) -> Result<()> {
    wasapi::initialize_mta().ok().context("COM initialization failed")?;

    let format = WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE as usize, 1, None);
    let block_align = format.get_blockalign() as usize;
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 };

    let mut client = match &source {
        Source::System => AudioClient::new_default_device_client(Direction::Render)
            .context("no default output device")?,
        Source::Process { pid, .. } => AudioClient::new_application_loopback_client(*pid, true)
            .context("could not open process loopback (needs Windows 10 2004 or later)")?,
    };
    client
        .initialize_client(&format, Direction::Capture, mode, None)
        .context("could not start loopback capture at 16 kHz mono")?;

    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    let mut bytes: VecDeque<u8> = VecDeque::new();
    client.start_stream()?;

    while !stop.load(Ordering::Relaxed) {
        // Loopback streams send no events while nothing is playing: a timeout is normal.
        let _ = event.wait_for_event(100);

        loop {
            let frames = capture.get_next_packet_size()?.unwrap_or(0);
            if frames == 0 {
                break;
            }
            capture.read_from_device_to_deque(&mut bytes)?;
        }

        let whole = bytes.len() / block_align * block_align;
        if whole == 0 {
            continue;
        }
        let raw: Vec<u8> = bytes.drain(..whole).collect();
        let samples: Vec<f32> = raw
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        if tx.send(samples).is_err() {
            break; // receiver gone
        }
    }

    client.stop_stream()?;
    Ok(())
}

/// Read a WAV file as 16 kHz mono f32. Stereo is averaged; other sample rates are rejected.
pub fn read_wav(path: &std::path::Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("open {}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE {
        bail!("{}: sample rate is {} Hz, expected {SAMPLE_RATE} Hz", path.display(), spec.sample_rate);
    }
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()?
        }
    };
    let ch = spec.channels as usize;
    Ok(interleaved.chunks_exact(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect())
}

/// Write 16 kHz mono samples as 16-bit PCM.
pub fn write_wav(path: &std::path::Path, samples: &[f32]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for &s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

/// Level of a block of samples in dBFS (very quiet blocks floor at -100).
pub fn rms_dbfs(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return -100.0;
    }
    let mean_sq = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
    (10.0 * mean_sq.max(1e-10).log10()).max(-100.0)
}
