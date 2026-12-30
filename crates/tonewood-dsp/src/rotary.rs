//! A rotary speaker (Spec Section 5.3): a cabinet whose treble horn and bass
//! drum turn, heard by two microphones.
//!
//! The sound is split at 800 Hz. Each half comes from a source that goes round
//! a circle, so toward a microphone it is sooner (the pitch bends, Doppler),
//! louder and brighter than away from it. The two rotors turn opposite ways and
//! take their own time to change speed. There is no cabinet resonance, no
//! reflection from its walls and no amplifier of its own, and the speeds, times
//! and depths are typical ones, not measured from a particular speaker.
//!
//! The rotors turn whether it is switched on or not, so where they are depends
//! only on the frames processed and the speeds asked for since the last reset.

use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

use rtsan_standalone::nonblocking;

use crate::compressor::keep;
use crate::oversample::{settled, LOUDEST};
use crate::SampleRate;

/// Turns a second of the horn and the drum, slow and fast.
pub const HORN_HZ: [f64; 2] = [0.8, 6.7];
pub const DRUM_HZ: [f64; 2] = [0.7, 5.7];
/// Time constants of speeding up and of slowing down, in seconds.
pub const HORN_SECS: [f64; 2] = [0.25, 0.35];
pub const DRUM_SECS: [f64; 2] = [1.2, 1.6];
pub const ROTARY_CROSSOVER_HZ: f64 = 800.0;

/// How much sooner a source is heard facing a microphone than in between, at
/// most: its circle's radius over the speed of sound.
const RADIUS_SECS: [f64; 2] = [0.000_55, 0.000_2];
/// How much quieter it is facing away, of 1.
const DEPTH: [f64; 2] = [0.6, 0.35];
/// Above this a source facing away is dull.
const DULL_HZ: [f64; 2] = [3000.0, 500.0];
/// Where the microphones stand, in turns: 90 degrees apart.
const MICS: [f64; 2] = [-0.125, 0.125];
/// Switching on or off fades over this.
const FADE_SECS: f64 = 0.02;
/// Its filters and delay run this long, unheard, before it fades in.
const WARM_UP_SECS: f64 = 0.01;
/// A power of two that holds the widest circle at 96 kHz.
const LINE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RotarySpeed {
    #[default]
    Slow,
    Fast,
    Brake,
}

/// A second-order Butterworth filter. Two in a row make the crossover, whose
/// halves add back to a flat response.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    fn new(high: bool, rate: f64) -> Self {
        let k = (PI * ROTARY_CROSSOVER_HZ / rate).tan();
        let norm = 1.0 / (1.0 + k / FRAC_1_SQRT_2 + k * k);
        let b = if high {
            [norm, -2.0 * norm, norm]
        } else {
            let g = k * k * norm;
            [g, 2.0 * g, g]
        };
        let a = [
            2.0 * (k * k - 1.0) * norm,
            (1.0 - k / FRAC_1_SQRT_2 + k * k) * norm,
        ];
        Self {
            b,
            a,
            state: [0.0; 2],
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state = [
            settled(self.b[1] * x - self.a[0] * y + self.state[1]),
            settled(self.b[2] * x - self.a[1] * y),
        ];
        y
    }
}

/// The horn or the drum, with the half of the sound it sends out.
#[derive(Debug, Clone)]
struct Rotor {
    hz: f64,
    /// In turns.
    at: f64,
    speeds: [f64; 2],
    /// What is left of a speed difference after a frame, up and down.
    keep: [f64; 2],
    /// 1 or -1.
    way: f64,
    radius: f64,
    depth: f64,
    /// The dulling filter's coefficient, and its state at each microphone.
    dull: f64,
    dulled: [f64; 2],
    split: [Biquad; 2],
    line: [f64; LINE],
}

impl Rotor {
    fn new(which: usize, rate: f64) -> Self {
        let secs = [HORN_SECS, DRUM_SECS][which];
        let speeds = [HORN_HZ, DRUM_HZ][which];
        Self {
            hz: speeds[0],
            at: 0.0,
            speeds,
            keep: secs.map(|secs| keep(secs, rate)),
            way: [1.0, -1.0][which],
            radius: RADIUS_SECS[which] * rate,
            depth: DEPTH[which],
            dull: 1.0 - (-TAU * DULL_HZ[which] / rate).exp(),
            dulled: [0.0; 2],
            split: [Biquad::new(which == 0, rate); 2],
            line: [0.0; LINE],
        }
    }

    #[nonblocking]
    fn aim(&self, speed: RotarySpeed) -> f64 {
        match speed {
            RotarySpeed::Slow => self.speeds[0],
            RotarySpeed::Fast => self.speeds[1],
            RotarySpeed::Brake => 0.0,
        }
    }

    #[inline]
    #[nonblocking]
    fn turn(&mut self, speed: RotarySpeed, rate: f64) {
        let to = self.aim(speed);
        let left = to - self.hz;
        self.hz = if left.abs() < 1.0e-3 {
            to
        } else {
            to - left * self.keep[usize::from(left < 0.0)]
        };
        self.at += self.hz / rate;
        self.at -= self.at.floor();
    }

    #[inline]
    #[nonblocking]
    fn hear(&mut self, now: usize, x: f64) -> [f64; 2] {
        let x = self.split[0].next(x);
        self.line[now] = self.split[1].next(x);
        std::array::from_fn(|mic| {
            let facing = (TAU * (self.way * self.at - MICS[mic])).cos();
            // Cubic interpolation needs a frame of room on both sides.
            let late = 2.0 + self.radius * (1.0 - facing);
            let whole = late as usize;
            let t = late - whole as f64;
            let [a, b, c, d] = [whole - 1, whole, whole + 1, whole + 2]
                .map(|age| self.line[(now + LINE - age) % LINE]);
            let bend = 2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a);
            let y = b + 0.5 * t * (c - a + t * bend);
            let dulled = &mut self.dulled[mic];
            *dulled = settled(*dulled + self.dull * (y - *dulled));
            let bright = 0.5 + 0.5 * facing;
            let near = 1.0 - self.depth * (0.5 - 0.5 * facing);
            near * (*dulled + bright * (y - *dulled))
        })
    }

    #[nonblocking]
    fn forget(&mut self) {
        self.line = [0.0; LINE];
        self.dulled = [0.0; 2];
        for filter in &mut self.split {
            filter.state = [0.0; 2];
        }
    }
}

/// The rotary speaker. It allocates nothing, and all of it may be called on the
/// audio thread.
///
/// It takes the two sides as one source. A sample that is not a number, or
/// infinite, counts as silence. Switched off, the audio stays bit for bit.
#[derive(Debug, Clone)]
pub struct RotarySpeaker {
    rate: f64,
    speed: RotarySpeed,
    on: bool,
    /// From 0, not heard, to 1.
    amount: f64,
    /// Frames heard since the filters were empty, up to the warm-up.
    warm: usize,
    rotors: [Rotor; 2],
    now: usize,
}

impl RotarySpeaker {
    /// Switched on, at slow speed and already turning.
    pub fn new(rate: SampleRate) -> Self {
        let rate = rate.as_f64();
        Self {
            warm: (WARM_UP_SECS * rate) as usize,
            rate,
            speed: RotarySpeed::Slow,
            on: true,
            amount: 1.0,
            rotors: [Rotor::new(0, rate), Rotor::new(1, rate)],
            now: 0,
        }
    }

    /// Asks the rotors to go to another speed, from the next frame on.
    #[nonblocking]
    pub fn set_speed(&mut self, speed: RotarySpeed) {
        self.speed = speed;
    }

    #[nonblocking]
    pub fn speed(&self) -> RotarySpeed {
        self.speed
    }

    #[nonblocking]
    pub fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    #[nonblocking]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let target = f64::from(self.on);
        let step = 1.0 / (FADE_SECS * self.rate);
        let warm_up = (WARM_UP_SECS * self.rate) as usize;
        for (l, r) in left.iter_mut().zip(right) {
            for rotor in &mut self.rotors {
                rotor.turn(self.speed, self.rate);
            }
            if self.amount == 0.0 {
                if !self.on {
                    self.warm = 0;
                    continue;
                }
                if self.warm == 0 {
                    for rotor in &mut self.rotors {
                        rotor.forget();
                    }
                }
            }
            let dry = [*l, *r].map(|x| {
                if x.is_finite() {
                    f64::from(x.clamp(-LOUDEST, LOUDEST))
                } else {
                    0.0
                }
            });
            let x = 0.5 * (dry[0] + dry[1]);
            self.now = (self.now + 1) % LINE;
            let [horn, drum] = &mut self.rotors;
            let horn = horn.hear(self.now, x);
            let drum = drum.hear(self.now, x);
            if self.warm < warm_up {
                self.warm += 1;
                continue;
            }
            self.amount = if self.on {
                (self.amount + step).min(target)
            } else {
                (self.amount - step).max(target)
            };
            // Faded out: the dry sound, exactly.
            if self.amount == 0.0 {
                continue;
            }
            for (side, out) in [l, r].into_iter().enumerate() {
                let wet = horn[side] + drum[side];
                *out = (dry[side] + self.amount * (wet - dry[side])) as f32;
            }
        }
    }

    /// Forgets all audio and puts the rotors where they start, already at the
    /// speed asked for.
    #[nonblocking]
    pub fn reset(&mut self) {
        for rotor in &mut self.rotors {
            rotor.forget();
            rotor.hz = rotor.aim(self.speed);
            rotor.at = 0.0;
        }
        self.amount = f64::from(self.on);
        self.warm = if self.on {
            (WARM_UP_SECS * self.rate) as usize
        } else {
            0
        };
        self.now = 0;
    }
}
