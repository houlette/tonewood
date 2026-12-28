//! Loudness (LUFS) and true peak of a stereo signal, to ITU-R BS.1770-4 with
//! the time scales of EBU Tech 3341 (Spec Section 8).
//!
//! * **Loudness:** each side is K-weighted (a high shelf, then a high-pass)
//!   and squared. *Momentary* is the mean over the last 400 ms and
//!   *short-term* over the last 3 s, both brought up to date every 10 ms.
//!   *Integrated* is the mean of the 400 ms blocks, one every 100 ms, that are
//!   louder than -70 LUFS and than 10 LU below the mean of those.
//! * **True peak:** the largest value of the signal between its samples too,
//!   from 8 times oversampling (4 times at 88.2 and 96 kHz). The standard asks
//!   for 192 kHz, which can read a tone near half the sample rate 0.7 dB low;
//!   this reads one at 20 kHz at most about 0.1 dB low.
//!
//! Integrated loudness covers any length of song in fixed memory: blocks are
//! counted in steps of 0.01 LU with their exact energy, so the only
//! approximation is on which side of the relative gate the blocks within
//! 0.01 LU of it fall.

use std::f64::consts::PI;

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;
use crate::verify::linear_to_dbfs;

/// 10 ms slots in the momentary and short-term windows.
const MOMENTARY: usize = 40;
const SHORT_TERM: usize = 300;
/// Slots from one gating block to the next.
const GATING_STEP: usize = 10;
const ABSOLUTE_GATE: f64 = -70.0;
const RELATIVE_GATE: f64 = -10.0;
const BINS_PER_LU: f64 = 100.0;
/// From the absolute gate to +10 LUFS; anything louder shares the last bin.
const BINS: usize = 8_000;

/// Original samples each interpolated one is made from.
const TAPS: usize = 32;
const MAX_PHASES: usize = 7;
/// Kaiser window: pass band to beyond 20 kHz at 44.1 kHz.
const KAISER_BETA: f64 = 5.0;

/// Mean square, summed over the sides, as LUFS; silence is `-inf`.
#[inline]
#[nonblocking]
fn lufs(energy: f64) -> f64 {
    if energy > 0.0 {
        -0.691 + 10.0 * energy.log10()
    } else {
        f64::NEG_INFINITY
    }
}

/// A second-order filter, transposed direct form II.
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state[0] = self.b[1] * x - self.a[0] * y + self.state[1];
        self.state[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Stops a tail before it reaches denormals, which are slow.
    #[nonblocking]
    fn flush(&mut self) {
        for s in &mut self.state {
            if s.abs() < 1.0e-30 {
                *s = 0.0;
            }
        }
    }
}

/// The K-weighting. The standard tabulates it at 48 kHz only; these are the
/// analogue filters behind that table, so that every rate measures alike.
fn k_weighting(rate: SampleRate) -> [Biquad; 2] {
    let shelf = {
        let k = (PI * 1_681.974_450_955_533 / rate.as_f64()).tan();
        let q = 0.707_175_236_955_419_6;
        let high = 10.0_f64.powf(3.999_843_853_973_347 / 20.0);
        let band = high.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b: [
                (high + band * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - band * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            state: [0.0; 2],
        }
    };
    let high_pass = {
        let k = (PI * 38.135_470_876_024_44 / rate.as_f64()).tan();
        let q = 0.500_327_037_323_877_3;
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            state: [0.0; 2],
        }
    };
    [shelf, high_pass]
}

/// Modified Bessel function of the first kind, order zero.
fn bessel_i0(x: f64) -> f64 {
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut k = 1.0;
    while term > sum * 1.0e-16 {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

/// The largest absolute value of one side, between its samples too.
struct TruePeak {
    /// Windowed-sinc weights of each point between two samples, oldest sample
    /// first.
    phases: [[f32; TAPS]; MAX_PHASES],
    used: usize,
    /// The last `TAPS` samples, held twice over so that they are always in one
    /// piece.
    history: [f32; 2 * TAPS],
    pos: usize,
    peak: f32,
}

impl TruePeak {
    fn new(rate: SampleRate) -> Self {
        let factor = if rate.as_hz() > 48_000 { 4 } else { 8 };
        let mut phases = [[0.0; TAPS]; MAX_PHASES];
        for (p, phase) in phases.iter_mut().take(factor - 1).enumerate() {
            let between = (p + 1) as f64 / factor as f64;
            let half = TAPS as f64 / 2.0;
            let weights: [f64; TAPS] = std::array::from_fn(|i| {
                // Distance from the point to sample `i`.
                let d = i as f64 - (half - 1.0) - between;
                let window = bessel_i0(KAISER_BETA * (1.0 - (d / half).powi(2)).max(0.0).sqrt());
                window * (PI * d).sin() / (PI * d)
            });
            let sum: f64 = weights.iter().sum();
            *phase = weights.map(|w| (w / sum) as f32);
        }
        Self {
            phases,
            used: factor - 1,
            history: [0.0; 2 * TAPS],
            pos: 0,
            peak: 0.0,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f32) {
        self.history[self.pos] = x;
        self.history[self.pos + TAPS] = x;
        self.pos = (self.pos + 1) % TAPS;
        self.peak = self.peak.max(x.abs());
        let recent = &self.history[self.pos..self.pos + TAPS];
        for phase in &self.phases[..self.used] {
            // Eight sums at a time, which the compiler turns into SIMD.
            let mut sums = [0.0_f32; 8];
            for (x, w) in recent.chunks_exact(8).zip(phase.chunks_exact(8)) {
                for ((sum, x), w) in sums.iter_mut().zip(x).zip(w) {
                    *sum += x * w;
                }
            }
            self.peak = self.peak.max(sums.iter().sum::<f32>().abs());
        }
    }

    #[nonblocking]
    fn reset(&mut self) {
        self.history = [0.0; 2 * TAPS];
        self.peak = 0.0;
    }
}

/// Gating blocks of nearly the same loudness.
#[derive(Clone, Copy, Default)]
struct Bin {
    blocks: u64,
    energy: f64,
}

/// What a [`LoudnessMeter`] has measured. Levels are in LUFS, or dBTP for the
/// true peak; `-inf` is silence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessReport {
    /// `-inf` too if nothing was louder than the absolute gate, or there was
    /// less than 400 ms.
    pub integrated: f64,
    pub max_momentary: f64,
    pub max_short_term: f64,
    pub true_peak: f64,
}

/// Measures stereo audio as it goes by. All memory is allocated by
/// [`Self::new`], and everything else may be called on the audio thread. The
/// result does not depend on the block size.
///
/// A sample that is not a number, or infinite, counts as silence for loudness
/// and as an infinite true peak.
pub struct LoudnessMeter {
    filters: [[Biquad; 2]; 2],
    peaks: [TruePeak; 2],
    slot_frames: usize,
    /// The slot being filled: frames in it, and its energy so far.
    filled: usize,
    energy: f64,
    /// Mean squares of the latest slots.
    slots: Box<[f64; SHORT_TERM]>,
    /// Slots finished since the start.
    finished: u64,
    momentary: f64,
    short_term: f64,
    max_momentary: f64,
    max_short_term: f64,
    bins: Box<[Bin]>,
    overload: bool,
}

impl LoudnessMeter {
    pub fn new(rate: SampleRate) -> Self {
        Self {
            filters: [k_weighting(rate); 2],
            peaks: [TruePeak::new(rate), TruePeak::new(rate)],
            // Whole at every supported rate.
            slot_frames: rate.as_hz() as usize / 100,
            filled: 0,
            energy: 0.0,
            slots: Box::new([0.0; SHORT_TERM]),
            finished: 0,
            momentary: 0.0,
            short_term: 0.0,
            max_momentary: 0.0,
            max_short_term: 0.0,
            bins: vec![Bin::default(); BINS].into_boxed_slice(),
            overload: false,
        }
    }

    /// Measures the next frames: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            for (side, x) in [l, r].into_iter().enumerate() {
                let x = if x.is_finite() {
                    x
                } else {
                    self.overload = true;
                    0.0
                };
                self.peaks[side].next(x);
                let y = self.filters[side]
                    .iter_mut()
                    .fold(f64::from(x), |x, f| f.next(x));
                self.energy += y * y;
            }
            self.filled += 1;
            if self.filled == self.slot_frames {
                self.finish_slot();
            }
        }
    }

    #[nonblocking]
    fn finish_slot(&mut self) {
        let at = (self.finished % SHORT_TERM as u64) as usize;
        self.slots[at] = self.energy / self.slot_frames as f64;
        self.finished += 1;
        self.filled = 0;
        self.energy = 0.0;
        self.filters.iter_mut().flatten().for_each(Biquad::flush);

        // Added up afresh each time, so that no error builds up. Before the
        // start counts as silence.
        let (mut momentary, mut short_term) = (0.0, 0.0);
        for i in 0..SHORT_TERM {
            short_term += self.slots[(at + SHORT_TERM - i) % SHORT_TERM];
            if i + 1 == MOMENTARY {
                momentary = short_term;
            }
        }
        self.momentary = momentary / MOMENTARY as f64;
        self.short_term = short_term / SHORT_TERM as f64;
        self.max_momentary = self.max_momentary.max(self.momentary);
        self.max_short_term = self.max_short_term.max(self.short_term);

        let whole = self.finished >= MOMENTARY as u64;
        if whole && self.finished % GATING_STEP as u64 == 0 {
            let above = lufs(self.momentary) - ABSOLUTE_GATE;
            if above > 0.0 {
                let bin = ((above * BINS_PER_LU) as usize).min(BINS - 1);
                self.bins[bin].blocks += 1;
                self.bins[bin].energy += self.momentary;
            }
        }
    }

    /// LUFS over the last 400 ms.
    #[nonblocking]
    pub fn momentary(&self) -> f64 {
        lufs(self.momentary)
    }

    /// LUFS over the last 3 s.
    #[nonblocking]
    pub fn short_term(&self) -> f64 {
        lufs(self.short_term)
    }

    /// Gated LUFS since the start; `-inf` as in [`LoudnessReport`]. Walks some
    /// thousands of bins, so ask a few times a second rather than every block.
    #[nonblocking]
    pub fn integrated(&self) -> f64 {
        let mean = |from: f64| {
            let (mut blocks, mut energy) = (0, 0.0);
            for bin in self.bins.iter() {
                if bin.blocks > 0 && bin.energy / bin.blocks as f64 > from {
                    blocks += bin.blocks;
                    energy += bin.energy;
                }
            }
            if blocks > 0 {
                energy / blocks as f64
            } else {
                0.0
            }
        };
        let gate = mean(0.0) * 10.0_f64.powf(RELATIVE_GATE / 10.0);
        lufs(mean(gate))
    }

    /// dBTP since the start. The last 16 frames are not wholly in it until
    /// more follow or [`Self::finish`] is called.
    #[nonblocking]
    pub fn true_peak(&self) -> f64 {
        if self.overload {
            return f64::INFINITY;
        }
        linear_to_dbfs(f64::from(self.peaks[0].peak.max(self.peaks[1].peak)))
    }

    /// The end of the audio: takes in what the last samples peak at when
    /// silence follows, and reports. [`Self::reset`] before measuring more.
    #[nonblocking]
    pub fn finish(&mut self) -> LoudnessReport {
        for peak in &mut self.peaks {
            for _ in 0..TAPS {
                peak.next(0.0);
            }
        }
        LoudnessReport {
            integrated: self.integrated(),
            max_momentary: lufs(self.max_momentary),
            max_short_term: lufs(self.max_short_term),
            true_peak: self.true_peak(),
        }
    }

    /// Starts afresh.
    #[nonblocking]
    pub fn reset(&mut self) {
        for filter in self.filters.iter_mut().flatten() {
            filter.state = [0.0; 2];
        }
        self.peaks.iter_mut().for_each(TruePeak::reset);
        self.slots.fill(0.0);
        self.bins.fill(Bin::default());
        self.filled = 0;
        self.energy = 0.0;
        self.finished = 0;
        self.momentary = 0.0;
        self.short_term = 0.0;
        self.max_momentary = 0.0;
        self.max_short_term = 0.0;
        self.overload = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EBU: f64 = 0.1;

    /// A meter that takes the true peak at the samples only: interpolating
    /// minutes of audio is slow without optimization.
    fn loudness_only(rate: SampleRate) -> LoudnessMeter {
        let mut meter = LoudnessMeter::new(rate);
        meter.peaks.iter_mut().for_each(|p| p.used = 0);
        meter
    }

    /// Feeds 1 kHz tones on both sides: (peak dBFS, seconds) one after
    /// another, calling `each` with the meter and the time every 10 ms.
    fn tones(
        rate: SampleRate,
        steps: &[(f64, f64)],
        mut each: impl FnMut(&LoudnessMeter, f64),
    ) -> LoudnessReport {
        let mut meter = loudness_only(rate);
        let sr = rate.as_f64();
        let slot = rate.as_hz() as usize / 100;
        let mut block = Vec::with_capacity(slot);
        let mut n = 0_usize;
        for &(level, seconds) in steps {
            let gain = 10.0_f64.powf(level / 20.0);
            for _ in 0..(seconds * sr).round() as usize {
                block.push((gain * (2.0 * PI * 1000.0 * n as f64 / sr).sin()) as f32);
                n += 1;
                if block.len() == slot {
                    meter.process(&block, &block);
                    block.clear();
                    each(&meter, n as f64 / sr);
                }
            }
        }
        meter.process(&block, &block);
        meter.finish()
    }

    fn near(got: f64, want: f64, by: f64, what: &str) {
        assert!((got - want).abs() <= by, "{what}: {got} instead of {want}");
    }

    #[test]
    fn the_weighting_is_the_one_tabulated_in_the_standard() {
        let [shelf, high_pass] = k_weighting(SampleRate::Hz48000);
        let table = [
            (shelf.b[0], 1.535_124_859_586_97),
            (shelf.b[1], -2.691_696_189_406_38),
            (shelf.b[2], 1.198_392_810_852_85),
            (shelf.a[0], -1.690_659_293_182_41),
            (shelf.a[1], 0.732_480_774_215_85),
            (high_pass.a[0], -1.990_047_454_833_98),
            (high_pass.a[1], 0.990_072_250_366_21),
        ];
        for (got, want) in table {
            near(got, want, 1e-10, "coefficient");
        }
    }

    #[test]
    fn a_full_scale_tone_on_one_side_is_minus_three() {
        // BS.1770-4: 997 Hz at 0 dBFS in one front channel reads -3.01 LKFS.
        for rate in SampleRate::ALL {
            let sr = rate.as_f64();
            let tone: Vec<f32> = (0..rate.as_hz() as usize * 5)
                .map(|i| (2.0 * PI * 997.0 * i as f64 / sr).sin() as f32)
                .collect();
            let mut meter = loudness_only(rate);
            meter.process(&tone, &vec![0.0; tone.len()]);
            near(meter.finish().integrated, -3.01, 0.02, "one side");
        }
    }

    #[test]
    fn ebu_3341_steady_and_gated_programmes() {
        for rate in SampleRate::ALL {
            // Cases 1 to 5.
            for (case, steps, want) in [
                (1, &[(-23.0, 20.0)][..], -23.0),
                (2, &[(-33.0, 20.0)][..], -33.0),
                (3, &[(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)][..], -23.0),
                (
                    4,
                    &[
                        (-72.0, 10.0),
                        (-36.0, 10.0),
                        (-23.0, 60.0),
                        (-36.0, 10.0),
                        (-72.0, 10.0),
                    ][..],
                    -23.0,
                ),
                (5, &[(-26.0, 20.0), (-20.0, 20.1), (-26.0, 20.0)][..], -23.0),
            ] {
                // The long ones at one rate are enough: gating works on slots.
                if case > 2 && rate != SampleRate::Hz48000 {
                    continue;
                }
                let report = tones(rate, steps, |_, _| {});
                let what = format!("case {case} at {rate:?}");
                near(report.integrated, want, EBU, &what);
                if case < 3 {
                    near(report.max_momentary, want, EBU, &what);
                    near(report.max_short_term, want, EBU, &what);
                }
            }
        }
    }

    #[test]
    fn ebu_3341_short_term_and_momentary() {
        let rate = SampleRate::Hz48000;
        // Case 9: constant once three seconds are in.
        let steps = [(-20.0, 1.34), (-30.0, 1.66)].repeat(5);
        tones(rate, &steps, |meter, at| {
            if at > 3.0 {
                near(meter.short_term(), -23.0, EBU, &format!("case 9 at {at}"));
            }
        });
        // Case 12.
        let steps = [(-20.0, 0.18), (-30.0, 0.22)].repeat(25);
        tones(rate, &steps, |meter, at| {
            if at > 1.0 {
                near(meter.momentary(), -23.0, EBU, &format!("case 12 at {at}"));
            }
        });
        // Cases 10 and 13: a tone as long as the window, starting anywhere.
        for i in 0..20 {
            let i = f64::from(i);
            let steps = [(-200.0, i * 0.15), (-23.0, 3.0), (-200.0, 1.0)];
            let report = tones(rate, &steps, |_, _| {});
            near(report.max_short_term, -23.0, EBU, "case 10");
            let steps = [(-200.0, i * 0.02), (-23.0, 0.4), (-200.0, 1.0)];
            let report = tones(rate, &steps, |_, _| {});
            near(report.max_momentary, -23.0, EBU, "case 13");
        }
    }

    #[test]
    fn ebu_3341_true_peak_of_tones_between_samples() {
        // Cases 15 to 19: divisor of the sample rate, phase in degrees, peak.
        for (divisor, phase, peak) in [
            (4.0, 0.0, 0.5_f64),
            (4.0, 45.0, 0.5),
            (6.0, 60.0, 0.5),
            (8.0, 67.5, 0.5),
            (4.0, 45.0, 1.41),
        ] {
            for rate in SampleRate::ALL {
                let got = tone_peak(rate, rate.as_f64() / divisor, phase, peak);
                let error = got - linear_to_dbfs(peak);
                assert!(
                    (-0.4..=0.2).contains(&error),
                    "1/{divisor} at {phase}, {rate:?}: off by {error} dB"
                );
            }
        }
    }

    /// The true peak read for a tone that fades in and out.
    fn tone_peak(rate: SampleRate, hz: f64, phase: f64, peak: f64) -> f64 {
        let frames = 3_000;
        let tone: Vec<f32> = (0..frames)
            .map(|i| {
                let edge = i.min(frames - i) as f64 / 1_000.0;
                let fade = (PI / 2.0 * edge.min(1.0)).sin().powi(2);
                let angle = 2.0 * PI * hz * i as f64 / rate.as_f64() + phase.to_radians();
                (fade * peak * angle.sin()) as f32
            })
            .collect();
        let mut meter = LoudnessMeter::new(rate);
        meter.process(&tone, &tone);
        meter.finish().true_peak
    }

    #[test]
    fn true_peak_is_close_for_every_audible_tone() {
        let mut worst = (0.0_f64, 0.0_f64);
        for rate in SampleRate::ALL {
            // Near whole fractions of the rate, samples miss the crest by most.
            let mut hz = 100.0;
            while hz <= 20_000.0 {
                for phase in [0.0, 45.0] {
                    let error = tone_peak(rate, hz, phase, 1.0);
                    worst = (worst.0.min(error), worst.1.max(error));
                    assert!(
                        (-0.2..=0.1).contains(&error),
                        "{hz} Hz, {rate:?}: off by {error} dB"
                    );
                }
                hz *= 1.21;
            }
            for divisor in [3.0, 4.0, 5.0] {
                let hz = (rate.as_f64() / divisor).min(20_000.0);
                let error = tone_peak(rate, hz, 45.0, 1.0);
                worst = (worst.0.min(error), worst.1.max(error));
                assert!((-0.2..=0.1).contains(&error), "{hz} Hz, {rate:?}: {error}");
            }
        }
        println!("true peak off by {:.3} to {:.3} dB", worst.0, worst.1);
    }

    #[test]
    fn peaks_are_found_on_either_side_and_at_the_very_end() {
        let rate = SampleRate::Hz48000;
        for side in 0..2 {
            let mut sides = [vec![0.0_f32; 500], vec![0.0_f32; 500]];
            // Two equal samples with a higher crest between them.
            sides[side][498..].fill(0.8);
            let mut meter = LoudnessMeter::new(rate);
            meter.process(&sides[0], &sides[1]);
            let report = meter.finish();
            assert!(report.true_peak > -0.5, "{side}: {}", report.true_peak);
        }
    }

    #[test]
    fn silence_and_shorts_have_no_integrated_loudness() {
        let rate = SampleRate::Hz48000;
        let mut meter = LoudnessMeter::new(rate);
        meter.process(&[0.0; 48_000], &[0.0; 48_000]);
        let silent = LoudnessReport {
            integrated: f64::NEG_INFINITY,
            max_momentary: f64::NEG_INFINITY,
            max_short_term: f64::NEG_INFINITY,
            true_peak: f64::NEG_INFINITY,
        };
        assert_eq!(meter.finish(), silent);
        let report = tones(rate, &[(-20.0, 0.39)], |_, _| {});
        assert_eq!(report.integrated, f64::NEG_INFINITY);
        assert!(report.max_momentary > -21.0);
        // Below the absolute gate.
        let report = tones(rate, &[(-71.0, 5.0)], |_, _| {});
        assert_eq!(report.integrated, f64::NEG_INFINITY);
        near(report.max_short_term, -71.0, EBU, "quiet");
    }

    #[test]
    fn values_that_are_not_numbers_are_reported_and_do_not_stick() {
        let mut meter = LoudnessMeter::new(SampleRate::Hz48000);
        meter.process(&[f32::NAN, 0.5], &[f32::INFINITY, 0.5]);
        meter.process(&[0.1; 48_000], &[0.1; 48_000]);
        let report = meter.finish();
        assert_eq!(report.true_peak, f64::INFINITY);
        assert!(!report.integrated.is_nan() && !meter.momentary().is_nan());
        meter.reset();
        meter.process(&[0.5; 10], &[0.5; 10]);
        assert!(meter.true_peak() < 0.0);
    }

    fn noise(frames: usize) -> Vec<f32> {
        let mut x = 88_172_645_u32;
        (0..frames)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                // Swells, so that the gates have something to do.
                let level = 0.5 * (i as f32 / 30_000.0).sin().powi(4);
                level * (x as f32 / u32::MAX as f32 - 0.5)
            })
            .collect()
    }

    #[test]
    fn block_size_does_not_matter_and_reset_starts_afresh() {
        let audio = noise(100_000);
        let mut meter = LoudnessMeter::new(SampleRate::Hz44100);
        meter.process(&audio, &audio);
        let whole = meter.finish();
        for block in [1, 64, 441, 5_000] {
            meter.reset();
            for part in audio.chunks(block) {
                meter.process(part, part);
            }
            assert_eq!(meter.finish(), whole, "blocks of {block}");
        }
    }

    #[test]
    fn integrated_agrees_with_gating_every_block_exactly() {
        // The definition, with every block kept.
        let audio = noise(48_000 * 30);
        let mut meter = loudness_only(SampleRate::Hz48000);
        let mut blocks = Vec::new();
        for (i, part) in audio.chunks(4_800).enumerate() {
            meter.process(part, part);
            if i >= 3 {
                blocks.push(meter.momentary);
            }
        }
        let gated = |from: f64| {
            let kept: Vec<f64> = blocks.iter().copied().filter(|&e| lufs(e) > from).collect();
            lufs(kept.iter().sum::<f64>() / kept.len() as f64)
        };
        let want = gated(gated(ABSOLUTE_GATE) + RELATIVE_GATE);
        assert!(want > gated(ABSOLUTE_GATE) + 0.5, "the gate did nothing");
        near(meter.finish().integrated, want, 0.005, "integrated");
    }
}
