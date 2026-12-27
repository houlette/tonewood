//! Denormal-safe one-pole parameter smoother for zipper-free audio updates.

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;

/// Exponential one-pole parameter smoother.
///
/// Initialized directly to `initial_value` so settled parameters emit zero
/// startup transient on frame 0.
#[derive(Debug, Clone, Copy)]
pub struct OnePoleSmoother {
    current: f64,
    coeff: f64,
}

impl OnePoleSmoother {
    const SNAP_EPSILON: f64 = 1.0e-7;

    /// Constructs a smoother settled at `initial_value` with time constant
    /// `time_ms` (milliseconds to reach ~63.2% of a step change).
    pub fn new(initial_value: f32, time_ms: f32, sample_rate: SampleRate) -> Self {
        let coeff = if time_ms <= 0.0 {
            0.0
        } else {
            let tau_samples = (time_ms as f64 * 0.001_f64) * sample_rate.as_f64();
            (-1.0_f64 / tau_samples).exp()
        };
        Self {
            current: initial_value as f64,
            coeff,
        }
    }

    /// Recomputes smoothing coefficient for a new sample rate or time constant
    /// without disturbing the current value.
    #[inline]
    #[nonblocking]
    pub fn set_time_ms(&mut self, time_ms: f32, sample_rate: SampleRate) {
        self.coeff = if time_ms <= 0.0 {
            0.0
        } else {
            let tau_samples = (time_ms as f64 * 0.001_f64) * sample_rate.as_f64();
            (-1.0_f64 / tau_samples).exp()
        };
    }

    /// Immediately snaps the internal state to `value` without ramping.
    #[inline]
    #[nonblocking]
    pub fn set_target_immediate(&mut self, value: f32) {
        self.current = value as f64;
    }

    /// Returns the currently held smoothed value.
    #[inline]
    #[nonblocking]
    pub fn current(&self) -> f32 {
        self.current as f32
    }

    /// Advances the smoother one sample toward `target` and snaps to `target`
    /// once within `SNAP_EPSILON` to eliminate denormal residuals.
    #[inline]
    #[nonblocking]
    pub fn next_value(&mut self, target: f32) -> f32 {
        let target_f64 = target as f64;
        let diff = target_f64 - self.current;
        if diff.abs() < Self::SNAP_EPSILON {
            self.current = target_f64;
        } else {
            self.current = target_f64 - self.coeff * diff;
        }
        self.current as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoother_starts_settled_with_zero_transient() {
        let mut s = OnePoleSmoother::new(1.0, 5.0, SampleRate::Hz48000);
        assert_eq!(s.next_value(1.0), 1.0);
        assert_eq!(s.next_value(1.0), 1.0);
    }

    #[test]
    fn smoother_ramps_monotonically_and_snaps() {
        let mut s = OnePoleSmoother::new(0.0, 2.0, SampleRate::Hz48000);
        let mut prev = 0.0;
        for _ in 0..4096 {
            let v = s.next_value(1.0);
            assert!(v >= prev && v <= 1.0);
            prev = v;
        }
        assert_eq!(s.current(), 1.0);
    }

    #[test]
    fn smoother_immediate_snap() {
        let mut s = OnePoleSmoother::new(0.25, 10.0, SampleRate::Hz48000);
        s.set_target_immediate(0.75);
        assert_eq!(s.next_value(0.75), 0.75);
    }
}
