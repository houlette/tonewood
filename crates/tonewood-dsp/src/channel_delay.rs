//! The channel's delay (Spec Section 6.3): echoes in time with the song, or of
//! any length, that step back while the part itself plays.
//!
//! The direct sound is never delayed or filtered, and while the delay is off
//! or blended out the audio stays bit for bit as it was. Every setting may
//! change at any time without a click. Echoes follow a tempo that drifts by
//! sliding along, as on tape, and one that jumps by fading over, without
//! bending the pitch. All of it is timed by the frames processed, never by the
//! block size.

use rtsan_standalone::nonblocking;

use crate::click::{MAX_BPM, MIN_BPM};
use crate::compressor::{keep, reduction_db, within, LowCut};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const DELAY_MS: [f64; 2] = [1.0, 2000.0];
pub const DELAY_FEEDBACK: [f64; 2] = [0.0, 0.95];
pub const DELAY_LOW_CUT_HZ: [f64; 2] = [20.0, 1000.0];
pub const DELAY_HIGH_CUT_HZ: [f64; 2] = [1000.0, 16_000.0];
pub const DELAY_DUCK_DB: [f64; 2] = [0.0, 24.0];
pub const DELAY_DUCK_THRESHOLD_DB: [f64; 2] = [-60.0, 0.0];
pub const DELAY_DUCK_RELEASE_MS: [f64; 2] = [20.0, 2000.0];
pub const DELAY_BLEND: [f64; 2] = [0.0, 1.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// Another time takes over within this long.
const FADE_SECS: f64 = 0.03;
/// Unless it is this close, or closer: then it slides there.
const SLIDE_SECS: f64 = 0.01;
const SLIDE_KEEP_SECS: f64 = 0.1;
/// The most it slides in a frame, in frames: bends the pitch by 17 cents.
const MAX_SLIDE: f64 = 0.01;
/// This close, in frames, is there.
const SNAP_FRAMES: f64 = 1.0e-4;
/// How long the direct sound is listened to for its level.
const AVERAGE_SECS: f64 = 0.01;
const DUCK_ATTACK_SECS: f64 = 0.01;
/// Around the threshold, ducking sets in over this many dB.
const KNEE_DB: f64 = 6.0;
/// A gain this close to where it is going, in dB, is there.
const SNAP_DB: f64 = 1.0e-4;
/// Limits what is stored, so that the echoes stay finite whatever arrives.
const MAX_FEED: f64 = 16.0;
/// -200 dBFS: echoes below this end.
const FLUSH: f64 = 1.0e-10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteLength {
    Half,
    Quarter,
    Eighth,
    Sixteenth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteFeel {
    Straight,
    /// Half as long again.
    Dotted,
    /// Three in the time of two.
    Triplet,
}

/// How many quarter notes a note lasts.
#[nonblocking]
pub(crate) fn quarters(length: NoteLength, feel: NoteFeel) -> f64 {
    let quarters = match length {
        NoteLength::Half => 2.0,
        NoteLength::Quarter => 1.0,
        NoteLength::Eighth => 0.5,
        NoteLength::Sixteenth => 0.25,
    };
    let feel = match feel {
        NoteFeel::Straight => 1.0,
        NoteFeel::Dotted => 1.5,
        NoteFeel::Triplet => 2.0 / 3.0,
    };
    quarters * feel
}

/// The time from one echo to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DelayTime {
    /// As long as a note at the song's tempo.
    Note(NoteLength, NoteFeel),
    Ms(f64),
}

/// A dotted half note.
const MOST_QUARTERS: f64 = 3.0;

impl DelayTime {
    /// With `bpm` quarter notes per minute.
    #[nonblocking]
    pub fn secs(self, bpm: f64) -> f64 {
        let (length, feel) = match self {
            Self::Ms(ms) => return within(ms, DELAY_MS, 500.0) / 1000.0,
            Self::Note(length, feel) => (length, feel),
        };
        quarters(length, feel) * 60.0 / within(bpm, [MIN_BPM, MAX_BPM], 120.0)
    }

    #[nonblocking]
    fn frames(self, bpm: f64, rate: SampleRate) -> f64 {
        (self.secs(bpm) * rate.as_f64()).round()
    }
}

/// What a [`ChannelDelay`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DelaySettings {
    pub on: bool,
    pub time: DelayTime,
    /// How loud each echo is compared with the one before.
    pub feedback: f64,
    /// Each echo has less below this than the one before...
    pub low_cut_hz: f64,
    /// ...and less above this.
    pub high_cut_hz: f64,
    /// Echoes alternate between the left, which has the first, and the right.
    pub ping_pong: bool,
    /// The most that echoes are turned down while the part plays.
    pub duck_db: f64,
    /// They are turned down as far as the part is louder than this.
    pub duck_threshold_db: f64,
    /// How quickly they come back after it.
    pub duck_release_ms: f64,
    /// From 0, only the direct sound, to 1, only the echoes.
    pub blend: f64,
}

impl Default for DelaySettings {
    fn default() -> Self {
        Self {
            on: true,
            time: DelayTime::Note(NoteLength::Eighth, NoteFeel::Dotted),
            feedback: 0.35,
            low_cut_hz: 150.0,
            high_cut_hz: 5000.0,
            ping_pong: false,
            duck_db: 9.0,
            duck_threshold_db: -36.0,
            duck_release_ms: 250.0,
            blend: 0.25,
        }
    }
}

impl DelaySettings {
    /// Seconds until the echoes of a sound are over, or 80 dB below the first.
    pub fn tail_secs(&self, bpm: f64) -> f64 {
        let c = self.sane();
        let more = if c.feedback < 1.0e-4 {
            0.0
        } else {
            (-80.0 / (20.0 * c.feedback.log10())).ceil()
        };
        // The low cut makes a sound a little longer.
        c.time.secs(bpm) * (1.0 + more) + 0.1
    }

    /// How far the echoes of a steady part this loud are turned down, in dB
    /// above 0. For drawing the curve.
    pub fn ducking_db(&self, level_db: f64) -> f64 {
        let c = self.sane();
        if c.on {
            reduction_db(level_db - c.duck_threshold_db, 1.0, KNEE_DB).min(c.duck_db)
        } else {
            0.0
        }
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            time: match self.time {
                DelayTime::Ms(ms) => DelayTime::Ms(within(ms, DELAY_MS, 500.0)),
                note => note,
            },
            feedback: within(self.feedback, DELAY_FEEDBACK, 0.0),
            low_cut_hz: within(self.low_cut_hz, DELAY_LOW_CUT_HZ, 150.0),
            high_cut_hz: within(self.high_cut_hz, DELAY_HIGH_CUT_HZ, 5000.0),
            duck_db: within(self.duck_db, DELAY_DUCK_DB, 0.0),
            duck_threshold_db: within(self.duck_threshold_db, DELAY_DUCK_THRESHOLD_DB, 0.0),
            duck_release_ms: within(self.duck_release_ms, DELAY_DUCK_RELEASE_MS, 250.0),
            blend: within(self.blend, DELAY_BLEND, 0.0),
            ..self
        }
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    amount: f64,
    blend: f64,
    feedback: f64,
    /// Base-2 logarithms of the frequencies.
    low_cut: f64,
    high_cut: f64,
    /// 1 is ping-pong.
    crossed: f64,
    duck_db: f64,
    threshold_db: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &DelaySettings) -> Self {
        Self {
            amount: f64::from(c.on),
            blend: c.blend,
            feedback: c.feedback,
            low_cut: c.low_cut_hz.log2(),
            high_cut: c.high_cut_hz.log2(),
            crossed: f64::from(c.ping_pong),
            duck_db: c.duck_db,
            threshold_db: c.duck_threshold_db,
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.amount, to.amount),
            (&mut self.blend, to.blend),
            (&mut self.feedback, to.feedback),
            (&mut self.low_cut, to.low_cut),
            (&mut self.high_cut, to.high_cut),
            (&mut self.crossed, to.crossed),
            (&mut self.duck_db, to.duck_db),
            (&mut self.threshold_db, to.threshold_db),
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

/// The last seconds of both sides.
pub(crate) struct Memory {
    frames: Box<[[f32; 2]]>,
    pos: usize,
    /// How many frames are not from before it was cleared, which makes
    /// clearing take no time.
    pub(crate) held: usize,
}

impl Memory {
    pub(crate) fn new(frames: usize) -> Self {
        Self {
            frames: vec![[0.0; 2]; frames].into_boxed_slice(),
            pos: 0,
            held: 0,
        }
    }

    #[inline]
    #[nonblocking]
    pub(crate) fn push(&mut self, frame: [f32; 2]) {
        self.frames[self.pos] = frame;
        self.pos += 1;
        if self.pos == self.frames.len() {
            self.pos = 0;
        }
        self.held = (self.held + 1).min(self.frames.len());
    }

    /// What was pushed `age` pushes ago, from 1.
    #[inline]
    #[nonblocking]
    fn aged(&self, age: usize) -> [f64; 2] {
        if age > self.held {
            return [0.0; 2];
        }
        let at = if self.pos >= age {
            self.pos - age
        } else {
            self.pos + self.frames.len() - age
        };
        self.frames[at].map(f64::from)
    }

    /// The same between two frames, from 2: a cubic through the four around.
    #[inline]
    #[nonblocking]
    pub(crate) fn between(&self, age: f64) -> [f64; 2] {
        let whole = age as usize;
        let t = age - whole as f64;
        if t == 0.0 {
            return self.aged(whole);
        }
        let [a, b, c, d] = [whole - 1, whole, whole + 1, whole + 2].map(|age| self.aged(age));
        [0, 1].map(|side| {
            let [a, b, c, d] = [a[side], b[side], c[side], d[side]];
            let bend = 2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a);
            b + 0.5 * t * (c - a + t * bend)
        })
    }
}

/// How far back the echoes are read, in frames.
struct Heads {
    from: f64,
    to: f64,
    faded: usize,
    fade: usize,
    /// Closer than this it slides.
    near: f64,
    slide: f64,
}

impl Heads {
    fn new(frames: f64, rate: SampleRate) -> Self {
        let sr = rate.as_f64();
        let fade = (FADE_SECS * sr) as usize;
        Self {
            from: frames,
            to: frames,
            faded: fade,
            fade,
            near: SLIDE_SECS * sr,
            slide: 1.0 - keep(SLIDE_KEEP_SECS, sr),
        }
    }

    /// The next frame, on the way to a delay of `frames`. A change during a
    /// fade waits for its end.
    #[inline]
    #[nonblocking]
    fn read(&mut self, memory: &Memory, frames: f64) -> [f64; 2] {
        if self.faded == self.fade {
            let left = frames - self.to;
            if left == 0.0 {
                return memory.between(self.to);
            }
            if left.abs() <= self.near {
                self.to = if left.abs() < SNAP_FRAMES {
                    frames
                } else {
                    self.to + (left * self.slide).clamp(-MAX_SLIDE, MAX_SLIDE)
                };
                return memory.between(self.to);
            }
            self.from = self.to;
            self.to = frames;
            self.faded = 0;
        }
        self.faded += 1;
        let share = self.faded as f64 / self.fade as f64;
        let share = share * share * (3.0 - 2.0 * share);
        let [from, to] = [self.from, self.to].map(|age| memory.between(age));
        [0, 1].map(|side| from[side] + (to[side] - from[side]) * share)
    }

    #[nonblocking]
    fn jump(&mut self, frames: f64) {
        self.from = frames;
        self.to = frames;
        self.faded = self.fade;
    }
}

/// How far the echoes are down while the part plays.
struct Ducker {
    average: f64,
    attack: f64,
    release: f64,
    /// Mean square of each side.
    powers: [f64; 2],
    /// In dB above 0.
    down: f64,
}

impl Ducker {
    fn new(release_ms: f64, rate: SampleRate) -> Self {
        let sr = rate.as_f64();
        Self {
            average: 1.0 - keep(AVERAGE_SECS, sr),
            attack: keep(DUCK_ATTACK_SECS, sr),
            release: keep(release_ms / 1000.0, sr),
            powers: [0.0; 2],
            down: 0.0,
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, direct: [f64; 2], threshold_db: f64, most_db: f64) {
        for (power, x) in self.powers.iter_mut().zip(direct) {
            *power += (x * x - *power) * self.average;
            if *power < 1.0e-30 {
                *power = 0.0;
            }
        }
        if most_db == 0.0 && self.down == 0.0 {
            return;
        }
        // On the scale of a sine's peak.
        let power = self.powers[0].max(self.powers[1]);
        let level_db = 10.0 * (2.0 * power).max(1.0e-20).log10();
        let want = reduction_db(level_db - threshold_db, 1.0, KNEE_DB).min(most_db);
        let keep = if want > self.down {
            self.attack
        } else {
            self.release
        };
        self.down = want + (self.down - want) * keep;
        if (self.down - want).abs() < SNAP_DB {
            self.down = want;
        }
    }

    #[inline]
    #[nonblocking]
    fn gain(&self) -> f64 {
        if self.down == 0.0 {
            1.0
        } else {
            (self.down * (-std::f64::consts::LN_10 / 20.0)).exp()
        }
    }
}

/// The delay. All memory is allocated by [`Self::new`], and everything else
/// may be called on the audio thread.
///
/// Switching it off fades it out and forgets the echoes, and switching it on
/// starts with silence. A sample that is not a number, or infinite, counts as
/// silence.
pub struct ChannelDelay {
    rate: SampleRate,
    settings: DelaySettings,
    bpm: f64,
    frames: f64,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    memory: Memory,
    heads: Heads,
    low_cut: LowCut,
    /// What this one lets through is what the echoes lose.
    highs: LowCut,
    ducker: Ducker,
    /// Nothing is stored anywhere.
    empty: bool,
}

impl ChannelDelay {
    /// `bpm` counts quarter notes, as a song's tempo map does.
    pub fn new(rate: SampleRate, settings: DelaySettings, bpm: f64) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let bpm = within(bpm, [MIN_BPM, MAX_BPM], 120.0);
        let values = Values::of(&settings);
        let frames = settings.time.frames(bpm, rate);
        // Two more for reading between frames.
        let most = (MOST_QUARTERS * 60.0 / MIN_BPM * sr).ceil() as usize + 2;
        Self {
            rate,
            settings,
            bpm,
            frames,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            memory: Memory::new(most),
            heads: Heads::new(frames, rate),
            low_cut: LowCut::new(values.low_cut, sr),
            highs: LowCut::new(values.high_cut, sr),
            ducker: Ducker::new(settings.duck_release_ms, rate),
            empty: true,
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: DelaySettings) {
        self.settings = settings.sane();
        self.target = Values::of(&self.settings);
        self.frames = self.settings.time.frames(self.bpm, self.rate);
        self.ducker.release = keep(self.settings.duck_release_ms / 1000.0, self.rate.as_f64());
    }

    /// Follows the song's tempo, in quarter notes per minute, from the next
    /// frame on. Non-finite values are ignored.
    #[nonblocking]
    pub fn set_bpm(&mut self, bpm: f64) {
        if !bpm.is_finite() {
            return;
        }
        self.bpm = bpm.clamp(MIN_BPM, MAX_BPM);
        self.frames = self.settings.time.frames(self.bpm, self.rate);
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> DelaySettings {
        self.settings
    }

    /// How far the echoes are being turned down right now, in dB: 0 or below.
    #[nonblocking]
    pub fn ducking_db(&self) -> f64 {
        0.0 - self.ducker.down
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
                self.glide();
            }
            let v = self.values;
            if v.amount == 0.0 {
                self.clear();
                continue;
            }
            self.empty = false;

            let direct = [f64::from(*l), f64::from(*r)];
            self.ducker.next(direct, v.threshold_db, v.duck_db);
            let echo = self.heads.read(&self.memory, self.frames);

            // Ping-pong takes the middle of the part to the left, and every
            // echo to the other side.
            let middle = 0.5 * (direct[0] + direct[1]);
            let feed = [
                direct[0] + (middle - direct[0]) * v.crossed,
                direct[1] * (1.0 - v.crossed),
            ];
            let mut store = [0.0_f32; 2];
            for side in 0..2 {
                let back = echo[side] + (echo[1 - side] - echo[side]) * v.crossed;
                let x = (feed[side] * v.amount + back * v.feedback).clamp(-MAX_FEED, MAX_FEED);
                let x = self.low_cut.next(side, x);
                let [corner, above] = self.highs.split(side, x);
                let x = x - corner - above;
                if x.abs() >= FLUSH {
                    store[side] = x as f32;
                }
            }
            self.memory.push(store);

            let blend = v.blend * v.amount;
            if blend == 0.0 {
                continue;
            }
            let gain = self.ducker.gain() * blend;
            for (side, x) in [l, r].into_iter().enumerate() {
                *x = (direct[side] * (1.0 - blend) + echo[side] * gain) as f32;
            }
        }
    }

    #[nonblocking]
    fn glide(&mut self) {
        let before = self.values;
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        let sr = self.rate.as_f64();
        if self.values.low_cut != before.low_cut {
            self.low_cut.tune(self.values.low_cut, sr);
        }
        if self.values.high_cut != before.high_cut {
            self.highs.tune(self.values.high_cut, sr);
        }
    }

    #[nonblocking]
    fn clear(&mut self) {
        // The time may change while it is off.
        self.heads.jump(self.frames);
        if self.empty {
            return;
        }
        self.empty = true;
        let sr = self.rate.as_f64();
        self.low_cut = LowCut::new(self.values.low_cut, sr);
        self.highs = LowCut::new(self.values.high_cut, sr);
        self.memory.held = 0;
        self.ducker.powers = [0.0; 2];
        self.ducker.down = 0.0;
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.lead = self.target;
        self.values = self.target;
        // Retunes the filters as well.
        self.empty = false;
        self.clear();
    }
}
