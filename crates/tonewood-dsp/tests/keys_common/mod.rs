//! What the tests of the electric piano and the synth share: playing notes, and
//! measuring what comes out.
#![allow(dead_code)]

use std::f64::consts::{PI, TAU};

use tonewood_dsp::{ElectricPiano, KeyEvent, Synth, TimedKeyEvent};

pub const SR: f64 = 48_000.0;

pub trait Plays {
    fn play(&mut self, left: &mut [f32], right: &mut [f32], events: &[TimedKeyEvent]);

    fn stereo(&mut self, frames: usize, events: &[TimedKeyEvent]) -> [Vec<f32>; 2] {
        // What was there is written over.
        let (mut l, mut r) = (vec![9.0; frames], vec![9.0; frames]);
        self.play(&mut l, &mut r, events);
        [l, r]
    }

    fn left(&mut self, frames: usize, events: &[TimedKeyEvent]) -> Vec<f32> {
        let [l, _] = self.stereo(frames, events);
        l
    }

    /// The same in blocks of `block`, both sides one after the other.
    fn in_blocks(&mut self, frames: usize, block: usize, events: &[TimedKeyEvent]) -> Vec<f32> {
        let mut out = [Vec::new(), Vec::new()];
        for at in (0..frames).step_by(block) {
            let n = block.min(frames - at);
            let here: Vec<_> = events
                .iter()
                .filter(|e| (at..at + n).contains(&(e.offset as usize)))
                .map(|e| TimedKeyEvent {
                    offset: e.offset - at as u32,
                    ..*e
                })
                .collect();
            for (out, part) in out.iter_mut().zip(self.stereo(n, &here)) {
                out.extend(part);
            }
        }
        out.concat()
    }
}

impl Plays for ElectricPiano {
    fn play(&mut self, left: &mut [f32], right: &mut [f32], events: &[TimedKeyEvent]) {
        self.process(left, right, events);
    }
}

impl Plays for Synth {
    fn play(&mut self, left: &mut [f32], right: &mut [f32], events: &[TimedKeyEvent]) {
        self.process(left, right, events);
    }
}

pub fn at(offset: usize, event: KeyEvent) -> TimedKeyEvent {
    TimedKeyEvent {
        offset: offset as u32,
        event,
    }
}

pub fn on(key: u8, velocity: u8, offset: usize) -> TimedKeyEvent {
    at(offset, KeyEvent::NoteOn { key, velocity })
}

pub fn off(key: u8, offset: usize) -> TimedKeyEvent {
    at(offset, KeyEvent::NoteOff { key })
}

pub fn pitch(key: u8) -> f64 {
    440.0 * ((f64::from(key) - 69.0) / 12.0).exp2()
}

pub fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1.0e-20).log10()
}

pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

pub fn peak(x: &[f32]) -> f64 {
    x.iter().fold(0.0, |most, &x| most.max(f64::from(x).abs()))
}

/// The largest second difference, which a jump or a corner makes large.
pub fn roughest(x: &[f32]) -> f64 {
    x.windows(3)
        .map(|w| f64::from(w[2] - 2.0 * w[1] + w[0]).abs())
        .fold(0.0, f64::max)
}

/// Height and phase of a tone at `hz`, through a Hann window.
pub fn tone(x: &[f32], hz: f64, sr: f64) -> (f64, f64) {
    let n = x.len() as f64;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let w = 1.0 - (TAU * i as f64 / n).cos();
        let (sin, cos) = (TAU * hz * i as f64 / sr).sin_cos();
        re += w * f64::from(x) * cos;
        im -= w * f64::from(x) * sin;
    }
    (2.0 * re.hypot(im) / n, im.atan2(re))
}

pub fn height(x: &[f32], hz: f64) -> f64 {
    tone(x, hz, SR).0
}

/// How many cents the tone near `about` is off it, from how its phase runs on
/// between two stretches.
pub fn cents_off(x: &[f32], about: f64, sr: f64) -> f64 {
    let (window, hop) = (x.len() / 2, x.len() / 4);
    let apart = hop as f64 / sr;
    let ran = tone(&x[hop..hop + window], about, sr).1 - tone(&x[..window], about, sr).1;
    let extra = ran - TAU * about * apart;
    let hz = about + (extra - TAU * (extra / TAU).round()) / (TAU * apart);
    1200.0 * (hz / about).log2()
}

/// The power at each multiple of `sr` over the length, up to half of `sr`,
/// through a window whose skirts are 180 dB down.
fn spectrum(x: &[f32]) -> Vec<f64> {
    const WINDOW: [f64; 7] = [
        0.271_051_400_693_42,
        -0.433_297_939_234_48,
        0.218_122_999_543_11,
        -0.065_925_446_388_03,
        0.010_811_742_098_37,
        -0.000_776_584_825_22,
        0.000_013_887_217_35,
    ];
    let n = x.len();
    assert!(n.is_power_of_two());
    let bits = n.trailing_zeros();
    let mut z = vec![[0.0; 2]; n];
    for (i, &x) in x.iter().enumerate() {
        let turn = TAU * i as f64 / n as f64;
        let w: f64 = (0..7).map(|k| WINDOW[k] * (k as f64 * turn).cos()).sum();
        z[i.reverse_bits() >> (usize::BITS - bits)][0] = w * f64::from(x);
    }
    let mut half = 1;
    while half < n {
        for k in 0..half {
            let (sin, cos) = (-PI * k as f64 / half as f64).sin_cos();
            for i in (k..n).step_by(2 * half) {
                let ([a, b], [c, d]) = (z[i], z[i + half]);
                let (c, d) = (c * cos - d * sin, c * sin + d * cos);
                z[i] = [a + c, b + d];
                z[i + half] = [a - c, b - d];
            }
        }
        half *= 2;
    }
    z[..n / 2].iter().map(|[a, b]| a * a + b * b).collect()
}

/// How loud everything is that is further than `near` Hz from a multiple of
/// `hz`, against all of it.
pub fn wrong_notes_db(x: &[f32], hz: f64, near: f64, sr: f64) -> f64 {
    let step = sr / x.len() as f64;
    assert!(near >= 7.0 * step && near < hz / 3.0);
    let (mut wrong, mut all) = (0.0, 0.0);
    for (i, power) in spectrum(x).into_iter().enumerate() {
        let f = i as f64 * step;
        all += power;
        if (f - hz * (f / hz).round()).abs() > near {
            wrong += power;
        }
    }
    10.0 * (wrong / all).max(1.0e-30).log10()
}

/// A number stream that is the same every run.
pub fn random(state: &mut u64) -> usize {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1);
    (*state >> 33) as usize
}

/// Keys and the pedal going up and down at random.
pub fn playing(frames: usize, apart: usize, state: &mut u64) -> Vec<TimedKeyEvent> {
    let mut events = Vec::new();
    let mut offset = 0;
    loop {
        offset += random(state) % apart;
        if offset >= frames {
            return events;
        }
        let key = 40 + (random(state) % 37) as u8;
        events.push(match random(state) % 16 {
            0 => at(offset, KeyEvent::Sustain(true)),
            1 => at(offset, KeyEvent::Sustain(false)),
            2..=8 => off(key, offset),
            _ => on(key, 1 + (random(state) % 127) as u8, offset),
        });
    }
}
