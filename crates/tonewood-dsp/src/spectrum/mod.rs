//! The spectrum behind the EQ's curves (Spec Section 6.2): what a stereo
//! signal holds at each frequency, and where one part hides another.
//!
//! A [`SpectrumAnalyzer`] takes one signal; before and after an EQ takes two.
//! Its FFT is too much work for the audio thread at once, so live audio goes
//! through the tap in `tonewood-kernel` to whichever thread draws.
//!
//! * **Points:** 241 of them, evenly spaced to the ear from 20 Hz to 20 kHz.
//!   Each holds the power in the sixth of an octave around it, so pink noise
//!   is level and a tone reads the same wherever it is.
//! * **Level:** a full-scale sine on both sides reads 0 dB, on one side -3 dB.
//! * **Resolution:** the window is 171 or 186 ms long and cannot tell
//!   frequencies closer than about 23 Hz apart. Below some 200 Hz that is
//!   wider than a sixth of an octave: tones still read right there, but noise
//!   reads higher, by 7 dB at 40 Hz.

pub(crate) mod fft;

use std::f64::consts::TAU;

use rtsan_standalone::nonblocking;

use self::fft::{Complex, Fft};
use crate::sample_rate::SampleRate;

/// Points in a [`Spectrum`].
pub const SPECTRUM_POINTS: usize = 241;
/// The first and the last point's frequency.
pub const SPECTRUM_HZ: [f64; 2] = [20.0, 20_000.0];

/// Each point covers this many octaves to either side.
const HALF_WIDTH_OCTAVES: f64 = 1.0 / 12.0;
/// A tone spreads over this many bins to either side of it.
const LOBE: f64 = 2.0;
/// A steady offset of the signal is in the bins below this.
const ABOVE_OFFSET: f64 = 1.5;
/// Analyses per window length.
const OVERLAP: usize = 8;
/// Powers below this (-200 dB) are silence.
const SILENCE: f64 = 1e-20;

/// How much louder something must be than another sound at the same frequency
/// to hide it.
const HIDES_FROM_DB: f64 = 6.0;
/// How fast that wears off below and above its frequency, in dB per critical
/// band (Schroeder's slopes).
const HIDES_BELOW: f64 = 25.0;
const HIDES_ABOVE: f64 = 10.0;
/// Nobody misses anything quieter than this.
const INAUDIBLE_DB: f64 = -80.0;

/// The frequency of a point; points past the last carry on above it.
pub fn spectrum_hz(point: usize) -> f64 {
    let [low, high] = SPECTRUM_HZ;
    low * (high / low).powf(point as f64 / (SPECTRUM_POINTS - 1) as f64)
}

/// The number of critical bands below a frequency (Zwicker and Terhardt).
fn critical_bands(hz: f64) -> f64 {
    13.0 * (0.000_76 * hz).atan() + 3.5 * (hz / 7500.0).powi(2).atan()
}

fn to_db(power: f64) -> f64 {
    if power > SILENCE {
        10.0 * power.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn from_db(db: f64) -> f64 {
    10.0_f64.powf(db / 10.0)
}

/// The power at each point.
#[derive(Clone, Debug, PartialEq)]
pub struct Spectrum {
    power: [f64; SPECTRUM_POINTS],
}

impl Default for Spectrum {
    fn default() -> Self {
        Self::SILENT
    }
}

impl Spectrum {
    pub const SILENT: Self = Self {
        power: [0.0; SPECTRUM_POINTS],
    };

    /// The level at a point in dB; `-inf` for silence and past the last point.
    pub fn db(&self, point: usize) -> f64 {
        self.power
            .get(point)
            .map_or(f64::NEG_INFINITY, |&p| to_db(p))
    }

    /// Adds another part's sound, as if the two were unrelated.
    pub fn add(&mut self, other: &Self) {
        for (sum, p) in self.power.iter_mut().zip(other.power) {
            *sum += p;
        }
    }

    /// By how many dB each point of this spectrum lies below what can still
    /// be heard next to `other`: 0 where it is clear, more the deeper it is
    /// buried. To test against several parts, [`add`](Self::add) them first.
    ///
    /// A sound hides what is 6 dB quieter at its own frequency, and less and
    /// less around it, further up than down. This is a simple model of
    /// hearing: it knows nothing of how loud the monitors are, of tones
    /// against noise, or of where the parts sit in the stereo image.
    /// What this part hides by itself, or is below -80 dB, does not count.
    pub fn hidden_by(&self, other: &Self) -> [f64; SPECTRUM_POINTS] {
        let theirs = other.hides();
        let own = self.hides();
        std::array::from_fn(|i| {
            let level = self.db(i);
            if level < INAUDIBLE_DB || self.power[i] < own[i] {
                return 0.0;
            }
            (to_db(theirs[i]) - level).max(0.0)
        })
    }

    /// The power below which this spectrum hides others.
    fn hides(&self) -> [f64; SPECTRUM_POINTS] {
        let bands: [f64; SPECTRUM_POINTS] = std::array::from_fn(|i| critical_bands(spectrum_hz(i)));
        let mut hides = self.power.map(|p| p * from_db(-HIDES_FROM_DB));
        for i in 1..SPECTRUM_POINTS {
            let fall = from_db(-HIDES_ABOVE * (bands[i] - bands[i - 1]));
            hides[i] = hides[i].max(hides[i - 1] * fall);
        }
        for i in (1..SPECTRUM_POINTS).rev() {
            let fall = from_db(-HIDES_BELOW * (bands[i] - bands[i - 1]));
            hides[i - 1] = hides[i - 1].max(hides[i] * fall);
        }
        hides
    }
}

/// What a [`SpectrumAnalyzer`] shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Averaging {
    /// The last moments, older ones counting less with this time constant.
    /// Rises show at once; a sound that stops falls by 4.3 dB each time.
    Recent { ms: f64 },
    /// Everything since the start or the last reset, counting alike.
    Everything,
}

impl Default for Averaging {
    /// Falls by 29 dB a second.
    fn default() -> Self {
        Self::Recent { ms: 150.0 }
    }
}

/// Follows the spectrum of a stereo signal, about 45 times a second.
///
/// Only `new` allocates. The result depends on the frames taken in, never on
/// how they were split into blocks.
pub struct SpectrumAnalyzer {
    fft: Fft,
    window: Box<[f64]>,
    /// The last window length of frames, the oldest at `next`.
    history: Box<[[f32; 2]]>,
    next: usize,
    /// Frames to go until the next analysis.
    wait: usize,
    work: Box<[Complex]>,
    /// `below[k]` is the power in all bins before `k`.
    below: Box<[f64]>,
    /// The range of bins of each point.
    spans: Box<[[f64; 2]]>,
    averaging: Averaging,
    /// Analyses since the start.
    count: u64,
    hop_ms: f64,
    spectrum: Spectrum,
}

impl SpectrumAnalyzer {
    pub fn new(rate: SampleRate) -> Self {
        let size = Self::window_frames(rate);
        // Hann, scaled so that a full-scale sine has a power of 1.
        let mut window: Box<[f64]> = (0..size)
            .map(|i| 0.5 - 0.5 * (TAU * i as f64 / size as f64).cos())
            .collect();
        let energy: f64 = window.iter().map(|w| w * w).sum();
        let scale = (4.0 / (size as f64 * energy)).sqrt();
        window.iter_mut().for_each(|w| *w *= scale);

        let bin = rate.as_f64() / size as f64;
        let spans = (0..SPECTRUM_POINTS)
            .map(|i| {
                let center = spectrum_hz(i) / bin;
                let ratio = HALF_WIDTH_OCTAVES.exp2();
                [
                    (center / ratio).min(center - LOBE).max(ABOVE_OFFSET),
                    (center * ratio).max(center + LOBE),
                ]
            })
            .collect();
        Self {
            fft: Fft::new(size),
            window,
            history: vec![[0.0; 2]; size].into(),
            next: 0,
            wait: size,
            work: vec![[0.0; 2]; size].into(),
            below: vec![0.0; size / 2 + 1].into(),
            spans,
            averaging: Averaging::default(),
            count: 0,
            hop_ms: 1000.0 * (size / OVERLAP) as f64 / rate.as_f64(),
            spectrum: Spectrum::SILENT,
        }
    }

    /// Frames looked at together. The spectrum is silent until it has them.
    pub const fn window_frames(rate: SampleRate) -> usize {
        match rate {
            SampleRate::Hz44100 | SampleRate::Hz48000 => 8192,
            SampleRate::Hz88200 | SampleRate::Hz96000 => 16_384,
        }
    }

    /// Applies from the next analysis on.
    #[nonblocking]
    pub fn set_averaging(&mut self, averaging: Averaging) {
        self.averaging = averaging;
    }

    #[nonblocking]
    pub fn spectrum(&self) -> &Spectrum {
        &self.spectrum
    }

    /// Takes in audio; returns whether the spectrum changed. Samples that are
    /// not numbers count as silence.
    #[nonblocking]
    pub fn process(&mut self, left: &[f32], right: &[f32]) -> bool {
        let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
        let mut changed = false;
        for (&l, &r) in left.iter().zip(right) {
            self.history[self.next] = [clean(l), clean(r)];
            self.next = (self.next + 1) % self.history.len();
            self.wait -= 1;
            if self.wait == 0 {
                self.wait = self.history.len() / OVERLAP;
                self.analyze();
                changed = true;
            }
        }
        changed
    }

    /// Forgets all audio.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.wait = self.history.len();
        self.count = 0;
        self.spectrum = Spectrum::SILENT;
    }

    #[nonblocking]
    fn analyze(&mut self) {
        let (newer, older) = self.history.split_at(self.next);
        let frames = older.iter().chain(newer);
        for ((z, [l, r]), w) in self.work.iter_mut().zip(frames).zip(&self.window) {
            // Both sides in one transform.
            *z = [f64::from(*l) * w, f64::from(*r) * w];
        }
        self.fft.forward(&mut self.work);

        let size = self.work.len();
        let power = |z: Complex| z[0] * z[0] + z[1] * z[1];
        let mut sum = 0.0;
        for (k, below) in self.below.iter_mut().enumerate() {
            *below = sum;
            // The mean of the sides: |L|^2 + |R|^2 is half of this sum.
            sum += (power(self.work[k]) + power(self.work[(size - k) % size])) / 4.0;
        }

        self.count += 1;
        let share = match self.averaging {
            Averaging::Recent { ms } if ms > 0.0 => 1.0 - (-self.hop_ms / ms).exp(),
            Averaging::Recent { .. } => 1.0,
            Averaging::Everything => 1.0 / self.count as f64,
        };
        // Bin k covers k - 0.5 to k + 0.5.
        let below = |at: f64| {
            let at = (at + 0.5).min((self.below.len() - 1) as f64);
            let k = (at as usize).min(self.below.len() - 2);
            self.below[k] + (at - k as f64) * (self.below[k + 1] - self.below[k])
        };
        for (p, [from, to]) in self.spectrum.power.iter_mut().zip(self.spans.iter()) {
            *p += share * (below(*to) - below(*from) - *p);
            if *p < SILENCE {
                *p = 0.0;
            }
        }
    }
}
