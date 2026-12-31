//! The channel's chorus, phaser and tremolo (Spec Section 6.3): one slow wave
//! that moves the pitch, the tone or the level of a part.
//!
//! While it is off or blended out the audio stays bit for bit as it was, and
//! nothing is ever delayed but the chorus's second voice. Every setting may
//! change at any time without a click, and another effect takes over by fading
//! through the direct sound. The wave keeps to the song's beats when its rate
//! is a note. All of it is timed by the frames processed, never by the block
//! size.

use std::f64::consts::{PI, TAU};

use rtsan_standalone::nonblocking;

use crate::channel_delay::{quarters, Memory, NoteFeel, NoteLength};
use crate::click::{MAX_BPM, MIN_BPM};
use crate::compressor::{keep, within};
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const MOD_HZ: [f64; 2] = [0.05, 12.0];
pub const MOD_DEPTH: [f64; 2] = [0.0, 1.0];
pub const MOD_WIDTH: [f64; 2] = [0.0, 1.0];
pub const MOD_FEEDBACK: [f64; 2] = [0.0, 0.9];
pub const MOD_SHAPE: [f64; 2] = [0.0, 1.0];
pub const MOD_BLEND: [f64; 2] = [0.0, 1.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// How late the chorus's voice is in the middle of its swing.
const CHORUS_MS: f64 = 8.0;
/// The most it swings to either side of that. A quicker wave swings less, so
/// that the pitch bends by 25 cents at most.
const CHORUS_SWING_MS: f64 = 4.0;
const CHORUS_BEND: f64 = 0.01455;
/// The phaser's stages turn over here in the middle of the sweep.
const PHASER_HZ: f64 = 800.0;
const PHASER_OCTAVES: f64 = 2.0;
const STAGES: usize = 4;
/// How steep the tremolo's steepest wave is.
const STEEPEST: f64 = 8.0;
/// Limits what is stored, so that it stays finite whatever arrives.
const MAX_FEED: f64 = 16.0;
/// What is left in the phaser is over below this.
const FLUSH: f64 = 1.0e-15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModKind {
    /// A second voice, a little late, whose pitch drifts up and down.
    Chorus,
    /// Two notches that sweep up and down.
    Phaser,
    /// Quieter and back, over and over.
    Tremolo,
}

impl ModKind {
    /// Time constant of each half of the glide of what moves the wave. A
    /// chorus that hurried would be heard as a slide in pitch.
    #[nonblocking]
    fn motion_secs(self) -> f64 {
        match self {
            Self::Chorus => 0.15,
            Self::Phaser => 0.02,
            Self::Tremolo => GLIDE_SECS,
        }
    }
}

/// How often the wave comes round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModRate {
    Hz(f64),
    /// Once in a note at the song's tempo, with its top on the beat.
    Note(NoteLength, NoteFeel),
}

impl ModRate {
    /// Waves in a second, with `bpm` quarter notes per minute.
    #[nonblocking]
    pub fn hz(self, bpm: f64) -> f64 {
        match self {
            Self::Hz(hz) => within(hz, MOD_HZ, 1.0),
            Self::Note(length, feel) => {
                within(bpm, [MIN_BPM, MAX_BPM], 120.0) / 60.0 / quarters(length, feel)
            }
        }
    }
}

/// What a [`Modulation`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModulationSettings {
    pub on: bool,
    pub kind: ModKind,
    pub rate: ModRate,
    /// How far the wave moves the sound. A tremolo at 1 goes down to silence.
    pub depth: f64,
    /// How far the right side's wave is from the left's: at 1, one is at its
    /// top while the other is at its bottom.
    pub width: f64,
    /// Phaser only: sharpens what is left between the notches.
    pub feedback: f64,
    /// Tremolo only: from 0, round, to 1, nearly on and off.
    pub shape: f64,
    /// From 0, only the direct sound, to 1, only the effect. The phaser's own
    /// mix is part of the effect.
    pub blend: f64,
}

impl ModulationSettings {
    /// Where each effect starts.
    pub fn of(kind: ModKind) -> Self {
        let (hz, depth, width, feedback, blend) = match kind {
            ModKind::Chorus => (0.6, 0.5, 0.5, 0.0, 0.4),
            ModKind::Phaser => (0.4, 0.6, 0.0, 0.3, 1.0),
            ModKind::Tremolo => (5.0, 0.5, 0.0, 0.0, 1.0),
        };
        Self {
            on: true,
            kind,
            rate: ModRate::Hz(hz),
            depth,
            width,
            feedback,
            shape: 0.0,
            blend,
        }
    }

    /// Seconds until the effect on a sound is over, or 80 dB below it.
    pub fn tail_secs(&self) -> f64 {
        let c = self.sane();
        match c.kind {
            ModKind::Chorus => (CHORUS_MS + CHORUS_SWING_MS + 1.0) / 1000.0,
            ModKind::Phaser => {
                let lowest = PHASER_HZ * (-PHASER_OCTAVES * c.depth).exp2();
                let round = STAGES as f64 / (PI * lowest);
                let rounds = if c.feedback < 1.0e-4 {
                    0.0
                } else {
                    1.0e-4_f64.ln() / c.feedback.ln()
                };
                round * (4.0 + rounds)
            }
            ModKind::Tremolo => 0.0,
        }
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            rate: match self.rate {
                ModRate::Hz(hz) => ModRate::Hz(within(hz, MOD_HZ, 1.0)),
                note => note,
            },
            depth: within(self.depth, MOD_DEPTH, 0.0),
            width: within(self.width, MOD_WIDTH, 0.0),
            feedback: within(self.feedback, MOD_FEEDBACK, 0.0),
            shape: within(self.shape, MOD_SHAPE, 0.0),
            blend: within(self.blend, MOD_BLEND, 0.0),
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
    shape: f64,
    depth: f64,
    /// Of a wave, between the left and the right.
    apart: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &ModulationSettings) -> Self {
        Self {
            amount: f64::from(c.on),
            blend: c.blend,
            feedback: c.feedback,
            shape: c.shape,
            depth: c.depth,
            apart: 0.5 * c.width,
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64, keep_motion: f64) {
        let pairs = [
            (&mut self.amount, to.amount, keep),
            (&mut self.blend, to.blend, keep),
            (&mut self.feedback, to.feedback, keep),
            (&mut self.shape, to.shape, keep),
            (&mut self.depth, to.depth, keep_motion),
            (&mut self.apart, to.apart, keep_motion),
        ];
        for (value, to, keep) in pairs {
            let left = to - *value;
            *value = if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            };
        }
    }
}

/// Where in the wave the sound is, in waves.
struct Clock {
    rate: ModRate,
    bpm: f64,
    sample_rate: f64,
    /// In quarter notes.
    beat: f64,
    /// Where a wave that ignores the beat is.
    free: f64,
    /// How far the wave is from where it belongs, after a change, on its way
    /// to 0 with `lead` ahead of it.
    off: f64,
    lead: f64,
    /// What is left of that after a frame.
    keep: f64,
}

impl Clock {
    /// Where the wave belongs.
    #[inline]
    #[nonblocking]
    fn home(&self) -> f64 {
        match self.rate {
            ModRate::Hz(_) => self.free,
            ModRate::Note(length, feel) => {
                let waves = self.beat / quarters(length, feel);
                waves - waves.floor()
            }
        }
    }

    /// How far the wave goes in a frame where it belongs.
    #[inline]
    #[nonblocking]
    fn step(&self) -> f64 {
        self.rate.hz(self.bpm) / self.sample_rate
    }

    /// Where the wave is, and how far it goes in this frame: one frame on.
    #[inline]
    #[nonblocking]
    fn next(&mut self) -> (f64, f64) {
        let at = self.home() + self.off;
        let mut step = self.step();
        self.beat += self.bpm / 60.0 / self.sample_rate;
        self.free += step;
        self.free -= self.free.floor();
        if self.off != 0.0 || self.lead != 0.0 {
            let before = self.off;
            self.lead *= self.keep;
            self.off = self.lead + (self.off - self.lead) * self.keep;
            step += self.off - before;
            if self.off.abs() < 1.0e-9 && self.lead.abs() < 1.0e-9 {
                (self.off, self.lead) = (0.0, 0.0);
            }
        }
        (at, step)
    }

    /// Whatever `change` does, the wave goes on from where it is and as
    /// quickly as it did, and then glides to where it belongs.
    #[nonblocking]
    fn gliding(&mut self, change: impl FnOnce(&mut Self)) {
        let (home, step) = (self.home(), self.step());
        change(self);
        let (moved, slower) = (home - self.home(), step - self.step());
        if moved != 0.0 || slower != 0.0 {
            // The short way round.
            let shift = moved - (self.off + moved).round();
            self.off += shift;
            self.lead += (shift + slower / (1.0 - self.keep)) / self.keep;
        }
    }
}

/// All-pass stages, one after the other. Each keeps the energy of what goes
/// through exactly, however quickly it is retuned, so that with feedback below
/// 1 the whole can never run away.
#[derive(Clone, Copy, Default)]
struct Phaser {
    stages: [f64; STAGES],
}

impl Phaser {
    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64, hz: f64, feedback: f64, sample_rate: f64) -> f64 {
        let g = (PI * hz / sample_rate).tan();
        let k = (1.0 - g) / (1.0 + g);
        let r = (1.0 - k * k).sqrt();
        // What comes out without any input, and what of the input comes
        // straight through, give the feedback without a frame's delay.
        let still = self.stages.iter().fold(0.0, |y, s| r * s - k * y);
        let input = ((1.0 - feedback) * x + feedback * still) / (1.0 - feedback * k.powi(4));
        let mut y = input;
        for s in &mut self.stages {
            let out = r * *s - k * y;
            *s = r * y + k * *s;
            if s.abs() < FLUSH {
                *s = 0.0;
            }
            y = out;
        }
        // The notches are where the two cancel.
        0.5 * (input + y)
    }
}

/// Chorus, phaser or tremolo. All memory is allocated by [`Self::new`], and
/// everything else may be called on the audio thread.
///
/// The tremolo only ever turns down, and no steady tone gets louder in the
/// phaser. A sample that is not a number, or infinite, counts as silence.
pub struct Modulation {
    settings: ModulationSettings,
    /// What is heard: another kind waits until this one has faded out.
    playing: ModKind,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    clock: Clock,
    memory: Memory,
    phasers: [Phaser; 2],
    /// Nothing is stored anywhere.
    empty: bool,
}

impl Modulation {
    /// `bpm` counts quarter notes, as a song's tempo map does. The song is at
    /// beat 0 until [`Self::set_beat`] says otherwise.
    pub fn new(rate: SampleRate, settings: ModulationSettings, bpm: f64) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let bpm = within(bpm, [MIN_BPM, MAX_BPM], 120.0);
        let values = Values::of(&settings);
        // A few more for reading between frames.
        let most = ((CHORUS_MS + CHORUS_SWING_MS) / 1000.0 * sr).ceil() as usize + 4;
        Self {
            settings,
            playing: settings.kind,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            clock: Clock {
                rate: settings.rate,
                bpm,
                sample_rate: sr,
                beat: 0.0,
                free: 0.0,
                off: 0.0,
                lead: 0.0,
                keep: keep(settings.kind.motion_secs(), sr),
            },
            memory: Memory::new(most),
            phasers: [Phaser::default(); 2],
            empty: true,
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: ModulationSettings) {
        self.settings = settings.sane();
        let rate = self.settings.rate;
        self.clock.gliding(|clock| {
            // Leaving the beat, the wave goes on from where it was.
            if let (ModRate::Note(..), ModRate::Hz(_)) = (clock.rate, rate) {
                clock.free = clock.home();
            }
            clock.rate = rate;
        });
        self.aim();
    }

    /// Follows the song's tempo, in quarter notes per minute, from the next
    /// frame on. Non-finite values are ignored.
    #[nonblocking]
    pub fn set_bpm(&mut self, bpm: f64) {
        if bpm.is_finite() {
            let bpm = bpm.clamp(MIN_BPM, MAX_BPM);
            self.clock.gliding(|clock| clock.bpm = bpm);
        }
    }

    /// Says where in the song the next frame is, in quarter notes: when
    /// playback starts, and after a jump. A wave in time with the song glides
    /// to its new place. Non-finite values are ignored.
    #[nonblocking]
    pub fn set_beat(&mut self, beat: f64) {
        if beat.is_finite() {
            self.clock.gliding(|clock| clock.beat = beat);
        }
    }

    /// Where in the song the next frame is taken to be, in quarter notes.
    #[nonblocking]
    pub fn beat(&self) -> f64 {
        self.clock.beat
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> ModulationSettings {
        self.settings
    }

    #[nonblocking]
    fn aim(&mut self) {
        if self.playing == self.settings.kind {
            self.target = Values::of(&self.settings);
        } else {
            self.target.amount = 0.0;
        }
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
                self.lead
                    .approach(&self.target, self.glide, self.clock.keep);
                self.values
                    .approach(&self.lead, self.glide, self.clock.keep);
            }
            let (at, step) = self.clock.next();
            let v = self.values;
            if v.amount == 0.0 {
                self.rest();
                continue;
            }

            let direct = [f64::from(*l), f64::from(*r)];
            let waves = [at, at + v.apart].map(|at| (TAU * at).cos());
            let blend = v.blend * v.amount;
            if self.playing == ModKind::Tremolo {
                let steep = STEEPEST * v.shape * v.shape;
                for ((x, direct), wave) in [l, r].into_iter().zip(direct).zip(waves) {
                    let bent = steep * wave;
                    let wave = wave * ((1.0 + steep * steep) / (1.0 + bent * bent)).sqrt();
                    let down = blend * v.depth * (0.5 - 0.5 * wave);
                    *x = (direct * (1.0 - down)) as f32;
                }
                continue;
            }

            self.empty = false;
            let feed = direct.map(|x| x.clamp(-MAX_FEED, MAX_FEED));
            let sr = self.clock.sample_rate;
            let wet = if self.playing == ModKind::Chorus {
                // Fades in what is stored, which would start with a click.
                self.memory.push(feed.map(|x| (x * v.amount) as f32));
                let bend = TAU * step * sr * CHORUS_SWING_MS / 1000.0 / CHORUS_BEND;
                let swing = v.depth * CHORUS_SWING_MS / (1.0 + bend * bend).sqrt();
                [0, 1].map(|side| {
                    let late = (CHORUS_MS + swing * waves[side]) / 1000.0;
                    // The newest frame is one push old.
                    self.memory.between(1.0 + late * sr)[side]
                })
            } else {
                [0, 1].map(|side| {
                    let hz = PHASER_HZ * (PHASER_OCTAVES * v.depth * waves[side]).exp2();
                    self.phasers[side].next(feed[side], hz, v.feedback, sr)
                })
            };
            if blend == 0.0 {
                continue;
            }
            for (side, x) in [l, r].into_iter().enumerate() {
                *x = (direct[side] * (1.0 - blend) + wet[side] * blend) as f32;
            }
        }
    }

    /// Nothing is heard: the moment to forget, and for another kind to start.
    #[nonblocking]
    fn rest(&mut self) {
        if !self.empty {
            self.empty = true;
            self.memory.held = 0;
            self.phasers = [Phaser::default(); 2];
        }
        if self.playing != self.settings.kind {
            self.playing = self.settings.kind;
            self.clock.keep = keep(self.playing.motion_secs(), self.clock.sample_rate);
            self.aim();
            self.values = Values {
                amount: 0.0,
                ..self.target
            };
            self.lead = self.values;
            (self.clock.off, self.clock.lead) = (0.0, 0.0);
        }
    }

    /// Starts afresh with the current settings and tempo, at beat 0.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.start_at(0.0);
    }

    /// Starts afresh as [`Self::reset`] does, but at `beat`, in quarter notes.
    /// A wave in time with the song is where it belongs at once. Non-finite
    /// values count as 0.
    #[nonblocking]
    pub fn start_at(&mut self, beat: f64) {
        self.empty = false;
        self.rest();
        self.lead = self.target;
        self.values = self.target;
        let clock = &mut self.clock;
        clock.beat = if beat.is_finite() { beat } else { 0.0 };
        clock.free = 0.0;
        (clock.off, clock.lead) = (0.0, 0.0);
    }
}
