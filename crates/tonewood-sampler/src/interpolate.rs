//! Playing a sample at another speed: a windowed sinc between its frames.
//!
//! When a sample plays faster, what would end up above half the sample rate
//! is filtered out, with one filter for every two semitones of speed-up. At
//! the sample's own speed and between no frames, the filter changes nothing
//! and is left out.

use std::f64::consts::PI;
use std::sync::{Arc, OnceLock};

use rtsan_standalone::nonblocking;

/// Faster than this, four octaves up, a sample does not play.
pub(crate) const FASTEST: f64 = 16.0;
/// Points between two frames, which are joined by lines: an error of some
/// -105 dB.
const PHASES: usize = 512;
/// The length at the sample's own speed, and at most: a filter for a faster one
/// has to be longer to be as steep.
const TAPS: usize = 48;
const MOST_TAPS: usize = 128;
/// Frames needed on either side.
pub(crate) const REACH: usize = MOST_TAPS / 2;
const PER_OCTAVE: usize = 6;
const FILTERS: usize = 4 * PER_OCTAVE + 1;
/// Kaiser window, down by 80 dB.
const KAISER_BETA: f64 = 8.0;
/// How far below its corner a filter of [`TAPS`] starts to fall, and above it
/// is down, as a part of half the sample rate.
const HALF_SLOPE: f64 = 0.107;

/// One speed's filter.
pub(crate) struct Filter {
    taps: usize,
    /// `taps` weights for each phase, from 0 to `PHASES` included.
    weights: Box<[f32]>,
}

pub(crate) struct Filters(Vec<Filter>);

fn bessel_i0(x: f64) -> f64 {
    let (mut term, mut sum, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1.0e-16 {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Filter {
    fn new(speed: f64) -> Self {
        let full = TAPS as f64 * speed;
        let taps = (full.ceil() as usize).next_multiple_of(8).min(MOST_TAPS);
        // A filter that is not as long as it should be is less steep, and
        // starts lower to be down in time.
        let missing = HALF_SLOPE * (TAPS as f64 / taps as f64 - 1.0 / speed).max(0.0);
        let corner = 1.0 / speed - missing;
        let half = taps as f64 / 2.0;
        let mut weights = Vec::with_capacity((PHASES + 1) * taps);
        for phase in 0..=PHASES {
            let between = phase as f64 / PHASES as f64;
            let row: Vec<f64> = (0..taps)
                .map(|k| {
                    let d = k as f64 - (half - 1.0) - between;
                    let window =
                        bessel_i0(KAISER_BETA * (1.0 - (d / half).powi(2)).max(0.0).sqrt());
                    let angle = PI * corner * d;
                    if d == 0.0 {
                        window
                    } else if corner == 1.0 && d.fract() == 0.0 {
                        0.0
                    } else {
                        window * angle.sin() / angle
                    }
                })
                .collect();
            let sum: f64 = row.iter().sum();
            weights.extend(row.iter().map(|w| (w / sum) as f32));
        }
        Self {
            taps,
            weights: weights.into(),
        }
    }

    /// Frames needed before (including the one at the position) and after it.
    #[nonblocking]
    pub fn reach(&self) -> usize {
        self.taps / 2
    }

    /// The value `frac` (of 2^32) after frame `at`.
    #[inline]
    #[nonblocking]
    pub fn between(&self, audio: &[f32], at: usize, frac: u32) -> f32 {
        const STEP: u32 = u32::MAX / PHASES as u32 + 1;
        let phase = (frac / STEP) as usize;
        let part = (frac % STEP) as f32 / STEP as f32;
        let rows = &self.weights[phase * self.taps..(phase + 2) * self.taps];
        let (low, high) = rows.split_at(self.taps);
        let first = at + 1 - self.taps / 2;
        let audio = &audio[first..first + self.taps];
        let mut sums = [0.0_f32; 8];
        for ((x, a), b) in audio
            .chunks_exact(8)
            .zip(low.chunks_exact(8))
            .zip(high.chunks_exact(8))
        {
            for i in 0..8 {
                sums[i] += x[i] * (a[i] + part * (b[i] - a[i]));
            }
        }
        sums.iter().sum()
    }
}

impl Filters {
    /// Made once, for all samplers: they take 5 MB.
    pub fn shared() -> Arc<Self> {
        static FILTERS_ONCE: OnceLock<Arc<Filters>> = OnceLock::new();
        Arc::clone(FILTERS_ONCE.get_or_init(|| {
            let speed = |i| (i as f64 / PER_OCTAVE as f64).exp2();
            Arc::new(Self((0..FILTERS).map(|i| Filter::new(speed(i))).collect()))
        }))
    }

    /// Which filter a speed, in frames per output frame, needs.
    #[nonblocking]
    pub fn index(&self, speed: f64) -> usize {
        let steps = PER_OCTAVE as f64 * speed.max(1.0).log2();
        // A rounding error is not worth a filter that takes more off.
        let i = (steps - 1.0e-6).ceil().max(0.0) as usize;
        i.min(self.0.len() - 1)
    }

    #[nonblocking]
    pub fn get(&self, index: usize) -> &Filter {
        &self.0[index]
    }
}
