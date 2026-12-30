//! A polyphonic synth (Spec Section 5.3): two wavetable oscillators a note,
//! with detuned copies, through a filter, with an envelope each for the filter
//! and the level and one slow wave (LFO) for all notes.
//!
//! What moves (envelopes, the slow wave, settings) is worked out every
//! [`TICK`] frames and runs in straight lines in between, which keeps the cost
//! low. Ticks are counted from the first frame processed, and a note starts at
//! its own frame between them, so nothing depends on the block size.

use std::f64::consts::{LN_10, PI, TAU};

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::keys::{KeyEvent, TimedKeyEvent};
use crate::oversample::settled;
use crate::wavetable::{SynthWave, Tables};
use crate::SampleRate;

/// Notes at once. One more takes the place of another.
pub const SYNTH_VOICES: usize = 16;
/// Copies of each oscillator at the most.
pub const MOST_UNISON: u8 = 5;
/// The longest that a note whose voice was taken needs to fade out, and so the
/// latest that the new one starts, give or take a third of a millisecond.
pub const STEAL_SECS: f64 = 0.003;
/// Settings outside these are moved to the nearest one inside.
pub const SYNTH_CUTOFF_HZ: [f64; 2] = [20.0, 20_000.0];
pub const SYNTH_LFO_HZ: [f64; 2] = [0.02, 20.0];

/// Frames between looks at what moves.
const TICK: u32 = 16;
/// Time constant of each of the two halves of a setting's glide.
const GLIDE_SECS: f64 = 0.005;
/// One oscillator at level 1 is as loud as a sine of -15 dBFS.
const LEVEL: f64 = 0.25;
/// An envelope this low is over: -100 dB.
const OVER: f64 = 1.0e-5;
/// The filter's sharpest peak, as 1/Q.
const SHARPEST: f64 = 0.08;
const COPIES: usize = MOST_UNISON as usize;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthOscillator {
    pub wave: SynthWave,
    /// From 0 to 1, through the wave's shapes.
    pub position: f64,
    /// From 0 to 1.
    pub level: f64,
    /// From -36 to 36.
    pub semitones: i8,
    /// From -100 to 100.
    pub cents: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SynthFilterKind {
    /// 24 dB an octave.
    LowPass,
    /// 12 dB an octave.
    SoftLowPass,
    BandPass,
    HighPass,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthFilter {
    pub kind: SynthFilterKind,
    /// Within [`SYNTH_CUTOFF_HZ`].
    pub cutoff_hz: f64,
    /// From 0, none, to 1, a peak of about 20 dB.
    pub resonance: f64,
    /// Octaves that the filter's envelope moves it at its top, -10 to 10.
    pub envelope: f64,
    /// From 0, the same for every key, to 1, following the pitch from middle C.
    pub follow_keys: f64,
    /// Octaves that the softest note is below the hardest, 0 to 5.
    pub velocity: f64,
}

/// Times are in seconds. The level rises in a straight line and falls 60 dB of
/// the way in the decay and release times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthEnvelope {
    /// From 0.001 to 20.
    pub attack: f64,
    /// From 0.005 to 60.
    pub decay: f64,
    /// From 0 to 1.
    pub sustain: f64,
    /// From 0.005 to 60.
    pub release: f64,
}

/// A sine, the same for all notes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthLfo {
    /// Within [`SYNTH_LFO_HZ`].
    pub hz: f64,
    /// How far it bends the pitch either way, 0 to 100 cents.
    pub cents: f64,
    /// How far it moves the cutoff either way, 0 to 4 octaves.
    pub octaves: f64,
    /// How far it moves both oscillators' positions either way, 0 to 1.
    pub position: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthSettings {
    pub oscillators: [SynthOscillator; 2],
    /// Copies of each oscillator, 1 to [`MOST_UNISON`].
    pub unison: u8,
    /// How far the outermost copies are from the pitch, 0 to 100 cents.
    pub detune: f64,
    /// How far apart the copies are from left to right, 0 to 1.
    pub width: f64,
    pub filter: SynthFilter,
    pub filter_envelope: SynthEnvelope,
    pub envelope: SynthEnvelope,
    pub lfo: SynthLfo,
    /// From 0, all notes as loud, to 1, the softest nearly silent.
    pub velocity: f64,
}

/// Places to start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SynthPreset {
    /// Two saws and an open filter.
    Saw,
    Bass,
    Pad,
    Pluck,
    Glass,
}

impl Default for SynthSettings {
    fn default() -> Self {
        Self::of(SynthPreset::Saw)
    }
}

impl SynthSettings {
    pub fn of(preset: SynthPreset) -> Self {
        let osc = |wave, position, level, semitones, cents| SynthOscillator {
            wave,
            position,
            level,
            semitones,
            cents,
        };
        let adsr = |attack, decay, sustain, release| SynthEnvelope {
            attack,
            decay,
            sustain,
            release,
        };
        let saw = 2.0 / 3.0;
        let start = Self {
            oscillators: [
                osc(SynthWave::Analog, saw, 0.7, 0, 0.0),
                osc(SynthWave::Analog, saw, 0.7, 0, 7.0),
            ],
            unison: 1,
            detune: 12.0,
            width: 0.8,
            filter: SynthFilter {
                kind: SynthFilterKind::LowPass,
                cutoff_hz: 4000.0,
                resonance: 0.1,
                envelope: 0.0,
                follow_keys: 0.5,
                velocity: 1.0,
            },
            filter_envelope: adsr(0.002, 0.8, 0.0, 0.3),
            envelope: adsr(0.004, 1.0, 0.8, 0.25),
            lfo: SynthLfo {
                hz: 5.0,
                cents: 0.0,
                octaves: 0.0,
                position: 0.0,
            },
            velocity: 0.6,
        };
        match preset {
            SynthPreset::Saw => start,
            SynthPreset::Bass => Self {
                oscillators: [
                    osc(SynthWave::Analog, saw, 0.8, 0, 0.0),
                    osc(SynthWave::Analog, 1.0, 0.8, -12, 0.0),
                ],
                filter: SynthFilter {
                    cutoff_hz: 180.0,
                    resonance: 0.35,
                    envelope: 3.0,
                    ..start.filter
                },
                filter_envelope: adsr(0.002, 0.6, 0.0, 0.2),
                envelope: adsr(0.003, 2.0, 0.6, 0.12),
                ..start
            },
            SynthPreset::Pad => Self {
                oscillators: [
                    osc(SynthWave::Analog, saw, 0.6, 0, 0.0),
                    osc(SynthWave::Vocal, 0.4, 0.5, 12, 0.0),
                ],
                unison: 3,
                filter: SynthFilter {
                    kind: SynthFilterKind::SoftLowPass,
                    cutoff_hz: 900.0,
                    resonance: 0.15,
                    envelope: 1.5,
                    ..start.filter
                },
                filter_envelope: adsr(1.5, 4.0, 0.5, 2.0),
                envelope: adsr(0.6, 2.0, 0.8, 2.5),
                lfo: SynthLfo {
                    hz: 0.25,
                    cents: 0.0,
                    octaves: 0.4,
                    position: 0.15,
                },
                ..start
            },
            SynthPreset::Pluck => Self {
                oscillators: [
                    osc(SynthWave::Pulse, 0.3, 0.8, 0, 0.0),
                    osc(SynthWave::Analog, saw, 0.5, 12, 5.0),
                ],
                filter: SynthFilter {
                    cutoff_hz: 400.0,
                    resonance: 0.3,
                    envelope: 4.0,
                    velocity: 2.0,
                    ..start.filter
                },
                filter_envelope: adsr(0.001, 0.5, 0.0, 0.3),
                envelope: adsr(0.001, 1.5, 0.0, 0.3),
                ..start
            },
            SynthPreset::Glass => Self {
                oscillators: [
                    osc(SynthWave::Glass, 0.5, 0.8, 0, 0.0),
                    osc(SynthWave::Glass, 0.0, 0.5, 12, 3.0),
                ],
                filter: SynthFilter {
                    cutoff_hz: 9000.0,
                    ..start.filter
                },
                envelope: adsr(0.002, 4.0, 0.0, 1.2),
                lfo: SynthLfo {
                    hz: 0.4,
                    position: 0.2,
                    ..start.lfo
                },
                ..start
            },
        }
    }

    #[nonblocking]
    fn sane(self) -> Self {
        let share = |x| within(x, [0.0, 1.0], 0.0);
        let envelope = |e: SynthEnvelope| SynthEnvelope {
            attack: within(e.attack, [0.001, 20.0], 0.001),
            decay: within(e.decay, [0.005, 60.0], 0.005),
            sustain: share(e.sustain),
            release: within(e.release, [0.005, 60.0], 0.005),
        };
        Self {
            oscillators: self.oscillators.map(|o| SynthOscillator {
                wave: o.wave,
                position: share(o.position),
                level: share(o.level),
                semitones: o.semitones.clamp(-36, 36),
                cents: within(o.cents, [-100.0, 100.0], 0.0),
            }),
            unison: self.unison.clamp(1, MOST_UNISON),
            detune: within(self.detune, [0.0, 100.0], 0.0),
            width: share(self.width),
            filter: SynthFilter {
                kind: self.filter.kind,
                cutoff_hz: within(self.filter.cutoff_hz, SYNTH_CUTOFF_HZ, 1000.0),
                resonance: share(self.filter.resonance),
                envelope: within(self.filter.envelope, [-10.0, 10.0], 0.0),
                follow_keys: share(self.filter.follow_keys),
                velocity: within(self.filter.velocity, [0.0, 5.0], 0.0),
            },
            filter_envelope: envelope(self.filter_envelope),
            envelope: envelope(self.envelope),
            lfo: SynthLfo {
                hz: within(self.lfo.hz, SYNTH_LFO_HZ, 1.0),
                cents: within(self.lfo.cents, [0.0, 100.0], 0.0),
                octaves: within(self.lfo.octaves, [0.0, 4.0], 0.0),
                position: share(self.lfo.position),
            },
            velocity: share(self.velocity),
        }
    }
}

/// What changes by gliding, also in the middle of notes.
#[derive(Debug, Clone, Copy)]
struct Values([f64; 16]);

impl Values {
    #[nonblocking]
    fn of(s: &SynthSettings) -> Self {
        let [a, b] = s.oscillators;
        Self([
            a.position,
            b.position,
            a.level,
            b.level,
            a.cents,
            b.cents,
            s.detune,
            // In octaves, as it is heard.
            s.filter.cutoff_hz.log2(),
            s.filter.resonance,
            s.filter.envelope,
            s.filter.follow_keys,
            s.lfo.cents,
            s.lfo.octaves,
            s.lfo.position,
            s.filter.velocity,
            s.velocity,
        ])
    }

    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        for (value, to) in self.0.iter_mut().zip(to.0) {
            let left = to - *value;
            *value = if left.abs() < 1.0e-6 {
                to
            } else {
                to - left * keep
            };
        }
    }

    #[nonblocking]
    fn oscillator(&self, o: usize) -> [f64; 3] {
        [self.0[o], self.0[2 + o], self.0[4 + o]]
    }
}

/// A straight line from here to the next tick.
#[derive(Debug, Clone, Copy, Default)]
struct Line {
    at: f32,
    step: f32,
}

impl Line {
    #[nonblocking]
    fn aim(&mut self, to: f64, frames: u32) {
        self.step = (to as f32 - self.at) / frames as f32;
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self) -> f32 {
        self.at += self.step;
        self.at
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Attack,
    Decay,
    Release,
}

#[derive(Debug, Clone, Copy, Default)]
struct Contour {
    stage: Stage,
    level: f64,
}

impl Contour {
    #[nonblocking]
    fn go(&mut self, e: &SynthEnvelope, secs: f64) {
        let fall = |secs: f64, over: f64| (-3.0 * LN_10 * secs / over).exp();
        match self.stage {
            Stage::Attack => {
                self.level += secs / e.attack;
                if self.level >= 1.0 {
                    (self.level, self.stage) = (1.0, Stage::Decay);
                }
            }
            Stage::Decay => {
                self.level = e.sustain + (self.level - e.sustain) * fall(secs, e.decay);
                // At a sustain of 0 the note is over, whether held or not.
                if (self.level - e.sustain).abs() < OVER * 1.0e-3 {
                    self.level = e.sustain;
                }
            }
            Stage::Release => {
                self.level *= fall(secs, e.release);
                if self.level < OVER {
                    self.level = 0.0;
                }
            }
        }
    }
}

/// A second-order filter whose cutoff may move at any speed.
#[derive(Debug, Clone, Copy, Default)]
struct Section {
    one: f64,
    two: f64,
}

impl Section {
    /// Low, band and high pass, with the band at 1 on its peak.
    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64, g: f64, k: f64, over: f64) -> [f64; 3] {
        let band = (self.one + g * (x - self.two)) * over;
        let low = self.two + g * band;
        self.one = 2.0 * band - self.one;
        self.two = 2.0 * low - self.two;
        [low, k * band, x - k * band - low]
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Strike {
    key: u8,
    velocity: u8,
    held: bool,
    /// Counts the notes: the lowest is the oldest.
    number: u64,
}

impl Strike {
    #[nonblocking]
    fn hard(&self) -> f64 {
        f64::from(self.velocity.min(127)) / 127.0
    }
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    sounding: bool,
    note: Strike,
    /// The velocity, from 0 to 1, on its way when the key is struck again.
    hard: f64,
    /// Takes over once this voice has faded out.
    waiting: Option<Strike>,
    /// What is left of that, from 1 to 0.
    fade: f64,
    amp: Contour,
    contour: Contour,
    /// What does not change in the middle of a note.
    waves: [SynthWave; 2],
    semitones: [f64; 2],
    copies: usize,
    /// Where each copy is from the lowest pitch, -1, to the highest, 1.
    sides: [f64; COPIES],
    pans: [[f32; 2]; COPIES],
    filter: SynthFilterKind,
    phases: [[u32; COPIES]; 2],
    steps: [[u32; COPIES]; 2],
    versions: [Option<usize>; 2],
    gain: Line,
    cutoff: Line,
    damping: Line,
    positions: [Line; 2],
    levels: [Line; 2],
    sections: [[Section; 2]; 2],
}

/// The same for every voice in a tick.
struct Shared<'a> {
    settings: &'a SynthSettings,
    values: &'a Values,
    /// The slow wave at the end of the tick.
    slow: f64,
    /// What a tick leaves of the way that a glide has to go.
    glide: f64,
    tables: &'static Tables,
    sr: f64,
}

/// A number that looks random and is the same every time.
#[nonblocking]
fn scattered(n: u64) -> u32 {
    let mut x = n.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb) as u32
}

impl Voice {
    fn new() -> Self {
        Self {
            sounding: false,
            note: Strike::default(),
            hard: 0.0,
            waiting: None,
            fade: 1.0,
            amp: Contour::default(),
            contour: Contour::default(),
            waves: [SynthWave::Analog; 2],
            semitones: [0.0; 2],
            copies: 1,
            sides: [0.0; COPIES],
            pans: [[1.0; 2]; COPIES],
            filter: SynthFilterKind::LowPass,
            phases: [[0; COPIES]; 2],
            steps: [[0; COPIES]; 2],
            versions: [None; 2],
            gain: Line::default(),
            cutoff: Line::default(),
            damping: Line::default(),
            positions: [Line::default(); 2],
            levels: [Line::default(); 2],
            sections: [[Section::default(); 2]; 2],
        }
    }

    /// Starts from silence, with `frames` to go until the next tick.
    #[nonblocking]
    fn start(&mut self, note: Strike, shared: &Shared, frames: u32) {
        let s = shared.settings;
        *self = Self {
            sounding: true,
            note,
            hard: note.hard(),
            waves: s.oscillators.map(|o| o.wave),
            semitones: s.oscillators.map(|o| f64::from(o.semitones)),
            copies: usize::from(s.unison),
            filter: s.filter.kind,
            ..Self::new()
        };
        let n = self.copies;
        for i in 0..n {
            let side = if n == 1 {
                0.0
            } else {
                2.0 * i as f64 / (n - 1) as f64 - 1.0
            };
            self.sides[i] = side;
            // As loud together however many there are and wherever they are.
            let (r, l) = ((1.0 + side * s.width) * PI / 4.0).sin_cos();
            let each = LEVEL * (2.0 / n as f64).sqrt();
            self.pans[i] = [l, r].map(|x| (x * each) as f32);
            // One copy starts where the wave does. More would cancel or add up,
            // so they are scattered.
            if n > 1 {
                for (o, phases) in self.phases.iter_mut().enumerate() {
                    phases[i] = scattered(note.number * 16 + (i * 2 + o) as u64);
                }
            }
        }
        // The lines start where they would be, but for the level.
        self.tick(shared, frames);
        let lines = [&mut self.cutoff, &mut self.damping]
            .into_iter()
            .chain(&mut self.positions)
            .chain(&mut self.levels);
        for line in lines {
            line.at += line.step * frames as f32;
            line.step = 0.0;
        }
    }

    /// Goes `frames` on to the next tick with everything that moves.
    #[nonblocking]
    fn tick(&mut self, shared: &Shared, frames: u32) {
        let (s, v) = (shared.settings, shared.values);
        let [cutoff, resonance, envelope, follow, cents, octaves, swing, darker, quieter] =
            std::array::from_fn(|i| v.0[7 + i]);
        let secs = f64::from(frames) / shared.sr;
        if self.waiting.is_some() {
            self.fade = (self.fade - secs / STEAL_SECS).max(0.0);
        }
        self.amp.go(&s.envelope, secs);
        self.contour.go(&s.filter_envelope, secs);
        // Dying away must not become slow.
        for section in self.sections.as_flattened_mut() {
            (section.one, section.two) = (settled(section.one), settled(section.two));
        }

        self.hard = self.note.hard() + (self.hard - self.note.hard()) * shared.glide;
        let hard = self.hard;
        let fade = self.fade * self.fade * (3.0 - 2.0 * self.fade);
        let gain = fade * self.amp.level * (1.0 - quieter * (1.0 - hard * hard));

        let above = (f64::from(self.note.key) - 60.0) / 12.0;
        let octave =
            cutoff + envelope * self.contour.level + follow * above + octaves * shared.slow
                - darker * (1.0 - hard);
        let [low, high] = SYNTH_CUTOFF_HZ;
        let hz = octave.exp2().clamp(low, high.min(0.45 * shared.sr));
        self.cutoff.aim((PI * hz / shared.sr).tan(), frames);
        // From as flat as it can be to its sharpest. The second half of the
        // steeper filter has the peak, and the first keeps it flat.
        let flat: f64 = if self.filter == SynthFilterKind::LowPass {
            0.765_367
        } else {
            std::f64::consts::SQRT_2
        };
        let sharp = (SHARPEST / flat).powf(resonance);
        self.damping.aim(flat * sharp, frames);
        // A peak would make it louder, so all else gets quieter.
        self.gain.aim(gain * sharp.sqrt(), frames);

        for o in 0..2 {
            let [position, level, tune] = v.oscillator(o);
            let position = (position + swing * shared.slow).clamp(0.0, 1.0);
            self.positions[o].aim(position, frames);
            self.levels[o].aim(level, frames);
            let hz = 440.0
                * ((f64::from(self.note.key) - 69.0 + self.semitones[o]) / 12.0
                    + (tune + cents * shared.slow) / 1200.0)
                    .exp2();
            let turn = hz / shared.sr;
            for i in 0..self.copies {
                let apart = (v.0[6] * self.sides[i] / 1200.0).exp2();
                self.steps[o][i] = (turn * apart * 4_294_967_296.0).round() as u32;
            }
            // Room for the highest that the pitch gets, so that the wave stays
            // the same as it moves.
            let detune = if self.copies > 1 { v.0[6] } else { 0.0 };
            let most = (cents * (1.0 - shared.slow) + detune) / 1200.0;
            self.versions[o] = shared
                .tables
                .version(turn * most.exp2() * 1.0001, shared.sr);
        }
    }

    /// Adds its next frames.
    #[nonblocking]
    fn render(&mut self, left: &mut [f32], right: &mut [f32], tables: &'static Tables) {
        // On both sides the same: half the work.
        let sides = if self.copies == 1 { 1 } else { 2 };
        let readers: [_; 2] =
            std::array::from_fn(|o| self.versions[o].map(|v| tables.reader(self.waves[o], v)));
        for (left, right) in left.iter_mut().zip(right) {
            let mut sum = [0.0_f32; 2];
            for o in 0..2 {
                let (position, level) = (self.positions[o].next(), self.levels[o].next());
                let Some(reader) = &readers[o] else {
                    continue;
                };
                if level == 0.0 {
                    continue;
                }
                for i in 0..self.copies {
                    let x = level * reader.read(self.phases[o][i], position);
                    sum[0] += x * self.pans[i][0];
                    sum[1] += x * self.pans[i][1];
                    self.phases[o][i] = self.phases[o][i].wrapping_add(self.steps[o][i]);
                }
            }
            let (g, k) = (
                f64::from(self.cutoff.next()),
                f64::from(self.damping.next()),
            );
            let gain = f64::from(self.gain.next());
            let over = 1.0 / (1.0 + g * (g + k));
            // 1/Q of the flat filter's other half.
            const FIRST: f64 = 1.847_759;
            let first = if self.filter == SynthFilterKind::LowPass {
                1.0 / (1.0 + g * (g + FIRST))
            } else {
                0.0
            };
            let mut out = [0.0_f32; 2];
            for side in 0..sides {
                let [one, two] = &mut self.sections[side];
                let x = f64::from(sum[side]);
                let y = match self.filter {
                    SynthFilterKind::LowPass => {
                        let x = one.next(x, g, FIRST, first)[0];
                        two.next(x, g, k, over)[0]
                    }
                    SynthFilterKind::SoftLowPass => two.next(x, g, k, over)[0],
                    SynthFilterKind::BandPass => two.next(x, g, k, over)[1],
                    SynthFilterKind::HighPass => two.next(x, g, k, over)[2],
                };
                out[side] = (y * gain) as f32;
            }
            if sides == 1 {
                out[1] = out[0];
            }
            *left += out[0];
            *right += out[1];
        }
    }
}

/// The synth. All memory is allocated by [`Self::new`], and everything else may
/// be called on the audio thread.
pub struct Synth {
    rate: f64,
    settings: SynthSettings,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    voices: [Voice; SYNTH_VOICES],
    pedal: bool,
    notes: u64,
    /// The slow wave, in turns, at the last tick and at the next.
    turn: f64,
    slow: f64,
    /// Frames until the next tick.
    left: u32,
    tables: &'static Tables,
}

impl Synth {
    /// The first one works out the waves, which takes a moment.
    pub fn new(rate: SampleRate, settings: SynthSettings) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        Self {
            rate: sr,
            settings,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr / f64::from(TICK)),
            voices: [Voice::new(); SYNTH_VOICES],
            pedal: false,
            notes: 0,
            turn: 0.0,
            slow: 0.0,
            left: 0,
            tables: Tables::get(),
        }
    }

    /// Changes the settings from the next tick on. Waves, semitones, unison,
    /// width and the kind of filter are for the notes that follow, and all else
    /// glides.
    #[nonblocking]
    pub fn set(&mut self, settings: SynthSettings) {
        self.settings = settings.sane();
        self.target = Values::of(&self.settings);
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> SynthSettings {
        self.settings
    }

    /// How many notes sound, those that are fading out included.
    #[nonblocking]
    pub fn sounding(&self) -> usize {
        self.voices.iter().filter(|v| v.sounding).count()
    }

    /// A key or the pedal moving before the next frame.
    #[nonblocking]
    pub fn event(&mut self, event: KeyEvent) {
        match event {
            KeyEvent::NoteOff { key } | KeyEvent::NoteOn { key, velocity: 0 } => {
                self.let_go(Some(key));
            }
            KeyEvent::NoteOn { key, velocity } if key <= 127 => {
                self.notes += 1;
                self.strike(Strike {
                    key,
                    velocity,
                    held: true,
                    number: self.notes,
                });
            }
            KeyEvent::NoteOn { .. } => {}
            KeyEvent::Sustain(down) => {
                self.pedal = down;
                self.release();
            }
            KeyEvent::AllOff => {
                self.pedal = false;
                self.let_go(None);
            }
        }
    }

    /// Lets go of a key, or of all.
    #[nonblocking]
    fn let_go(&mut self, key: Option<u8>) {
        for voice in &mut self.voices {
            for note in [Some(&mut voice.note), voice.waiting.as_mut()] {
                if let Some(note) = note.filter(|n| key.map_or(true, |k| n.key == k)) {
                    note.held = false;
                }
            }
        }
        self.release();
    }

    /// Ends every note that neither its key nor the pedal holds.
    #[nonblocking]
    fn release(&mut self) {
        for voice in &mut self.voices {
            if !voice.note.held && !self.pedal {
                voice.amp.stage = Stage::Release;
                voice.contour.stage = Stage::Release;
            }
        }
    }

    #[nonblocking]
    fn strike(&mut self, note: Strike) {
        // The frames up to the next tick. Right at one, the tick comes first.
        let frames = self.left;
        let again = |v: &Voice| v.sounding && v.waiting.map_or(v.note.key, |w| w.key) == note.key;
        let i = if let Some(i) = self.voices.iter().position(again) {
            // The same key goes on from where its note is.
            let voice = &mut self.voices[i];
            if let Some(waiting) = &mut voice.waiting {
                *waiting = note;
            } else {
                voice.note = note;
                voice.amp.stage = Stage::Attack;
                voice.contour.stage = Stage::Attack;
            }
            return;
        } else if let Some(i) = self.voices.iter().position(|v| !v.sounding) {
            i
        } else {
            self.taken()
        };
        if self.voices[i].sounding {
            self.voices[i].waiting = Some(note);
            return;
        }
        if frames == 0 {
            // Starts with the tick.
            self.voices[i] = Voice {
                sounding: true,
                waiting: Some(note),
                fade: 0.0,
                ..Voice::new()
            };
            return;
        }
        let shared = Shared {
            settings: &self.settings,
            values: &self.values,
            slow: self.slow,
            glide: self.glide,
            tables: self.tables,
            sr: self.rate,
        };
        self.voices[i].start(note, &shared, frames);
    }

    /// The voice to take: the quietest that was let go, or else the oldest.
    #[nonblocking]
    fn taken(&self) -> usize {
        let mut best = (0, (3, f64::MAX));
        for (i, v) in self.voices.iter().enumerate() {
            let cost = match (v.waiting, v.amp.stage) {
                (Some(w), _) => (2, w.number as f64),
                (None, Stage::Release) => (0, v.amp.level),
                (None, _) => (1, v.note.number as f64),
            };
            if cost < best.1 {
                best = (i, cost);
            }
        }
        best.0
    }

    #[nonblocking]
    fn tick(&mut self) {
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        self.turn += self.settings.lfo.hz * f64::from(TICK) / self.rate;
        self.turn -= self.turn.floor();
        self.slow = (TAU * self.turn).sin();
        self.left = TICK;
        let shared = Shared {
            settings: &self.settings,
            values: &self.values,
            slow: self.slow,
            glide: self.glide,
            tables: self.tables,
            sr: self.rate,
        };
        for voice in self.voices.iter_mut().filter(|v| v.sounding) {
            let over = voice.amp.stage != Stage::Attack && voice.amp.level == 0.0;
            match voice.waiting {
                Some(note) if over || voice.fade == 0.0 => {
                    if note.held || self.pedal {
                        voice.start(note, &shared, TICK);
                    } else {
                        *voice = Voice::new();
                    }
                }
                None if over => *voice = Voice::new(),
                _ => voice.tick(&shared, TICK),
            }
        }
    }

    /// Writes the next frames over what is there: as many as the shorter side
    /// has. `events` are in order of their offsets; any past the end of the
    /// block take effect at its end, so that no key is ever lost.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], events: &[TimedKeyEvent]) {
        let frames = left.len().min(right.len());
        let mut events = events.iter().peekable();
        left[..frames].fill(0.0);
        right[..frames].fill(0.0);
        let mut at = 0;
        while at < frames {
            while let Some(e) = events.next_if(|e| e.offset as usize <= at) {
                self.event(e.event);
            }
            if self.left == 0 {
                self.tick();
            }
            let mut to = frames.min(at + self.left as usize);
            if let Some(e) = events.peek() {
                to = to.min(e.offset as usize);
            }
            for voice in self.voices.iter_mut().filter(|v| v.sounding) {
                voice.render(&mut left[at..to], &mut right[at..to], self.tables);
            }
            self.left -= (to - at) as u32;
            at = to;
        }
        for e in events {
            self.event(e.event);
        }
    }

    /// Stops every note at once, lets go of the pedal and starts afresh with
    /// the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.target = Values::of(&self.settings);
        (self.lead, self.values) = (self.target, self.target);
        self.voices = [Voice::new(); SYNTH_VOICES];
        self.pedal = false;
        self.notes = 0;
        (self.turn, self.slow, self.left) = (0.0, 0.0, 0);
    }
}
