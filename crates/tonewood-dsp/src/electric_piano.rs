//! A modeled electric piano (Spec Section 5.3): struck tines with magnetic
//! pickups, or struck reeds with electrostatic ones.
//!
//! Each key has a bar of its own that swings in three modes. A hammer pushes it
//! for a few milliseconds, longer when played softly, which leaves the upper
//! modes alone. The bar's distance from its pickup makes the signal, and the
//! further it swings the more that bends: this is what makes hard notes bark.
//! Because every key has its bar, no note ever takes another's place, and a key
//! struck again strikes a bar that may still be moving.
//!
//! What is simpler than in the instruments: one pickup curve for both, with the
//! bar resting beside its peak or further off; no tone bar to beat against the
//! tine, no sound of the hammer, damper or key; the same hammer for every key
//! but for its softness; and no amplifier or speaker. The upper modes' pitches
//! are those of an ideal bar, with a tip a fifth of the bar's weight on the
//! reed. All other figures were chosen, not measured from an instrument.
//!
//! All of it is timed by the frames processed, never by the block size.

use std::f64::consts::{LN_10, PI, TAU};

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::keys::{KeyEvent, TimedKeyEvent};
use crate::modulation::{ModKind, ModRate, Modulation, ModulationSettings, MOD_HZ};
use crate::oversample::{settled, Points, Weights, MAX_POINTS, TAPS};
use crate::SampleRate;

/// MIDI notes of the lowest and highest key, by [`PianoKind`].
pub const TINE_KEYS: [u8; 2] = [28, 100];
pub const REED_KEYS: [u8; 2] = [33, 96];

const MODES: usize = 3;
const FIRST_KEY: u8 = 28;
const BARS: usize = 73;
/// Upper modes above this are left out.
const HIGHEST_HZ: f64 = 18_000.0;
/// About as high as one hard note peaks, before the pickup's bend.
const LEVEL: f64 = 0.16;
/// A swing this small, -140 dB from a hard one, is over.
const STILL: f64 = 1.0e-7;
/// Time constant of each of the two halves of a setting's glide.
const GLIDE_SECS: f64 = 0.004;
/// The figures below are for middle C.
const MIDDLE_HZ: f64 = 261.625_565;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PianoKind {
    /// Struck rods and magnetic pickups: bell-like, long, barking when hit.
    Tine,
    /// Struck flat reeds and electrostatic pickups: shorter, reedier.
    Reed,
}

impl PianoKind {
    /// MIDI notes of the lowest and the highest key.
    #[nonblocking]
    pub fn keys(self) -> [u8; 2] {
        match self {
            Self::Tine => TINE_KEYS,
            Self::Reed => REED_KEYS,
        }
    }

    #[nonblocking]
    fn body(self) -> &'static Body {
        match self {
            Self::Tine => &TINE,
            Self::Reed => &REED,
        }
    }
}

struct Body {
    /// How high each mode is, against the first.
    ratios: [f64; MODES],
    /// How far a sudden blow swings each mode, against the first.
    swings: [f64; MODES],
    /// Seconds to fall 60 dB when left to ring, and how that shortens as the
    /// pitch rises: by this power of it.
    ring_secs: f64,
    ring_slope: f64,
    /// The same for each upper mode, as a share of the first's.
    ring_shares: [f64; MODES],
    /// Seconds to fall 60 dB under the damper.
    damp_secs: f64,
    /// Where the bar rests beside the pickup's peak, in widths of that peak.
    rest: f64,
    /// How far the hardest blow swings it, in the same widths, at bark 0.5.
    swing: f64,
    /// The pickup hears how fast the bar moves below this, how far above it.
    pickup_hz: f64,
}

const TINE: Body = Body {
    ratios: [1.0, 6.267, 17.55],
    swings: [1.0, 0.1, 0.02],
    ring_secs: 9.0,
    ring_slope: 0.6,
    ring_shares: [1.0, 0.08, 0.03],
    damp_secs: 0.18,
    rest: 0.45,
    swing: 0.9,
    pickup_hz: 5000.0,
};

const REED: Body = Body {
    ratios: [1.0, 6.972, 20.51],
    swings: [1.0, 0.04, 0.008],
    ring_secs: 4.0,
    ring_slope: 0.7,
    ring_shares: [1.0, 0.1, 0.04],
    damp_secs: 0.12,
    rest: 1.5,
    swing: 1.5,
    pickup_hz: 2300.0,
};

/// How long the hammer of middle C touches at the softest and hardest.
const TOUCH_SECS: [f64; 2] = [0.003, 0.0009];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PianoSettings {
    pub kind: PianoKind,
    /// How near the pickup is, from 0, far and clean, to 1, as near as it goes.
    pub bark: f64,
    /// How much of the upper modes is struck, from 0, none, to 1.
    pub bell: f64,
    /// From 0, off, to 1, down to silence.
    pub tremolo: f64,
    /// Within [`MOD_HZ`].
    pub tremolo_hz: f64,
    /// The tremolo moves from side to side, rather than up and down.
    pub pan: bool,
}

impl PianoSettings {
    /// Where each kind starts: no tremolo, and moving sideways only on the
    /// tines.
    pub fn of(kind: PianoKind) -> Self {
        Self {
            kind,
            bark: 0.5,
            bell: 0.5,
            tremolo: 0.0,
            tremolo_hz: 5.0,
            pan: kind == PianoKind::Tine,
        }
    }

    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            bark: within(self.bark, [0.0, 1.0], 0.0),
            bell: within(self.bell, [0.0, 1.0], 0.0),
            tremolo: within(self.tremolo, [0.0, 1.0], 0.0),
            tremolo_hz: within(self.tremolo_hz, MOD_HZ, 5.0),
            ..self
        }
    }

    #[nonblocking]
    fn modulation(&self) -> ModulationSettings {
        ModulationSettings {
            on: self.tremolo > 0.0,
            kind: ModKind::Tremolo,
            rate: ModRate::Hz(self.tremolo_hz),
            depth: self.tremolo,
            width: if self.pan { 1.0 } else { 0.0 },
            feedback: 0.0,
            shape: 0.0,
            blend: 1.0,
        }
    }

    /// The bar's swing is scaled by this: 12 dB either way.
    #[nonblocking]
    fn nearness(&self) -> f64 {
        (4.0 * self.bark - 2.0).exp2()
    }
}

/// One mode of a bar, as a point turning on a shrinking circle.
#[derive(Debug, Clone, Copy, Default)]
struct Mode {
    /// Where the bar is, and how fast it moves.
    at: [f64; 2],
    /// How far it turns between two points, without shrinking.
    turn: [f64; 2],
    /// What the two add to each point after a frame.
    from_at: Points,
    from_speed: Points,
    /// Over a whole frame.
    frame: [f64; 2],
    /// How fast it shrinks when left to ring: a share per second.
    rate: f64,
    kick: f64,
}

impl Mode {
    /// Fills in the turn, with `damper` added to how fast it shrinks.
    #[nonblocking]
    fn shrink(&mut self, damper: f64, points: usize, sr: f64) {
        let left = (-(self.rate + damper) / (sr * points as f64)).exp();
        let [cos, sin] = self.turn.map(|t| t * left);
        let (mut c, mut s) = (1.0, 0.0);
        for p in 0..points {
            self.from_at[p] = c as f32;
            self.from_speed[p] = s as f32;
            (c, s) = (c * cos - s * sin, c * sin + s * cos);
        }
        self.frame = [c, s];
    }

    #[nonblocking]
    fn size(&self) -> f64 {
        self.at[0].abs().max(self.at[1].abs())
    }
}

/// The bar of a key, with its hammer and its damper.
#[derive(Debug, Clone, Copy, Default)]
struct Bar {
    held: bool,
    /// Held up by the key or the pedal when last looked at.
    open: bool,
    sounding: bool,
    modes: [Mode; MODES],
    damper: f64,
    /// Frames of the hammer's touch, and those left.
    touch: u32,
    left: u32,
    /// Evens out the keys.
    gain: f64,
}

/// How well a push shaped like a raised cosine that lasts `turns` of a mode
/// swings it, against a sudden one.
#[nonblocking]
fn catches(turns: f64) -> f64 {
    let x = PI * turns;
    let bend = 1.0 - turns * turns;
    if x < 1.0e-6 {
        1.0
    } else if bend.abs() < 1.0e-6 {
        0.5
    } else {
        (x.sin() / x / bend).abs()
    }
}

impl Bar {
    #[nonblocking]
    fn strike(&mut self, [key, velocity]: [u8; 2], s: &PianoSettings, points: usize, sr: f64) {
        let body = s.kind.body();
        let hz = 440.0 * ((f64::from(key) - 69.0) / 12.0).exp2();
        let up = hz / MIDDLE_HZ;
        let hard = f64::from(velocity.min(127)) / 127.0;

        // The bars get shorter and stiffer, and the hammers harder.
        let [soft, most] = TOUCH_SECS;
        let secs = soft * (most / soft).powf(hard) * up.powf(-0.6);
        self.touch = (secs.min(0.8 / hz) * sr).round().max(4.0) as u32;
        self.left = self.touch;
        let secs = f64::from(self.touch) / sr;

        // The touching hammer also stops most of what moved before, by a factor
        // of e, so that blow after blow does not add up without end. It takes
        // its share of the new blow, too, which is made up for.
        let swing = body.swing * up.powf(-0.35) * hard.powf(1.6);
        let blow = swing / (1.0 - (-1.0_f64).exp()) / catches(hz * secs);
        let ring = body.ring_secs * up.powf(-body.ring_slope);
        self.damper = 3.0 * LN_10 / (body.damp_secs * up.powf(-0.35));
        for (m, mode) in self.modes.iter_mut().enumerate() {
            let hz = hz * body.ratios[m];
            let turn = TAU * hz / (sr * points as f64);
            mode.turn = [turn.cos(), turn.sin()];
            mode.rate = 3.0 * LN_10 / (ring * body.ring_shares[m]);
            mode.kick = if m > 0 && hz > HIGHEST_HZ {
                0.0
            } else {
                let share = if m == 0 { 1.0 } else { 2.0 * s.bell };
                share * blow * body.swings[m]
            };
        }
        // The pickup's slope at rest, and what it makes of this pitch.
        let slope = 2.0 * body.rest / (1.0 + body.rest * body.rest).powi(2);
        let heard = hz / hz.hypot(body.pickup_hz);
        self.gain = LEVEL / (body.swing * up.powf(-0.35) * slope * heard);
        self.sounding = true;
    }

    /// Adds the next frame's points.
    #[inline]
    #[nonblocking]
    fn next<const N: usize>(&mut self, sum: &mut [f32; N], rest: f32, near: f32) {
        if self.left > 0 {
            let along = f64::from(self.touch - self.left) + 0.5;
            let push = (1.0 - (TAU * along / f64::from(self.touch)).cos()) / f64::from(self.touch);
            let muffle = (-push).exp();
            for mode in &mut self.modes {
                mode.at = mode.at.map(|x| x * muffle);
                mode.at[1] += push * mode.kick;
            }
            self.left -= 1;
        }
        let mut x = [0.0_f32; N];
        for mode in &mut self.modes {
            let [at, speed] = mode.at.map(|v| v as f32);
            for p in 0..N {
                x[p] += at * mode.from_at[p] + speed * mode.from_speed[p];
            }
            let ([at, speed], [c, s]) = (mode.at, mode.frame);
            mode.at = [at * c + speed * s, speed * c - at * s];
        }
        // The field, 1 / (1 + y^2) at y widths from its peak, less what it is
        // at rest: put so that nothing cancels when the swing is small.
        let gain = self.gain as f32 / (1.0 + rest * rest);
        for p in 0..N {
            let y = rest - near * x[p];
            sum[p] += gain * x[p] * (rest + y) / (1.0 + y * y);
        }
    }

    #[nonblocking]
    fn settle(&mut self) {
        if self.left == 0 && self.modes.iter().all(|m| m.size() < STILL) {
            self.sounding = false;
            for mode in &mut self.modes {
                mode.at = [0.0; 2];
            }
        }
    }
}

#[nonblocking]
fn pickup_turn(kind: PianoKind, sr: f64) -> f64 {
    (PI * kind.body().pickup_hz / sr).tan()
}

/// The electric piano. All memory is allocated by [`Self::new`], and everything
/// else may be called on the audio thread.
pub struct ElectricPiano {
    rate: f64,
    settings: PianoSettings,
    /// What is heard: another kind waits until this one has faded out.
    playing: PianoKind,
    /// Loudness and nearness, on their way with `lead` in between.
    target: [f64; 2],
    lead: [f64; 2],
    values: [f64; 2],
    glide: f64,
    bars: [Bar; BARS],
    pedal: bool,
    weights: Weights,
    points: [Points; 2 * TAPS],
    at: usize,
    /// Frames for which something may still come out of the filters.
    ringing: u32,
    /// The pickups' filter: what went in and what came out.
    pickup: [f64; 2],
    pickup_turn: f64,
    tremolo: Modulation,
    now: u64,
}

impl ElectricPiano {
    pub fn new(rate: SampleRate, settings: PianoSettings) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = [1.0, settings.nearness()];
        Self {
            rate: sr,
            settings,
            playing: settings.kind,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            bars: [Bar::default(); BARS],
            pedal: false,
            weights: Weights::new(rate),
            points: [[0.0; MAX_POINTS]; 2 * TAPS],
            at: 0,
            ringing: 0,
            pickup: [0.0; 2],
            pickup_turn: pickup_turn(settings.kind, sr),
            tremolo: Modulation::new(rate, settings.modulation(), 120.0),
            now: 0,
        }
    }

    /// How many frames after its event a sound comes out. Always the same.
    #[nonblocking]
    pub fn latency_frames(&self) -> usize {
        TAPS / 2 - 1
    }

    /// Changes the settings from the next frame on. Bark and the tremolo glide,
    /// and bell is for the notes that follow. Another kind takes over by fading
    /// out, and what was held has to be struck again.
    #[nonblocking]
    pub fn set(&mut self, settings: PianoSettings) {
        self.settings = settings.sane();
        let same = self.playing == self.settings.kind;
        self.target = [f64::from(same), self.settings.nearness()];
        self.tremolo.set(self.settings.modulation());
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> PianoSettings {
        self.settings
    }

    #[nonblocking]
    fn bar(&self, key: u8) -> Option<usize> {
        let [low, high] = self.playing.keys();
        (low..=high)
            .contains(&key)
            .then(|| usize::from(key - FIRST_KEY))
    }

    /// A key or the pedal moving before the next frame. Keys that the kind does
    /// not have are ignored.
    #[nonblocking]
    pub fn event(&mut self, event: KeyEvent) {
        match event {
            KeyEvent::NoteOff { key } | KeyEvent::NoteOn { key, velocity: 0 } => {
                if let Some(i) = self.bar(key) {
                    self.bars[i].held = false;
                    self.damp(i, false);
                }
            }
            KeyEvent::NoteOn { key, velocity } => {
                if let Some(i) = self.bar(key) {
                    let settings = PianoSettings {
                        kind: self.playing,
                        ..self.settings
                    };
                    self.bars[i].held = true;
                    self.bars[i].strike([key, velocity], &settings, self.weights.points, self.rate);
                    self.damp(i, true);
                }
            }
            KeyEvent::Sustain(down) => {
                self.pedal = down;
                for i in 0..BARS {
                    self.damp(i, false);
                }
            }
            KeyEvent::AllOff => {
                self.pedal = false;
                for i in 0..BARS {
                    self.bars[i].held = false;
                    self.damp(i, false);
                }
            }
        }
    }

    /// Puts the damper where the key and the pedal want it.
    #[nonblocking]
    fn damp(&mut self, i: usize, struck: bool) {
        let bar = &mut self.bars[i];
        let open = bar.held || self.pedal;
        if bar.sounding && (struck || open != bar.open) {
            let damper = if open { 0.0 } else { bar.damper };
            for mode in &mut bar.modes {
                mode.shrink(damper, self.weights.points, self.rate);
            }
        }
        bar.open = open;
    }

    #[nonblocking]
    fn glide(&mut self) {
        for i in 0..2 {
            let toward = |from: &mut f64, to: f64, keep: f64| {
                let left = to - *from;
                *from = if left.abs() < 1.0e-6 {
                    to
                } else {
                    to - left * keep
                };
            };
            toward(&mut self.lead[i], self.target[i], self.glide);
            toward(&mut self.values[i], self.lead[i], self.glide);
        }
        if self.values[0] == 0.0 && self.playing != self.settings.kind {
            self.quiet();
            self.playing = self.settings.kind;
            self.pickup_turn = pickup_turn(self.playing, self.rate);
            self.target[0] = 1.0;
        }
    }

    /// Stops every bar and forgets what is on its way out.
    #[nonblocking]
    fn quiet(&mut self) {
        for bar in &mut self.bars {
            *bar = Bar::default();
        }
        self.points = [[0.0; MAX_POINTS]; 2 * TAPS];
        self.pickup = [0.0; 2];
        self.ringing = 0;
    }

    #[inline]
    #[nonblocking]
    fn next<const N: usize>(&mut self) -> f32 {
        if self.values != self.target || self.lead != self.target {
            self.glide();
        }
        self.now += 1;
        let look = self.now % 256 == 0;
        let [loud, near] = self.values;
        let rest = self.playing.body().rest as f32;
        let mut sum = [0.0; N];
        for bar in self.bars.iter_mut().filter(|b| b.sounding) {
            bar.next(&mut sum, rest, near as f32);
            if look {
                bar.settle();
            }
            self.ringing = TAPS as u32;
        }
        let x = if self.ringing > 0 {
            self.ringing -= 1;
            self.at = (self.at + 1) % TAPS;
            let mut points = [0.0; MAX_POINTS];
            points[..N].copy_from_slice(&sum);
            self.points[self.at] = points;
            self.points[self.at + TAPS] = points;
            let recent = &self.points[self.at + 1..self.at + 1 + TAPS];
            f64::from(self.weights.down::<N>(recent))
        } else {
            0.0
        };
        let g = self.pickup_turn;
        let [before, out] = self.pickup;
        let y = settled((x - before + (1.0 - g) * out) / (1.0 + g));
        self.pickup = [x, y];
        (y * loud) as f32
    }

    /// Writes the next frames over what is there: as many as the shorter side
    /// has. `events` are in order of their offsets; any past the end of the
    /// block take effect at its end, so that no key is ever lost.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], events: &[TimedKeyEvent]) {
        let frames = left.len().min(right.len());
        let mut events = events.iter().peekable();
        for (i, x) in left.iter_mut().take(frames).enumerate() {
            while let Some(e) = events.next_if(|e| e.offset as usize <= i) {
                self.event(e.event);
            }
            *x = if self.weights.points == 4 {
                self.next::<4>()
            } else {
                self.next::<MAX_POINTS>()
            };
        }
        for e in events {
            self.event(e.event);
        }
        right[..frames].copy_from_slice(&left[..frames]);
        self.tremolo
            .process(&mut left[..frames], &mut right[..frames]);
    }

    /// Stops every bar at once, lets go of the pedal and starts afresh with the
    /// current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.quiet();
        self.playing = self.settings.kind;
        self.pickup_turn = pickup_turn(self.playing, self.rate);
        self.target = [1.0, self.settings.nearness()];
        (self.lead, self.values) = (self.target, self.target);
        self.pedal = false;
        self.at = 0;
        self.tremolo.reset();
        self.now = 0;
    }
}
