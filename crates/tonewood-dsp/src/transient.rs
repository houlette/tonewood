//! The transient shaper (Spec Section 6.3): makes the front of each hit
//! harder or softer, and the tail that follows it longer or shorter.
//!
//! It has no threshold. It compares how loud the sound is with how loud it
//! was a moment ago, so quiet hits are shaped just as much as loud ones, and
//! a sound that neither rises nor falls stays bit for bit as it was.
//!
//! It adds no latency: the front of a hit is shaped from its first sample.
//! Both sides share one gain so the image stays put. Every setting may change
//! at any time: values glide, and times count from then on. All of it is timed
//! by the frames processed, never by the block size.

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const SHAPER_ATTACK_DB: [f64; 2] = [-24.0, 24.0];
pub const SHAPER_SUSTAIN_DB: [f64; 2] = [-24.0, 24.0];
pub const SHAPER_ATTACK_MS: [f64; 2] = [1.0, 200.0];
pub const SHAPER_SUSTAIN_MS: [f64; 2] = [20.0, 3000.0];
pub const SHAPER_OUTPUT_DB: [f64; 2] = [-24.0, 24.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// The level is the highest peak of about the last 13 ms: every half wave of
/// 40 Hz has its top in there, so a low drum reads evenly.
const PIECES: usize = 8;
const PIECE_SECS: f64 = 0.0125 / (PIECES - 1) as f64;
/// Time constant with which the level falls to that peak, without steps.
const FALL_SECS: f64 = 0.003;
/// Levels below the first, -120 dBFS, count as silence. Those above the second
/// count as +60 dBFS, so that one broken sample is soon forgotten.
const LEVELS: [f64; 2] = [1.0e-6, 1.0e3];
/// Levels this close to each other, as a ratio, are the same.
const SNAP: f64 = 1.0e-6;
const NEPERS_PER_DB: f64 = std::f64::consts::LN_10 / 20.0;

/// What a [`TransientShaper`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shaping {
    pub on: bool,
    /// By how much the very front of a hit is turned up, or down below 0. A
    /// hit that is not much louder than what is around it gets less.
    pub attack_db: f64,
    /// By how much a tail is turned up, or down below 0, once it has fallen
    /// far. Halfway down, as a level, it gets half.
    pub sustain_db: f64,
    /// How long a front is: after this time 37% of `attack_db` is left.
    pub attack_ms: f64,
    /// How long a tail is: this time after a hit, the level that the tail is
    /// compared with has fallen to 37%. A sound that dies away more slowly
    /// has no tail.
    pub sustain_ms: f64,
    /// Turns everything up or down, to make room for harder hits.
    pub output_db: f64,
}

impl Default for Shaping {
    /// Changes nothing until the attack or the sustain is turned.
    fn default() -> Self {
        Self {
            on: true,
            attack_db: 0.0,
            sustain_db: 0.0,
            attack_ms: 20.0,
            sustain_ms: 300.0,
            output_db: 0.0,
        }
    }
}

impl Shaping {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            on: self.on,
            attack_db: within(self.attack_db, SHAPER_ATTACK_DB, 0.0),
            sustain_db: within(self.sustain_db, SHAPER_SUSTAIN_DB, 0.0),
            attack_ms: within(self.attack_ms, SHAPER_ATTACK_MS, 20.0),
            sustain_ms: within(self.sustain_ms, SHAPER_SUSTAIN_MS, 300.0),
            output_db: within(self.output_db, SHAPER_OUTPUT_DB, 0.0),
        }
    }
}

/// What changes by gliding, all in dB: nothing at all while switched off.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    attack: f64,
    sustain: f64,
    output: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &Shaping) -> Self {
        let amount = f64::from(c.on);
        Self {
            attack: c.attack_db * amount,
            sustain: c.sustain_db * amount,
            output: c.output_db * amount,
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.attack, to.attack),
            (&mut self.sustain, to.sustain),
            (&mut self.output, to.output),
        ];
        for (value, to) in pairs {
            let left = to - *value;
            *value = if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            };
        }
    }
}

/// The level now, and what it is compared with. A rise shows at once, a fall
/// without steps.
#[derive(Debug, Clone, Copy)]
struct Levels {
    /// The peaks of the last pieces of time, the current one included.
    pieces: [f64; PIECES],
    at: usize,
    /// Frames in a piece, and how many the current one still takes.
    frames: usize,
    left: usize,
    /// The highest of `pieces`.
    peak: f64,
    fall: f64,
    now: f64,
    /// Follows a rise slowly and a fall at once: well below `now` at a front.
    before: f64,
    /// Follows a rise at once and a fall slowly: well above `now` in a tail.
    after: f64,
}

impl Levels {
    #[nonblocking]
    fn new(rate: f64) -> Self {
        let frames = (PIECE_SECS * rate).ceil() as usize;
        Self {
            pieces: [LEVELS[0]; PIECES],
            at: 0,
            frames,
            left: frames,
            peak: LEVELS[0],
            fall: keep(FALL_SECS, rate),
            now: LEVELS[0],
            before: LEVELS[0],
            after: LEVELS[0],
        }
    }

    /// How much of a front and of a tail this frame is, each from 0 to 1.
    /// `keep` has what is left of either after a frame.
    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64, keep: [f64; 2]) -> [f64; 2] {
        if self.left == 0 {
            self.left = self.frames;
            self.at = (self.at + 1) % PIECES;
            self.pieces[self.at] = LEVELS[0];
            self.peak = self.pieces.iter().fold(LEVELS[0], |p, x| p.max(*x));
        }
        self.left -= 1;
        let x = x.min(LEVELS[1]);
        self.pieces[self.at] = self.pieces[self.at].max(x);
        self.peak = self.peak.max(x);

        let above = (self.now - self.peak) * self.fall;
        self.now = if above > self.peak * SNAP {
            self.peak + above
        } else {
            self.peak
        };
        let below = (self.now - self.before) * keep[0];
        self.before = if below > self.now * SNAP {
            self.now - below
        } else {
            self.now
        };
        self.after = self.now.max(self.after * keep[1]);
        [1.0 - self.before / self.now, 1.0 - self.now / self.after]
    }
}

/// The transient shaper. It allocates nothing, and all of it may be called on
/// the audio thread.
///
/// A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct TransientShaper {
    rate: SampleRate,
    settings: Shaping,
    /// What is left of a front and of a tail after a frame.
    keep: [f64; 2],
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    levels: Levels,
    gain_db: f64,
}

impl TransientShaper {
    pub fn new(rate: SampleRate, settings: Shaping) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        Self {
            rate,
            settings,
            keep: Self::times(&settings, sr),
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            levels: Levels::new(sr),
            gain_db: values.output,
        }
    }

    #[nonblocking]
    fn times(c: &Shaping, rate: f64) -> [f64; 2] {
        [
            keep(c.attack_ms / 1000.0, rate),
            keep(c.sustain_ms / 1000.0, rate),
        ]
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: Shaping) {
        self.settings = settings.sane();
        self.keep = Self::times(&self.settings, self.rate.as_f64());
        self.target = Values::of(&self.settings);
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> Shaping {
        self.settings
    }

    /// How far the sound is being turned up right now, or down below 0, in dB.
    #[nonblocking]
    pub fn gain_db(&self) -> f64 {
        self.gain_db
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            for x in [&mut *l, &mut *r] {
                if !x.is_finite() {
                    *x = 0.0;
                }
            }
            if self.values != self.target {
                self.lead.approach(&self.target, self.glide);
                self.values.approach(&self.lead, self.glide);
            }

            let [front, tail] = self.levels.next(f64::from(l.abs().max(r.abs())), self.keep);
            let v = &self.values;
            self.gain_db = v.output + v.attack * front + v.sustain * tail;
            if self.gain_db == 0.0 {
                continue;
            }
            let gain = (self.gain_db * NEPERS_PER_DB).exp();
            for x in [l, r] {
                let most = f64::from(f32::MAX);
                *x = (f64::from(*x) * gain).clamp(-most, most) as f32;
            }
        }
    }

    /// Forgets all audio, and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.lead = self.target;
        self.values = self.target;
        self.levels = Levels::new(self.rate.as_f64());
        self.gain_db = self.values.output;
    }
}
