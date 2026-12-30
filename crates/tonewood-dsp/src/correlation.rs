//! The phase correlation meter (Spec Section 8): how alike the two sides are,
//! from +1 (the same) through 0 (unrelated, or a quarter wave apart) to -1
//! (one the other upside down, which vanishes in mono).
//!
//! It is the mean of L times R over the root of the mean squares, with those
//! means fading with a time constant of 300 ms. While either side is silent
//! (below -120 dBFS) there is nothing to compare, and it reads 0.

use rtsan_standalone::nonblocking;

use crate::SampleRate;

const WINDOW_SECS: f64 = 0.3;
/// Mean square under which a side is silent.
const SILENT: f64 = 1.0e-12;
/// Samples beyond this count as this, so that one cannot hold the meter.
const MOST: f64 = 1000.0;

/// `sums` are of L², R² and LR, over `frames` frames' worth of weight.
#[inline]
#[nonblocking]
fn correlation([ll, rr, lr]: [f64; 3], frames: f64) -> f64 {
    let floor = SILENT * frames;
    if ll > floor && rr > floor {
        (lr / (ll.sqrt() * rr.sqrt())).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Measures stereo audio as it goes by. It allocates nothing, all of it may be
/// called on the audio thread, and the result does not depend on the block
/// size. A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct CorrelationMeter {
    keep: f64,
    /// Frames until the window has been heard once.
    window: u64,
    frames: u64,
    means: [f64; 3],
    whole: [f64; 3],
    lowest: f64,
}

impl CorrelationMeter {
    pub fn new(rate: SampleRate) -> Self {
        let window = WINDOW_SECS * rate.as_f64();
        Self {
            keep: (-1.0 / window).exp(),
            window: window as u64,
            frames: 0,
            means: [0.0; 3],
            whole: [0.0; 3],
            lowest: f64::INFINITY,
        }
    }

    /// Measures the next frames: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            let [l, r] = [l, r].map(|x| {
                if x.is_finite() {
                    f64::from(x).clamp(-MOST, MOST)
                } else {
                    0.0
                }
            });
            let now = [l * l, r * r, l * r];
            for ((mean, whole), now) in self.means.iter_mut().zip(&mut self.whole).zip(now) {
                *mean = now + (*mean - now) * self.keep;
                if mean.abs() < 1.0e-30 {
                    *mean = 0.0;
                }
                *whole += now;
            }
            self.frames += 1;
            let [ll, rr, _] = self.means;
            if self.frames >= self.window && ll > SILENT && rr > SILENT {
                self.lowest = self.lowest.min(correlation(self.means, 1.0));
            }
        }
    }

    /// Over the last moments.
    #[nonblocking]
    pub fn value(&self) -> f64 {
        correlation(self.means, 1.0)
    }

    /// Over everything since the start, all of it counting alike.
    #[nonblocking]
    pub fn overall(&self) -> f64 {
        correlation(self.whole, self.frames as f64)
    }

    /// The lowest [`Self::value`] so far, after the first 300 ms. 0 if there
    /// has been none.
    #[nonblocking]
    pub fn lowest(&self) -> f64 {
        if self.lowest.is_finite() {
            self.lowest
        } else {
            0.0
        }
    }

    /// Starts afresh.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.frames = 0;
        self.means = [0.0; 3];
        self.whole = [0.0; 3];
        self.lowest = f64::INFINITY;
    }
}
