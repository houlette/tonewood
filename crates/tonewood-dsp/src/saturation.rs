//! Tape and tube saturation (Spec Section 6.3): rounds off what is loud, which
//! adds harmonics, and leaves what is quiet as it was.
//!
//! Bending a wave makes overtones without end, and those above half the sample
//! rate would come back as wrong notes. So the bending happens at 8 times the
//! sample rate (4 times at 88.2 and 96 kHz), and what is too high is filtered
//! out on the way back.
//!
//! Only what the bending changes takes that way. The sound itself is merely
//! delayed by [`Saturator::latency_frames`] and the change added to it, so
//! blending is free of phase trouble, and at a blend of 0 or switched off the
//! audio stays bit for bit.
//!
//! The characters are simple curves, not models of particular machines: there
//! is no hiss, flutter, head bump or hysteresis in them. Each side is bent on
//! its own. Every setting may change at any time: values glide, and switches
//! (character, on/off) crossfade. All of it is timed by the frames processed,
//! never by the block size.

use std::f64::consts::{PI, TAU};

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::true_peak::bessel_i0;
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const SAT_DRIVE_DB: [f64; 2] = [0.0, 24.0];
pub const SAT_BLEND: [f64; 2] = [0.0, 1.0];
pub const SAT_OUTPUT_DB: [f64; 2] = [-24.0, 24.0];

/// Time constant of each of the two halves of a value's glide, as in the EQ.
const GLIDE_SECS: f64 = 0.003;
/// Frames that each point between two is made from, and the other way round.
const TAPS: usize = 32;
const MAX_POINTS: usize = 8;
/// Kaiser window: what would come back as wrong notes is down by 80 dB.
const KAISER_BETA: f64 = 8.0;
const LATENCY: usize = TAPS - 1;
/// A character that starts up is heard once its filters are full and settled.
const WARM_UP: usize = 2 * TAPS + 32;
/// Tape gets its highs louder, up to 3 times (9.5 dB) from the first corner to
/// the second, and gives them back quieter.
const TAPE_HZ: [f64; 2] = [3180.0, 9540.0];
/// How lopsided the tube's curve is.
const TUBE_BIAS: f64 = 0.2;
/// Below this, the constant offset that a lopsided curve makes is taken out.
const OFFSET_HZ: f64 = 5.0;
/// Louder samples than this, +120 dBFS, are bent as if they were this loud.
const LOUDEST: f32 = 1.0e6;
/// Quieter than this, -400 dBFS, is silence: dying away must not become slow.
const SILENCE: f64 = 1.0e-20;
const NEPERS_PER_DB: f64 = std::f64::consts::LN_10 / 20.0;

/// What kind of harmonics a [`Saturator`] adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Warmth {
    /// Odd harmonics. Highs are rounded off sooner than lows, so a loud, bright
    /// sound gets softer rather than harsher.
    #[default]
    Tape,
    /// Even and odd harmonics, with the second, an octave up, ahead until it
    /// is driven hard. Treats lows and highs alike.
    Tube,
}

impl Warmth {
    pub const ALL: [Self; 2] = [Self::Tape, Self::Tube];
}

/// What a [`Saturator`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Saturation {
    pub on: bool,
    pub character: Warmth,
    /// How far down it reaches: at 0 only levels near full scale are rounded
    /// off, at 12 all that is louder than some -12 dBFS. No level comes out
    /// much higher than that, so more drive is quieter, not louder.
    pub drive_db: f64,
    /// How much of the saturated sound there is: 0 is none, 1 nothing else.
    pub blend: f64,
    /// Turns everything up or down, to make up for what was rounded off.
    pub output_db: f64,
}

impl Default for Saturation {
    fn default() -> Self {
        Self {
            on: true,
            character: Warmth::Tape,
            drive_db: 6.0,
            blend: 1.0,
            output_db: 0.0,
        }
    }
}

impl Saturation {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            drive_db: within(self.drive_db, SAT_DRIVE_DB, 0.0),
            blend: within(self.blend, SAT_BLEND, 0.0),
            output_db: within(self.output_db, SAT_OUTPUT_DB, 0.0),
            ..self
        }
    }
}

/// What changes by gliding.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Values {
    /// 0 is off and 1 is on.
    on: f64,
    /// How much there is of each character.
    amounts: [f64; 2],
    drive_db: f64,
    output_db: f64,
}

impl Values {
    #[nonblocking]
    fn of(c: &Saturation) -> Self {
        Self {
            on: f64::from(c.on),
            amounts: Warmth::ALL.map(|w| if w == c.character { c.blend } else { 0.0 }),
            drive_db: c.drive_db,
            output_db: c.output_db,
        }
    }

    /// Goes part of the way to `to`, or all of it if hardly any is left.
    #[nonblocking]
    fn approach(&mut self, to: &Self, keep: f64) {
        let [tape, tube] = &mut self.amounts;
        let pairs = [
            (&mut self.on, to.on),
            (tape, to.amounts[0]),
            (tube, to.amounts[1]),
            (&mut self.drive_db, to.drive_db),
            (&mut self.output_db, to.output_db),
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

/// A value for each point after a frame. At 4 points per frame, only the first
/// 4 are used.
type Points = [f32; MAX_POINTS];

/// The weights of the filters up to the high rate and back down.
#[derive(Debug, Clone)]
struct Weights {
    /// Points per frame.
    points: usize,
    /// What each of the frames around a point, oldest first, adds to it. The
    /// first point is a frame itself.
    up: [Points; TAPS],
    /// What the points of each of the frames around one, oldest first, add to
    /// it.
    down: [Points; TAPS],
}

impl Weights {
    fn new(rate: SampleRate) -> Self {
        let points = if rate.as_hz() > 48_000 { 4 } else { 8 };
        let half = TAPS as f64 / 2.0;
        // By the distance in frames.
        let weight = |d: f64| {
            let window = bessel_i0(KAISER_BETA * (1.0 - (d / half).powi(2)).max(0.0).sqrt());
            let sinc = if d == 0.0 {
                1.0
            } else {
                (PI * d).sin() / (PI * d)
            };
            window * sinc
        };
        let mut up = [[0.0; MAX_POINTS]; TAPS];
        let mut down = [[0.0; MAX_POINTS]; TAPS];
        for p in 0..points {
            let after = p as f64 / points as f64;
            let row: [f64; TAPS] = std::array::from_fn(|i| weight(i as f64 - (half - 1.0) - after));
            let sum: f64 = row.iter().sum();
            for i in 0..TAPS {
                up[i][p] = (row[i] / sum) as f32;
                down[i][p] = weight(i as f64 - half + after);
            }
        }
        let sum: f64 = down.as_flattened().iter().sum();
        let down = down.map(|row| row.map(|w| (w / sum) as f32));
        Self { points, up, down }
    }
}

/// The hyperbolic tangent to within 1e-10, without calls or branches, so that
/// the compiler can turn it into SIMD. The same on every
/// machine, too.
#[inline]
#[nonblocking]
fn tanh<const N: usize>(v: [f64; N]) -> [f64; N] {
    /// Adding this leaves a whole number in the lowest bits.
    const ROUND: f64 = 6_755_399_441_055_744.0;
    v.map(|v| {
        // By way of e^2v, which is 2^n e^r.
        let x = 2.0 * v.clamp(-20.0, 20.0);
        let n = x * std::f64::consts::LOG2_E + ROUND;
        let r = x - (n - ROUND) * std::f64::consts::LN_2;
        let power = f64::from_bits((n.to_bits() << 52).wrapping_add(1.0_f64.to_bits()));
        let mut series = 1.0;
        for k in [9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0] {
            series = 1.0 + series * r * (1.0 / k);
        }
        1.0 - 2.0 / (power * series + 1.0)
    })
}

/// A first-order shelf and its exact inverse.
#[derive(Debug, Clone, Copy)]
struct Tilt {
    b: [f64; 2],
    a: f64,
}

impl Tilt {
    #[nonblocking]
    fn new(rate: f64) -> Self {
        let [g, h] = TAPE_HZ.map(|hz| 1.0 / (PI * hz / rate).tan());
        Self {
            b: [(1.0 + g) / (1.0 + h), (1.0 - g) / (1.0 + h)],
            a: (1.0 - h) / (1.0 + h),
        }
    }

    /// `last` has the previous value going in and coming out.
    #[inline]
    #[nonblocking]
    fn raise(&self, last: &mut [f64; 2], x: f64) -> f64 {
        let y = settled(self.b[0] * x + self.b[1] * last[0] - self.a * last[1]);
        *last = [x, y];
        y
    }

    #[inline]
    #[nonblocking]
    fn lower(&self, last: &mut [f64; 2], x: f64) -> f64 {
        let y = settled((x + self.a * last[0] - self.b[1] * last[1]) / self.b[0]);
        *last = [x, y];
        y
    }
}

#[inline]
#[nonblocking]
fn settled(x: f64) -> f64 {
    if x.abs() < SILENCE {
        0.0
    } else {
        x
    }
}

/// One side of one character.
#[derive(Debug, Clone, Copy)]
struct Side {
    raised: [f64; 2],
    lowered: [f64; 2],
    /// The last frames, and the change at the points after them. Held twice
    /// over so that they are always in one piece.
    before: [f32; 2 * TAPS],
    after: [Points; 2 * TAPS],
    offset: f64,
}

impl Side {
    const EMPTY: Self = Self {
        raised: [0.0; 2],
        lowered: [0.0; 2],
        before: [0.0; 2 * TAPS],
        after: [[0.0; MAX_POINTS]; 2 * TAPS],
        offset: 0.0,
    };
}

/// What stays the same for all of them.
#[derive(Debug, Clone)]
struct Fixed {
    weights: Weights,
    tilt: Tilt,
    offset_keep: f64,
}

impl Side {
    /// Takes in a frame. Returns what the character changes about the one
    /// `LATENCY` before it. `at` is where in the last frames this one goes.
    #[inline]
    #[nonblocking]
    fn next(&mut self, fixed: &Fixed, character: Warmth, at: usize, drive: f64, x: f32) -> f64 {
        if fixed.weights.points == 4 {
            self.bend::<4>(fixed, character, at, drive, x)
        } else {
            self.bend::<MAX_POINTS>(fixed, character, at, drive, x)
        }
    }

    #[inline]
    #[nonblocking]
    fn bend<const N: usize>(
        &mut self,
        fixed: &Fixed,
        character: Warmth,
        at: usize,
        drive: f64,
        x: f32,
    ) -> f64 {
        let x = x.clamp(-LOUDEST, LOUDEST);
        let x = match character {
            Warmth::Tape => fixed.tilt.raise(&mut self.raised, f64::from(x)) as f32,
            Warmth::Tube => x,
        };
        self.before[at] = x;
        self.before[at + TAPS] = x;
        let recent = at + 1..at + 1 + TAPS;
        let mut points = [0.0_f32; N];
        for (x, up) in self.before[recent.clone()].iter().zip(&fixed.weights.up) {
            for (point, w) in points.iter_mut().zip(up) {
                *point += x * w;
            }
        }

        let v = points.map(|x| f64::from(x) * drive);
        let t = tanh(v);
        let mut lopsided = 0.0;
        let mut change = [0.0; MAX_POINTS];
        for ((change, v), t) in change.iter_mut().zip(v).zip(t) {
            let bent = match character {
                Warmth::Tape => t,
                Warmth::Tube => {
                    // tanh around a bias, moved back to go through 0 at a
                    // slope of 1. The half of it that is alike for a wave and
                    // its mirror image is what makes an offset.
                    let c = TUBE_BIAS * t;
                    lopsided -= c * t / (1.0 - c * c);
                    t / (1.0 + c) - self.offset
                }
            };
            *change = ((bent - v) / drive) as f32;
        }

        self.after[at] = change;
        self.after[at + TAPS] = change;
        let mut sums = [0.0_f32; N];
        for (after, down) in self.after[recent].iter().zip(&fixed.weights.down) {
            for ((sum, x), w) in sums.iter_mut().zip(after).zip(down) {
                *sum += x * w;
            }
        }
        let sum: f32 = sums.iter().sum();
        match character {
            Warmth::Tape => fixed.tilt.lower(&mut self.lowered, f64::from(sum)),
            Warmth::Tube => {
                let to = lopsided / N as f64;
                self.offset = settled(to - (to - self.offset) * fixed.offset_keep);
                f64::from(sum)
            }
        }
    }
}

/// Tape or tube saturation. It allocates nothing, and all of it may be called
/// on the audio thread.
///
/// The output is [`Self::latency_frames`] late, also when switched off. A
/// sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct Saturator {
    settings: Saturation,
    target: Values,
    /// On its way to `target`, with `values` behind it.
    lead: Values,
    values: Values,
    glide: f64,
    /// Whether anything is, or is about to be, on its way.
    moving: bool,
    /// Frames until the glides go on, while a character warms up.
    wait: usize,
    running: [bool; 2],
    drive: f64,
    output: f64,
    fixed: Fixed,
    /// By character, then side.
    sides: [[Side; 2]; 2],
    dry: [[f32; TAPS]; 2],
    at: usize,
}

impl Saturator {
    pub fn new(rate: SampleRate, settings: Saturation) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let values = Values::of(&settings);
        let mut new = Self {
            settings,
            target: values,
            lead: values,
            values,
            glide: keep(GLIDE_SECS, sr),
            moving: false,
            wait: 0,
            running: [false; 2],
            drive: 1.0,
            output: 1.0,
            fixed: Fixed {
                weights: Weights::new(rate),
                tilt: Tilt::new(sr),
                offset_keep: keep(1.0 / (TAU * OFFSET_HZ), sr),
            },
            sides: [[Side::EMPTY; 2]; 2],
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
    pub fn set(&mut self, settings: Saturation) {
        self.settings = settings.sane();
        self.target = Values::of(&self.settings);
        self.moving = true;
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> Saturation {
        self.settings
    }

    #[nonblocking]
    fn is_needed(&self, character: usize) -> bool {
        let all = [&self.target, &self.lead, &self.values];
        all.iter().any(|v| v.on != 0.0) && all.iter().any(|v| v.amounts[character] != 0.0)
    }

    #[nonblocking]
    fn settle(&mut self) {
        self.lead = self.target;
        self.values = self.target;
        self.moving = false;
        self.wait = 0;
        self.drive = (self.values.drive_db * NEPERS_PER_DB).exp();
        self.output = (self.values.output_db * NEPERS_PER_DB).exp();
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
        for character in 0..2 {
            let needed = self.is_needed(character);
            if needed && !self.running[character] {
                self.sides[character] = [Side::EMPTY; 2];
                self.wait = WARM_UP;
            }
            self.running[character] = needed;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        self.lead.approach(&self.target, self.glide);
        self.values.approach(&self.lead, self.glide);
        self.drive = (self.values.drive_db * NEPERS_PER_DB).exp();
        self.output = (self.values.output_db * NEPERS_PER_DB).exp();
        self.moving = self.lead != self.target || self.values != self.target;
        if !self.moving {
            // What has just faded out can stop.
            self.running = [self.is_needed(0), self.is_needed(1)];
        }
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            if self.moving {
                self.glide();
            }
            let at = self.at;
            self.at = (at + 1) % TAPS;
            for (side, x) in [l, r].into_iter().enumerate() {
                let new = if x.is_finite() { *x } else { 0.0 };
                self.dry[side][at] = new;
                let dry = self.dry[side][self.at];
                *x = dry;
                let mut change = 0.0;
                for (i, character) in Warmth::ALL.into_iter().enumerate() {
                    if self.running[i] {
                        let side = &mut self.sides[i][side];
                        change += self.values.amounts[i]
                            * side.next(&self.fixed, character, at, self.drive, new);
                    }
                }
                if self.values.on != 0.0 {
                    let dry = f64::from(dry);
                    let wet = (dry + change) * self.output;
                    let most = f64::from(f32::MAX);
                    *x = (dry + self.values.on * (wet - dry)).clamp(-most, most) as f32;
                }
            }
        }
    }

    /// Forgets all audio, and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.settle();
        self.running = [self.is_needed(0), self.is_needed(1)];
        self.sides = [[Side::EMPTY; 2]; 2];
        self.dry = [[0.0; TAPS]; 2];
        self.at = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tanh_is_close_enough() {
        for i in -60_000..=60_000 {
            let v = f64::from(i) * 0.0005;
            let off = (tanh([v; 4])[2] - v.tanh()).abs();
            assert!(off < 1.0e-10, "{v}: {off}");
        }
        for v in [f64::MAX, f64::INFINITY, 1.0e9] {
            assert_eq!(tanh([v, -v, 0.0, -0.0]), [1.0, -1.0, 0.0, 0.0]);
        }
    }
}
