//! The channel compressor (Spec Section 6.3): turns loud passages down, in one
//! of four characters that differ in how they listen and let go.
//!
//! It adds no latency, both sides share one gain so the image stays put, and
//! below the threshold the audio stays bit for bit as it was. Every setting
//! may change at any time: values glide, and switches (character, on/off)
//! crossfade. All of it is timed by the frames processed, never by the block
//! size.
//!
//! The characters are about movement only. The harmonics that tubes and
//! transformers add are not part of them.

use rtsan_standalone::nonblocking;

use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const COMP_THRESHOLD_DB: [f64; 2] = [-60.0, 0.0];
pub const COMP_RATIO: [f64; 2] = [1.0, 100.0];
pub const COMP_ATTACK_MS: [f64; 2] = [0.02, 300.0];
pub const COMP_RELEASE_MS: [f64; 2] = [5.0, 3000.0];
pub const COMP_MAKEUP_DB: [f64; 2] = [-24.0, 24.0];
pub const COMP_KEY_LOW_CUT_HZ: [f64; 2] = [10.0, 500.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
const CROSSFADE_SECS: f64 = 0.01;
/// The characters that hear the average level hear it over about this long.
const AVERAGE_SECS: f64 = 0.01;
/// The slow half of [`Character::Opto`] takes no longer than this, unless the
/// release itself does.
const OPTO_LONGEST_MS: f64 = 5000.0;
/// A gain this close to where it is going, in dB, is there.
const SNAP_DB: f64 = 1.0e-4;

/// How a compressor listens and lets go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Character {
    /// Clean and predictable. Hears the average level, so the very front of a
    /// hit gets through, and lets go evenly.
    #[default]
    Vca,
    /// Hears every peak and can act within a sample or two. Fast settings
    /// follow the wave itself on low notes, which roughens them.
    Fet,
    /// Sets in gradually. Lets go of half the reduction at the release time
    /// and of the rest much more slowly, the more so the longer and harder it
    /// has been working.
    Opto,
    /// For a whole mix or Band Part. Lets go of short peaks at the release
    /// time, and eight times more slowly of what has been loud for a while.
    BusGlue,
}

impl Character {
    pub const ALL: [Self; 4] = [Self::Vca, Self::Fet, Self::Opto, Self::BusGlue];

    /// Around the threshold, compression sets in over this many dB.
    #[nonblocking]
    fn knee_db(self) -> f64 {
        match self {
            Self::Vca => 2.0,
            Self::Fet => 4.0,
            Self::Opto => 12.0,
            Self::BusGlue => 8.0,
        }
    }

    /// Settings to start from.
    pub fn starting_point(self) -> Compression {
        let (ratio, attack_ms, release_ms) = match self {
            Self::Vca => (4.0, 5.0, 100.0),
            Self::Fet => (4.0, 0.2, 60.0),
            Self::Opto => (3.0, 10.0, 60.0),
            Self::BusGlue => (2.0, 10.0, 100.0),
        };
        Compression {
            on: true,
            character: self,
            threshold_db: -20.0,
            ratio,
            attack_ms,
            release_ms,
            makeup_db: 0.0,
            key_low_cut_hz: COMP_KEY_LOW_CUT_HZ[0],
        }
    }
}

/// How far a level of `over` dB above the threshold is turned down, in dB.
#[inline]
#[nonblocking]
pub(crate) fn reduction_db(over: f64, slope: f64, knee: f64) -> f64 {
    let into = over + knee / 2.0;
    if into <= 0.0 {
        0.0
    } else if into < knee {
        slope * into * into / (2.0 * knee)
    } else {
        slope * over
    }
}

/// What a [`Compressor`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Compression {
    pub on: bool,
    pub character: Character,
    /// The level, as the peak of a sine, above which it is turned down.
    pub threshold_db: f64,
    /// At 4, a level 8 dB above the threshold comes out 2 dB above it.
    pub ratio: f64,
    /// Time to cover 63% of the way down. All but [`Character::Fet`] also need
    /// some milliseconds to hear that it got louder.
    pub attack_ms: f64,
    /// Time to cover 63% of the way back up.
    pub release_ms: f64,
    pub makeup_db: f64,
    /// What the compressor listens to is without the lows, 12 dB per octave
    /// under this, so that a kick does not pull everything down. The sound
    /// itself keeps them. The lowest setting leaves nearly all of them in.
    pub key_low_cut_hz: f64,
}

impl Compression {
    /// The level that a steady one comes out at, for drawing the curve.
    pub fn output_db(&self, input_db: f64) -> f64 {
        if !self.on {
            return input_db;
        }
        let c = self.sane();
        let slope = 1.0 - 1.0 / c.ratio;
        input_db - reduction_db(input_db - c.threshold_db, slope, c.character.knee_db())
            + c.makeup_db
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            threshold_db: within(self.threshold_db, COMP_THRESHOLD_DB, 0.0),
            ratio: within(self.ratio, COMP_RATIO, 1.0),
            attack_ms: within(self.attack_ms, COMP_ATTACK_MS, 10.0),
            release_ms: within(self.release_ms, COMP_RELEASE_MS, 100.0),
            makeup_db: within(self.makeup_db, COMP_MAKEUP_DB, 0.0),
            key_low_cut_hz: within(self.key_low_cut_hz, COMP_KEY_LOW_CUT_HZ, 10.0),
            ..self
        }
    }
}

#[nonblocking]
pub(crate) fn within(value: f64, [low, high]: [f64; 2], otherwise: f64) -> f64 {
    if value.is_nan() {
        otherwise
    } else {
        value.clamp(low, high)
    }
}

/// What is left after a frame of something that fades with this time constant.
#[nonblocking]
pub(crate) fn keep(secs: f64, rate: f64) -> f64 {
    (-1.0 / (secs * rate)).exp()
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    amount: f64,
    threshold_db: f64,
    /// Share of what is above the threshold that is taken away.
    slope: f64,
    makeup_db: f64,
    /// Base-2 logarithm of the key's low cut.
    octave: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &Compression) -> Self {
        Self {
            amount: f64::from(c.on),
            threshold_db: c.threshold_db,
            slope: 1.0 - 1.0 / c.ratio,
            makeup_db: c.makeup_db,
            octave: c.key_low_cut_hz.log2(),
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.amount, to.amount),
            (&mut self.threshold_db, to.threshold_db),
            (&mut self.slope, to.slope),
            (&mut self.makeup_db, to.makeup_db),
            (&mut self.octave, to.octave),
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

/// Second-order high-pass without resonance, for both sides.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LowCut {
    solved: [f64; 3],
    state: [[f64; 2]; 2],
}

impl LowCut {
    const K: f64 = std::f64::consts::SQRT_2;

    #[nonblocking]
    pub(crate) fn new(octave: f64, rate: f64) -> Self {
        let mut cut = Self {
            solved: [0.0; 3],
            state: [[0.0; 2]; 2],
        };
        cut.tune(octave, rate);
        cut
    }

    #[nonblocking]
    pub(crate) fn tune(&mut self, octave: f64, rate: f64) {
        let g = (std::f64::consts::PI * octave.exp2() / rate).tan();
        let a = 1.0 / (1.0 + g * (g + Self::K));
        self.solved = [a, g * a, g * g * a];
    }

    #[inline]
    #[nonblocking]
    pub(crate) fn next(&mut self, side: usize, x: f64) -> f64 {
        self.split(side, x)[1]
    }

    /// What is around the corner, and what is above it. With what is below,
    /// they add up to `x`.
    #[inline]
    #[nonblocking]
    pub(crate) fn split(&mut self, side: usize, x: f64) -> [f64; 2] {
        let [a1, a2, a3] = self.solved;
        let [s1, s2] = self.state[side];
        let v3 = x - s2;
        let v1 = a1 * s1 + a2 * v3;
        let v2 = s2 + a2 * s1 + a3 * v3;
        // Dying away must not become slow.
        let settle = |s: f64| if s.abs() < 1.0e-30 { 0.0 } else { s };
        self.state[side] = [settle(2.0 * v1 - s1), settle(2.0 * v2 - s2)];
        [Self::K * v1, x - Self::K * v1 - v2]
    }
}

/// What is left after a frame, for each of the things that take time.
#[derive(Debug, Clone, Copy)]
struct Times {
    attack: f64,
    release: f64,
    release_ms: f64,
    /// Eight times the release.
    glue_release: f64,
    glue_charge: f64,
    opto_memory: f64,
}

impl Times {
    #[nonblocking]
    fn of(c: &Compression, rate: f64) -> Self {
        Self {
            attack: keep(c.attack_ms / 1000.0, rate),
            release: keep(c.release_ms / 1000.0, rate),
            release_ms: c.release_ms,
            glue_release: keep(8.0 * c.release_ms / 1000.0, rate),
            glue_charge: keep(0.3, rate),
            opto_memory: keep(2.0, rate),
        }
    }
}

/// How far down one character is. All in dB, above 0.
#[derive(Debug, Clone, Copy)]
struct Voice {
    character: Character,
    /// Rises at once, falls at the release time.
    fast: f64,
    slow: f64,
    /// How hard [`Character::Opto`] has been working lately: 0 to 1.
    memory: f64,
    now: f64,
}

impl Voice {
    /// Starts out being `now` down.
    #[nonblocking]
    fn new(character: Character, now: f64) -> Self {
        Self {
            character,
            fast: now,
            slow: now,
            memory: 0.0,
            now,
        }
    }

    /// `peak` and `average` are squares, on the scale of a sine's peak.
    #[inline]
    #[nonblocking]
    fn next(&mut self, peak: f64, average: f64, values: &Values, times: &Times, rate: f64) {
        let power = if self.character == Character::Fet {
            peak
        } else {
            average
        };
        let level_db = 10.0 * power.max(1.0e-20).log10();
        let over = level_db - values.threshold_db;
        let want = reduction_db(over, values.slope, self.character.knee_db());
        if want == 0.0 && self.fast == 0.0 && self.slow == 0.0 && self.now == 0.0 {
            self.memory *= times.opto_memory;
            return;
        }

        let fall = |from: f64, keep: f64| {
            let to = want + (from - want) * keep;
            if to - want < SNAP_DB {
                want
            } else {
                to
            }
        };
        self.fast = fall(self.fast, times.release);
        let aim = match self.character {
            Character::Vca | Character::Fet => self.fast,
            Character::Opto => {
                let lately = (self.now / 10.0).min(1.0);
                self.memory = lately + (self.memory - lately) * times.opto_memory;
                if self.slow > want {
                    let ms = times.release_ms * (8.0 + 40.0 * self.memory);
                    let ms = ms.min(OPTO_LONGEST_MS.max(times.release_ms));
                    // Close enough to `exp` for times this long.
                    let keep = 1.0 - 1000.0 / (ms * rate);
                    self.slow = fall(self.slow, keep);
                } else {
                    self.slow = want;
                }
                0.5 * (self.fast + self.slow)
            }
            Character::BusGlue => {
                self.slow = if self.slow > want {
                    fall(self.slow, times.glue_release)
                } else {
                    want + (self.slow - want) * times.glue_charge
                };
                self.fast.max(self.slow)
            }
        };
        self.now = aim + (self.now - aim) * times.attack;
        if (self.now - aim).abs() < SNAP_DB {
            self.now = aim;
        }
    }
}

/// The channel compressor. It allocates nothing, and all of it may be called
/// on the audio thread.
///
/// A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct Compressor {
    rate: SampleRate,
    settings: Compression,
    times: Times,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    cut: LowCut,
    /// Mean square of the louder side.
    power: f64,
    average: f64,
    now: Voice,
    old: Voice,
    /// Frames of a crossfade from `old` to `now`, and how many are left.
    fade: usize,
    fading: usize,
    /// The gain of the last frame, without makeup, and the lowest one, in dB.
    reduction: f64,
    most: f64,
}

impl Compressor {
    pub fn new(rate: SampleRate, settings: Compression) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        let voice = Voice::new(settings.character, 0.0);
        Self {
            rate,
            settings,
            times: Times::of(&settings, sr),
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            cut: LowCut::new(values.octave, sr),
            power: 0.0,
            average: 1.0 - keep(AVERAGE_SECS, sr),
            now: voice,
            old: voice,
            fade: (CROSSFADE_SECS * sr).round() as usize,
            fading: 0,
            reduction: 0.0,
            most: 0.0,
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: Compression) {
        self.settings = settings.sane();
        self.times = Times::of(&self.settings, self.rate.as_f64());
        self.target = Values::of(&self.settings);
        self.switch();
    }

    /// Starts a crossfade if the character is not the one wanted, unless one
    /// is under way, which ends first.
    #[nonblocking]
    fn switch(&mut self) {
        if self.fading == 0 && self.now.character != self.settings.character {
            self.old = self.now;
            self.now = Voice::new(self.settings.character, self.old.now);
            self.fading = self.fade;
        }
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> Compression {
        self.settings
    }

    /// How far the sound is being turned down right now, without the makeup
    /// gain, in dB: 0 or below.
    #[nonblocking]
    pub fn reduction_db(&self) -> f64 {
        0.0 - self.reduction
    }

    /// The most it was turned down since this was last asked, or since the
    /// start, in dB: 0 or below.
    #[nonblocking]
    pub fn take_reduction_db(&mut self) -> f64 {
        0.0 - std::mem::replace(&mut self.most, 0.0)
    }

    /// The gain for a frame, in dB.
    #[inline]
    #[nonblocking]
    fn next(&mut self, frame: [f64; 2]) -> f64 {
        let sr = self.rate.as_f64();
        if self.values != self.target {
            let octave = self.values.octave;
            self.lead.approach(&self.target, self.glide);
            self.values.approach(&self.lead, self.glide);
            if self.values.octave != octave {
                self.cut.tune(self.values.octave, sr);
            }
        }
        let [l, r] = [0, 1].map(|side| self.cut.next(side, frame[side]).abs());
        let peak = l.max(r) * l.max(r);
        self.power += (peak - self.power) * self.average;
        if self.power < 1.0e-30 {
            self.power = 0.0;
        }

        let average = 2.0 * self.power;
        self.now.next(peak, average, &self.values, &self.times, sr);
        let mut down = self.now.now;
        if self.fading > 0 {
            self.old.next(peak, average, &self.values, &self.times, sr);
            let left = self.fading as f64 / (self.fade + 1) as f64;
            down += (self.old.now - down) * left;
            self.fading -= 1;
            self.switch();
        }
        self.reduction = down * self.values.amount;
        self.most = self.most.max(self.reduction);
        self.values.makeup_db * self.values.amount - self.reduction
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
            let frame = [f64::from(*l), f64::from(*r)];
            let gain_db = self.next(frame);
            if gain_db != 0.0 {
                let gain = (gain_db * (std::f64::consts::LN_10 / 20.0)).exp();
                *l = (frame[0] * gain) as f32;
                *r = (frame[1] * gain) as f32;
            }
        }
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        let sr = self.rate.as_f64();
        self.lead = self.target;
        self.values = self.target;
        self.cut = LowCut::new(self.values.octave, sr);
        self.power = 0.0;
        self.now = Voice::new(self.settings.character, 0.0);
        self.fading = 0;
        self.reduction = 0.0;
        self.most = 0.0;
    }
}
