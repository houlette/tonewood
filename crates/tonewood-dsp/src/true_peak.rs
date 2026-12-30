//! The signal between its samples, by windowed-sinc oversampling: what the
//! true-peak meter reads and the true-peak limiter acts on.

use std::f64::consts::PI;

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;

/// How many samples the true-peak meter makes each point from. The limiter reads
/// with as many too, so that the two agree.
pub(crate) const METER_TAPS: usize = 32;
const MAX_PHASES: usize = 7;
/// Kaiser window: pass band to beyond 20 kHz at 44.1 kHz.
const KAISER_BETA: f64 = 5.0;

/// Modified Bessel function of the first kind, order zero.
pub(crate) fn bessel_i0(x: f64) -> f64 {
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

/// Finds how high one side gets between samples: 8 times oversampled, or 4
/// times at 88.2 and 96 kHz. Each point is made from `TAPS` samples, a multiple
/// of 8; more of them see further towards half the sample rate.
pub(crate) struct Interpolator<const TAPS: usize> {
    /// Windowed-sinc weights of each point between two samples, oldest sample
    /// first.
    phases: [[f32; TAPS]; MAX_PHASES],
    used: usize,
    /// The last `TAPS` samples, held twice over so that they are always in one
    /// piece.
    history: [[f32; TAPS]; 2],
    pos: usize,
}

impl<const TAPS: usize> Interpolator<TAPS> {
    pub(crate) fn new(rate: SampleRate) -> Self {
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
            history: [[0.0; TAPS]; 2],
            pos: 0,
        }
    }

    /// Takes in a sample. Returns the largest absolute value strictly between
    /// the samples `TAPS / 2` and `TAPS / 2 - 1` before it.
    #[inline]
    #[nonblocking]
    pub(crate) fn next(&mut self, x: f32) -> f32 {
        self.history[0][self.pos] = x;
        self.history[1][self.pos] = x;
        self.pos = (self.pos + 1) % TAPS;
        let recent = &self.history.as_flattened()[self.pos..self.pos + TAPS];
        let mut peak = 0.0_f32;
        for phase in &self.phases[..self.used] {
            // Eight sums at a time, which the compiler turns into SIMD.
            let mut sums = [0.0_f32; 8];
            for (x, w) in recent.chunks_exact(8).zip(phase.chunks_exact(8)) {
                for ((sum, x), w) in sums.iter_mut().zip(x).zip(w) {
                    *sum += x * w;
                }
            }
            peak = peak.max(sums.iter().sum::<f32>().abs());
        }
        peak
    }

    #[nonblocking]
    pub(crate) fn reset(&mut self) {
        self.history = [[0.0; TAPS]; 2];
    }

    /// Leaves out everything between samples, for tests that need no peaks.
    #[cfg(test)]
    pub(crate) fn at_samples_only(&mut self) {
        self.used = 0;
    }
}
