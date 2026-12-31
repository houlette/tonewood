//! Converts finished audio to the sample rate of the file it goes to. Not for
//! the audio thread: it allocates, and takes its time.
//!
//! A linear-phase, Kaiser-windowed sinc, worked out in phases for the two
//! rates. Flat up to 90.7% of half the lower rate (20 kHz at 44.1), and from
//! half the lower rate on everything is down by about 140 dB, so nothing folds
//! back. Its delay is taken out: frame `n` of the output is the input at time
//! `n / to`. It rings equally before and after a sharp edge, by up to a few
//! milliseconds.
//!
//! Unlike `resample`, which makes short responses start as early as they can,
//! this keeps the wave's shape.

use std::collections::VecDeque;
use std::f64::consts::PI;

use crate::sample_rate::SampleRate;
use crate::true_peak::bessel_i0;

/// Where the passband ends, of half the lower rate.
pub const PASSBAND: f64 = 20_000.0 / 22_050.0;
/// What the window is designed to reject, in dB.
const DESIGN_DB: f64 = 150.0;

pub(crate) fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// The filter from `from` to `to` Hz at `up` times the rate `from`, with its
/// middle in the middle.
pub(crate) fn sinc_filter(from: u64, to: u64, up: u64) -> Vec<f64> {
    let fast = (from * up) as f64;
    let nyquist = from.min(to) as f64 / 2.0;
    // Cycles per frame of the fast rate: the slope and its middle.
    let width = (1.0 - PASSBAND) * nyquist / fast;
    let corner = (1.0 + PASSBAND) / 2.0 * nyquist / fast;
    let beta = 0.1102 * (DESIGN_DB - 8.7);
    let half = ((DESIGN_DB - 7.95) / (2.285 * 2.0 * PI * width) / 2.0).ceil() as usize;
    let height = 1.0 / bessel_i0(beta);
    (0..=2 * half)
        .map(|i| {
            let d = i as f64 - half as f64;
            let inside = (1.0 - (d / half as f64).powi(2)).max(0.0);
            let window = bessel_i0(beta * inside.sqrt()) * height;
            let angle = 2.0 * PI * corner * d;
            let sinc = if d == 0.0 { 1.0 } else { angle.sin() / angle };
            up as f64 * 2.0 * corner * sinc * window
        })
        .collect()
}

/// Converts several channels in step, fed in blocks of any size.
#[derive(Debug)]
pub struct ExportResampler {
    up: u64,
    down: u64,
    /// The filter at `up` times the input rate; empty when the rates are equal.
    filter: Vec<f64>,
    middle: u64,
    /// The input still needed, from frame `dropped` on.
    history: Vec<VecDeque<f32>>,
    dropped: u64,
    received: u64,
    made: u64,
}

impl ExportResampler {
    pub fn new(from: SampleRate, to: SampleRate, channels: usize) -> Self {
        let (from, to) = (u64::from(from.as_hz()), u64::from(to.as_hz()));
        let shared = gcd(from, to);
        let (up, down) = (to / shared, from / shared);
        let filter = if from == to {
            Vec::new()
        } else {
            sinc_filter(from, to, up)
        };
        Self {
            up,
            down,
            middle: filter.len().saturating_sub(1) as u64 / 2,
            filter,
            history: vec![VecDeque::new(); channels],
            dropped: 0,
            received: 0,
            made: 0,
        }
    }

    /// The frames that come out for `frames` that go in.
    pub fn frames_out(&self, frames: u64) -> u64 {
        (frames * self.up).div_ceil(self.down)
    }

    /// Takes in `input`, one equally long slice per channel, and appends what
    /// can be worked out so far to `out`, one vector per channel.
    ///
    /// # Panics
    /// If there is not one slice and one vector for each channel.
    pub fn push(&mut self, input: &[&[f32]], out: &mut [Vec<f32>]) {
        assert_eq!(input.len(), self.history.len());
        assert_eq!(out.len(), self.history.len());
        let frames = input.first().map_or(0, |c| c.len());
        if self.filter.is_empty() {
            for (out, input) in out.iter_mut().zip(input) {
                out.extend_from_slice(input);
            }
            return;
        }
        for (history, input) in self.history.iter_mut().zip(input) {
            let clean = |&x: &f32| if x.is_finite() { x } else { 0.0 };
            history.extend(input.iter().map(clean));
        }
        self.received += frames as u64;
        // Only what has all of its input.
        while (self.made * self.down + self.middle) / self.up < self.received {
            self.make(out);
        }
    }

    /// Appends the frames that are left, with silence after the input.
    pub fn finish(&mut self, out: &mut [Vec<f32>]) {
        if self.filter.is_empty() {
            return;
        }
        while self.made < self.frames_out(self.received) {
            self.make(out);
        }
    }

    fn make(&mut self, out: &mut [Vec<f32>]) {
        let at = self.made * self.down;
        // The input frames whose filter reaches `at`.
        let first = at.saturating_sub(self.middle).div_ceil(self.up);
        let past = ((at + self.middle) / self.up + 1).min(self.received);
        // Nothing before the first one is needed again.
        let unused = (first.min(self.received) - self.dropped) as usize;
        if unused >= 4096 {
            for history in &mut self.history {
                history.drain(..unused);
            }
            self.dropped += unused as u64;
        }
        for (history, out) in self.history.iter_mut().zip(out.iter_mut()) {
            let samples = history.make_contiguous();
            let mut sum = 0.0;
            if first < past {
                let taps = (at + self.middle - first * self.up) as usize;
                let samples = &samples[(first - self.dropped) as usize..];
                let samples = &samples[..(past - first) as usize];
                let weights = (0..=taps).rev().step_by(self.up as usize);
                for (&x, i) in samples.iter().zip(weights) {
                    sum += f64::from(x) * self.filter[i];
                }
            }
            out.push(sum as f32);
        }
        self.made += 1;
    }
}
