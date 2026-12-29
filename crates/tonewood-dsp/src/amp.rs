//! Guitar and bass amps (Spec Section 6.3): a chain of tube-like stages that
//! overdrive one another, with bass, mid and treble before the last one.
//!
//! An amp is no speaker. What comes out here is bright and buzzy, as at the
//! output of a real amp: a speaker cabinet belongs after it.
//!
//! These are simple stages voiced for a purpose, not models of particular
//! amps: there is no power supply that sags, no hum and no noise. Everything
//! from the first stage to the last happens at 8 times the sample rate (4
//! times at 88.2 and 96 kHz), as in the saturation, so that few overtones come
//! back as wrong notes.
//!
//! Each side is played through an amp of its own. Switched off, the audio is
//! delayed by [`Amp::latency_frames`] and otherwise stays bit for bit. Every
//! setting may change at any time: values glide, and switches (kind of amp,
//! on/off) crossfade. All of it is timed by the frames processed, never by the
//! block size.

use std::f64::consts::{PI, TAU};

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::oversample::{settled, tanh, Points, Weights, LATENCY, LOUDEST, MAX_POINTS, TAPS};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const AMP_GAIN: [f64; 2] = [0.0, 10.0];
pub const AMP_TONE_DB: [f64; 2] = [-12.0, 12.0];
pub const AMP_OUTPUT_DB: [f64; 2] = [-24.0, 24.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// An amp that starts up is heard once its filters have mostly settled.
const WARM_UP_SECS: f64 = 0.01;
/// The last stage bends at full scale. This brings it to -6 dBFS, to leave
/// room for the speaker after it.
const LEVEL: f64 = 0.5;
/// What the last stage is driven by, on top of the ones before it.
const POWER_DB: f64 = 6.0;
/// Below this, the offset that is left after the last stage is taken out.
const OFFSET_HZ: f64 = 8.0;
const NEPERS_PER_DB: f64 = std::f64::consts::LN_10 / 20.0;
const KINDS: usize = AmpKind::ALL.len();

/// Which amp an [`Amp`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AmpKind {
    /// Stays clean for long, with scooped mids and bright highs. Turned up, it
    /// breaks up when played hard.
    #[default]
    Clean,
    /// Forward mids and an overdrive that follows the playing.
    Crunch,
    /// Three stages for long, singing distortion, with tight lows.
    Lead,
    /// For bass: keeps the lowest notes whole and growls when turned up.
    Bass,
}

impl AmpKind {
    pub const ALL: [Self; 4] = [Self::Clean, Self::Crunch, Self::Lead, Self::Bass];

    #[nonblocking]
    fn voice(self) -> &'static Voice {
        match self {
            Self::Clean => &Voice {
                stages: 1,
                gain_db: [0.0, 24.0],
                low_cut_hz: 60.0,
                coupling_hz: 20.0,
                high_cut_hz: 10_000.0,
                bias: 0.2,
                tone_hz: [160.0, 500.0, 2500.0],
                tone_db: [2.0, -5.0, 3.0],
            },
            Self::Crunch => &Voice {
                stages: 2,
                gain_db: [12.0, 40.0],
                low_cut_hz: 110.0,
                coupling_hz: 30.0,
                high_cut_hz: 7000.0,
                bias: 0.25,
                tone_hz: [160.0, 700.0, 2200.0],
                tone_db: [0.0, 3.0, 1.0],
            },
            Self::Lead => &Voice {
                stages: 3,
                gain_db: [30.0, 60.0],
                low_cut_hz: 180.0,
                coupling_hz: 40.0,
                high_cut_hz: 6000.0,
                bias: 0.2,
                tone_hz: [140.0, 800.0, 2200.0],
                tone_db: [3.0, 2.0, 1.0],
            },
            Self::Bass => &Voice {
                stages: 2,
                gain_db: [0.0, 30.0],
                low_cut_hz: 20.0,
                coupling_hz: 8.0,
                high_cut_hz: 5000.0,
                bias: 0.15,
                tone_hz: [90.0, 450.0, 1800.0],
                tone_db: [2.0, -2.0, 1.0],
            },
        }
    }
}

const MAX_STAGES: usize = 3;

/// What makes one amp different from another.
#[derive(Debug)]
struct Voice {
    /// Before the last one, which all of them have.
    stages: usize,
    /// Of these stages together, with the gain at 0 and at 10.
    gain_db: [f64; 2],
    /// How far down the first stage hears.
    low_cut_hz: f64,
    /// The same for the stages after it: this is what takes out the offsets.
    coupling_hz: f64,
    /// After each stage but the last.
    high_cut_hz: f64,
    /// How lopsided the curves are, all but the last.
    bias: f64,
    /// Corner of the bass, middle of the mids, corner of the treble.
    tone_hz: [f64; 3],
    /// Where the tone controls are when they are set to 0.
    tone_db: [f64; 3],
}

/// What an [`Amp`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmpSettings {
    pub on: bool,
    pub kind: AmpKind,
    /// From 0 to 10. What it does depends on the amp: 0 on the lead amp has
    /// more overdrive than 10 on the clean one.
    pub gain: f64,
    /// These come before the last stage, so they also change how hard that one
    /// is driven. 0 is how the amp is meant to be.
    pub bass_db: f64,
    pub mid_db: f64,
    pub treble_db: f64,
    /// Turns everything up or down, without any overdrive.
    pub output_db: f64,
}

impl Default for AmpSettings {
    fn default() -> Self {
        Self {
            on: true,
            kind: AmpKind::Clean,
            gain: 4.0,
            bass_db: 0.0,
            mid_db: 0.0,
            treble_db: 0.0,
            output_db: 0.0,
        }
    }
}

impl AmpSettings {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            gain: within(self.gain, AMP_GAIN, 0.0),
            bass_db: within(self.bass_db, AMP_TONE_DB, 0.0),
            mid_db: within(self.mid_db, AMP_TONE_DB, 0.0),
            treble_db: within(self.treble_db, AMP_TONE_DB, 0.0),
            output_db: within(self.output_db, AMP_OUTPUT_DB, 0.0),
            ..self
        }
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    on: f64,
    /// How much there is of each amp.
    amounts: [f64; KINDS],
    gain: f64,
    tone_db: [f64; 3],
    output_db: f64,
}

impl Values {
    #[nonblocking]
    fn of(s: &AmpSettings) -> Self {
        Self {
            on: f64::from(s.on),
            amounts: AmpKind::ALL.map(|k| f64::from(k == s.kind)),
            gain: s.gain,
            tone_db: [s.bass_db, s.mid_db, s.treble_db],
            output_db: s.output_db,
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let pairs = [
            (&mut self.on, to.on),
            (&mut self.gain, to.gain),
            (&mut self.output_db, to.output_db),
        ];
        let amounts = self.amounts.iter_mut().zip(to.amounts);
        let tone = self.tone_db.iter_mut().zip(to.tone_db);
        for (value, to) in pairs.into_iter().chain(amounts).chain(tone) {
            let left = to - *value;
            *value = if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            };
        }
    }
}

/// How far a first-order low pass goes towards its input at each point.
#[nonblocking]
fn step(hz: f64, rate: f64) -> f64 {
    1.0 - (-TAU * hz / rate).exp()
}

#[inline(always)]
#[nonblocking]
fn low_pass(last: &mut f64, step: f64, x: f64) -> f64 {
    *last += step * (x - *last);
    *last
}

/// The filters of a [`Voice`] at the high rate.
#[derive(Debug, Clone, Copy)]
struct Filters {
    low_cut: f64,
    coupling: f64,
    high_cut: f64,
    bass: f64,
    treble: f64,
    /// Of a state-variable filter: its frequency, damping and what follows
    /// from them.
    mid: [f64; 3],
}

impl Filters {
    fn new(voice: &Voice, rate: f64) -> Self {
        let g = (PI * voice.tone_hz[1] / rate).tan();
        // A bit over two octaves wide.
        let damping = 1.6;
        Self {
            low_cut: step(voice.low_cut_hz, rate),
            coupling: step(voice.coupling_hz, rate),
            high_cut: step(voice.high_cut_hz, rate),
            bass: step(voice.tone_hz[0], rate),
            treble: step(voice.tone_hz[2], rate),
            mid: [g, damping, 1.0 / (1.0 + g * (g + damping))],
        }
    }
}

/// What the current settings make of a [`Voice`].
#[derive(Debug, Clone, Copy)]
struct Gains {
    /// Of each stage before the last.
    stage: f64,
    /// How much more than all of it there is of bass, mids and treble.
    tone: [f64; 3],
}

impl Gains {
    const NONE: Self = Self {
        stage: 1.0,
        tone: [0.0; 3],
    };

    #[nonblocking]
    fn new(voice: &Voice, values: &Values) -> Self {
        let [low, high] = voice.gain_db;
        let all = low + (high - low) * values.gain / AMP_GAIN[1];
        let mut tone = voice.tone_db;
        for (own, set) in tone.iter_mut().zip(values.tone_db) {
            *own = ((*own + set) * NEPERS_PER_DB).exp_m1();
        }
        Self {
            stage: (all / voice.stages as f64 * NEPERS_PER_DB).exp(),
            tone,
        }
    }
}

/// One side of one amp.
#[derive(Debug, Clone, Copy)]
struct Side {
    /// The low cut before and the high cut after each stage.
    stages: [[f64; 2]; MAX_STAGES],
    /// Low cut, bass, mids (two) and treble before the last stage.
    tone: [f64; 5],
    offset: f64,
    /// What came out at the points after the last frames. Held twice over so
    /// that it is always in one piece.
    after: [Points; 2 * TAPS],
}

impl Side {
    const EMPTY: Self = Self {
        stages: [[0.0; 2]; MAX_STAGES],
        tone: [0.0; 5],
        offset: 0.0,
        after: [[0.0; MAX_POINTS]; 2 * TAPS],
    };
}

/// One amp, with what stays the same about it.
#[derive(Debug, Clone)]
struct Unit {
    voice: &'static Voice,
    filters: Filters,
    gains: Gains,
    running: bool,
    sides: [Side; 2],
}

impl Unit {
    /// `points` are those after the last frame but `TAPS / 2`. Returns the
    /// frame `LATENCY` before the last one.
    #[inline]
    #[nonblocking]
    fn next<const N: usize>(
        &mut self,
        side: usize,
        weights: &Weights,
        offset_step: f64,
        at: usize,
        points: &[f32; N],
    ) -> f64 {
        let side = &mut self.sides[side];
        let f = &self.filters;
        let mut v = points.map(f64::from);

        let mut low_cut = f.low_cut;
        for [low, high] in &mut side.stages[..self.voice.stages] {
            for x in &mut v {
                *x = (*x - low_pass(low, low_cut, *x)) * self.gains.stage;
            }
            // Bends one half of a wave more than the other. Its slope at 0 is 1.
            v = tanh(v).map(|t| t / (1.0 + self.voice.bias * t));
            for x in &mut v {
                *x = low_pass(high, f.high_cut, *x);
            }
            low_cut = f.coupling;
            *low = settled(*low);
            *high = settled(*high);
        }

        let power = (POWER_DB * NEPERS_PER_DB).exp();
        let [cut, bass, mid_a, mid_b, treble] = &mut side.tone;
        let [more_bass, more_mid, more_treble] = self.gains.tone;
        let [g, damping, a] = f.mid;
        for x in &mut v {
            let mut y = *x - low_pass(cut, f.coupling, *x);
            y += more_bass * low_pass(bass, f.bass, y);
            let band = a * (*mid_a + g * (y - *mid_b));
            let low = *mid_b + g * band;
            *mid_a = 2.0 * band - *mid_a;
            *mid_b = 2.0 * low - *mid_b;
            y += more_mid * damping * band;
            y += more_treble * (y - low_pass(treble, f.treble, y));
            *x = y * power;
        }
        for state in &mut side.tone {
            *state = settled(*state);
        }

        let mut out = [0.0; MAX_POINTS];
        for (out, t) in out.iter_mut().zip(tanh(v)) {
            *out = t as f32;
        }
        side.after[at] = out;
        side.after[at + TAPS] = out;
        let y = f64::from(weights.down::<N>(&side.after[at + 1..at + 1 + TAPS]));
        let y = y - low_pass(&mut side.offset, offset_step, y);
        side.offset = settled(side.offset);
        y * LEVEL
    }
}

/// A guitar or bass amp, without the speaker. It allocates nothing after
/// [`Self::new`], and all else may be called on the audio thread.
///
/// The output is [`Self::latency_frames`] late, also when switched off. A
/// sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct Amp {
    settings: AmpSettings,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    /// Whether anything is, or is about to be, on its way.
    moving: bool,
    /// Frames until the glides go on, while an amp warms up.
    wait: usize,
    warm_up: usize,
    output: f64,
    offset_step: f64,
    weights: Weights,
    units: [Unit; KINDS],
    /// The last frames of each side, held twice over like [`Side::after`].
    before: [[f32; 2 * TAPS]; 2],
    dry: [[f32; TAPS]; 2],
    at: usize,
}

impl Amp {
    pub fn new(rate: SampleRate, settings: AmpSettings) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        let weights = Weights::new(rate);
        let high_rate = sr * weights.points as f64;
        let mut new = Self {
            settings,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            moving: false,
            wait: 0,
            warm_up: 2 * TAPS + (WARM_UP_SECS * sr) as usize,
            output: 1.0,
            offset_step: step(OFFSET_HZ, sr),
            weights,
            units: AmpKind::ALL.map(|kind| Unit {
                voice: kind.voice(),
                filters: Filters::new(kind.voice(), high_rate),
                gains: Gains::NONE,
                running: false,
                sides: [Side::EMPTY; 2],
            }),
            before: [[0.0; 2 * TAPS]; 2],
            dry: [[0.0; TAPS]; 2],
            at: 0,
        };
        new.reset();
        new
    }

    /// How many frames later the output is than the input: always the same.
    #[nonblocking]
    pub fn latency_frames(&self) -> usize {
        LATENCY
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: AmpSettings) {
        self.settings = settings.sane();
        self.target = Values::of(&self.settings);
        self.moving = true;
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> AmpSettings {
        self.settings
    }

    #[nonblocking]
    fn is_needed(&self, kind: usize) -> bool {
        let all = [&self.target, &self.lead, &self.values];
        all.iter().any(|v| v.on != 0.0) && all.iter().any(|v| v.amounts[kind] != 0.0)
    }

    /// Works out what follows from the values.
    #[nonblocking]
    fn apply(&mut self) {
        self.output = (self.values.output_db * NEPERS_PER_DB).exp();
        for unit in self.units.iter_mut().filter(|u| u.running) {
            unit.gains = Gains::new(unit.voice, &self.values);
        }
    }

    #[nonblocking]
    fn settle(&mut self) {
        self.lead = self.target;
        self.values = self.target;
        self.moving = false;
        self.wait = 0;
    }

    #[nonblocking]
    fn glide(&mut self) {
        if self.lead.on == 0.0 && self.values.on == 0.0 && self.wait == 0 {
            // Nothing is heard of it, so it can start from anywhere.
            let on = self.target.on;
            self.target.on = 0.0;
            self.settle();
            self.target.on = on;
            self.moving = on != 0.0;
        }
        for kind in 0..KINDS {
            let needed = self.is_needed(kind);
            let unit = &mut self.units[kind];
            if needed && !unit.running {
                unit.sides = [Side::EMPTY; 2];
                unit.gains = Gains::new(unit.voice, &self.values);
                self.wait = self.warm_up;
            }
            unit.running = needed;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        self.moving = self.lead != self.target || self.values != self.target;
        self.apply();
        if !self.moving {
            // What has just faded out can stop.
            for kind in 0..KINDS {
                self.units[kind].running = self.is_needed(kind);
            }
        }
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.weights.points == 4 {
            self.play::<4>(left, right);
        } else {
            self.play::<MAX_POINTS>(left, right);
        }
    }

    #[nonblocking]
    fn play<const N: usize>(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            if self.moving {
                self.glide();
            }
            let at = self.at;
            self.at = (at + 1) % TAPS;
            let running = self.units.iter().any(|u| u.running);
            for (side, x) in [l, r].into_iter().enumerate() {
                let new = if x.is_finite() { *x } else { 0.0 };
                self.dry[side][at] = new;
                let dry = self.dry[side][self.at];
                *x = dry;
                let before = &mut self.before[side];
                before[at] = new.clamp(-LOUDEST, LOUDEST);
                before[at + TAPS] = before[at];
                if !running {
                    continue;
                }
                let points = self.weights.up::<N>(&before[at + 1..at + 1 + TAPS]);
                let mut wet = 0.0;
                for (unit, amount) in self.units.iter_mut().zip(self.values.amounts) {
                    if unit.running {
                        let y = unit.next::<N>(side, &self.weights, self.offset_step, at, &points);
                        wet += amount * y;
                    }
                }
                if self.values.on != 0.0 {
                    let dry = f64::from(dry);
                    let wet = wet * self.output;
                    *x = (dry + self.values.on * (wet - dry)) as f32;
                }
            }
        }
    }

    /// Forgets all audio, and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.settle();
        for kind in 0..KINDS {
            self.units[kind].running = self.is_needed(kind);
            self.units[kind].sides = [Side::EMPTY; 2];
        }
        self.apply();
        self.before = [[0.0; 2 * TAPS]; 2];
        self.dry = [[0.0; TAPS]; 2];
        self.at = 0;
    }
}
