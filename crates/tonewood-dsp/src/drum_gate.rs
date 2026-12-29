//! The drum gate and expander (Spec Section 6.3): turns a drum's microphone
//! down between its hits, so that the rest of the kit does not come through.
//!
//! It opens at the threshold and closes only once the level is some way below
//! it and a hold time has passed, so a ringing drum does not make it flutter.
//! At a high ratio it is a gate; at a low one, an expander, which turns quiet
//! sounds down the more the quieter they are.
//!
//! It adds no latency, so it cannot open before a hit: the attack takes a
//! little off its very front. Both sides share one gain so the image stays
//! put, and while it is open the audio stays bit for bit as it was. Every
//! setting may change at any time: values glide, and times count from then on.
//! All of it is timed by the frames processed, never by the block size.

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, reduction_db, within, LowCut};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const GATE_THRESHOLD_DB: [f64; 2] = [-80.0, 0.0];
pub const GATE_HYSTERESIS_DB: [f64; 2] = [0.0, 24.0];
pub const GATE_RATIO: [f64; 2] = [1.0, 100.0];
pub const GATE_MOST_DB: [f64; 2] = [0.0, 90.0];
pub const GATE_ATTACK_MS: [f64; 2] = [0.02, 100.0];
pub const GATE_HOLD_MS: [f64; 2] = [0.0, 2000.0];
pub const GATE_RELEASE_MS: [f64; 2] = [5.0, 3000.0];
pub const GATE_KEY_LOW_CUT_HZ: [f64; 2] = [10.0, 10_000.0];
pub const GATE_KEY_HIGH_CUT_HZ: [f64; 2] = [100.0, 20_000.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// The level is the highest peak of about the last 13 ms: every half wave of
/// 40 Hz has its top in there, so a low drum reads evenly.
const PIECES: usize = 8;
const PIECE_SECS: f64 = 0.0125 / (PIECES - 1) as f64;
/// A gain this close to where it is going, in dB, is there.
const SNAP_DB: f64 = 1.0e-4;
const NEPERS_PER_DB: f64 = std::f64::consts::LN_10 / 20.0;

/// What a [`DrumGate`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gating {
    pub on: bool,
    /// The peak level at which it opens.
    pub threshold_db: f64,
    /// It closes this far below the threshold.
    pub hysteresis_db: f64,
    /// At 3, a level 5 dB below the threshold comes out 15 dB below it. The
    /// highest settings make a gate.
    pub ratio: f64,
    /// It never turns the sound down further than this.
    pub most_db: f64,
    /// Time to cover 63% of the way to open, as a gain.
    pub attack_ms: f64,
    /// How long it stays open after the level has fallen, on top of the 13 ms
    /// or so that it takes to hear that.
    pub hold_ms: f64,
    /// Time to cover 63% of the way to closed, in dB.
    pub release_ms: f64,
    /// What it listens to is only what lies between these two, 12 dB per
    /// octave outside them, so that a hi-hat does not open the snare. The
    /// sound itself keeps everything. The lower the high cut, the later it
    /// hears a hit.
    pub key_low_cut_hz: f64,
    pub key_high_cut_hz: f64,
    /// Plays what it listens to instead, to set the two cuts by.
    pub listen: bool,
}

impl Default for Gating {
    fn default() -> Self {
        Self {
            on: true,
            threshold_db: -30.0,
            hysteresis_db: 6.0,
            ratio: GATE_RATIO[1],
            most_db: 40.0,
            attack_ms: 0.1,
            hold_ms: 50.0,
            release_ms: 100.0,
            key_low_cut_hz: GATE_KEY_LOW_CUT_HZ[0],
            key_high_cut_hz: GATE_KEY_HIGH_CUT_HZ[1],
            listen: false,
        }
    }
}

impl Gating {
    /// How far a steady level is turned down while closed, in dB above 0. For
    /// drawing the curve. While open, nothing is turned down.
    pub fn reduction_db(&self, level_db: f64) -> f64 {
        let c = self.sane();
        if c.on {
            reduction_db(c.threshold_db - level_db, c.ratio - 1.0, 0.0).min(c.most_db)
        } else {
            0.0
        }
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            threshold_db: within(self.threshold_db, GATE_THRESHOLD_DB, -80.0),
            hysteresis_db: within(self.hysteresis_db, GATE_HYSTERESIS_DB, 6.0),
            ratio: within(self.ratio, GATE_RATIO, 1.0),
            most_db: within(self.most_db, GATE_MOST_DB, 0.0),
            attack_ms: within(self.attack_ms, GATE_ATTACK_MS, 0.1),
            hold_ms: within(self.hold_ms, GATE_HOLD_MS, 50.0),
            release_ms: within(self.release_ms, GATE_RELEASE_MS, 100.0),
            key_low_cut_hz: within(self.key_low_cut_hz, GATE_KEY_LOW_CUT_HZ, 10.0),
            key_high_cut_hz: within(self.key_high_cut_hz, GATE_KEY_HIGH_CUT_HZ, 20_000.0),
            ..self
        }
    }

    /// Where a closed gate starts. On or off does not matter here.
    #[nonblocking]
    fn silence_db(&self) -> f64 {
        let below = self.threshold_db - 20.0 * Peak::FLOOR.log10();
        reduction_db(below, self.ratio - 1.0, 0.0).min(self.most_db)
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    amount: f64,
    threshold_db: f64,
    /// By how many dB more each dB below the threshold is turned down.
    slope: f64,
    most_db: f64,
    /// Base-2 logarithms of the key's two cuts.
    low_octave: f64,
    high_octave: f64,
    /// 1 plays only what it listens to.
    listen: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &Gating) -> Self {
        Self {
            amount: f64::from(c.on),
            threshold_db: c.threshold_db,
            slope: c.ratio - 1.0,
            most_db: c.most_db,
            low_octave: c.key_low_cut_hz.log2(),
            high_octave: c.key_high_cut_hz.log2(),
            listen: f64::from(c.listen),
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.amount, to.amount),
            (&mut self.threshold_db, to.threshold_db),
            (&mut self.slope, to.slope),
            (&mut self.most_db, to.most_db),
            (&mut self.low_octave, to.low_octave),
            (&mut self.high_octave, to.high_octave),
            (&mut self.listen, to.listen),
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

/// What is left after a frame of the way to open and to closed, and the hold
/// in frames.
#[derive(Debug, Clone, Copy)]
struct Times {
    attack: f64,
    release: f64,
    hold: usize,
}

impl Times {
    #[nonblocking]
    fn of(c: &Gating, rate: f64) -> Self {
        Self {
            attack: keep(c.attack_ms / 1000.0, rate),
            release: keep(c.release_ms / 1000.0, rate),
            hold: (c.hold_ms / 1000.0 * rate).round() as usize,
        }
    }
}

/// The highest peak of the last few milliseconds.
#[derive(Debug, Clone, Copy)]
struct Peak {
    /// The peaks of the last pieces of time, the current one included.
    pieces: [f64; PIECES],
    at: usize,
    /// Frames in a piece, and how many the current one still takes.
    frames: usize,
    left: usize,
    /// The highest of `pieces`, and the same in dB.
    peak: f64,
    db: f64,
}

impl Peak {
    /// Silence.
    const FLOOR: f64 = 1.0e-10;

    #[nonblocking]
    fn new(rate: f64) -> Self {
        let frames = (PIECE_SECS * rate).ceil() as usize;
        Self {
            pieces: [0.0; PIECES],
            at: 0,
            frames,
            left: frames,
            peak: 0.0,
            db: 20.0 * Self::FLOOR.log10(),
        }
    }

    /// The level in dB, with this frame.
    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64) -> f64 {
        let before = self.peak;
        if self.left == 0 {
            self.left = self.frames;
            self.at = (self.at + 1) % PIECES;
            self.pieces[self.at] = 0.0;
            self.peak = self.pieces.iter().fold(0.0, |p, x| p.max(*x));
        }
        self.left -= 1;
        self.pieces[self.at] = self.pieces[self.at].max(x);
        self.peak = self.peak.max(x);
        if self.peak != before {
            self.db = 20.0 * self.peak.max(Self::FLOOR).log10();
        }
        self.db
    }
}

/// The drum gate. It allocates nothing, and all of it may be called on the
/// audio thread. It starts out closed.
///
/// A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct DrumGate {
    rate: SampleRate,
    settings: Gating,
    times: Times,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    low_cut: LowCut,
    /// Splits off what is above the key's high cut.
    high_cut: LowCut,
    peak: Peak,
    open: bool,
    /// Frames until it may close.
    hold: usize,
    /// How far the sound is down, in dB above 0.
    down: f64,
}

impl DrumGate {
    pub fn new(rate: SampleRate, settings: Gating) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        Self {
            rate,
            settings,
            times: Times::of(&settings, sr),
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            low_cut: LowCut::new(values.low_octave, sr),
            high_cut: LowCut::new(values.high_octave, sr),
            peak: Peak::new(sr),
            open: false,
            hold: 0,
            down: settings.silence_db(),
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: Gating) {
        self.settings = settings.sane();
        self.times = Times::of(&self.settings, self.rate.as_f64());
        self.target = Values::of(&self.settings);
        self.hold = self.hold.min(self.times.hold);
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> Gating {
        self.settings
    }

    /// How far the sound is being turned down right now, in dB: 0 or below.
    #[nonblocking]
    pub fn reduction_db(&self) -> f64 {
        0.0 - self.down * self.values.amount
    }

    /// Whether it lets the sound through, the hold included.
    #[nonblocking]
    pub fn is_open(&self) -> bool {
        self.open || self.values.amount == 0.0
    }

    /// How far the sound should be down at this level.
    #[inline]
    #[nonblocking]
    fn wanted(&mut self, level_db: f64) -> f64 {
        let below = self.values.threshold_db - level_db;
        if below <= 0.0 {
            self.open = true;
        }
        if self.open {
            if below <= self.settings.hysteresis_db {
                self.hold = self.times.hold;
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                self.open = false;
            }
        }
        if self.open {
            0.0
        } else {
            reduction_db(below, self.values.slope, 0.0).min(self.values.most_db)
        }
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let sr = self.rate.as_f64();
        for (l, r) in left.iter_mut().zip(right) {
            for x in [&mut *l, &mut *r] {
                if !x.is_finite() {
                    *x = 0.0;
                }
            }
            if self.values != self.target {
                let before = self.values;
                self.lead.approach(&self.target, self.glide);
                self.values.approach(&self.lead, self.glide);
                if self.values.low_octave != before.low_octave {
                    self.low_cut.tune(self.values.low_octave, sr);
                }
                if self.values.high_octave != before.high_octave {
                    self.high_cut.tune(self.values.high_octave, sr);
                }
            }

            let frame = [f64::from(*l), f64::from(*r)];
            let key = [0, 1].map(|side| {
                let x = self.low_cut.next(side, frame[side]);
                let [corner, above] = self.high_cut.split(side, x);
                x - corner - above
            });
            let level_db = self.peak.next(key[0].abs().max(key[1].abs()));
            let want = self.wanted(level_db);
            if want < self.down {
                // Opening in dB would keep a hit silent for too long.
                let to = (-want * NEPERS_PER_DB).exp();
                let from = (-self.down * NEPERS_PER_DB).exp();
                let gain = to + (from - to) * self.times.attack;
                self.down = gain.ln() / -NEPERS_PER_DB;
            } else {
                self.down = want + (self.down - want) * self.times.release;
            }
            if (self.down - want).abs() < SNAP_DB {
                self.down = want;
            }

            let down = self.down * self.values.amount;
            let listen = self.values.listen * self.values.amount;
            if down == 0.0 && listen == 0.0 {
                continue;
            }
            let gain = (-down * NEPERS_PER_DB).exp();
            [*l, *r] = [0, 1].map(|side| {
                let kept = frame[side] * gain;
                (kept + (key[side] - kept) * listen) as f32
            });
        }
    }

    /// Forgets all audio, closes, and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        let sr = self.rate.as_f64();
        self.lead = self.target;
        self.values = self.target;
        self.low_cut = LowCut::new(self.values.low_octave, sr);
        self.high_cut = LowCut::new(self.values.high_octave, sr);
        self.peak = Peak::new(sr);
        self.open = false;
        self.hold = 0;
        self.down = self.settings.silence_db();
    }
}
