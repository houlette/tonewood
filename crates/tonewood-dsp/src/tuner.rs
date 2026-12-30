//! The strobe chromatic tuner (Spec Section 6.3): which note one string or
//! voice is playing, how far off it is, and a strobe that stands still when it
//! is in tune.
//!
//! It works in two steps, 40 times a second. How soon the wave repeats gives
//! the note, even if its fundamental is weak. (Above some 600 Hz it needs one: it
//! does not hear the partials that would make up for it.) Then the phase of one
//! partial is followed over 50 ms, which tells its frequency far more exactly
//! than a reading of the spectrum or of the period could.
//!
//! That partial is the fundamental, unless it is more than 30 dB below one of
//! the next three. The partials of a real string are a little sharp of whole
//! multiples, so a tuner that mixes them in reads sharp.

use std::f64::consts::{PI, TAU};

use rtsan_standalone::nonblocking;

use crate::compressor::within;
use crate::eq::Note;
use crate::spectrum::fft::{Complex, Fft};
use crate::true_peak::bessel_i0;
use crate::SampleRate;

/// The notes it hears: from below a five-string bass to above a guitar.
pub const TUNER_HZ: [f64; 2] = [26.0, 1600.0];
/// What A4 can be set to. Others are moved to the nearest one inside.
pub const TUNER_A4_HZ: [f64; 2] = [400.0, 480.0];

/// Analyses per second.
const PER_SECOND: usize = 40;
/// Lengths, in the time from one analysis to the next (25 ms): what is
/// searched for the period, what a partial is measured in, and how far the
/// two measurements of its phase are apart.
const PERIOD_HOPS: usize = 4;
const PARTIAL_HOPS: usize = 6;
const APART_HOPS: usize = 2;
/// A first pair of measurements is this much closer together than a hop. It
/// is less exact, but does not mistake one turn for another.
const CLOSER: usize = 5;

/// The analysis runs at 11.025 or 12 kHz, without what is above this.
const HIGHEST_PARTIAL_HZ: f64 = 1800.0;
const CORNER_HZ: f64 = 2500.0;
/// The length of the filter for that, in frames of the lower rate, and the
/// shape of its Kaiser window: down by 80 dB from 3.3 kHz.
const FILTER_FRAMES: usize = 40;
const KAISER_BETA: f64 = 8.0;

/// Quieter than this (RMS, -65 dBFS) is silence.
const SILENCE: f64 = 5.6e-4;
/// How well the wave has to repeat; 1 is perfectly.
const REPEATS: f64 = 0.85;
/// The first repeat that is nearly as good as the best one is the period.
const NEARLY: f64 = 0.95;
/// Partials looked at, and how weak one may be next to the strongest.
const PARTIALS: usize = 4;
const WEAKEST: f64 = 0.03;
/// If a partial changes by more than this factor between the measurements, a
/// note is only just starting or ending.
const STEADY: f64 = 4.0;
/// A note is kept until the pitch is this many semitones away, so that one
/// halfway between two does not flicker.
const LEAVES_AT: f64 = 0.55;

/// What a [`Tuner`] hears.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TunerReading {
    pub hz: f64,
    /// The note to tune to, itself in tune: its own `cents` are 0.
    pub note: Note,
    /// How far the pitch is above that note: -55 to 55, in hundredths of a
    /// semitone.
    pub cents: f64,
    /// Where the strobe stands, from 0 to 1. It goes round once for every
    /// wave that the string gains on the note, backwards if it is flat, and
    /// stands still in tune. It starts at 0 with each note.
    pub strobe: f64,
}

/// Listens to one note at a time and changes nothing.
///
/// Only `new` allocates. An analysis is a fair amount of work for one block of
/// live audio, so it is better done on another thread, like the spectrum. The
/// readings depend on the frames taken in, never on the size of the blocks.
pub struct Tuner {
    a4_hz: f64,
    /// Input frames per frame of the analysis.
    step: usize,
    filter: Box<[f64]>,
    /// The last frames of input, the oldest at `next`.
    input: Box<[f64]>,
    next: usize,
    /// Input frames to go until the next one of the analysis.
    wait: usize,

    /// The rate of the analysis.
    rate: f64,
    hop: usize,
    /// The last frames at that rate. Those from `filled` on are still to come.
    frames: Box<[f64]>,
    filled: usize,
    window: Box<[f64]>,
    fft: Fft,
    work: Box<[Complex]>,
    /// How alike the wave and itself some frames later are, from -1 to 1.
    alike: Box<[f64]>,
    reading: Option<TunerReading>,
}

impl Tuner {
    /// Tunes to an A4 of 440 Hz.
    pub fn new(rate: SampleRate) -> Self {
        let step = match rate {
            SampleRate::Hz44100 | SampleRate::Hz48000 => 4,
            SampleRate::Hz88200 | SampleRate::Hz96000 => 8,
        };
        let filter = low_pass(FILTER_FRAMES * step, CORNER_HZ / rate.as_f64());
        let rate = rate.as_f64() / step as f64;
        let hop = rate as usize / PER_SECOND;
        let frames = (PARTIAL_HOPS + APART_HOPS) * hop;
        // Blackman-Harris: other partials are down by 92 dB.
        let size = PARTIAL_HOPS * hop;
        let window = (0..size)
            .map(|i| {
                let at = TAU * i as f64 / size as f64;
                0.35875 - 0.48829 * at.cos() + 0.14128 * (2.0 * at).cos()
                    - 0.01168 * (3.0 * at).cos()
            })
            .collect();
        let lags = (rate / TUNER_HZ[0]) as usize + 3;
        let size = (PERIOD_HOPS * hop + lags).next_power_of_two();
        Self {
            a4_hz: 440.0,
            step,
            input: vec![0.0; filter.len()].into(),
            filter,
            next: 0,
            wait: step,
            rate,
            hop,
            frames: vec![0.0; frames].into(),
            filled: frames - hop,
            window,
            fft: Fft::new(size),
            work: vec![[0.0; 2]; size].into(),
            alike: vec![0.0; lags].into(),
            reading: None,
        }
    }

    /// What A4 is tuned to, from the next analysis on.
    #[nonblocking]
    pub fn set_a4_hz(&mut self, hz: f64) {
        self.a4_hz = within(hz, TUNER_A4_HZ, 440.0);
    }

    #[nonblocking]
    pub fn a4_hz(&self) -> f64 {
        self.a4_hz
    }

    /// `None` if there is no single note to hear.
    #[nonblocking]
    pub fn reading(&self) -> Option<TunerReading> {
        self.reading
    }

    /// Takes in audio; returns whether there was a new analysis. Samples that
    /// are not numbers count as silence.
    #[nonblocking]
    pub fn process(&mut self, audio: &[f32]) -> bool {
        let mut analyzed = false;
        for &x in audio {
            self.input[self.next] = if x.is_finite() { f64::from(x) } else { 0.0 };
            self.next = (self.next + 1) % self.input.len();
            self.wait -= 1;
            if self.wait > 0 {
                continue;
            }
            self.wait = self.step;
            let (newer, older) = self.input.split_at(self.next);
            let input = older.iter().chain(newer);
            self.frames[self.filled] = input.zip(&self.filter).map(|(x, w)| x * w).sum();
            self.filled += 1;
            if self.filled == self.frames.len() {
                self.reading = self.analyze();
                self.frames.copy_within(self.hop.., 0);
                self.filled -= self.hop;
                analyzed = true;
            }
        }
        analyzed
    }

    /// Forgets all audio.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.input.fill(0.0);
        self.frames.fill(0.0);
        self.next = 0;
        self.wait = self.step;
        self.filled = self.frames.len() - self.hop;
        self.reading = None;
    }

    #[nonblocking]
    fn analyze(&mut self) -> Option<TunerReading> {
        let hz = self.rate / self.period()?;
        if !(TUNER_HZ[0]..=TUNER_HZ[1]).contains(&hz) {
            return None;
        }
        let hz = self.refine(hz)?;

        let exact = 69.0 + 12.0 * (hz / self.a4_hz).log2();
        let before = self
            .reading
            .filter(|r| (exact - f64::from(r.note.number)).abs() < LEAVES_AT);
        let number = before.map_or(exact.round() as i32, |r| r.note.number);
        let away = exact - f64::from(number);
        let note_hz = self.a4_hz * ((f64::from(number) - 69.0) / 12.0).exp2();
        let gained = (hz - note_hz) * self.hop as f64 / self.rate;
        Some(TunerReading {
            hz,
            note: Note { number, cents: 0 },
            cents: 100.0 * away,
            // Rounding can make a tiny step backwards from 0 a whole turn.
            strobe: before.map_or(0.0, |r| (r.strobe + gained).rem_euclid(1.0) % 1.0),
        })
    }

    /// After how many frames the wave repeats (McLeod and Wyvill's method).
    #[nonblocking]
    fn period(&mut self) -> Option<f64> {
        let recent = &self.frames[self.frames.len() - PERIOD_HOPS * self.hop..];
        let count = recent.len() as f64;
        let mean = recent.iter().sum::<f64>() / count;
        self.work.fill([0.0; 2]);
        for (z, x) in self.work.iter_mut().zip(recent) {
            z[0] = x - mean;
        }
        let energy: f64 = self.work.iter().map(|z| z[0] * z[0]).sum();
        if energy < SILENCE * SILENCE * count {
            return None;
        }
        // The energy of the frames that have a partner, counted on both sides.
        let mut both = 2.0 * energy;
        for (lag, alike) in self.alike.iter_mut().enumerate() {
            *alike = both;
            both -= (recent[lag] - mean).powi(2) + (recent[recent.len() - 1 - lag] - mean).powi(2);
        }
        // The sums of products, by way of the power spectrum. That is even, so
        // forward and back are the same.
        self.fft.forward(&mut self.work);
        for z in self.work.iter_mut() {
            *z = [z[0] * z[0] + z[1] * z[1], 0.0];
        }
        self.fft.forward(&mut self.work);
        let scale = 2.0 / self.work.len() as f64;
        for (alike, z) in self.alike.iter_mut().zip(&self.work) {
            *alike = if *alike > 1.0e-6 * energy {
                scale * z[0] / *alike
            } else {
                0.0
            };
        }

        let alike = &self.alike;
        // Close by, every wave is like itself.
        let start = alike.iter().position(|&a| a < 0.0)?;
        let tops = || {
            (start + 1..alike.len() - 1)
                .filter(|&i| alike[i] > 0.0 && alike[i] >= alike[i - 1] && alike[i] > alike[i + 1])
                .map(|i| top(i, alike[i - 1], alike[i], alike[i + 1]))
        };
        let best = tops().map(|(_, height)| height).fold(0.0, f64::max);
        if best < REPEATS {
            return None;
        }
        tops()
            .find(|(_, height)| *height >= NEARLY * best)
            .map(|(at, _)| at)
    }

    /// The exact pitch, from one that is off by a few hertz at most.
    #[nonblocking]
    fn refine(&self, hz: f64) -> Option<f64> {
        let newest = self.frames.len() - self.window.len();
        let mut found = [[0.0; 2]; PARTIALS];
        for (i, found) in found.iter_mut().enumerate() {
            let hz = hz * (i + 1) as f64;
            if i == 0 || hz < HIGHEST_PARTIAL_HZ {
                *found = self.partial(newest, hz);
            }
        }
        let size = |z: Complex| z[0].hypot(z[1]);
        let strongest = found.iter().fold(0.0_f64, |most, z| most.max(size(*z)));
        let lowest = found.iter().position(|z| size(*z) > WEAKEST * strongest)?;
        let (now, times) = (found[lowest], (lowest + 1) as f64);

        let guess = hz * times;
        let close = self.hop / CLOSER;
        let mut exact = guess;
        for apart in [close, APART_HOPS * self.hop] {
            let then = self.partial(newest - apart, guess);
            let change = size(now) / size(then);
            if !(1.0 / STEADY..STEADY).contains(&change) {
                return None;
            }
            let turns = (now[1].atan2(now[0]) - then[1].atan2(then[0])) / TAU;
            let secs = apart as f64 / self.rate;
            // Of all the whole turns there may have been, the likeliest.
            let whole = (exact * secs - turns).round();
            exact = (turns + whole) / secs;
        }
        let exact = exact / times;
        // More than a semitone from the guess is not the same sound.
        ((exact / hz).log2().abs() < 1.0 / 12.0).then_some(exact)
    }

    /// The height and phase of what is at `hz`, in the window from `start` on.
    #[nonblocking]
    fn partial(&self, start: usize, hz: f64) -> Complex {
        let (sin, cos) = (TAU * hz / self.rate).sin_cos();
        let mut turn = [1.0, 0.0];
        let mut sum = [0.0, 0.0];
        for (x, w) in self.frames[start..].iter().zip(&self.window) {
            sum[0] += x * w * turn[0];
            sum[1] -= x * w * turn[1];
            turn = [turn[0] * cos - turn[1] * sin, turn[1] * cos + turn[0] * sin];
        }
        sum
    }
}

/// Where the parabola through a value and its neighbors is highest, and how
/// high.
#[nonblocking]
fn top(at: usize, before: f64, here: f64, after: f64) -> (f64, f64) {
    let shift = 0.5 * (before - after) / (before - 2.0 * here + after);
    (at as f64 + shift, here - 0.25 * (before - after) * shift)
}

fn low_pass(len: usize, corner: f64) -> Box<[f64]> {
    let middle = (len - 1) as f64 / 2.0;
    let mut filter: Box<[f64]> = (0..len)
        .map(|i| {
            // Never 0: the length is even.
            let d = i as f64 - middle;
            let window = bessel_i0(KAISER_BETA * (1.0 - (d / middle).powi(2)).max(0.0).sqrt());
            window * (TAU * corner * d).sin() / (PI * d)
        })
        .collect();
    let sum: f64 = filter.iter().sum();
    filter.iter_mut().for_each(|w| *w /= sum);
    filter
}
