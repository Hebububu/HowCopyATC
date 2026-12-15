//! Splits a live audio stream into single radio transmissions using a simple level gate.
//!
//! The gate follows the background noise: a frame counts as speech when it is at least
//! `margin_db` above the noise floor (and never below `threshold_db`). A transmission starts
//! after `start_ms` of speech and ends after `hangover_ms` without it. VATSIM audio stops cleanly when the controller releases PTT,
//! so a short hangover is usually enough. The end is also forced by wall-clock time,
//! because a loopback stream may stop delivering samples altogether when nothing plays.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::audio::{SAMPLE_RATE, rms_dbfs};

const FRAME: usize = (SAMPLE_RATE as usize) / 50; // 20 ms

#[derive(Debug, Clone)]
pub struct SegmenterConfig {
    /// Lowest level that can count as speech, used when the line is silent.
    pub threshold_db: f32,
    /// How far above the noise floor speech must be.
    pub margin_db: f32,
    pub start_ms: u32,
    pub hangover_ms: u32,
    pub preroll_ms: u32,
    pub min_speech_ms: u32,
    pub max_segment_ms: u32,
}

pub struct Transmission {
    pub samples: Vec<f32>,
    /// Wall-clock time the last loud frame arrived: our best estimate of "controller stopped talking".
    pub speech_end: Instant,
    /// Wall-clock time the end was detected.
    pub detected: Instant,
    pub peak_db: f32,
    /// Gate level when the transmission ended.
    pub gate_db: f32,
    /// Position of the first sample in the whole stream, in samples.
    pub start_sample: u64,
}

pub enum Event {
    Started,
    Ended(Transmission),
    /// Too short to be speech (a click or a burst of noise).
    Discarded,
}

/// Tracks background noise as the 10th percentile of frame levels over the last few seconds.
/// Pauses between words drop to the noise level, so it stays low during speech too.
pub struct NoiseFloor {
    levels: VecDeque<f32>,
    window: usize,
}

impl NoiseFloor {
    pub fn new() -> Self {
        Self { levels: VecDeque::new(), window: 5 * 50 } // 5 s of 20 ms frames
    }

    pub fn update(&mut self, db: f32) -> f32 {
        self.levels.push_back(db);
        if self.levels.len() > self.window {
            self.levels.pop_front();
        }
        self.floor()
    }

    pub fn floor(&self) -> f32 {
        if self.levels.is_empty() {
            return -100.0;
        }
        let mut v: Vec<f32> = self.levels.iter().copied().collect();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 10]
    }
}

pub struct Segmenter {
    cfg: SegmenterConfig,
    noise: NoiseFloor,
    /// Samples processed so far, and where the current transmission started.
    pos: u64,
    start_pos: u64,
    pending: Vec<f32>,
    preroll: VecDeque<Vec<f32>>,
    in_speech: bool,
    loud_run: u32,
    buf: Vec<f32>,
    voiced_frames: u32,
    quiet_samples: usize,
    last_loud: Option<Instant>,
    peak_db: f32,
}

impl Segmenter {
    pub fn new(cfg: SegmenterConfig) -> Self {
        Self {
            cfg,
            noise: NoiseFloor::new(),
            pos: 0,
            start_pos: 0,
            pending: Vec::new(),
            preroll: VecDeque::new(),
            in_speech: false,
            loud_run: 0,
            buf: Vec::new(),
            voiced_frames: 0,
            quiet_samples: 0,
            last_loud: None,
            peak_db: -100.0,
        }
    }

    fn ms_to_frames(ms: u32) -> u32 {
        (ms / 20).max(1)
    }

    fn ms_to_samples(ms: u32) -> usize {
        ms as usize * SAMPLE_RATE as usize / 1000
    }

    /// Feed newly captured samples. `now` is when they arrived.
    pub fn push(&mut self, samples: &[f32], now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        self.pending.extend_from_slice(samples);
        let mut offset = 0;
        while self.pending.len() - offset >= FRAME {
            let frame = self.pending[offset..offset + FRAME].to_vec();
            offset += FRAME;
            if let Some(ev) = self.frame(frame, now) {
                events.push(ev);
            }
        }
        self.pending.drain(..offset);
        events
    }

    fn frame(&mut self, frame: Vec<f32>, now: Instant) -> Option<Event> {
        self.pos += frame.len() as u64;
        let db = rms_dbfs(&frame);
        let floor = self.noise.update(db);
        let loud = db >= self.gate(floor);

        if !self.in_speech {
            self.loud_run = if loud { self.loud_run + 1 } else { 0 };
            self.preroll.push_back(frame);
            while self.preroll.len() as u32 > Self::ms_to_frames(self.cfg.preroll_ms) {
                self.preroll.pop_front();
            }
            if self.loud_run >= Self::ms_to_frames(self.cfg.start_ms) {
                self.in_speech = true;
                self.buf = self.preroll.drain(..).flatten().collect();
                self.start_pos = self.pos - self.buf.len() as u64;
                self.voiced_frames = self.loud_run;
                self.quiet_samples = 0;
                self.last_loud = Some(now);
                self.peak_db = db;
                return Some(Event::Started);
            }
            return None;
        }

        self.buf.extend_from_slice(&frame);
        if loud {
            self.voiced_frames += 1;
            self.quiet_samples = 0;
            self.last_loud = Some(now);
            self.peak_db = self.peak_db.max(db);
        } else {
            self.quiet_samples += frame.len();
        }

        let too_long = self.buf.len() >= Self::ms_to_samples(self.cfg.max_segment_ms);
        if self.quiet_samples >= Self::ms_to_samples(self.cfg.hangover_ms) || too_long {
            return Some(self.finish(now));
        }
        None
    }

    fn gate(&self, floor: f32) -> f32 {
        self.cfg.threshold_db.max(floor + self.cfg.margin_db)
    }

    /// End of input: close a transmission that is still open.
    pub fn flush(&mut self, now: Instant) -> Option<Event> {
        if self.in_speech { Some(self.finish(now)) } else { None }
    }

    /// Call regularly: ends a transmission when audio stopped arriving altogether.
    pub fn tick(&mut self, now: Instant) -> Option<Event> {
        let last = self.last_loud?;
        if self.in_speech && now.duration_since(last) >= Duration::from_millis(self.cfg.hangover_ms as u64) {
            return Some(self.finish(now));
        }
        None
    }

    fn finish(&mut self, now: Instant) -> Event {
        // Keep a little tail after the last loud frame, drop the rest of the hangover.
        let keep_tail = Self::ms_to_samples(150);
        let trim = self.quiet_samples.saturating_sub(keep_tail);
        let new_len = self.buf.len().saturating_sub(trim);
        self.buf.truncate(new_len);

        let samples = std::mem::take(&mut self.buf);
        let speech_end = self.last_loud.take().unwrap_or(now);
        let voiced_ms = self.voiced_frames * 20;
        let peak_db = self.peak_db;

        self.in_speech = false;
        self.loud_run = 0;
        self.voiced_frames = 0;
        self.quiet_samples = 0;
        self.peak_db = -100.0;

        if voiced_ms < self.cfg.min_speech_ms {
            return Event::Discarded;
        }
        let gate_db = self.gate(self.noise.floor());
        Event::Ended(Transmission { samples, speech_end, detected: now, peak_db, gate_db, start_sample: self.start_pos })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SegmenterConfig {
        SegmenterConfig {
            threshold_db: -45.0,
            margin_db: 8.0,
            start_ms: 60,
            hangover_ms: 300,
            preroll_ms: 300,
            min_speech_ms: 250,
            max_segment_ms: 30_000,
        }
    }

    fn tone(ms: usize) -> Vec<f32> {
        (0..ms * 16).map(|i| 0.3 * (i as f32 * 0.2).sin()).collect()
    }

    fn silence(ms: usize) -> Vec<f32> {
        vec![0.0; ms * 16]
    }

    #[test]
    fn ends_on_quiet_audio() {
        let mut s = Segmenter::new(cfg());
        let t = Instant::now();
        let mut ev = s.push(&silence(500), t);
        ev.extend(s.push(&tone(1000), t));
        ev.extend(s.push(&silence(400), t));
        assert!(matches!(ev[0], Event::Started));
        let Some(Event::Ended(tx)) = ev.pop() else { panic!("no end") };
        // preroll + speech + 150 ms tail, trimmed hangover
        let ms = tx.samples.len() / 16;
        assert!((1100..=1500).contains(&ms), "segment was {ms} ms");
    }

    #[test]
    fn ends_when_audio_stops_arriving() {
        let mut s = Segmenter::new(cfg());
        let t = Instant::now();
        let mut ev = s.push(&silence(500), t);
        ev.extend(s.push(&tone(1000), t));
        assert!(matches!(ev[0], Event::Started));
        assert!(s.tick(t + Duration::from_millis(100)).is_none());
        assert!(matches!(s.tick(t + Duration::from_millis(350)), Some(Event::Ended(_))));
    }

    #[test]
    fn ends_over_steady_hiss() {
        // Like a scanner feed: constant noise at about -32 dBFS, speech well above it.
        let hiss = |ms: usize| -> Vec<f32> {
            (0..ms * 16).map(|i| 0.035 * if (i * 7919) % 13 < 6 { 1.0 } else { -1.0 }).collect()
        };
        let mut s = Segmenter::new(cfg());
        let t = Instant::now();
        let mut ev = s.push(&hiss(3000), t);
        assert!(ev.is_empty(), "hiss alone must not start a transmission");
        let speech: Vec<f32> = tone(1000).iter().zip(hiss(1000)).map(|(a, b)| a + b).collect();
        ev.extend(s.push(&speech, t));
        ev.extend(s.push(&hiss(500), t));
        assert!(matches!(ev.first(), Some(Event::Started)));
        assert!(matches!(ev.last(), Some(Event::Ended(_))));
    }

    #[test]
    fn ignores_short_clicks() {
        let mut s = Segmenter::new(cfg());
        let t = Instant::now();
        let mut ev = s.push(&silence(500), t);
        ev.extend(s.push(&tone(100), t));
        ev.extend(s.push(&silence(400), t));
        assert!(matches!(ev.last(), Some(Event::Discarded)));
    }
}
