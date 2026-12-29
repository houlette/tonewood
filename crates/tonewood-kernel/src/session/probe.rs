//! Test signals: the channel identification tone, the latency ping and the
//! search for it in what came back.

use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;

use crate::monitor::MAX_PROBE_LEVEL;

/// Length of the ping (a maximum length sequence).
pub const PING_LEN: usize = 255;
/// Fade in and out of the identification tone.
const FADE_SECS: f64 = 0.05;
/// Smallest normalized correlation accepted as the ping.
const MIN_CORRELATION: f64 = 0.5;
/// Segments quieter than this RMS (-100 dBFS) are not searched.
const SILENCE_RMS: f64 = 1e-5;

/// The ping at `amplitude`: an 8-bit maximum length sequence, whose sharp
/// autocorrelation gives a single clear peak even in noise.
pub fn ping_signal(amplitude: f32) -> [f32; PING_LEN] {
    let amplitude = amplitude.clamp(0.0, MAX_PROBE_LEVEL);
    let mut state = 1_u8;
    let mut out = [0.0; PING_LEN];
    for s in &mut out {
        *s = if state & 1 == 1 {
            amplitude
        } else {
            -amplitude
        };
        // x^8 + x^6 + x^5 + x^4 + 1.
        let bit = state & 1;
        state >>= 1;
        if bit == 1 {
            state ^= 0xb8;
        }
    }
    out
}

/// Where the ping was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    /// Samples from the start of the capture to the start of the ping.
    pub lag: usize,
    /// Normalized correlation, `0..=1`.
    pub correlation: f64,
    pub inverted: bool,
    /// RMS of the received ping.
    pub level_dbfs: f64,
}

/// Finds [`ping_signal`] in `capture`, at any level and either polarity.
pub fn detect_ping(capture: &[f32]) -> Option<Detection> {
    let ping = ping_signal(MAX_PROBE_LEVEL);
    let signs: Vec<f64> = ping.iter().map(|&s| f64::from(s.signum())).collect();
    let n = PING_LEN as f64;
    let mut best: Option<Detection> = None;
    for (lag, segment) in capture.windows(PING_LEN).enumerate() {
        let (mut dot, mut sum, mut energy) = (0.0, 0.0, 0.0);
        for (&x, &p) in segment.iter().zip(&signs) {
            let x = f64::from(x);
            dot += x * p;
            sum += x;
            energy += x * x;
        }
        // Remove the segment's mean, so a DC offset doesn't count.
        let power = energy - sum * sum / n;
        let mean_sign = signs.iter().sum::<f64>() / n;
        let dot = dot - sum * mean_sign;
        let sign_power = n - n * mean_sign * mean_sign;
        let rms = (power / n).max(0.0).sqrt();
        if rms.is_nan() || rms < SILENCE_RMS {
            continue;
        }
        let correlation = dot / (power * sign_power).sqrt();
        if correlation.abs() >= MIN_CORRELATION
            && best.map_or(true, |b| correlation.abs() > b.correlation)
        {
            best = Some(Detection {
                lag,
                correlation: correlation.abs(),
                inverted: correlation < 0.0,
                level_dbfs: 20.0 * rms.log10(),
            });
        }
    }
    best
}

/// A sine with linear fades, then silence.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tone {
    phase: f64,
    step: f64,
    amplitude: f32,
    elapsed: u64,
    length: u64,
    fade: u64,
}

impl Tone {
    #[nonblocking]
    pub(super) fn new(rate: SampleRate, hz: f64, amplitude: f32, length: u64) -> Self {
        let sr = rate.as_f64();
        Self {
            phase: 0.0,
            step: std::f64::consts::TAU * hz / sr,
            amplitude: amplitude.clamp(0.0, MAX_PROBE_LEVEL),
            elapsed: 0,
            length,
            fade: ((FADE_SECS * sr) as u64).max(1),
        }
    }

    /// Ends the tone with a fade out from where it is.
    #[nonblocking]
    pub(super) fn stop(&mut self) {
        self.length = self.length.min(self.elapsed.saturating_add(self.fade));
    }

    #[nonblocking]
    pub(super) fn finished(&self) -> bool {
        self.elapsed >= self.length
    }

    #[inline]
    #[nonblocking]
    pub(super) fn next_sample(&mut self) -> f32 {
        if self.finished() {
            return 0.0;
        }
        let edge = (self.elapsed + 1).min(self.length - self.elapsed);
        let gain = (edge as f64 / self.fade as f64).min(1.0);
        let out = (self.phase.sin() * gain) as f32 * self.amplitude;
        self.phase += self.step;
        if self.phase >= std::f64::consts::TAU {
            self.phase -= std::f64::consts::TAU;
        }
        self.elapsed += 1;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_fades_in_and_out_and_stays_quiet() {
        let mut tone = Tone::new(SampleRate::Hz48000, 440.0, 1.0, 48_000);
        let out: Vec<f32> = (0..50_000).map(|_| tone.next_sample()).collect();
        assert!(out.iter().all(|s| s.abs() <= MAX_PROBE_LEVEL));
        assert!(out[..100].iter().all(|s| s.abs() < 0.01));
        assert!(out[47_900..48_000].iter().all(|s| s.abs() < 0.01));
        assert!(out[48_000..].iter().all(|&s| s == 0.0));
        assert!(out[10_000..11_000].iter().any(|s| s.abs() > 0.09));

        let mut tone = Tone::new(SampleRate::Hz48000, 440.0, 0.01, u64::MAX);
        for _ in 0..10_000 {
            tone.next_sample();
        }
        tone.stop();
        for _ in 0..2_400 {
            tone.next_sample();
        }
        assert!(tone.finished());
    }
}
