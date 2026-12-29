//! Zero-latency peak limiter for the headphone mix (hearing protection).
//!
//! Stereo-linked, instant attack, smooth release, ceiling -1 dBFS **sample**
//! peak. It is unrelated to the true-peak limiter of the mastering chain:
//! it does not look ahead or oversample, so it adds no latency.

use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;

/// -1 dBFS as the largest `f32` not above `10^(-1/20)`.
pub const HEADPHONE_CEILING: f32 = 0.891_250_9;

/// Time constant of the gain recovery.
const RELEASE_SECS: f64 = 0.1;
/// Recovery snaps to exactly unity this close to it (about -0.00001 dB).
const SNAP: f64 = 1e-6;

/// Gain is exactly 1.0 until a peak exceeds the ceiling, and again once the
/// release has finished, so quiet material passes bit-identically.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limiter {
    gain: f64,
    release: f64,
}

impl Limiter {
    pub(super) fn new(sample_rate: SampleRate) -> Self {
        Self {
            gain: 1.0,
            release: (-1.0 / (RELEASE_SECS * sample_rate.as_f64())).exp(),
        }
    }

    /// Limits one stereo frame. Non-finite samples come out as silence.
    #[inline]
    #[nonblocking]
    pub(super) fn next(&mut self, left: f32, right: f32) -> (f32, f32) {
        let left = if left.is_finite() { left } else { 0.0 };
        let right = if right.is_finite() { right } else { 0.0 };
        if self.gain < 1.0 {
            self.gain = 1.0 - (1.0 - self.gain) * self.release;
            if 1.0 - self.gain < SNAP {
                self.gain = 1.0;
            }
        }
        let peak = f64::from(left.abs().max(right.abs()));
        let ceiling = f64::from(HEADPHONE_CEILING);
        if peak * self.gain > ceiling {
            self.gain = ceiling / peak;
        }
        if self.gain >= 1.0 {
            return (left, right);
        }
        // The clamp covers the last-bit rounding of the product.
        let apply = |x: f32| {
            ((f64::from(x) * self.gain) as f32).clamp(-HEADPHONE_CEILING, HEADPHONE_CEILING)
        };
        (apply(left), apply(right))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn ceiling_is_minus_one_dbfs() {
        let exact = 10.0_f64.powf(-1.0 / 20.0);
        assert!(f64::from(HEADPHONE_CEILING) <= exact);
        assert!(exact - f64::from(HEADPHONE_CEILING) < 1e-7);
    }

    #[test]
    fn never_exceeds_the_ceiling_for_any_input() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for rate in SampleRate::ALL {
            let mut limiter = Limiter::new(rate);
            for i in 0..200_000_u32 {
                // Arbitrary bit patterns (NaN, infinity, huge, denormal)
                // interleaved with ordinary and hot audio.
                let mut draw = || {
                    let r = rng(&mut state);
                    match i % 4 {
                        0 => f32::from_bits(r as u32),
                        1 => (r % 2001) as f32 / 1000.0 - 1.0,
                        2 => (r % 2001) as f32 / 100.0 - 10.0,
                        _ => [f32::MAX, f32::MIN, f32::NAN, f32::INFINITY, 1.0][r as usize % 5],
                    }
                };
                let (l, r) = (draw(), draw());
                let (a, b) = limiter.next(l, r);
                assert!(a.abs() <= HEADPHONE_CEILING, "{l} -> {a}");
                assert!(b.abs() <= HEADPHONE_CEILING, "{r} -> {b}");
            }
        }
    }

    #[test]
    fn quiet_material_is_bit_identical_before_and_after_a_peak() {
        let mut limiter = Limiter::new(SampleRate::Hz48000);
        let mut state = 7_u64;
        let mut quiet = |limiter: &mut Limiter| {
            for _ in 0..10_000 {
                let x = (rng(&mut state) % 1_700_000) as f32 / 1_000_000.0 - 0.85;
                let (a, b) = limiter.next(x, -x);
                assert_eq!((a.to_bits(), b.to_bits()), (x.to_bits(), (-x).to_bits()));
            }
        };
        quiet(&mut limiter);
        let _ = limiter.next(4.0, 0.0);
        for _ in 0..96_000 {
            let _ = limiter.next(0.0, 0.0);
        }
        quiet(&mut limiter);
    }

    #[test]
    fn attack_is_instant_release_is_smooth_and_channels_are_linked() {
        let mut limiter = Limiter::new(SampleRate::Hz48000);
        let (l, r) = limiter.next(2.0, 0.5);
        assert_eq!(l, HEADPHONE_CEILING);
        assert!((r - 0.5 * HEADPHONE_CEILING / 2.0).abs() < 1e-6, "{r}");
        let mut previous = limiter.next(0.5, 0.5).0;
        assert!(previous < 0.25);
        for _ in 0..96_000 {
            let now = limiter.next(0.5, 0.5).0;
            assert!(now >= previous && now - previous < 1e-4);
            previous = now;
        }
        assert_eq!(previous, 0.5);
    }
}
