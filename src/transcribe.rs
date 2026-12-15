//! Whisper wrapper tuned for latency: greedy decoding, English only, no timestamps,
//! no context carried between transmissions, no temperature fallback.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

/// Decoding and audio options, for comparing accuracy against speed.
#[derive(Clone, Debug, Default)]
pub struct Decode {
    pub prompt: Option<String>,
    /// Shrink the encoder window to the audio length instead of always encoding 30 s.
    pub short_ctx: bool,
    /// Beam search width; 0 or 1 is greedy.
    pub beam: usize,
    /// Re-decode at higher temperature when the result looks unreliable (Whisper's default).
    pub fallback: bool,
    /// Keep only the radio voice band, 300-3400 Hz.
    pub bandpass: bool,
    /// Bring each transmission to the same loudness.
    pub normalize: bool,
}

pub struct Transcriber {
    _ctx: WhisperContext,
    state: WhisperState,
    threads: i32,
    opts: Decode,
}

pub struct Transcript {
    pub text: String,
    pub no_speech_prob: f32,
    pub elapsed: Duration,
    /// Whisper looped and the repeats were removed.
    pub repeated: bool,
}

impl Transcriber {
    pub fn load(model: &Path, use_gpu: bool, opts: Decode) -> Result<Self> {
        whisper_rs::install_logging_hooks(); // silence whisper.cpp's console output
        let mut cp = WhisperContextParameters::default();
        cp.use_gpu(use_gpu);
        let ctx = WhisperContext::new_with_params(model, cp)
            .with_context(|| format!("could not load model {}", model.display()))?;
        let state = ctx.create_state().context("could not create whisper state")?;
        let threads = std::thread::available_parallelism().map(|n| n.get() as i32).unwrap_or(4).min(8);
        Ok(Self { _ctx: ctx, state, threads, opts })
    }

    pub fn transcribe(&mut self, samples: &[f32]) -> Result<Transcript> {
        let processed;
        let samples = if self.opts.bandpass || self.opts.normalize {
            let mut v = samples.to_vec();
            if self.opts.bandpass {
                bandpass(&mut v);
            }
            if self.opts.normalize {
                normalize(&mut v);
            }
            processed = v;
            &processed[..]
        } else {
            samples
        };
        let strategy = if self.opts.beam >= 2 {
            SamplingStrategy::BeamSearch { beam_size: self.opts.beam as i32, patience: -1.0 }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        };
        let mut p = FullParams::new(strategy);
        p.set_language(Some("en"));
        p.set_translate(false);
        p.set_n_threads(self.threads);
        p.set_no_context(true);
        p.set_single_segment(true);
        p.set_no_timestamps(true);
        p.set_suppress_blank(true);
        p.set_suppress_nst(true);
        if !self.opts.fallback {
            p.set_temperature_inc(0.0); // never re-decode: speed over robustness
        }
        p.set_print_special(false);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_timestamps(false);
        if let Some(prompt) = &self.opts.prompt {
            p.set_initial_prompt(prompt);
        }
        // Radio speech is ~4 tokens/s. A cap at twice that stops a repetition loop early
        // instead of letting it run until the decoder gives up (seconds of wasted time).
        let audio_s = samples.len() as f32 / 16_000.0;
        p.set_max_tokens((audio_s * 8.0).ceil() as i32 + 16);

        // Whisper needs at least ~1 s of audio; pad very short transmissions with silence.
        let min = 16_000 + 1_600;
        let padded;
        let input = if samples.len() < min {
            padded = [samples, &vec![0.0; min - samples.len()]].concat();
            &padded[..]
        } else {
            samples
        };
        if self.opts.short_ctx {
            // The encoder sees 50 frames per second of audio (1500 = 30 s). Encoding only what
            // is there, plus a margin, is much faster for 2-10 s radio calls.
            let frames = (input.len() as f32 / 16_000.0 * 50.0).ceil() as i32 + 64;
            p.set_audio_ctx(frames.min(1500));
        }

        let t0 = Instant::now();
        self.state.full(p, input).context("whisper failed")?;
        let elapsed = t0.elapsed();

        let mut text = String::new();
        let mut no_speech_prob: f32 = 0.0;
        for seg in self.state.as_iter() {
            text.push_str(&seg.to_str_lossy()?);
            no_speech_prob = no_speech_prob.max(seg.no_speech_probability());
        }
        let (text, repeated) = collapse_repeats(text.trim());
        Ok(Transcript { text, no_speech_prob, elapsed, repeated })
    }
}

/// Second-order (RBJ biquad) high-pass at 300 Hz then low-pass at 3400 Hz, at 16 kHz: the band a
/// VHF radio carries. Removes engine rumble and hiss outside the voice.
fn bandpass(x: &mut [f32]) {
    fn biquad(x: &mut [f32], f0: f32, highpass: bool) {
        let w0 = 2.0 * std::f32::consts::PI * f0 / 16_000.0;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let (b0, b1, b2) = if highpass {
            ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0)
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0)
        };
        let (a0, a1, a2) = (1.0 + alpha, -2.0 * cos, 1.0 - alpha);
        let (mut x1, mut x2, mut y1, mut y2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for s in x.iter_mut() {
            let y = (b0 * *s + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2) / a0;
            x2 = x1;
            x1 = *s;
            y2 = y1;
            y1 = y;
            *s = y;
        }
    }
    biquad(x, 300.0, true);
    biquad(x, 3400.0, false);
}

/// Scale to about -20 dBFS RMS, at most +20 dB, without letting peaks clip.
fn normalize(x: &mut [f32]) {
    let rms = (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt();
    let peak = x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if rms < 1e-6 || peak < 1e-6 {
        return;
    }
    let gain = (0.1 / rms).min(10.0).min(0.95 / peak);
    x.iter_mut().for_each(|s| *s *= gain);
}

/// Whisper's well-known inventions on silence or noise.
pub fn looks_like_hallucination(text: &str) -> bool {
    let t = text.trim().trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace()).to_lowercase();
    t.is_empty()
        || t.starts_with('[')
        || t.starts_with('(')
        || matches!(
            t.as_str(),
            "thank you" | "thanks for watching" | "thank you for watching" | "you" | "bye" | "okay" | "so"
        )
}

/// Remove Whisper repetition loops: a run of words repeated back to back is kept once.
/// Blocks of 4+ words count from two copies; 2-3 word blocks need three, so normal radio
/// repeats like "40, 24, 27, 40, 24, 27" or "hold short, hold short" are left alone.
/// A cut-off copy at the very end (the token cap hit mid-repeat) is dropped too.
pub fn collapse_repeats(text: &str) -> (String, bool) {
    let words: Vec<&str> = text.split_whitespace().collect();
    let norm: Vec<String> = words
        .iter()
        .map(|w| w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase())
        .collect();
    let len = words.len();
    let mut out: Vec<&str> = Vec::with_capacity(len);
    let mut repeated = false;
    let mut i = 0;
    'outer: while i < len {
        for k in 2..=(len - i) / 2 {
            let mut count = 1;
            while i + (count + 1) * k <= len && norm[i..i + k] == norm[i + count * k..i + (count + 1) * k] {
                count += 1;
            }
            let needed = if k >= 4 { 2 } else { 3 };
            if count >= needed {
                out.extend_from_slice(&words[i..i + k]);
                let mut j = i + count * k;
                let mut m = 0;
                while j + m < len && m < k && norm[j + m] == norm[i + m] {
                    m += 1;
                }
                // The last word may itself be cut short, e.g. "Ch" for "Chupel".
                if j + m == len - 1 && m < k && !norm[len - 1].is_empty() && norm[i + m].starts_with(&norm[len - 1]) {
                    m += 1;
                }
                if j + m == len {
                    j = len;
                }
                i = j;
                repeated = true;
                continue 'outer;
            }
        }
        out.push(words[i]);
        i += 1;
    }
    (out.join(" "), repeated)
}

#[cfg(test)]
mod tests {
    use super::collapse_repeats;

    #[test]
    fn collapses_sentence_loop() {
        let s = "L.A. heading to departure, good morning. L.A. heading to departure, good morning. L.A. heading to departure, good morning.";
        assert_eq!(collapse_repeats(s), ("L.A. heading to departure, good morning.".to_string(), true));
    }

    #[test]
    fn drops_cut_off_copy_at_end() {
        let s = "Jetblue 1587, wind calm, cleared for takeoff Jetblue 1587, wind calm, cleared for takeoff Jetblue 1587, wind";
        assert_eq!(collapse_repeats(s), ("Jetblue 1587, wind calm, cleared for takeoff".to_string(), true));
        let s = "Chupel 1687, wind calm, start for takeoff Chupel 1687, wind calm, start for takeoff Ch";
        assert_eq!(collapse_repeats(s), ("Chupel 1687, wind calm, start for takeoff".to_string(), true));
    }

    #[test]
    fn keeps_normal_radio_repeats() {
        for s in [
            "Speedbird 12, climb 40, 24, 27, 40, 24, 27 via",
            "hold short, hold short runway 22 right",
            "cleared for takeoff, runway 22R, cleared for takeoff, American 140",
        ] {
            assert_eq!(collapse_repeats(s), (s.to_string(), false), "{s}");
        }
    }
}
