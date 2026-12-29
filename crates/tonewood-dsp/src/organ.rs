//! A modeled tonewheel organ (Spec Section 5.3): 91 wheels that always turn,
//! drawbars, key contacts, percussion, the scanner vibrato and chorus, and a
//! tube preamp.
//!
//! A key makes no sound of its own. It only closes contacts that let wheels
//! through, so the cost is one sum over the wheels however many keys are down,
//! and a note always has the phase its wheel happens to be at.
//!
//! What is simpler than in the instrument: the wheels are pure sines, all
//! equally loud (no tapering, leakage or crosstalk); each pedal drawbar is one
//! wheel rather than a mixture; vibrato is on for both manuals and the pedals
//! or for none; and percussion does not lower the drawbars' volume. Times and
//! depths were chosen, not measured from an organ.
//!
//! The output is mono on both sides and [`Organ::latency_frames`] late, the
//! preamp's filters' delay, with drive or without. All of it is timed by the
//! frames processed, never by the block size.

use std::f64::consts::TAU;

use rtsan_standalone::nonblocking;

use crate::compressor::{keep, within};
use crate::saturation::{Saturation, Saturator, Warmth};
use crate::SampleRate;

/// The wheels, numbered from 1 as on the instrument.
pub const TONEWHEELS: usize = 91;
/// MIDI notes of the 61 keys of a manual and the 25 pedals.
pub const MANUAL_KEYS: [u8; 2] = [36, 96];
pub const PEDAL_KEYS: [u8; 2] = [24, 48];
/// The scanner's turns a second: 412 a minute.
pub const SCANNER_HZ: f64 = 6.87;
/// Seconds for the percussion to fall 60 dB.
pub const PERCUSSION_FAST_SECS: f64 = 1.0;
pub const PERCUSSION_SLOW_SECS: f64 = 4.0;
/// The latest that a contact closes or opens after its key.
pub const CONTACT_SPREAD_SECS: f64 = 0.004;

/// Driver and driven gear of each note, C first. The motor shaft turns 20 times
/// a second, and a wheel has 2, 4, 8 and so on up to 128 teeth by octave, so
/// its pitch is `20 * driver / driven * teeth`. A comes out exact and the rest of
/// wheels 1 to 84 within 0.7 cents of equal temperament. The top seven (85 to
/// 91) have 192 teeth and use the gears of F to B, three halves of the teeth and
/// so a fifth higher, which leaves them up to 2 cents sharp.
const GEARS: [[f64; 2]; 12] = [
    [85.0, 104.0],
    [71.0, 82.0],
    [67.0, 73.0],
    [105.0, 108.0],
    [103.0, 100.0],
    [84.0, 77.0],
    [74.0, 64.0],
    [98.0, 80.0],
    [96.0, 74.0],
    [88.0, 64.0],
    [67.0, 46.0],
    [108.0, 70.0],
];

/// Semitones from the 8' pitch of a manual's drawbars: 16', 5 1/3', 8', 4',
/// 2 2/3', 2', 1 3/5', 1 1/3', 1'.
const HARMONICS: [i32; 9] = [-12, 7, 0, 12, 19, 24, 28, 31, 36];
/// How loud one wheel is through a drawbar at 8: -22 dBFS.
const WHEEL_LEVEL: f64 = 0.08;
/// Percussion is as loud as a drawbar at 8, or half that when soft.
const SOFT: f64 = 0.501_187;
/// How far the scanner's delay swings in V1/C1, V2/C2 and V3/C3.
const SWING_SECS: [f64; 3] = [0.000_35, 0.000_65, 0.001];
/// The time constant of a contact's edge, from no click to all of it.
const CLICK_SECS: [f64; 2] = [0.003, 0.000_02];
/// Time constant of each of the two halves of a drawbar's or switch's glide.
const GLIDE_SECS: f64 = 0.004;

const MANUAL_COUNT: usize = 61;
const KEYS: usize = 2 * MANUAL_COUNT + 25;
const BUSES: usize = 20;
/// The first drawbar bus of each manual.
const FIRST_BUS: [usize; 3] = [0, 9, 18];
/// What glides: the buses, then these.
const PERC_2ND: usize = BUSES;
const PERC_3RD: usize = BUSES + 1;
const SWING: usize = BUSES + 2;
const WET: usize = BUSES + 3;
const GLIDES: usize = BUSES + 4;
/// The wheels rounded up to a multiple of the lanes summed at once.
const LANES: usize = 8;
const SLOTS: usize = 96;
/// A power of two that holds the longest swing at 96 kHz.
const SCAN: usize = 256;

/// The frequency of a wheel, numbered 1 to 91.
pub fn tonewheel_hz(number: usize) -> f64 {
    let at = number.clamp(1, TONEWHEELS) - 1;
    let (note, teeth) = if at < 84 {
        (at % 12, f64::from(2_u32 << (at / 12)))
    } else {
        (at - 84 + 5, 192.0)
    };
    let [driver, driven] = GEARS[note];
    20.0 * driver / driven * teeth
}

/// The wheel, from 0, that a key's drawbar lets through. Pitches below or above
/// what a manual reaches repeat the octave inside it (foldback).
#[nonblocking]
fn wheel(manual: usize, key: usize, drawbar: usize) -> usize {
    if manual == 2 {
        return key + 12 * drawbar;
    }
    let mut n = 13 + key as i32 + HARMONICS[drawbar];
    while n < 13 {
        n += 12;
    }
    while n > TONEWHEELS as i32 {
        n -= 12;
    }
    n as usize - 1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Manual {
    Upper,
    Lower,
    Pedals,
}

/// A key going down or up. Keys are MIDI notes; those the manual does not have
/// are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrganEvent {
    NoteOn { manual: Manual, key: u8 },
    NoteOff { manual: Manual, key: u8 },
    AllOff,
}

/// An event `offset` frames into the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedOrganEvent {
    pub offset: u32,
    pub event: OrganEvent,
}

/// The harmonic percussion of the upper manual. While it is on, the 1' drawbar
/// of that manual is silent, as on the instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Percussion {
    pub on: bool,
    /// An octave and a fifth above the key, rather than an octave.
    pub third: bool,
    pub soft: bool,
    pub slow: bool,
}

/// The scanner: vibrato (V) is the swinging pitch alone, chorus (C) mixes it
/// with the steady one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Vibrato {
    #[default]
    Off,
    V1,
    V2,
    V3,
    C1,
    C2,
    C3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrganSettings {
    /// 16' to 1', each 0 (silent) to 8, 3 dB a step.
    pub upper: [u8; 9],
    pub lower: [u8; 9],
    /// 16' and 8'.
    pub pedals: [u8; 2],
    pub percussion: Percussion,
    pub vibrato: Vibrato,
    /// From 0, soft contacts, to 1, the hardest key click.
    pub click: f64,
    /// From 0, off, to 1, the most the preamp is driven.
    pub drive: f64,
}

impl Default for OrganSettings {
    fn default() -> Self {
        Self {
            upper: [8, 8, 8, 0, 0, 0, 0, 0, 0],
            lower: [8, 8, 8, 0, 0, 0, 0, 0, 0],
            pedals: [8, 0],
            percussion: Percussion::default(),
            vibrato: Vibrato::Off,
            click: 0.7,
            drive: 0.0,
        }
    }
}

impl OrganSettings {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            upper: self.upper.map(|d| d.min(8)),
            lower: self.lower.map(|d| d.min(8)),
            pedals: self.pedals.map(|d| d.min(8)),
            click: within(self.click, [0.0, 1.0], 0.0),
            drive: within(self.drive, [0.0, 1.0], 0.0),
            ..self
        }
    }

    #[nonblocking]
    fn saturation(&self) -> Saturation {
        Saturation {
            on: self.drive > 0.0,
            character: Warmth::Tube,
            drive_db: 24.0 * self.drive,
            blend: 1.0,
            output_db: 0.0,
        }
    }

    /// Where everything that glides is headed.
    #[nonblocking]
    fn aims(&self, rate: f64) -> [f64; GLIDES] {
        let mut aims = [0.0; GLIDES];
        let drawbars = self.upper.iter().chain(&self.lower).chain(&self.pedals);
        for (aim, &d) in aims.iter_mut().zip(drawbars) {
            if d > 0 {
                *aim = 10.0_f64.powf(-3.0 * f64::from(8 - d) / 20.0);
            }
        }
        let p = self.percussion;
        if p.on {
            aims[8] = 0.0;
            let level = if p.soft { SOFT } else { 1.0 };
            aims[if p.third { PERC_3RD } else { PERC_2ND }] = level;
        }
        let (depth, wet) = match self.vibrato {
            Vibrato::Off => (None, 0.0),
            Vibrato::V1 => (Some(0), 1.0),
            Vibrato::V2 => (Some(1), 1.0),
            Vibrato::V3 => (Some(2), 1.0),
            Vibrato::C1 => (Some(0), 0.5),
            Vibrato::C2 => (Some(1), 0.5),
            Vibrato::C3 => (Some(2), 0.5),
        };
        aims[SWING] = depth.map_or(0.0, |d: usize| SWING_SECS[d] * rate);
        aims[WET] = wet;
        aims
    }
}

/// The wheels as turning points, which needs no call to sine per frame.
#[derive(Debug, Clone)]
struct Wheels {
    sin: [f64; SLOTS],
    cos: [f64; SLOTS],
    turn_sin: [f64; SLOTS],
    turn_cos: [f64; SLOTS],
    /// Where each wheel's gain is headed, and where it is, through the drawbars
    /// and through the percussion.
    aim: [f64; SLOTS],
    gain: [f64; SLOTS],
    perc_aim: [f64; SLOTS],
    perc_gain: [f64; SLOTS],
}

/// A number from 0 to 1 that looks random and is the same every time.
fn scattered(n: u64) -> f64 {
    let mut x = n.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x ^ (x >> 31)) as f64 / u64::MAX as f64
}

impl Wheels {
    fn new(rate: f64) -> Self {
        let mut wheels = Self {
            sin: [0.0; SLOTS],
            cos: [1.0; SLOTS],
            turn_sin: [0.0; SLOTS],
            turn_cos: [1.0; SLOTS],
            aim: [0.0; SLOTS],
            gain: [0.0; SLOTS],
            perc_aim: [0.0; SLOTS],
            perc_gain: [0.0; SLOTS],
        };
        for w in 0..TONEWHEELS {
            let (s, c) = (TAU * tonewheel_hz(w + 1) / rate).sin_cos();
            wheels.turn_sin[w] = s;
            wheels.turn_cos[w] = c;
            // Scattered starts, as if the motor had been on for a while.
            (wheels.sin[w], wheels.cos[w]) = (TAU * scattered(w as u64)).sin_cos();
        }
        wheels
    }

    /// Turns every wheel by a frame. Returns what comes through the drawbars
    /// and through the percussion.
    #[inline]
    #[nonblocking]
    fn next(&mut self, edge: f64) -> (f64, f64) {
        let mut sums = [0.0; LANES];
        let mut perc = [0.0; LANES];
        for at in (0..SLOTS).step_by(LANES) {
            for lane in 0..LANES {
                let w = at + lane;
                let toward = |gain: f64, aim: f64| {
                    let left = aim - gain;
                    if left.abs() < 1.0e-6 {
                        aim
                    } else {
                        gain + left * edge
                    }
                };
                self.gain[w] = toward(self.gain[w], self.aim[w]);
                self.perc_gain[w] = toward(self.perc_gain[w], self.perc_aim[w]);
                let (s, c) = (self.sin[w], self.cos[w]);
                sums[lane] += self.gain[w] * s;
                perc[lane] += self.perc_gain[w] * s;
                self.sin[w] = s * self.turn_cos[w] + c * self.turn_sin[w];
                self.cos[w] = c * self.turn_cos[w] - s * self.turn_sin[w];
            }
        }
        (sums.iter().sum(), perc.iter().sum())
    }

    /// Takes out what rounding has added to the circles' size.
    #[nonblocking]
    fn round_off(&mut self) {
        for (s, c) in self.sin.iter_mut().zip(&mut self.cos) {
            let fix = 1.5 - 0.5 * (*s * *s + *c * *c);
            *s *= fix;
            *c *= fix;
        }
    }
}

/// The contacts under all the keys, and how many are closed to each wheel.
#[derive(Debug, Clone)]
struct Contacts {
    held: [bool; KEYS],
    closed: [u16; KEYS],
    due: [[u64; 9]; KEYS],
    delay: [[u16; 9]; KEYS],
    /// By drawbar bus and wheel.
    count: [[u16; SLOTS]; BUSES],
    /// The next frame at which a contact may move.
    next: u64,
    upper_held: usize,
}

impl Contacts {
    fn new(rate: f64) -> Self {
        let most = CONTACT_SPREAD_SECS * rate;
        let mut delay = [[0; 9]; KEYS];
        for (i, d) in delay.as_flattened_mut().iter_mut().enumerate() {
            *d = (scattered(1000 + i as u64) * most) as u16;
        }
        Self {
            held: [false; KEYS],
            closed: [0; KEYS],
            due: [[0; 9]; KEYS],
            delay,
            count: [[0; SLOTS]; BUSES],
            next: u64::MAX,
            upper_held: 0,
        }
    }

    #[nonblocking]
    fn index(manual: Manual, key: u8) -> Option<usize> {
        let ([low, high], first) = match manual {
            Manual::Upper => (MANUAL_KEYS, 0),
            Manual::Lower => (MANUAL_KEYS, MANUAL_COUNT),
            Manual::Pedals => (PEDAL_KEYS, 2 * MANUAL_COUNT),
        };
        (low..=high)
            .contains(&key)
            .then(|| first + usize::from(key - low))
    }

    #[nonblocking]
    fn hold(&mut self, i: usize, down: bool, now: u64) {
        if self.held[i] == down {
            return;
        }
        self.held[i] = down;
        if i < MANUAL_COUNT {
            self.upper_held = if down {
                self.upper_held + 1
            } else {
                self.upper_held - 1
            };
        }
        for (due, &delay) in self.due[i].iter_mut().zip(&self.delay[i]) {
            *due = now + u64::from(delay);
        }
        self.next = now;
    }

    /// Moves the contacts that are due. Says whether any did.
    #[nonblocking]
    fn settle(&mut self, now: u64) -> bool {
        let (mut next, mut moved) = (u64::MAX, false);
        for i in 0..KEYS {
            let manual = (i / MANUAL_COUNT).min(2);
            let drawbars = if manual == 2 { 2 } else { 9 };
            let want = if self.held[i] {
                (1_u16 << drawbars) - 1
            } else {
                0
            };
            if self.closed[i] == want {
                continue;
            }
            for d in 0..drawbars {
                if (self.closed[i] ^ want) & (1 << d) == 0 {
                    continue;
                }
                if self.due[i][d] > now {
                    next = next.min(self.due[i][d]);
                    continue;
                }
                self.closed[i] ^= 1 << d;
                moved = true;
                let w = wheel(manual, i - manual * MANUAL_COUNT, d);
                let count = &mut self.count[FIRST_BUS[manual] + d][w];
                if want == 0 {
                    *count -= 1;
                } else {
                    *count += 1;
                }
            }
        }
        self.next = next;
        moved
    }
}

/// The scanner's delay line.
#[derive(Debug, Clone)]
struct Scanner {
    line: [f64; SCAN],
    at: usize,
    /// Of a turn.
    turn: f64,
    step: f64,
}

impl Scanner {
    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64, swing: f64, wet: f64) -> f64 {
        self.at = (self.at + 1) % SCAN;
        self.line[self.at] = x;
        let up_and_down = 1.0 - (2.0 * self.turn - 1.0).abs();
        self.turn += self.step;
        if self.turn >= 1.0 {
            self.turn -= 1.0;
        }
        if wet == 0.0 {
            return x;
        }
        let late = 2.0 + swing * up_and_down;
        let whole = late as usize;
        let t = late - whole as f64;
        let [a, b, c, d] = [whole - 1, whole, whole + 1, whole + 2]
            .map(|age| self.line[(self.at + SCAN - age) % SCAN]);
        let bend = 2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a);
        let late = b + 0.5 * t * (c - a + t * bend);
        x + wet * (late - x)
    }
}

/// The organ. It allocates nothing, and all of it may be called on the audio
/// thread.
#[derive(Debug, Clone)]
pub struct Organ {
    rate: f64,
    settings: OrganSettings,
    target: [f64; GLIDES],
    /// On its way to `target`, with `values` behind it.
    lead: [f64; GLIDES],
    values: [f64; GLIDES],
    gliding: bool,
    /// The wheels' aims are out of date.
    stale: bool,
    glide: f64,
    edge: f64,
    wheels: Wheels,
    contacts: Contacts,
    /// The percussion's level, from 1 on striking, and what is left of it after
    /// a frame.
    strike: f64,
    fade: f64,
    scanner: Scanner,
    preamp: Saturator,
    now: u64,
}

impl Organ {
    pub fn new(rate: SampleRate, settings: OrganSettings) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let aims = settings.aims(sr);
        let mut organ = Self {
            rate: sr,
            settings,
            target: aims,
            lead: aims,
            values: aims,
            gliding: false,
            stale: true,
            glide: keep(GLIDE_SECS, sr),
            edge: 1.0,
            wheels: Wheels::new(sr),
            contacts: Contacts::new(sr),
            strike: 0.0,
            fade: 0.0,
            scanner: Scanner {
                line: [0.0; SCAN],
                at: 0,
                turn: 0.0,
                step: SCANNER_HZ / sr,
            },
            preamp: Saturator::new(rate, settings.saturation()),
            now: 0,
        };
        organ.follow();
        organ
    }

    /// How many frames after its event a sound comes out, not counting the
    /// contact's own delay. Always the same.
    #[nonblocking]
    pub fn latency_frames(&self) -> usize {
        self.preamp.latency_frames()
    }

    /// What follows from the settings without gliding.
    #[nonblocking]
    fn follow(&mut self) {
        let [soft, hard] = CLICK_SECS;
        let secs = soft * (hard / soft).powf(self.settings.click);
        self.edge = 1.0 - keep(secs, self.rate);
        let secs = if self.settings.percussion.slow {
            PERCUSSION_SLOW_SECS
        } else {
            PERCUSSION_FAST_SECS
        };
        self.fade = 0.001_f64.powf(1.0 / (secs * self.rate));
    }

    /// Changes the settings from the next frame on. Drawbars and switches
    /// glide.
    #[nonblocking]
    pub fn set(&mut self, settings: OrganSettings) {
        self.settings = settings.sane();
        self.target = self.settings.aims(self.rate);
        self.gliding = true;
        self.follow();
        self.preamp.set(self.settings.saturation());
    }

    /// The settings, with every value inside its range.
    #[nonblocking]
    pub fn settings(&self) -> OrganSettings {
        self.settings
    }

    /// A key going down or up before the next frame.
    #[nonblocking]
    pub fn event(&mut self, event: OrganEvent) {
        let now = self.now;
        match event {
            OrganEvent::NoteOn { manual, key } => {
                if let Some(i) = Contacts::index(manual, key) {
                    // Struck only by the first key of the upper manual.
                    if manual == Manual::Upper && self.contacts.upper_held == 0 {
                        self.strike = 1.0;
                    }
                    self.contacts.hold(i, true, now);
                }
            }
            OrganEvent::NoteOff { manual, key } => {
                if let Some(i) = Contacts::index(manual, key) {
                    self.contacts.hold(i, false, now);
                }
            }
            OrganEvent::AllOff => {
                for i in 0..KEYS {
                    self.contacts.hold(i, false, now);
                }
            }
        }
    }

    #[nonblocking]
    fn glide(&mut self) {
        let all = self.lead.iter_mut().zip(&mut self.values);
        for ((lead, value), &target) in all.zip(&self.target) {
            let toward = |from: &mut f64, to: f64, keep: f64| {
                let left = to - *from;
                *from = if left.abs() < 1.0e-6 {
                    to
                } else {
                    to - left * keep
                };
            };
            toward(lead, target, self.glide);
            toward(value, *lead, self.glide);
        }
        self.gliding = self.lead != self.target || self.values != self.target;
        self.stale = true;
    }

    #[nonblocking]
    fn aim(&mut self) {
        self.stale = false;
        let wheels = &mut self.wheels;
        wheels.aim = [0.0; SLOTS];
        for (count, &level) in self.contacts.count.iter().zip(&self.values) {
            for (aim, &n) in wheels.aim.iter_mut().zip(count) {
                *aim += level * f64::from(n);
            }
        }
        // Percussion takes its signal from the upper manual's 4' or 2 2/3'
        // contacts, wherever those drawbars stand.
        let [second, third] = [PERC_2ND, PERC_3RD].map(|i| self.values[i]);
        let counts = self.contacts.count[3].iter().zip(&self.contacts.count[4]);
        for (aim, (&a, &b)) in wheels.perc_aim.iter_mut().zip(counts) {
            *aim = second * f64::from(a) + third * f64::from(b);
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self) -> f32 {
        if self.gliding {
            self.glide();
        }
        if self.now >= self.contacts.next {
            self.stale |= self.contacts.settle(self.now);
        }
        if self.stale {
            self.aim();
        }
        let (bars, perc) = self.wheels.next(self.edge);
        let x = WHEEL_LEVEL * (bars + self.strike * perc);
        self.strike *= self.fade;
        if self.strike < 1.0e-7 {
            self.strike = 0.0;
        }
        self.now += 1;
        if self.now % 4096 == 0 {
            self.wheels.round_off();
        }
        self.scanner.next(x, self.values[SWING], self.values[WET]) as f32
    }

    /// Writes the next frames over what is there: as many as the shorter side
    /// has. `events` are in order of their offsets; any past the end of the
    /// block take effect at its end, so that no key is ever lost.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], events: &[TimedOrganEvent]) {
        let frames = left.len().min(right.len());
        let mut events = events.iter().peekable();
        for (i, x) in left.iter_mut().take(frames).enumerate() {
            while let Some(e) = events.next_if(|e| e.offset as usize <= i) {
                self.event(e.event);
            }
            *x = self.next();
        }
        for e in events {
            self.event(e.event);
        }
        right[..frames].copy_from_slice(&left[..frames]);
        self.preamp
            .process(&mut left[..frames], &mut right[..frames]);
    }

    /// Lets go of every key at once and starts the wheels and the scanner
    /// afresh, with the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.target = self.settings.aims(self.rate);
        (self.lead, self.values) = (self.target, self.target);
        (self.gliding, self.stale) = (false, true);
        for w in 0..TONEWHEELS {
            (self.wheels.sin[w], self.wheels.cos[w]) = (TAU * scattered(w as u64)).sin_cos();
        }
        self.wheels.gain = [0.0; SLOTS];
        self.wheels.perc_gain = [0.0; SLOTS];
        let contacts = &mut self.contacts;
        contacts.held = [false; KEYS];
        contacts.closed = [0; KEYS];
        contacts.count = [[0; SLOTS]; BUSES];
        contacts.next = u64::MAX;
        contacts.upper_held = 0;
        self.strike = 0.0;
        self.scanner.line = [0.0; SCAN];
        (self.scanner.at, self.scanner.turn) = (0, 0.0);
        self.preamp.reset();
        self.now = 0;
    }
}
