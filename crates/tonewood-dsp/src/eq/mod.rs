//! The channel EQ (Spec Section 6.2): up to 12 bands, each of which can also
//! react to the sound, and act on the middle or the sides alone.
//!
//! It adds no latency. Bands at 0 dB, off, or at rest leave the audio bit for
//! bit as it was. Every setting may change at any time: values glide, and
//! switches (kind, slope, placement, on/off, solo) crossfade over 10 ms. All
//! of it is timed by the frames processed, never by the block size.

use std::f64::consts::PI;

use rtsan_standalone::nonblocking;

use crate::SampleRate;

mod design;
mod note;

use design::Coefs;
pub use note::Note;

pub const MAX_EQ_BANDS: usize = 12;
/// Settings outside these are moved to the nearest one inside.
pub const EQ_HZ: [f64; 2] = [10.0, 20_000.0];
pub const EQ_GAIN_DB: [f64; 2] = [-30.0, 30.0];
pub const EQ_Q: [f64; 2] = [0.1, 40.0];

/// Second-order filters in a row: 12 dB per octave each.
const MAX_STAGES: usize = 8;
/// Settings are looked at this often while they move, and filters glide in
/// between.
const STEP: usize = 16;
/// Time constant of each of the two halves of a value's glide: one follows the
/// other, so that it neither starts nor ends with a kink.
const GLIDE_SECS: f64 = 0.003;
const CROSSFADE_SECS: f64 = 0.01;
/// Around a threshold, dynamics set in over this many dB.
const KNEE_DB: f64 = 6.0;
/// Frames handled at a time.
const CHUNK: usize = 64;

/// What a band does to the spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandKind {
    Bell,
    LowShelf,
    HighShelf,
    /// Lifts everything above the frequency by the gain and lowers everything
    /// below it by as much.
    Tilt,
    Notch,
    /// Takes away the lows, `slope` in dB per octave: 12 to 96, in twelves.
    LowCut {
        slope: u8,
    },
    /// Takes away the highs.
    HighCut {
        slope: u8,
    },
}

impl BandKind {
    fn has_gain(self) -> bool {
        matches!(
            self,
            Self::Bell | Self::LowShelf | Self::HighShelf | Self::Tilt
        )
    }

    /// The part of the spectrum the band is about.
    #[nonblocking]
    fn region(self) -> Region {
        match self {
            Self::Bell | Self::Notch => Region::Around,
            Self::LowShelf | Self::LowCut { .. } => Region::Below,
            Self::HighShelf | Self::HighCut { .. } | Self::Tilt => Region::Above,
        }
    }
}

/// What a band acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    #[default]
    Stereo,
    /// What both sides have in common.
    Mid,
    /// What differs between them.
    Side,
}

/// Makes a band with a gain react to the level within its own range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dynamics {
    /// The level, as the peak of a sine, above which the gain starts to move.
    pub threshold_db: f64,
    /// How much of what is above the threshold moves the gain: at 4, 8 dB
    /// above it move the gain by 6 dB, as in a 4:1 compressor. 1 and up.
    pub ratio: f64,
    /// The most the gain moves: below 0, loud passages are turned down
    /// (compression), above 0, up (expansion).
    pub range_db: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
}

impl Dynamics {
    /// How far a level moves the gain, in dB.
    #[nonblocking]
    pub fn offset_db(&self, level_db: f64) -> f64 {
        let over = level_db - self.threshold_db;
        let over = if over <= -KNEE_DB / 2.0 {
            return 0.0;
        } else if over < KNEE_DB / 2.0 {
            (over + KNEE_DB / 2.0).powi(2) / (2.0 * KNEE_DB)
        } else {
            over
        };
        let moved = over * (1.0 - 1.0 / self.ratio);
        moved.min(self.range_db.abs()).copysign(self.range_db)
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            threshold_db: within(self.threshold_db, [-90.0, 12.0], 0.0),
            ratio: within(self.ratio, [1.0, 100.0], 1.0),
            range_db: within(self.range_db, EQ_GAIN_DB, 0.0),
            attack_ms: within(self.attack_ms, [0.1, 1000.0], 10.0),
            release_ms: within(self.release_ms, [1.0, 5000.0], 100.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub on: bool,
    pub kind: BandKind,
    pub placement: Placement,
    pub hz: f64,
    /// Ignored by cuts and notches.
    pub gain_db: f64,
    /// Narrowness of bells and notches, steepness of shelves and tilts, and
    /// resonance of cuts: 0.707 is neutral for the last three.
    pub q: f64,
    /// Ignored by cuts and notches.
    pub dynamics: Option<Dynamics>,
}

impl Default for Band {
    /// A bell at 1 kHz that is switched off.
    fn default() -> Self {
        Self {
            on: false,
            kind: BandKind::Bell,
            placement: Placement::Stereo,
            hz: 1000.0,
            gain_db: 0.0,
            q: std::f64::consts::FRAC_1_SQRT_2,
            dynamics: None,
        }
    }
}

impl Band {
    pub fn new(kind: BandKind, hz: f64, gain_db: f64, q: f64) -> Self {
        Self {
            on: true,
            kind,
            hz,
            gain_db,
            q,
            ..Self::default()
        }
    }

    /// The band's gain in dB at `hz`, for drawing, with its dynamics having
    /// moved it by `offset_db`. This is the curve of the filters that run, not
    /// of an ideal one.
    pub fn response_db(&self, hz: f64, offset_db: f64, rate: SampleRate) -> f64 {
        if !self.on {
            return 0.0;
        }
        let band = self.sane();
        let values = Values::of(&band);
        let shape = Shape::Eq(band.kind);
        let w = 2.0 * PI * hz / rate.as_f64();
        let power: f64 = (0..shape.stages())
            .map(|i| {
                shape
                    .design(i, values, offset_db, rate.as_f64())
                    .power_at(w)
            })
            .product();
        10.0 * power.log10()
    }

    #[nonblocking]
    fn sane(self) -> Self {
        let stages = |slope: u8| 12 * (slope / 12).clamp(1, MAX_STAGES as u8);
        Self {
            kind: match self.kind {
                BandKind::LowCut { slope } => BandKind::LowCut {
                    slope: stages(slope),
                },
                BandKind::HighCut { slope } => BandKind::HighCut {
                    slope: stages(slope),
                },
                kind => kind,
            },
            hz: within(self.hz, EQ_HZ, 1000.0),
            gain_db: within(self.gain_db, EQ_GAIN_DB, 0.0),
            q: within(self.q, EQ_Q, std::f64::consts::FRAC_1_SQRT_2),
            dynamics: self.dynamics.map(Dynamics::sane),
            ..self
        }
    }
}

#[nonblocking]
fn within(value: f64, [low, high]: [f64; 2], otherwise: f64) -> f64 {
    if value.is_nan() {
        otherwise
    } else {
        value.clamp(low, high)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    Below,
    Around,
    Above,
}

impl Region {
    #[nonblocking]
    fn design(self, w: f64, q: f64) -> Coefs {
        match self {
            Self::Below => design::low_pass(w, std::f64::consts::FRAC_1_SQRT_2),
            Self::Around => design::band_pass(w, q),
            Self::Above => design::high_pass(w, std::f64::consts::FRAC_1_SQRT_2),
        }
    }
}

/// What changes by crossfading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Through,
    Eq(BandKind),
    /// Only this part of the spectrum, to find what a band is about.
    Solo(Region),
}

impl Shape {
    #[nonblocking]
    fn stages(self) -> usize {
        match self {
            Self::Through => 0,
            Self::Eq(BandKind::LowCut { slope } | BandKind::HighCut { slope }) => {
                usize::from(slope) / 12
            }
            _ => 1,
        }
    }

    /// Stage `i`, with the gain moved by `offset_db`.
    #[nonblocking]
    fn design(self, i: usize, values: Values, offset_db: f64, rate: f64) -> Coefs {
        let w = 2.0 * PI * values.octave.exp2() / rate;
        let q = values.q.exp2();
        let gain = values.gain_db + offset_db;
        // The sharpest stage carries the resonance.
        let cut_q = |stages| {
            let flat = design::butterworth_q(i, stages);
            if i == 0 {
                flat * q * std::f64::consts::SQRT_2
            } else {
                flat
            }
        };
        match self {
            Self::Through => Coefs::THROUGH,
            Self::Solo(region) => region.design(w, q),
            Self::Eq(kind) => match kind {
                BandKind::Bell => design::bell(w, gain, q),
                BandKind::LowShelf => design::low_shelf(w, gain, q),
                BandKind::HighShelf => design::high_shelf(w, gain, q),
                BandKind::Tilt => design::tilt(w, gain, q),
                BandKind::Notch => design::notch(w, q),
                BandKind::LowCut { .. } => design::high_pass(w, cut_q(self.stages())),
                BandKind::HighCut { .. } => design::low_pass(w, cut_q(self.stages())),
            },
        }
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// Base-2 logarithms of the frequency and of Q.
    octave: f64,
    q: f64,
    gain_db: f64,
}

impl Values {
    #[nonblocking]
    fn of(band: &Band) -> Self {
        Self {
            octave: band.hz.log2(),
            q: band.q.log2(),
            gain_db: if band.kind.has_gain() {
                band.gain_db
            } else {
                0.0
            },
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: Self, keep: f64) {
        let left = [
            to.octave - self.octave,
            to.q - self.q,
            to.gain_db - self.gain_db,
        ];
        if left.iter().all(|x| x.abs() < 1.0e-4) {
            *self = to;
        } else {
            self.octave = to.octave - left[0] * keep;
            self.q = to.q - left[1] * keep;
            self.gain_db = to.gain_db - left[2] * keep;
        }
    }
}

/// A filter on its way from one setting to another.
#[derive(Debug, Clone, Copy)]
struct Stage {
    now: Coefs,
    to: Coefs,
    /// What `g`, `k` and the output weights move by in a frame.
    step: Coefs,
    moving: bool,
    solved: [f64; 3],
    state: [[f64; 2]; 2],
}

impl Stage {
    #[nonblocking]
    fn at(coefs: Coefs) -> Self {
        Self {
            now: coefs,
            to: coefs,
            step: coefs,
            moving: false,
            solved: Self::solve(coefs),
            state: [[0.0; 2]; 2],
        }
    }

    #[inline]
    #[nonblocking]
    fn solve(Coefs { g, k, .. }: Coefs) -> [f64; 3] {
        let a = 1.0 / (1.0 + g * (g + k));
        [a, g * a, g * g * a]
    }

    /// Glides to `to` over the next [`STEP`] frames.
    #[nonblocking]
    fn glide(&mut self, to: Coefs) {
        // Arrive exactly at the end of the last glide first.
        self.now = self.to;
        self.moving = to != self.now;
        if self.moving {
            let by = 1.0 / STEP as f64;
            let (now, mut m) = (self.now, [0.0; 3]);
            for (m, (to, now)) in m.iter_mut().zip(to.m.iter().zip(now.m)) {
                *m = (to - now) * by;
            }
            self.step = Coefs {
                g: (to.g - now.g) * by,
                k: (to.k - now.k) * by,
                m,
            };
            self.to = to;
        } else {
            self.solved = Self::solve(to);
        }
        // Keeps what has died away from becoming slow, and bad input out.
        for v in self.state.iter_mut().flatten() {
            if !v.is_finite() || v.abs() < 1.0e-30 {
                *v = 0.0;
            }
        }
    }

    #[inline]
    #[nonblocking]
    fn advance(&mut self) {
        if self.moving {
            self.now.g += self.step.g;
            self.now.k += self.step.k;
            for (m, step) in self.now.m.iter_mut().zip(self.step.m) {
                *m += step;
            }
            self.solved = Self::solve(self.now);
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, side: usize, x: f64) -> f64 {
        let [a1, a2, a3] = self.solved;
        let [s1, s2] = self.state[side];
        let v3 = x - s2;
        let v1 = a1 * s1 + a2 * v3;
        let v2 = s2 + a2 * s1 + a3 * v3;
        self.state[side] = [2.0 * v1 - s1, 2.0 * v2 - s2];
        let [m0, m1, m2] = self.now.m;
        m0 * x + m1 * v1 + m2 * v2
    }
}

/// Measures the level in a band's range and moves its gain.
#[derive(Debug, Clone, Copy)]
struct Follower {
    region: Region,
    filter: Stage,
    /// Mean square, over two periods of the band's frequency or so.
    power: f64,
    follow: f64,
    offset_db: f64,
}

impl Follower {
    #[nonblocking]
    fn new(region: Region) -> Self {
        Self {
            region,
            filter: Stage::at(Coefs::THROUGH),
            power: 0.0,
            follow: 0.0,
            offset_db: 0.0,
        }
    }

    #[nonblocking]
    fn forget(&mut self) {
        self.filter.state = [[0.0; 2]; 2];
        self.power = 0.0;
    }

    #[nonblocking]
    fn step(&mut self, dynamics: Option<Dynamics>, rate: f64) {
        let level_db = 10.0 * (2.0 * self.power).max(1.0e-20).log10();
        let (want, attack, release) = dynamics.map_or((0.0, 10.0, 100.0), |d| {
            (d.offset_db(level_db), d.attack_ms, d.release_ms)
        });
        let ms = if want.abs() > self.offset_db.abs() {
            attack
        } else {
            release
        };
        let keep = (-(STEP as f64) * 1000.0 / (ms * rate)).exp();
        self.offset_db = want + (self.offset_db - want) * keep;
        if (self.offset_db - want).abs() < 1.0e-3 {
            self.offset_db = want;
        }
    }

    #[nonblocking]
    fn tune(&mut self, values: Values, rate: f64) {
        let hz = values.octave.exp2();
        let to = self.region.design(2.0 * PI * hz / rate, values.q.exp2());
        self.filter.glide(to);
        self.follow = 1.0 - (-1.0 / ((2.0 / hz).clamp(0.002, 0.02) * rate)).exp();
    }

    #[inline]
    #[nonblocking]
    fn hear(&mut self, [a, b]: [f64; 2]) {
        self.filter.advance();
        let loudest = self
            .filter
            .next(0, a)
            .abs()
            .max(self.filter.next(1, b).abs());
        self.power += (loudest * loudest - self.power) * self.follow;
    }
}

/// The part of `x` that `placement` is about, with nothing in the second place
/// unless it is both sides.
#[inline]
#[nonblocking]
fn part([l, r]: [f64; 2], placement: Placement) -> [f64; 2] {
    match placement {
        Placement::Stereo => [l, r],
        Placement::Mid => [0.5 * (l + r), 0.0],
        Placement::Side => [0.5 * (l - r), 0.0],
    }
}

/// One band in one shape, with everything it remembers.
#[derive(Debug, Clone, Copy)]
struct Voice {
    shape: Shape,
    placement: Placement,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    dynamics: Option<Dynamics>,
    follower: Follower,
    stages: [Stage; MAX_STAGES],
    /// What the filters were last designed for, with the dynamic offset.
    designed: (Values, f64),
    /// Frames until the settings are looked at again.
    wait: usize,
}

/// What a voice is asked to be.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Setting {
    shape: Shape,
    placement: Placement,
    values: Values,
    dynamics: Option<Dynamics>,
}

impl Setting {
    /// `band` has to be sane.
    #[nonblocking]
    fn eq(band: &Band) -> Self {
        let shape = if band.on {
            Shape::Eq(band.kind)
        } else {
            Shape::Through
        };
        Self {
            shape,
            placement: band.placement,
            values: Values::of(band),
            dynamics: band.dynamics.filter(|_| band.on && band.kind.has_gain()),
        }
    }

    #[nonblocking]
    fn solo(band: Option<&Band>) -> Self {
        let mut setting = Self::eq(band.unwrap_or(&Band::default()));
        setting.shape = match band {
            Some(band) => Shape::Solo(band.kind.region()),
            None => Shape::Through,
        };
        setting.dynamics = None;
        setting
    }
}

impl Voice {
    /// Starts out settled, having heard nothing.
    #[nonblocking]
    fn new(setting: Setting, rate: f64) -> Self {
        let region = match setting.shape {
            Shape::Eq(kind) => kind.region(),
            _ => Region::Around,
        };
        let mut voice = Self {
            shape: setting.shape,
            placement: setting.placement,
            target: setting.values,
            lead: setting.values,
            values: setting.values,
            dynamics: setting.dynamics,
            follower: Follower::new(region),
            stages: [Stage::at(Coefs::THROUGH); MAX_STAGES],
            designed: (setting.values, 0.0),
            wait: 0,
        };
        for i in 0..voice.shape.stages() {
            voice.stages[i] = Stage::at(voice.shape.design(i, voice.values, 0.0, rate));
        }
        voice.follower.filter = Stage::at(region.design(
            2.0 * PI * voice.values.octave.exp2() / rate,
            voice.values.q.exp2(),
        ));
        voice
    }

    #[nonblocking]
    fn fits(&self, setting: &Setting) -> bool {
        self.shape == setting.shape
            && (self.placement == setting.placement || self.shape == Shape::Through)
    }

    /// Glides to a setting that fits.
    #[nonblocking]
    fn aim(&mut self, setting: &Setting) {
        if self.shape == Shape::Through {
            return;
        }
        // At rest, a change begins with the very next frame. A glide under way
        // takes it up when its step ends.
        let resting = self.glided() && !self.stages[0].moving;
        if self.target != setting.values && resting {
            self.wait = 0;
        }
        if setting.dynamics.is_some() && !self.follows() {
            self.follower.forget();
        }
        self.target = setting.values;
        self.dynamics = setting.dynamics;
    }

    #[nonblocking]
    fn glided(&self) -> bool {
        self.lead == self.target && self.values == self.target
    }

    /// Whether the level has to be measured.
    #[inline]
    #[nonblocking]
    fn follows(&self) -> bool {
        self.dynamics.is_some() || self.follower.offset_db != 0.0
    }

    #[nonblocking]
    fn control(&mut self, rate: f64) {
        let keep = (-(STEP as f64) / (GLIDE_SECS * rate)).exp();
        if !self.glided() {
            self.lead.approach(self.target, keep);
            self.values.approach(self.lead, keep);
        }
        if self.follows() {
            self.follower.step(self.dynamics, rate);
            self.follower.tune(self.values, rate);
        }
        let wanted = (self.values, self.follower.offset_db);
        let changed = wanted != self.designed;
        self.designed = wanted;
        for i in 0..self.shape.stages() {
            let to = if changed {
                self.shape.design(i, wanted.0, wanted.1, rate)
            } else {
                self.stages[i].to
            };
            self.stages[i].glide(to);
        }
    }

    /// Replaces `audio`; `key` is what the EQ was given for the same frames.
    #[nonblocking]
    fn process(&mut self, key: &[[f64; 2]], audio: &mut [[f64; 2]], rate: f64) {
        let count = self.shape.stages();
        if count == 0 {
            return;
        }
        let mut at = 0;
        while at < audio.len() {
            if self.wait == 0 {
                self.control(rate);
                self.wait = STEP;
            }
            let end = audio.len().min(at + self.wait);
            self.wait -= end - at;
            if self.follows() {
                for &key in &key[at..end] {
                    self.follower.hear(part(key, self.placement));
                }
            }
            let run = &mut audio[at..end];
            let stages = &mut self.stages[..count];
            match self.placement {
                Placement::Stereo => {
                    for stage in stages {
                        for x in run.iter_mut() {
                            stage.advance();
                            *x = [stage.next(0, x[0]), stage.next(1, x[1])];
                        }
                    }
                }
                placement => {
                    let solo = matches!(self.shape, Shape::Solo(_));
                    let sign = if placement == Placement::Mid {
                        1.0
                    } else {
                        -1.0
                    };
                    for x in run.iter_mut() {
                        let [before, _] = part(*x, placement);
                        let mut y = before;
                        for stage in stages.iter_mut() {
                            stage.advance();
                            y = stage.next(0, y);
                        }
                        *x = if solo {
                            [y, sign * y]
                        } else {
                            // The other half of the image is not touched.
                            let change = y - before;
                            [x[0] + change, x[1] + sign * change]
                        };
                    }
                }
            }
            at = end;
        }
    }
}

/// A band, crossfading from one voice to the next when it has to.
#[derive(Debug, Clone, Copy)]
struct Slot {
    want: Setting,
    now: Voice,
    old: Voice,
    /// Frames left of a crossfade from `old` to `now`.
    fade: usize,
}

impl Slot {
    #[nonblocking]
    fn new(setting: Setting, rate: f64) -> Self {
        let voice = Voice::new(setting, rate);
        Self {
            want: setting,
            now: voice,
            old: voice,
            fade: 0,
        }
    }

    #[nonblocking]
    fn set(&mut self, setting: Setting, rate: f64, fade: usize) {
        self.want = setting;
        if self.now.fits(&setting) {
            self.now.aim(&setting);
        } else if self.fade == 0 {
            self.old = self.now;
            self.now = Voice::new(setting, rate);
            self.fade = fade;
        }
        // Otherwise the crossfade under way ends first.
    }

    #[nonblocking]
    fn process(&mut self, key: &[[f64; 2]], audio: &mut [[f64; 2]], rate: f64, fade: usize) {
        let mut at = 0;
        while self.fade > 0 && at < audio.len() {
            let len = self.fade.min(audio.len() - at);
            let (key, audio) = (&key[at..at + len], &mut audio[at..at + len]);
            let mut old = [[0.0; 2]; CHUNK];
            let old = &mut old[..len];
            old.copy_from_slice(audio);
            self.old.process(key, old, rate);
            self.now.process(key, audio, rate);
            for (i, (new, old)) in audio.iter_mut().zip(old).enumerate() {
                let left = (self.fade - i) as f64 / (fade + 1) as f64;
                for (new, old) in new.iter_mut().zip(old) {
                    *new += (*old - *new) * left;
                }
            }
            self.fade -= len;
            at += len;
            if self.fade == 0 {
                self.set(self.want, rate, fade);
            }
        }
        self.now.process(&key[at..], &mut audio[at..], rate);
    }
}

/// The channel EQ. Everything is allocated by [`Self::new`], and everything
/// else may be called on the audio thread.
///
/// A sample that is not a number, or infinite, counts as silence.
pub struct ParametricEq {
    rate: SampleRate,
    fade: usize,
    bands: [Band; MAX_EQ_BANDS],
    slots: Box<[Slot]>,
    /// After all bands: what is heard while one of them is soloed.
    solo: Box<Slot>,
    soloed: Option<usize>,
}

impl ParametricEq {
    /// All bands start switched off.
    pub fn new(rate: SampleRate) -> Self {
        let sr = rate.as_f64();
        let bands = [Band::default(); MAX_EQ_BANDS];
        Self {
            rate,
            fade: (CROSSFADE_SECS * sr).round() as usize,
            bands,
            slots: vec![Slot::new(Setting::eq(&bands[0]), sr); MAX_EQ_BANDS].into_boxed_slice(),
            solo: Box::new(Slot::new(Setting::solo(None), sr)),
            soloed: None,
        }
    }

    /// Changes a band from the next frame on. An index without a band is
    /// ignored.
    #[nonblocking]
    pub fn set_band(&mut self, index: usize, band: Band) {
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        let band = band.sane();
        self.bands[index] = band;
        slot.set(Setting::eq(&band), self.rate.as_f64(), self.fade);
        if self.soloed == Some(index) {
            self.set_solo(self.soloed);
        }
    }

    /// The band as it was set, with every value inside its range.
    #[nonblocking]
    pub fn band(&self, index: usize) -> Option<Band> {
        self.bands.get(index).copied()
    }

    /// Leaves only the part of the EQ's output that a band is about, or ends
    /// that. For listening while adjusting; not part of a mix.
    #[nonblocking]
    pub fn set_solo(&mut self, index: Option<usize>) {
        self.soloed = index.filter(|&i| i < MAX_EQ_BANDS);
        let setting = Setting::solo(self.soloed.map(|i| &self.bands[i]));
        self.solo.set(setting, self.rate.as_f64(), self.fade);
    }

    /// How far a band's dynamics are moving its gain, in dB.
    #[nonblocking]
    pub fn dynamic_offset_db(&self, index: usize) -> f64 {
        self.slots
            .get(index)
            .map_or(0.0, |slot| slot.now.follower.offset_db)
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let sr = self.rate.as_f64();
        for (left, right) in left.chunks_mut(CHUNK).zip(right.chunks_mut(CHUNK)) {
            let len = left.len().min(right.len());
            let mut key = [[0.0; 2]; CHUNK];
            for (key, (l, r)) in key.iter_mut().zip(left.iter().zip(right.iter())) {
                *key = [*l, *r].map(|x| if x.is_finite() { f64::from(x) } else { 0.0 });
            }
            let key = &key[..len];
            let mut audio = [[0.0; 2]; CHUNK];
            let audio = &mut audio[..len];
            audio.copy_from_slice(key);
            for slot in self.slots.iter_mut() {
                slot.process(key, audio, sr, self.fade);
            }
            self.solo.process(key, audio, sr, self.fade);
            for (out, (l, r)) in audio.iter().zip(left.iter_mut().zip(right.iter_mut())) {
                for (x, out) in [l, r].into_iter().zip(out) {
                    // Not even the sign of a zero changes for nothing.
                    if *x != *out as f32 {
                        *x = *out as f32;
                    }
                }
            }
        }
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        let sr = self.rate.as_f64();
        for slot in self.slots.iter_mut().chain([&mut *self.solo]) {
            *slot = Slot::new(slot.want, sr);
        }
    }
}
