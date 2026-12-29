//! What the effects that bend waves share: the way up to a higher rate, where
//! overtones have room, and back down without those that are too high.

use std::f64::consts::PI;

use rtsan_standalone::nonblocking;

use crate::true_peak::bessel_i0;
use crate::SampleRate;

/// Frames that each point between two is made from, and the other way round.
pub(crate) const TAPS: usize = 32;
pub(crate) const MAX_POINTS: usize = 8;
/// Kaiser window: what would come back as wrong notes is down by 80 dB.
const KAISER_BETA: f64 = 8.0;
pub(crate) const LATENCY: usize = TAPS - 1;
/// Louder samples than this, +120 dBFS, are bent as if they were this loud.
pub(crate) const LOUDEST: f32 = 1.0e6;
/// Quieter than this, -400 dBFS, is silence: dying away must not become slow.
const SILENCE: f64 = 1.0e-20;

/// A value for each point after a frame. At 4 points per frame, only the first
/// 4 are used.
pub(crate) type Points = [f32; MAX_POINTS];

/// The weights of the filters up to the high rate and back down.
#[derive(Debug, Clone)]
pub(crate) struct Weights {
    /// Points per frame.
    pub(crate) points: usize,
    /// What each of the frames around a point, oldest first, adds to it. The
    /// first point is a frame itself.
    up: [Points; TAPS],
    /// What the points of each of the frames around one, oldest first, add to
    /// it.
    down: [Points; TAPS],
}

impl Weights {
    pub(crate) fn new(rate: SampleRate) -> Self {
        let points = if rate.as_hz() > 48_000 { 4 } else { 8 };
        let half = TAPS as f64 / 2.0;
        // By the distance in frames.
        let weight = |d: f64| {
            let window = bessel_i0(KAISER_BETA * (1.0 - (d / half).powi(2)).max(0.0).sqrt());
            let sinc = if d == 0.0 {
                1.0
            } else {
                (PI * d).sin() / (PI * d)
            };
            window * sinc
        };
        let mut up = [[0.0; MAX_POINTS]; TAPS];
        let mut down = [[0.0; MAX_POINTS]; TAPS];
        for p in 0..points {
            let after = p as f64 / points as f64;
            let row: [f64; TAPS] = std::array::from_fn(|i| weight(i as f64 - (half - 1.0) - after));
            let sum: f64 = row.iter().sum();
            for i in 0..TAPS {
                up[i][p] = (row[i] / sum) as f32;
                down[i][p] = weight(i as f64 - half + after);
            }
        }
        let sum: f64 = down.as_flattened().iter().sum();
        let down = down.map(|row| row.map(|w| (w / sum) as f32));
        Self { points, up, down }
    }

    /// The `N` points after the middle one of the last `TAPS` frames.
    #[inline]
    #[nonblocking]
    pub(crate) fn up<const N: usize>(&self, frames: &[f32]) -> [f32; N] {
        let mut points = [0.0; N];
        for (x, up) in frames.iter().zip(&self.up) {
            for (point, w) in points.iter_mut().zip(up) {
                *point += x * w;
            }
        }
        points
    }

    /// The frame in the middle of the points of the last `TAPS` frames.
    #[inline]
    #[nonblocking]
    pub(crate) fn down<const N: usize>(&self, frames: &[Points]) -> f32 {
        let mut sums = [0.0_f32; N];
        for (points, down) in frames.iter().zip(&self.down) {
            for ((sum, x), w) in sums.iter_mut().zip(points).zip(down) {
                *sum += x * w;
            }
        }
        sums.iter().sum()
    }
}

/// The hyperbolic tangent to within 1e-10, without calls or branches, so that
/// the compiler can turn it into SIMD. The same on every
/// machine, too.
#[inline]
#[nonblocking]
pub(crate) fn tanh<const N: usize>(v: [f64; N]) -> [f64; N] {
    /// Adding this leaves a whole number in the lowest bits.
    const ROUND: f64 = 6_755_399_441_055_744.0;
    v.map(|v| {
        // By way of e^2v, which is 2^n e^r.
        let x = 2.0 * v.clamp(-20.0, 20.0);
        let n = x * std::f64::consts::LOG2_E + ROUND;
        let r = x - (n - ROUND) * std::f64::consts::LN_2;
        let power = f64::from_bits((n.to_bits() << 52).wrapping_add(1.0_f64.to_bits()));
        let mut series = 1.0;
        for k in [9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0] {
            series = 1.0 + series * r * (1.0 / k);
        }
        1.0 - 2.0 / (power * series + 1.0)
    })
}

/// Leaves out what is too quiet to matter.
#[inline]
#[nonblocking]
pub(crate) fn settled(x: f64) -> f64 {
    if x.abs() < SILENCE {
        0.0
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tanh_is_close_enough() {
        for i in -60_000..=60_000 {
            let v = f64::from(i) * 0.0005;
            let off = (tanh([v; 4])[2] - v.tanh()).abs();
            assert!(off < 1.0e-10, "{v}: {off}");
        }
        for v in [f64::MAX, f64::INFINITY, 1.0e9] {
            assert_eq!(tanh([v, -v, 0.0, -0.0]), [1.0, -1.0, 0.0, 0.0]);
        }
    }
}
