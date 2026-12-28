//! Sample-accurate metronome click with independent headphone-cue routing and
//! a Tap Tempo estimator (Spec Sections 2.1 and 4: "Flexible Tempo & Click").
//!
//! Beat `k` of a constant-tempo segment starts exactly at sample
//! `ceil(origin + k * samples_per_beat)`, computed from the segment origin
//! (not by accumulation), so there is zero cumulative drift even for
//! non-integer beat lengths over arbitrarily long sessions. Tempo changes are
//! applied on the next beat boundary, preserving phase continuity.
//!
//! **Tempo intent.** [`ClickGenerator::set_bpm`] is a *live* change: it applies
//! at the next beat, even if the transport jumps first (a loop point), and then
//! at the first beat after the jump. [`ClickGenerator::set_song_bpm`] sets the
//! tempo of the whole grid from origin 0 and clears the history; use it while
//! stopped, or when loading a song.
//!
//! **Tempo history.** Each live change starts a new constant-tempo segment, so
//! rewinding replays the same grid and bar accents, later changes included. A
//! new live change after a rewind replaces the later segments. The history
//! holds [`TEMPO_HISTORY_CAPACITY`] segments; past that the oldest is
//! forgotten, and positions before the oldest one kept are extrapolated from it
//! (so only that early stretch replays differently).

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;

/// Static click voicing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickConfig {
    pub sample_rate: SampleRate,
    pub bpm: f64,
    pub beats_per_bar: u32,
    pub accent_hz: f32,
    pub beat_hz: f32,
    pub accent_level: f32,
    pub beat_level: f32,
    pub click_ms: f32,
}

impl Default for ClickConfig {
    fn default() -> Self {
        Self {
            sample_rate: SampleRate::Hz48000,
            bpm: 120.0,
            beats_per_bar: 4,
            accent_hz: 1760.0,
            beat_hz: 1320.0,
            accent_level: 0.5,
            beat_level: 0.32,
            click_ms: 15.0,
        }
    }
}

/// Valid tempo range for the click and Tap Tempo.
pub const MIN_BPM: f64 = 20.0;
pub const MAX_BPM: f64 = 400.0;

/// Constant-tempo segments remembered for replay.
pub const TEMPO_HISTORY_CAPACITY: usize = 128;

/// A run of constant tempo starting with beat `beat` at sample `origin`.
#[derive(Debug, Clone, Copy)]
struct Segment {
    origin: f64,
    beat: i64,
    spb: f64,
}

impl Segment {
    #[inline]
    #[nonblocking]
    fn position(&self, beat: i64) -> f64 {
        self.origin + (beat - self.beat) as f64 * self.spb
    }
}

/// Deterministic, allocation-free metronome generator.
pub struct ClickGenerator {
    config: ClickConfig,
    sr: f64,
    /// Preallocated; the first `segments_len` are in use, in timeline order.
    segments: Box<[Segment]>,
    segments_len: usize,
    /// Segment of the current tempo.
    segment: usize,
    /// Next beat to sound, counted from the grid origin (accents).
    beat: i64,
    next_onset: u64,
    expected_frame: Option<u64>,
    pending_bpm: Option<f64>,
    burst: Burst,
    onsets: u64,
    last_onset: Option<u64>,
    last_onset_accent: bool,
}

/// First whole sample at or after the grid position `position`.
#[inline]
#[nonblocking]
fn onset_sample(position: f64) -> i64 {
    // Tiny epsilon protects exact-integer grid points from FP noise.
    (position - 1e-7).ceil() as i64
}

/// The sound of one click: a decaying cosine whose first sample is at full
/// level.
struct Burst {
    remaining: u32,
    phase: f32,
    phase_inc: f32,
    amp: f32,
    decay: f32,
    len: u32,
}

impl Burst {
    /// A silent burst voiced by `config`.
    fn new(config: &ClickConfig) -> Self {
        let sr = config.sample_rate.as_f64();
        let len = ((config.click_ms.max(1.0) as f64) * 1e-3 * sr).round() as u32;
        // Decay to -60 dB over the burst.
        let decay = (0.001_f64.ln() / len.max(1) as f64).exp() as f32;
        Self {
            remaining: 0,
            phase: 0.0,
            phase_inc: 0.0,
            amp: 0.0,
            decay,
            len,
        }
    }

    #[inline]
    #[nonblocking]
    fn start(&mut self, config: &ClickConfig, accent: bool) {
        let (hz, level) = if accent {
            (config.accent_hz, config.accent_level)
        } else {
            (config.beat_hz, config.beat_level)
        };
        self.phase = 0.0;
        self.phase_inc = (std::f64::consts::TAU * hz as f64 / config.sample_rate.as_f64()) as f32;
        self.amp = level;
        self.remaining = self.len;
    }

    #[inline]
    #[nonblocking]
    fn next_sample(&mut self) -> f32 {
        if self.remaining == 0 {
            return 0.0;
        }
        let out = self.amp * self.phase.cos();
        self.phase += self.phase_inc;
        if self.phase > std::f32::consts::TAU {
            self.phase -= std::f32::consts::TAU;
        }
        self.amp *= self.decay;
        self.remaining -= 1;
        out
    }
}

/// One whole click, for renderers that play it from any offset.
pub(crate) fn burst_table(config: &ClickConfig, accent: bool) -> Box<[f32]> {
    let mut burst = Burst::new(config);
    burst.start(config, accent);
    (0..burst.len).map(|_| burst.next_sample()).collect()
}

impl ClickGenerator {
    pub fn new(config: ClickConfig) -> Self {
        let sr = config.sample_rate.as_f64();
        let bpm = config.bpm.clamp(MIN_BPM, MAX_BPM);
        let spb = 60.0 * sr / bpm;
        let burst = Burst::new(&config);
        let start = Segment {
            origin: 0.0,
            beat: 0,
            spb,
        };
        Self {
            config: ClickConfig { bpm, ..config },
            sr,
            segments: vec![start; TEMPO_HISTORY_CAPACITY].into_boxed_slice(),
            segments_len: 1,
            segment: 0,
            beat: 0,
            next_onset: 0,
            expected_frame: None,
            pending_bpm: None,
            burst,
            onsets: 0,
            last_onset: None,
            last_onset_accent: false,
        }
    }

    pub fn config(&self) -> ClickConfig {
        self.config
    }

    pub fn bpm(&self) -> f64 {
        60.0 * self.sr / self.samples_per_beat()
    }

    pub fn samples_per_beat(&self) -> f64 {
        self.segments[self.segment].spb
    }

    /// Total click onsets emitted.
    pub fn onsets_emitted(&self) -> u64 {
        self.onsets
    }

    /// Sample index and accent flag of the most recent onset.
    pub fn last_onset(&self) -> Option<(u64, bool)> {
        self.last_onset.map(|s| (s, self.last_onset_accent))
    }

    /// Live tempo change, applied at the next beat boundary. It stays pending
    /// across a jump and applies at the next beat after it. Non-finite values
    /// are ignored.
    #[nonblocking]
    pub fn set_bpm(&mut self, bpm: f64) {
        if bpm.is_finite() {
            self.pending_bpm = Some(bpm.clamp(MIN_BPM, MAX_BPM));
        }
    }

    /// Sets the song tempo: one grid from origin 0, discarding the tempo
    /// history and any pending live change. Takes effect from the next
    /// [`ClickGenerator::process`] call. Non-finite values are ignored.
    #[nonblocking]
    pub fn set_song_bpm(&mut self, bpm: f64) {
        if !bpm.is_finite() {
            return;
        }
        let bpm = bpm.clamp(MIN_BPM, MAX_BPM);
        self.segments[0] = Segment {
            origin: 0.0,
            beat: 0,
            spb: 60.0 * self.sr / bpm,
        };
        self.segments_len = 1;
        self.segment = 0;
        self.pending_bpm = None;
        self.config.bpm = bpm;
        // Relocate onto the new grid at the next block.
        self.expected_frame = None;
    }

    /// Relocates the transport to `frame`, following the tempo history. A
    /// pending live change stays pending.
    #[nonblocking]
    pub fn locate(&mut self, frame: u64) {
        self.burst.remaining = 0;
        let target = frame as i64;
        self.segment = 0;
        while self.segment + 1 < self.segments_len
            && onset_sample(self.segments[self.segment + 1].origin) <= target
        {
            self.segment += 1;
        }
        let s = self.segments[self.segment];
        // Start at or below the answer and walk up to the first onset >= frame.
        let mut beat = s.beat + ((frame as f64 - s.origin) / s.spb).floor() as i64 - 1;
        while onset_sample(s.position(beat)) < target {
            beat += 1;
        }
        self.beat = beat;
        self.next_onset = onset_sample(s.position(beat)) as u64;
        self.config.bpm = 60.0 * self.sr / s.spb;
        self.expected_frame = Some(frame);
    }

    /// Segment the next beat belongs to.
    #[inline]
    #[nonblocking]
    fn upcoming_segment(&self) -> usize {
        let next = self.segment + 1;
        if next < self.segments_len && self.beat >= self.segments[next].beat {
            next
        } else {
            self.segment
        }
    }

    /// Starts a tempo of `spb` at the current beat, replacing anything later.
    #[nonblocking]
    fn change_tempo(&mut self, spb: f64) {
        let current = self.segments[self.segment];
        if self.beat != current.beat {
            if self.segment + 1 == TEMPO_HISTORY_CAPACITY {
                self.segments.copy_within(1.., 0);
                self.segment -= 1;
            }
            self.segment += 1;
        }
        self.segments[self.segment] = Segment {
            origin: current.position(self.beat),
            beat: self.beat,
            spb,
        };
        self.segments_len = self.segment + 1;
    }

    #[inline]
    #[nonblocking]
    fn trigger(&mut self, at: u64) {
        self.segment = self.upcoming_segment();
        // Apply a pending tempo change at this beat boundary.
        if let Some(bpm) = self.pending_bpm.take() {
            self.change_tempo(60.0 * self.sr / bpm);
        }
        self.config.bpm = 60.0 * self.sr / self.segments[self.segment].spb;
        let accent = self.config.beats_per_bar > 0
            && self.beat.rem_euclid(self.config.beats_per_bar as i64) == 0;
        self.burst.start(&self.config, accent);
        self.onsets += 1;
        self.last_onset = Some(at);
        self.last_onset_accent = accent;
        self.beat += 1;
        let next = self.segments[self.upcoming_segment()];
        self.next_onset = onset_sample(next.position(self.beat)) as u64;
    }

    /// Renders `out.len()` mono click samples (overwriting `out`) for the block
    /// starting at absolute transport sample `transport_frame`.
    #[nonblocking]
    pub fn process(&mut self, transport_frame: u64, out: &mut [f32]) {
        if self.expected_frame != Some(transport_frame) {
            self.locate(transport_frame);
        }
        for (i, o) in out.iter_mut().enumerate() {
            let now = transport_frame + i as u64;
            if now == self.next_onset {
                self.trigger(now);
            }
            *o = self.burst.next_sample();
        }
        self.expected_frame = Some(transport_frame + out.len() as u64);
    }
}

/// Where the click is heard. The default keeps the click out of the mains
/// (performer headphone cue only).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickRouting {
    pub to_cue: bool,
    pub to_mains: bool,
    pub cue_gain: f32,
    pub mains_gain: f32,
}

impl Default for ClickRouting {
    fn default() -> Self {
        Self {
            to_cue: true,
            to_mains: false,
            cue_gain: 1.0,
            mains_gain: 1.0,
        }
    }
}

/// Adds a rendered mono click into the cue and/or mains planar buses.
#[nonblocking]
pub fn mix_click(
    click: &[f32],
    routing: ClickRouting,
    mains: &mut [&mut [f32]],
    cue: &mut [&mut [f32]],
) {
    if routing.to_cue {
        for ch in cue.iter_mut() {
            for (d, &c) in ch.iter_mut().zip(click.iter()) {
                *d += c * routing.cue_gain;
            }
        }
    }
    if routing.to_mains {
        for ch in mains.iter_mut() {
            for (d, &c) in ch.iter_mut().zip(click.iter()) {
                *d += c * routing.mains_gain;
            }
        }
    }
}

const TAP_HISTORY: usize = 8;
/// Leeway for a human tapping at [`MIN_BPM`].
const TAP_RESET_TOLERANCE_SECS: f64 = 0.15;

/// Tap Tempo estimator (UI button, Oxygen 25 pad, or MIDI note hook).
///
/// Taps are timestamped in samples. Uses the mean interval of up to the last
/// [`TAP_HISTORY`] taps; a gap longer than one beat at [`MIN_BPM`] (3 s) plus
/// [`TAP_RESET_TOLERANCE_SECS`] starts over.
pub struct TapTempo {
    sr: f64,
    taps: [u64; TAP_HISTORY],
    count: usize,
    reset_after: u64,
}

impl TapTempo {
    pub fn new(sample_rate: SampleRate) -> Self {
        let sr = sample_rate.as_f64();
        Self {
            sr,
            taps: [0; TAP_HISTORY],
            count: 0,
            reset_after: ((60.0 / MIN_BPM + TAP_RESET_TOLERANCE_SECS) * sr).round() as u64,
        }
    }

    pub fn reset(&mut self) {
        self.count = 0;
    }

    /// Registers a tap; returns the estimated BPM once two taps are known.
    #[nonblocking]
    pub fn tap(&mut self, sample_time: u64) -> Option<f64> {
        if self.count > 0 {
            let last = self.taps[(self.count - 1).min(TAP_HISTORY - 1)];
            if sample_time <= last || sample_time - last > self.reset_after {
                self.count = 0;
            }
        }
        if self.count == TAP_HISTORY {
            self.taps.copy_within(1.., 0);
            self.taps[TAP_HISTORY - 1] = sample_time;
        } else {
            self.taps[self.count] = sample_time;
            self.count += 1;
        }
        if self.count < 2 {
            return None;
        }
        let span = (self.taps[self.count - 1] - self.taps[0]) as f64;
        let intervals = (self.count - 1) as f64;
        let bpm = 60.0 * self.sr * intervals / span;
        Some(bpm.clamp(MIN_BPM, MAX_BPM))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn onsets(gen: &mut ClickGenerator, total: usize, block: usize) -> Vec<(u64, bool)> {
        let mut out = vec![0.0_f32; block];
        let mut found = Vec::new();
        let mut last = gen.onsets_emitted();
        let mut pos = 0_u64;
        while (pos as usize) < total {
            let n = block.min(total - pos as usize);
            gen.process(pos, &mut out[..n]);
            if gen.onsets_emitted() != last {
                // At most one onset per block for the block sizes used here.
                found.push(gen.last_onset().unwrap());
                last = gen.onsets_emitted();
            }
            pos += n as u64;
        }
        found
    }

    #[test]
    fn integer_grid_is_exact_with_bar_accents() {
        let mut g = ClickGenerator::new(ClickConfig::default()); // 120 BPM @ 48k
        let found = onsets(&mut g, 48_000 * 4, 64);
        assert_eq!(found.len(), 8);
        for (k, &(s, accent)) in found.iter().enumerate() {
            assert_eq!(s, k as u64 * 24_000);
            assert_eq!(accent, k % 4 == 0);
        }
    }

    #[test]
    fn fractional_grid_has_zero_cumulative_drift() {
        let cfg = ClickConfig {
            sample_rate: SampleRate::Hz44100,
            bpm: 97.0,
            ..ClickConfig::default()
        };
        let spb = 60.0 * 44_100.0 / 97.0;
        let mut g = ClickGenerator::new(cfg);
        let total = 44_100 * 600; // 10 minutes
        let found = onsets(&mut g, total, 512);
        for (k, &(s, _)) in found.iter().enumerate() {
            let exact = (k as f64 * spb - 1e-7).ceil() as u64;
            assert_eq!(s, exact, "beat {k}");
        }
        assert_eq!(found.len(), (total as f64 / spb).ceil() as usize);
    }

    #[test]
    fn tempo_change_applies_on_next_beat() {
        let mut g = ClickGenerator::new(ClickConfig::default());
        let mut buf = vec![0.0_f32; 100];
        g.process(0, &mut buf); // beat 0 at 0
        g.set_bpm(60.0);
        let found = onsets(&mut g, 0, 64); // no-op
        assert!(found.is_empty());
        let mut out = vec![0.0_f32; 48_000 * 3];
        g.process(100, &mut out);
        // Beat 1 still at 24000 (old tempo grid) — tempo applies from there.
        assert_eq!(g.onsets_emitted(), 1 + 3);
        assert_eq!(g.last_onset().unwrap().0, 24_000 + 2 * 48_000);
    }

    #[test]
    fn full_tempo_history_forgets_only_the_oldest_stretch() {
        let mut g = ClickGenerator::new(ClickConfig::default());
        let mut out = [0.0_f32; 64];
        let mut first = Vec::new();
        let mut pos = 0;
        // A change on every beat, well past capacity.
        while first.len() < 3 * TEMPO_HISTORY_CAPACITY {
            let before = g.onsets_emitted();
            g.process(pos, &mut out);
            pos += 64;
            if g.onsets_emitted() != before {
                first.push(g.last_onset().unwrap());
                g.set_bpm(if first.len() % 2 == 0 { 300.0 } else { 400.0 });
            }
        }
        g.pending_bpm = None;
        assert_eq!(g.segments_len, TEMPO_HISTORY_CAPACITY);
        let kept = onset_sample(g.segments[0].origin) as u64;
        g.locate(kept);
        for &expected in first.iter().filter(|(s, _)| *s >= kept) {
            let before = g.onsets_emitted();
            while g.onsets_emitted() == before {
                let at = g.expected_frame.unwrap();
                g.process(at, &mut out);
            }
            assert_eq!(g.last_onset().unwrap(), expected);
        }
        // Before it, the click still runs forward on the extrapolated grid.
        g.process(0, &mut out);
        let mut at = 64;
        let before = g.onsets_emitted();
        while at < kept {
            g.process(at, &mut out);
            at += 64;
        }
        assert!(g.onsets_emitted() - before > 10);
    }

    #[test]
    fn click_routes_to_cue_only_by_default() {
        let click = [0.5_f32; 8];
        let mut m0 = [0.0_f32; 8];
        let mut c0 = [0.0_f32; 8];
        let mut c1 = [0.0_f32; 8];
        let mut mains: [&mut [f32]; 1] = [&mut m0];
        let mut cue: [&mut [f32]; 2] = [&mut c0, &mut c1];
        mix_click(&click, ClickRouting::default(), &mut mains, &mut cue);
        assert!(m0.iter().all(|&s| s == 0.0));
        assert!(c0.iter().chain(c1.iter()).all(|&s| s == 0.5));
    }

    #[test]
    fn tap_tempo_estimates_and_resets() {
        let mut t = TapTempo::new(SampleRate::Hz48000);
        assert_eq!(t.tap(0), None);
        let bpm = t.tap(24_000).unwrap();
        assert!((bpm - 120.0).abs() < 1e-9);
        for i in 2..12 {
            t.tap(i * 24_000);
        }
        assert!((t.tap(12 * 24_000).unwrap() - 120.0).abs() < 1e-9);
        // Long gap resets.
        assert_eq!(t.tap(12 * 24_000 + 200_000), None);
        let bpm = t.tap(12 * 24_000 + 200_000 + 32_000).unwrap();
        assert!((bpm - 90.0).abs() < 1e-9);
    }
}
