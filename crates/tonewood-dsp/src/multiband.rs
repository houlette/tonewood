//! Multiband dynamics for the master (Spec Section 8): the sound is split into
//! three or four bands, each is compressed on its own, and they are added up.
//!
//! The crossovers are fourth-order Linkwitz-Riley, 24 dB per octave. A band
//! split off early also goes through the all-pass of every later crossover, so
//! that the bands add up to an all-pass: **with nothing turned down and no
//! band gain, the level is flat at every frequency, but the phase is not as it
//! was.** It is minimum-phase filtering with no latency, not linear phase.
//! Switched off, the audio is bit for bit as it was.
//!
//! Each band is a [`Compressor`] of the VCA character, so its curve, timing
//! and linked sides are those of the channel compressor. Settings glide, and
//! all of it is timed by the frames processed, never by the block size.

use rtsan_standalone::nonblocking;

use crate::compressor::{within, LowCut};
use crate::glide::Glide;
use crate::{Character, Compression, Compressor, SampleRate, COMP_KEY_LOW_CUT_HZ};

pub const MAX_MULTIBAND_BANDS: usize = 4;
const CROSSOVERS: usize = MAX_MULTIBAND_BANDS - 1;
/// Crossovers outside these, or closer together than [`APART`], are moved.
pub const MULTIBAND_HZ: [f64; 2] = [30.0, 16_000.0];
const APART: f64 = 1.25;

/// Slower than other glides, as moving a crossover sweeps the phase.
const CROSSOVER_GLIDE_SECS: f64 = 0.02;
const AMOUNT_GLIDE_SECS: f64 = 0.005;
/// Frames handled at a time.
const CHUNK: usize = 64;

/// How one band is compressed. See [`Compression`] for the meanings and
/// ranges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MultibandBand {
    pub threshold_db: f64,
    /// At 1, nothing is turned down.
    pub ratio: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    /// The band's level, after compression.
    pub gain_db: f64,
}

impl Default for MultibandBand {
    /// Neutral.
    fn default() -> Self {
        Self {
            threshold_db: -24.0,
            ratio: 1.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            gain_db: 0.0,
        }
    }
}

impl MultibandBand {
    fn compression(&self) -> Compression {
        Compression {
            on: true,
            character: Character::Vca,
            threshold_db: self.threshold_db,
            ratio: self.ratio,
            attack_ms: self.attack_ms,
            release_ms: self.release_ms,
            makeup_db: self.gain_db,
            key_low_cut_hz: COMP_KEY_LOW_CUT_HZ[0],
        }
    }

    /// The level that a steady one comes out at, for drawing the curve.
    pub fn output_db(&self, input_db: f64) -> f64 {
        self.compression().output_db(input_db)
    }
}

/// What a [`Multiband`] is set to. With three bands, the last crossover and
/// the last band are not used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MultibandSettings {
    pub on: bool,
    /// Where one band ends and the next begins, rising.
    pub crossovers_hz: [f64; CROSSOVERS],
    /// From the lowest.
    pub bands: [MultibandBand; MAX_MULTIBAND_BANDS],
}

impl Default for MultibandSettings {
    fn default() -> Self {
        Self {
            on: true,
            crossovers_hz: [120.0, 1000.0, 6000.0],
            bands: [MultibandBand::default(); MAX_MULTIBAND_BANDS],
        }
    }
}

impl MultibandSettings {
    #[nonblocking]
    fn sane(mut self, count: usize) -> Self {
        let [low, high] = MULTIBAND_HZ;
        let mut from = low;
        for (i, hz) in self.crossovers_hz.iter_mut().take(count - 1).enumerate() {
            // Room for the ones above.
            let mut to = high;
            for _ in i + 2..count {
                to /= APART;
            }
            let otherwise: f64 = [120.0, 1000.0, 6000.0][i];
            *hz = within(*hz, [from, to], otherwise.max(from));
            from = *hz * APART;
        }
        self
    }
}

/// A crossover: a second-order Butterworth, twice over, for each output.
#[derive(Debug, Clone, Copy)]
struct Split {
    first: LowCut,
    low: LowCut,
    high: LowCut,
}

impl Split {
    #[nonblocking]
    fn new(octave: f64, rate: f64) -> Self {
        let filter = LowCut::new(octave, rate);
        Self {
            first: filter,
            low: filter,
            high: filter,
        }
    }

    #[nonblocking]
    fn tune(&mut self, octave: f64, rate: f64) {
        for filter in [&mut self.first, &mut self.low, &mut self.high] {
            filter.tune(octave, rate);
        }
    }

    /// What is below and what is above.
    #[inline]
    #[nonblocking]
    fn next(&mut self, side: usize, x: f64) -> [f64; 2] {
        let [middle, above] = self.first.split(side, x);
        let below = x - middle - above;
        let [middle, rest] = self.low.split(side, below);
        [below - middle - rest, self.high.next(side, above)]
    }
}

/// The multiband compressor. All memory is allocated by [`Self::new`], and
/// everything else may be called on the audio thread.
///
/// A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct Multiband {
    rate: SampleRate,
    count: usize,
    settings: MultibandSettings,
    /// 0 is off and 1 is on.
    amount: Glide,
    /// Base-2 logarithms of the crossovers.
    octaves: [Glide; CROSSOVERS],
    splits: [Split; CROSSOVERS],
    /// The all-pass of crossover `i` for band `j` below it, at `[i][j]`.
    passes: [[LowCut; CROSSOVERS - 1]; CROSSOVERS],
    compressors: [Compressor; MAX_MULTIBAND_BANDS],
    /// The bands of a chunk: band, side, frame.
    bands: Box<[[[f32; CHUNK]; 2]; MAX_MULTIBAND_BANDS]>,
}

impl Multiband {
    /// `bands` is 3 or 4 (others are moved to the nearest) and stays.
    pub fn new(rate: SampleRate, bands: usize, settings: MultibandSettings) -> Self {
        let sr = rate.as_f64();
        let count = bands.clamp(3, MAX_MULTIBAND_BANDS);
        let settings = settings.sane(count);
        let octaves = settings
            .crossovers_hz
            .map(|hz| Glide::new(hz.log2(), CROSSOVER_GLIDE_SECS, sr));
        Self {
            rate,
            count,
            settings,
            amount: Glide::new(f64::from(settings.on), AMOUNT_GLIDE_SECS, sr),
            octaves,
            splits: octaves.map(|o| Split::new(o.value, sr)),
            passes: octaves.map(|o| [LowCut::new(o.value, sr); CROSSOVERS - 1]),
            compressors: settings
                .bands
                .map(|band| Compressor::new(rate, band.compression())),
            bands: Box::new([[[0.0; CHUNK]; 2]; MAX_MULTIBAND_BANDS]),
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: MultibandSettings) {
        self.settings = settings.sane(self.count);
        self.amount.target = f64::from(self.settings.on);
        for (octave, hz) in self.octaves.iter_mut().zip(self.settings.crossovers_hz) {
            octave.target = hz.log2();
        }
        for (compressor, band) in self.compressors.iter_mut().zip(self.settings.bands) {
            compressor.set(band.compression());
        }
    }

    /// The settings, with the crossovers where they will be.
    #[nonblocking]
    pub fn settings(&self) -> MultibandSettings {
        self.settings
    }

    /// How many bands there are.
    #[nonblocking]
    pub fn bands(&self) -> usize {
        self.count
    }

    /// The most a band was turned down since this was last asked, or since the
    /// start, in dB: 0 or below. A band that is not there, or a multiband that
    /// is off, reads 0.
    #[nonblocking]
    pub fn take_reduction_db(&mut self, band: usize) -> f64 {
        if band >= self.count {
            return 0.0;
        }
        let down = self.compressors[band].take_reduction_db();
        if self.amount.value == 0.0 {
            0.0
        } else {
            down
        }
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = left.len().min(right.len());
        for (left, right) in left[..len]
            .chunks_mut(CHUNK)
            .zip(right[..len].chunks_mut(CHUNK))
        {
            self.chunk(left, right);
        }
    }

    #[nonblocking]
    fn chunk(&mut self, left: &mut [f32], right: &mut [f32]) {
        let sr = self.rate.as_f64();
        let len = left.len();
        let top = self.count - 1;
        let mut amounts = [0.0; CHUNK];
        for i in 0..len {
            for x in [&mut left[i], &mut right[i]] {
                if !x.is_finite() {
                    *x = 0.0;
                }
            }
            self.amount.step();
            amounts[i] = self.amount.value;
            for c in 0..top {
                if self.octaves[c].step() {
                    let octave = self.octaves[c].value;
                    self.splits[c].tune(octave, sr);
                    for pass in &mut self.passes[c] {
                        pass.tune(octave, sr);
                    }
                }
            }
            for (side, x) in [left[i], right[i]].into_iter().enumerate() {
                let mut rest = f64::from(x);
                let mut bands = [0.0; MAX_MULTIBAND_BANDS];
                for c in 0..top {
                    [bands[c], rest] = self.splits[c].next(side, rest);
                    for (band, pass) in bands[..c].iter_mut().zip(&mut self.passes[c]) {
                        let [middle, _] = pass.split(side, *band);
                        *band -= 2.0 * middle;
                    }
                }
                bands[top] = rest;
                for (held, band) in self.bands.iter_mut().zip(bands) {
                    held[side][i] = band as f32;
                }
            }
        }
        for (compressor, band) in self.compressors.iter_mut().zip(self.bands.iter_mut()) {
            let [l, r] = band;
            compressor.process(&mut l[..len], &mut r[..len]);
        }
        for (side, audio) in [left, right].into_iter().enumerate() {
            for (i, x) in audio.iter_mut().enumerate() {
                if amounts[i] != 0.0 {
                    let wet: f64 = self.bands[..self.count]
                        .iter()
                        .map(|band| f64::from(band[side][i]))
                        .sum();
                    let dry = f64::from(*x);
                    *x = (dry + (wet - dry) * amounts[i]) as f32;
                }
            }
        }
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        let sr = self.rate.as_f64();
        self.amount.settle();
        for (c, octave) in self.octaves.iter_mut().enumerate() {
            octave.settle();
            self.splits[c] = Split::new(octave.value, sr);
            self.passes[c] = [LowCut::new(octave.value, sr); CROSSOVERS - 1];
        }
        self.compressors.iter_mut().for_each(Compressor::reset);
    }
}
