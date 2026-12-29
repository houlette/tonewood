//! The gain, trim and polarity utility (Spec Section 6.3): turns a part up or
//! down, evens out its two sides, and flips the polarity of either.
//!
//! It adds no latency. At 0 dB, or switched off, the audio stays bit for bit
//! as it was, and a side that is only flipped is its exact negative. Every
//! setting may change at any time without a click: a side that is flipped
//! passes through silence. All of it is timed by the frames processed, never
//! by the block size.

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const GAIN_DB: [f64; 2] = [-60.0, 24.0];
pub const GAIN_TRIM_DB: [f64; 2] = [-12.0, 12.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// A factor this close to where it is going is there.
const SNAP: f64 = 1.0e-7;

/// What a [`Gain`] is set to. Sides are left, then right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GainSettings {
    pub on: bool,
    /// Turns both sides up, or down below 0.
    pub gain_db: f64,
    /// Turns each side up or down on top of that.
    pub trim_db: [f64; 2],
    /// Flips the polarity of a side: what pushed now pulls.
    pub invert: [bool; 2],
}

impl Default for GainSettings {
    /// Changes nothing.
    fn default() -> Self {
        Self {
            on: true,
            gain_db: 0.0,
            trim_db: [0.0; 2],
            invert: [false; 2],
        }
    }
}

impl GainSettings {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            gain_db: within(self.gain_db, GAIN_DB, 0.0),
            trim_db: self.trim_db.map(|db| within(db, GAIN_TRIM_DB, 0.0)),
            ..self
        }
    }

    /// What each side is multiplied by; negative if it is flipped.
    #[nonblocking]
    fn factors(&self) -> [f64; 2] {
        if !self.on {
            return [1.0; 2];
        }
        let side = |i: usize| {
            let size = 10.0_f64.powf((self.gain_db + self.trim_db[i]) / 20.0);
            if self.invert[i] {
                -size
            } else {
                size
            }
        };
        [side(0), side(1)]
    }
}

/// One side's factor on its way to `target`.
#[derive(Debug, Clone, Copy)]
struct Factor {
    target: f64,
    /// On its way to `target`, with `value` behind it.
    lead: f64,
    value: f64,
}

impl Factor {
    #[nonblocking]
    fn at(value: f64) -> Self {
        Self {
            target: value,
            lead: value,
            value,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, keep: f64) -> f64 {
        if self.value != self.target || self.lead != self.target {
            self.lead = approach(self.lead, self.target, keep);
            self.value = approach(self.value, self.lead, keep);
        }
        self.value
    }
}

/// Goes part of the way to `to`, or all of it if hardly any is left.
#[inline]
#[nonblocking]
fn approach(from: f64, to: f64, keep: f64) -> f64 {
    let left = to - from;
    if left.abs() < SNAP {
        to
    } else {
        to - left * keep
    }
}

/// The gain, trim and polarity utility. It allocates nothing, and all of it
/// may be called on the audio thread.
///
/// A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct Gain {
    settings: GainSettings,
    sides: [Factor; 2],
    glide: f64,
}

impl Gain {
    pub fn new(rate: SampleRate, settings: GainSettings) -> Self {
        let settings = settings.sane();
        Self {
            settings,
            sides: settings.factors().map(Factor::at),
            glide: keep(GLIDE_SECS, rate.as_f64()),
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: GainSettings) {
        self.settings = settings.sane();
        let [left, right] = self.settings.factors();
        self.sides[0].target = left;
        self.sides[1].target = right;
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> GainSettings {
        self.settings
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let most = f64::from(f32::MAX);
        for (l, r) in left.iter_mut().zip(right) {
            for (x, side) in [l, r].into_iter().zip(&mut self.sides) {
                let factor = side.next(self.glide);
                *x = if x.is_finite() {
                    (f64::from(*x) * factor).clamp(-most, most) as f32
                } else {
                    0.0
                };
            }
        }
    }

    /// Settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.sides = [
            Factor::at(self.sides[0].target),
            Factor::at(self.sides[1].target),
        ];
    }
}
