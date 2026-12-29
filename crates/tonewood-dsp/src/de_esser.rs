//! The split-band de-esser (Spec Section 6.3): turns down the highs of a voice
//! while an "s" or "sh" sounds, and leaves the rest of it alone.
//!
//! It compares the highs with the whole voice, not with a fixed level. In an
//! "s" nearly everything is high, in a vowel hardly anything is, so quiet and
//! loud singing are treated alike.
//!
//! It adds no latency, both sides share one gain so the image stays put, and
//! while it is idle the audio stays bit for bit as it was. Every setting may
//! change at any time and glides. All of it is timed by the frames processed,
//! never by the block size.

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, reduction_db, within, LowCut};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const DE_ESS_HZ: [f64; 2] = [2000.0, 12_000.0];
pub const DE_ESS_THRESHOLD_DB: [f64; 2] = [-40.0, 0.0];
pub const DE_ESS_MOST_DB: [f64; 2] = [0.0, 24.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// Both levels are heard over about this long, so that their relation is right
/// from the first moments of a sound.
const AVERAGE_SECS: f64 = 0.005;
const ATTACK_SECS: f64 = 0.001;
const RELEASE_SECS: f64 = 0.04;
/// Around the threshold, it sets in over this many dB.
const KNEE_DB: f64 = 6.0;
/// Rumble below this is not part of the voice that the highs are compared with.
const RUMBLE_HZ: f64 = 120.0;
/// Highs below the first level are taken for hiss and left alone; from the
/// second on, it works in full.
const HISS_DB: [f64; 2] = [-66.0, -54.0];
/// A gain this close to where it is going, in dB, is there.
const SNAP_DB: f64 = 1.0e-4;

/// What a [`DeEsser`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeEssing {
    pub on: bool,
    /// The highs are what is above this.
    pub hz: f64,
    /// How loud the highs may be compared with the whole voice.
    pub threshold_db: f64,
    /// They are never turned down further than this.
    pub most_db: f64,
    /// Plays what is being taken out instead, to set the rest by.
    pub listen: bool,
}

impl Default for DeEssing {
    fn default() -> Self {
        Self {
            on: true,
            hz: 5000.0,
            threshold_db: -8.0,
            most_db: 8.0,
            listen: false,
        }
    }
}

impl DeEssing {
    /// How far steady highs are turned down, in dB above 0, if they are this
    /// loud compared with the whole voice. For drawing the curve.
    pub fn reduction_db(&self, highs_db: f64) -> f64 {
        let c = self.sane();
        if c.on {
            reduction_db(highs_db - c.threshold_db, 1.0, KNEE_DB).min(c.most_db)
        } else {
            0.0
        }
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            hz: within(self.hz, DE_ESS_HZ, 5000.0),
            threshold_db: within(self.threshold_db, DE_ESS_THRESHOLD_DB, 0.0),
            most_db: within(self.most_db, DE_ESS_MOST_DB, 0.0),
            ..self
        }
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    amount: f64,
    /// Base-2 logarithm of the frequency.
    octave: f64,
    threshold_db: f64,
    most_db: f64,
    /// 1 plays only what is taken out.
    listen: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &DeEssing) -> Self {
        Self {
            amount: f64::from(c.on),
            octave: c.hz.log2(),
            threshold_db: c.threshold_db,
            most_db: c.most_db,
            listen: f64::from(c.listen),
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.amount, to.amount),
            (&mut self.octave, to.octave),
            (&mut self.threshold_db, to.threshold_db),
            (&mut self.most_db, to.most_db),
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

/// The de-esser. It allocates nothing, and all of it may be called on the
/// audio thread.
///
/// A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct DeEsser {
    rate: SampleRate,
    settings: DeEssing,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    average: f64,
    attack: f64,
    release: f64,
    highs: LowCut,
    rumble: LowCut,
    /// Mean squares of each side's highs and of its whole.
    powers: [[f64; 2]; 2],
    /// How far the highs are down, and the furthest they were, in dB above 0.
    down: f64,
    most: f64,
}

impl DeEsser {
    pub fn new(rate: SampleRate, settings: DeEssing) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        Self {
            rate,
            settings,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            average: 1.0 - keep(AVERAGE_SECS, sr),
            attack: keep(ATTACK_SECS, sr),
            release: keep(RELEASE_SECS, sr),
            highs: LowCut::new(values.octave, sr),
            rumble: LowCut::new(RUMBLE_HZ.log2(), sr),
            powers: [[0.0; 2]; 2],
            down: 0.0,
            most: 0.0,
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: DeEssing) {
        self.settings = settings.sane();
        self.target = Values::of(&self.settings);
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> DeEssing {
        self.settings
    }

    /// How far the highs are being turned down right now, in dB: 0 or below.
    #[nonblocking]
    pub fn reduction_db(&self) -> f64 {
        0.0 - self.down * self.values.amount
    }

    /// The most they were turned down since this was last asked, or since the
    /// start, in dB: 0 or below.
    #[nonblocking]
    pub fn take_reduction_db(&mut self) -> f64 {
        0.0 - std::mem::replace(&mut self.most, 0.0)
    }

    /// How far one side asks for the highs to be turned down.
    #[inline]
    #[nonblocking]
    fn wanted(&mut self, side: usize, highs: f64, whole: f64) -> f64 {
        let powers = &mut self.powers[side];
        for (power, x) in powers.iter_mut().zip([highs, whole]) {
            *power += (x * x - *power) * self.average;
            if *power < 1.0e-30 {
                *power = 0.0;
            }
        }
        let [highs, whole] = *powers;
        // On the scale of a sine's peak.
        let level_db = 10.0 * (2.0 * highs).max(1.0e-20).log10();
        let sure = (level_db - HISS_DB[0]) / (HISS_DB[1] - HISS_DB[0]);
        if sure <= 0.0 {
            return 0.0;
        }
        let highs_db = 10.0 * (highs / whole.max(1.0e-20)).log10();
        let over = highs_db - self.values.threshold_db;
        reduction_db(over, 1.0, KNEE_DB).min(self.values.most_db) * sure.min(1.0)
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
                let octave = self.values.octave;
                self.lead.approach(&self.target, self.glide);
                self.values.approach(&self.lead, self.glide);
                if self.values.octave != octave {
                    self.highs.tune(self.values.octave, self.rate.as_f64());
                }
            }

            let frame = [f64::from(*l), f64::from(*r)];
            let mut want = 0.0_f64;
            let mut parts = [[0.0; 2]; 2];
            for side in 0..2 {
                let x = frame[side];
                parts[side] = self.highs.split(side, x);
                let whole = self.rumble.next(side, x);
                want = want.max(self.wanted(side, parts[side][1], whole));
            }
            let keep = if want > self.down {
                self.attack
            } else {
                self.release
            };
            self.down = want + (self.down - want) * keep;
            if (self.down - want).abs() < SNAP_DB {
                self.down = want;
            }

            let down = self.down * self.values.amount;
            self.most = self.most.max(down);
            let listen = self.values.listen * self.values.amount;
            if down == 0.0 && listen == 0.0 {
                continue;
            }
            // Taking the square root of the gain around the corner makes a
            // shelf that falls evenly, without a bump below it.
            let gain = (down * (-std::f64::consts::LN_10 / 20.0)).exp();
            let out = [0, 1].map(|side| {
                let [corner, highs] = parts[side];
                let taken = corner * (1.0 - gain.sqrt()) + highs * (1.0 - gain);
                let kept = frame[side] - taken;
                (kept + (taken - kept) * listen) as f32
            });
            [*l, *r] = out;
        }
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        let sr = self.rate.as_f64();
        self.lead = self.target;
        self.values = self.target;
        self.highs = LowCut::new(self.values.octave, sr);
        self.rumble = LowCut::new(RUMBLE_HZ.log2(), sr);
        self.powers = [[0.0; 2]; 2];
        self.down = 0.0;
        self.most = 0.0;
    }
}
