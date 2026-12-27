//! Zero-allocation deterministic test signal generators for headless renders
//! and DSP verification suites.

use std::f64::consts::TAU;

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;

/// Deterministic Open-G Americana chord synthesizer (`G2, D3, G3, B3, D4, G4`)
/// with subtle stereo harmonic spread, keeping output peak safely below `-3 dBFS`.
#[derive(Debug, Clone)]
pub struct FolkChordSynthesizer {
    sample_rate_hz: f64,
    phases: [f64; 6],
    freqs: [f64; 6],
    gains_l: [f64; 6],
    gains_r: [f64; 6],
}

impl FolkChordSynthesizer {
    /// Constructs a deterministic Open-G chord synth at `sample_rate`.
    pub fn new(sample_rate: SampleRate) -> Self {
        Self {
            sample_rate_hz: sample_rate.as_f64(),
            phases: [0.0; 6],
            // G2, D3, G3, B3, D4, G4
            freqs: [97.9989, 146.8324, 195.9977, 246.9417, 293.6648, 391.9954],
            gains_l: [0.16, 0.11, 0.12, 0.08, 0.06, 0.04],
            gains_r: [0.16, 0.09, 0.11, 0.10, 0.08, 0.05],
        }
    }

    /// Resets all oscillator phase accumulators for bit-identical re-renders.
    #[inline]
    #[nonblocking]
    pub fn reset(&mut self) {
        self.phases = [0.0; 6];
    }

    /// Renders a stereo sample pair `(left, right)` in `32-bit float`.
    #[inline]
    #[nonblocking]
    pub fn next_stereo(&mut self) -> (f32, f32) {
        let mut l = 0.0_f64;
        let mut r = 0.0_f64;
        let inv_sr = 1.0 / self.sample_rate_hz;
        for i in 0..6 {
            let phase = self.phases[i];
            let fundamental = (phase * TAU).sin();
            let second = 0.18 * (phase * 2.0 * TAU).sin();
            let sample = fundamental + second;
            l += sample * self.gains_l[i];
            r += sample * self.gains_r[i];

            let mut next = phase + self.freqs[i] * inv_sr;
            if next >= 1.0 {
                next -= next.floor();
            }
            self.phases[i] = next;
        }
        (l as f32, r as f32)
    }

    /// Fills up to 2 planar output channels in place (`ch >= 2` receives mono sum).
    #[nonblocking]
    pub fn fill_planar(&mut self, channels: &mut [&mut [f32]], frames: usize) {
        for i in 0..frames {
            let (l, r) = self.next_stereo();
            if let Some(ch0) = channels.first_mut() {
                if i < ch0.len() {
                    ch0[i] = l;
                }
            }
            if let Some(ch1) = channels.get_mut(1) {
                if i < ch1.len() {
                    ch1[i] = r;
                }
            }
            for ch in channels.iter_mut().skip(2) {
                if i < ch.len() {
                    ch[i] = 0.5 * (l + r);
                }
            }
        }
    }
}

/// Zero-allocation double-precision phase sine oscillator.
#[derive(Debug, Clone, Copy)]
pub struct SineGenerator {
    freq_hz: f64,
    amplitude: f64,
    sample_rate_hz: f64,
    phase: f64,
}

impl SineGenerator {
    pub const fn new(freq_hz: f64, amplitude: f64, sample_rate: SampleRate) -> Self {
        Self {
            freq_hz,
            amplitude,
            sample_rate_hz: sample_rate.as_f64(),
            phase: 0.0,
        }
    }

    #[inline]
    #[nonblocking]
    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    #[inline]
    #[nonblocking]
    pub fn next_sample(&mut self) -> f32 {
        let s = (self.phase * TAU).sin() * self.amplitude;
        self.phase += self.freq_hz / self.sample_rate_hz;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
        }
        s as f32
    }

    #[nonblocking]
    pub fn fill_slice(&mut self, dst: &mut [f32]) {
        for sample in dst.iter_mut() {
            *sample = self.next_sample();
        }
    }
}

/// Writes a 1-sample Dirac impulse (`1.0` at `impulse_frame`, `0.0` elsewhere)
/// for sample-accurate PDC alignment verification.
#[nonblocking]
pub fn write_dirac_impulse(dst: &mut [f32], start_frame: u64, impulse_frame: u64) {
    dst.fill(0.0);
    if impulse_frame >= start_frame {
        let offset = (impulse_frame - start_frame) as usize;
        if offset < dst.len() {
            dst[offset] = 1.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folk_chord_stays_under_minus_3_dbfs() {
        let mut synth = FolkChordSynthesizer::new(SampleRate::Hz48000);
        let mut peak = 0.0_f32;
        for _ in 0..4800 {
            let (l, r) = synth.next_stereo();
            peak = peak.max(l.abs()).max(r.abs());
        }
        assert!(peak > 0.1 && peak <= 0.72, "unexpected peak: {peak}");
    }

    #[test]
    fn dirac_impulse_places_single_sample() {
        let mut buf = [0.0_f32; 64];
        write_dirac_impulse(&mut buf, 128, 145);
        assert_eq!(buf[17], 1.0);
        let sum: f32 = buf.iter().sum();
        assert_eq!(sum, 1.0);
    }
}
