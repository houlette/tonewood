//! Rooms, plates and halls: early reflections, and a late tail from a
//! sixteen-line feedback delay network with an orthogonal (Hadamard) matrix.
//!
//! Every line has a loop gain below one, so the tail always dies away, and
//! state below [`FLUSH`] is zeroed, so it reaches exact silence.

use std::f64::consts::TAU;

use rtsan_standalone::nonblocking;

use crate::SampleRate;

const LINES: usize = 16;
/// -200 dBFS.
const FLUSH: f32 = 1.0e-10;
/// Less if the diffusers would ring for longer than the tail.
const DIFFUSION: f64 = 0.66;
/// The right side's reflections are this much later than their mirror images
/// from the left, so that a centered source is not a mono room.
const RIGHT_STRETCH: f64 = 1.07;
/// The two sides' diffusers differ by this much, which keeps them apart.
const RIGHT_DIFFUSERS: f64 = 1.13;

#[inline]
#[nonblocking]
pub(super) fn flush(v: f32) -> f32 {
    if v.abs() < FLUSH {
        0.0
    } else {
        v
    }
}

/// How long something rings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Ring {
    /// Seconds in which low notes fall by 60 dB.
    pub decay_secs: f64,
    /// Where it takes half as long.
    pub damping_hz: f64,
}

/// The loss of one pass around a loop: a one-pole low-pass.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Loss {
    /// What it lets through of low notes.
    pub gain: f64,
    pub feed: f32,
    pub keep: f32,
}

impl Loss {
    /// For a loop that takes low notes `secs`, and those at the damping
    /// frequency `damped_secs`.
    #[nonblocking]
    pub(super) fn new(ring: Ring, secs: f64, damped_secs: f64, rate: f64) -> Self {
        let per_sec = -3.0 * std::f64::consts::LN_10 / ring.decay_secs;
        let gain = (per_sec * secs).exp();
        // The square of how much less passes at the damping frequency.
        let less = (2.0 * per_sec * (2.0 * damped_secs - secs)).exp();
        let b = (1.0 - less * (TAU * ring.damping_hz / rate).cos()) / (1.0 - less);
        let pole = 1.0 / (b + (b * b - 1.0).max(0.0).sqrt());
        Self {
            gain,
            feed: (gain * (1.0 - pole)) as f32,
            keep: pole as f32,
        }
    }
}

/// A delay line read before it is written.
pub(super) struct Line {
    buf: Box<[f32]>,
    pos: usize,
}

impl Line {
    pub(super) fn new(frames: usize) -> Self {
        Self {
            buf: vec![0.0; frames.max(1)].into_boxed_slice(),
            pos: 0,
        }
    }

    /// The oldest sample: as many frames old as the line is long.
    #[inline]
    #[nonblocking]
    pub(super) fn oldest(&self) -> f32 {
        self.buf[self.pos]
    }

    #[inline]
    #[nonblocking]
    pub(super) fn push(&mut self, x: f32) {
        self.buf[self.pos] = x;
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
    }

    /// The sample pushed `age` pushes ago, from 1 to the line's length.
    #[inline]
    #[nonblocking]
    pub(super) fn aged(&self, age: usize) -> f32 {
        let at = if self.pos >= age {
            self.pos - age
        } else {
            self.pos + self.buf.len() - age
        };
        self.buf[at]
    }

    #[nonblocking]
    pub(super) fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    #[inline]
    #[nonblocking]
    fn allpass(&mut self, x: f32, diffusion: f32) -> f32 {
        let held = self.oldest();
        let v = flush(x + diffusion * held);
        self.push(v);
        held - diffusion * v
    }
}

/// What a room, plate or hall is made of. All times are in milliseconds.
pub(super) struct Design {
    /// Time, gain, and place from -1 (left) to 1 (right) of each reflection of
    /// a source on the left.
    early: &'static [(f64, f64, f64)],
    /// Before the late tail starts to build up.
    late_after: f64,
    diffusers: [f64; 4],
    lines: [f64; LINES],
    /// Scales the whole; see the loudness test.
    level: f64,
}

pub(super) const ROOM: Design = Design {
    early: &[
        (3.1, 0.40, -0.8),
        (5.3, 0.36, 0.9),
        (7.9, 0.33, -0.6),
        (10.3, 0.29, 0.7),
        (13.7, 0.25, -1.0),
        (17.1, 0.21, 1.0),
        (21.1, 0.17, 0.5),
        (25.7, 0.14, -0.7),
    ],
    late_after: 6.0,
    diffusers: [1.7, 2.9, 4.3, 6.1],
    lines: [
        9.1, 10.7, 12.1, 13.7, 14.9, 16.7, 18.1, 19.7, 21.1, 22.9, 24.1, 25.9, 27.7, 29.3, 31.1,
        33.1,
    ],
    level: 0.9,
};

pub(super) const PLATE: Design = Design {
    early: &[],
    late_after: 0.0,
    diffusers: [1.3, 2.3, 3.7, 5.9],
    lines: [
        11.3, 13.1, 14.9, 17.3, 19.1, 21.7, 23.9, 26.3, 28.7, 31.1, 33.7, 36.1, 38.9, 41.9, 44.3,
        47.9,
    ],
    level: 1.27,
};

pub(super) const HALL: Design = Design {
    early: &[
        (13.1, 0.30, -0.8),
        (19.7, 0.28, 0.9),
        (26.3, 0.25, -0.9),
        (34.9, 0.23, 0.7),
        (43.1, 0.20, 1.0),
        (52.7, 0.18, -0.6),
        (63.1, 0.15, 0.6),
        (74.9, 0.13, -1.0),
    ],
    late_after: 16.0,
    diffusers: [5.3, 8.9, 14.3, 23.1],
    lines: [
        41.3, 44.9, 48.1, 51.7, 55.3, 58.9, 62.3, 65.9, 69.1, 73.3, 77.3, 80.9, 84.7, 88.3, 92.9,
        97.1,
    ],
    level: 1.0,
};

struct Reflection {
    age: usize,
    /// To the left and right.
    gains: [f32; 2],
}

pub(super) struct Tank {
    rate: f64,
    ring: Option<Ring>,
    /// What came in, per side.
    fed: [Line; 2],
    early: [Box<[Reflection]>; 2],
    late_after: usize,
    diffusers: [[Line; 4]; 2],
    diffusion: [[f32; 4]; 2],
    lines: [Line; LINES],
    /// Of the late tail, going in.
    gain: f32,
    feed: [f32; LINES],
    keep: [f32; LINES],
    low: [f32; LINES],
    level: f32,
}

impl Tank {
    pub(super) fn new(design: &Design, rate: SampleRate) -> Self {
        let rate = rate.as_f64();
        let frames = |ms: f64| ((ms * rate / 1000.0).round() as usize).max(1);
        let early = [(1.0, 1.0), (RIGHT_STRETCH, -1.0)].map(|(stretch, side)| {
            let reflection = |&(ms, gain, place): &(f64, f64, f64)| Reflection {
                age: frames(ms * stretch),
                gains: [-side, side]
                    .map(|to| (gain * design.level * ((1.0 + place * to) / 2.0).sqrt()) as f32),
            };
            design.early.iter().map(reflection).collect::<Box<[_]>>()
        });
        let late_after = frames(design.late_after);
        let ages = early.iter().flat_map(|side| side.iter().map(|r| r.age));
        let longest = ages.fold(late_after, usize::max);
        Self {
            rate,
            ring: None,
            fed: [Line::new(longest), Line::new(longest)],
            early,
            late_after,
            diffusers: [1.0, RIGHT_DIFFUSERS]
                .map(|by| design.diffusers.map(|ms| Line::new(frames(ms * by)))),
            diffusion: [[0.0; 4]; 2],
            lines: design.lines.map(|ms| Line::new(frames(ms))),
            gain: 0.0,
            feed: [0.0; LINES],
            keep: [0.0; LINES],
            low: [0.0; LINES],
            level: design.level as f32,
        }
    }

    /// For this many frames without a sound anywhere, nothing can come back.
    pub(super) fn longest(&self) -> usize {
        let lines = self.fed.iter().chain(&self.lines);
        lines.map(|line| line.buf.len()).max().unwrap_or(0)
    }

    #[nonblocking]
    fn tune(&mut self, ring: Ring) {
        self.ring = Some(ring);
        let mut power = 0.0;
        for (i, line) in self.lines.iter().enumerate() {
            let secs = line.buf.len() as f64 / self.rate;
            let loss = Loss::new(ring, secs, secs, self.rate);
            self.feed[i] = loss.feed;
            self.keep[i] = loss.keep;
            power += loss.gain * loss.gain;
        }
        let diffusers = self.diffusers.iter().flatten();
        for (line, diffusion) in diffusers.zip(self.diffusion.iter_mut().flatten()) {
            let secs = line.buf.len() as f64 / self.rate;
            let most = 10.0_f64.powf(-3.0 * secs / ring.decay_secs);
            *diffusion = DIFFUSION.min(most) as f32;
        }
        // Noise comes out as loud as it goes in, however long it rings.
        self.gain = ((1.0 - power / LINES as f64) * 2.0 / LINES as f64).sqrt() as f32;
    }

    /// The next frame, and whether anything still sounds inside.
    #[inline]
    #[nonblocking]
    pub(super) fn next(&mut self, input: [f32; 2], ring: Ring) -> ([f32; 2], bool) {
        if self.ring != Some(ring) {
            self.tune(ring);
        }
        let mut out = [0.0_f32; 2];
        let mut stored = 0.0_f32;
        let mut sides = [0.0_f32; 2];
        for side in 0..2 {
            let x = flush(input[side]);
            stored = stored.max(x.abs());
            let fed = &mut self.fed[side];
            for r in &*self.early[side] {
                let y = fed.aged(r.age);
                out[0] += y * r.gains[0];
                out[1] += y * r.gains[1];
            }
            let mut y = fed.aged(self.late_after);
            fed.push(x);
            let diffusers = self.diffusers[side].iter_mut();
            for (line, diffusion) in diffusers.zip(self.diffusion[side]) {
                y = line.allpass(y, diffusion);
                stored = stored.max(y.abs());
            }
            sides[side] = y * self.gain;
        }

        let mut v = [0.0_f32; LINES];
        for (v, line) in v.iter_mut().zip(&self.lines) {
            *v = line.oldest();
        }
        for (i, y) in v.iter().enumerate() {
            // Even lines sound on the left, odd ones on the right.
            let sign = if i & 2 == 0 { self.level } else { -self.level };
            out[i & 1] += sign * y;
        }
        for (i, v) in v.iter_mut().enumerate() {
            let low = flush(self.feed[i] * *v + self.keep[i] * self.low[i]);
            self.low[i] = low;
            *v = low;
        }
        for span in [1, 2, 4, 8] {
            for i in 0..LINES {
                if i & span == 0 {
                    let (a, b) = (v[i], v[i + span]);
                    v[i] = a + b;
                    v[i + span] = a - b;
                }
            }
        }
        for (i, (line, v)) in self.lines.iter_mut().zip(v).enumerate() {
            // A quarter keeps the matrix orthogonal.
            let x = flush(sides[i & 1] + v * 0.25);
            stored = stored.max(x.abs());
            line.push(x);
        }
        (out, stored > 0.0)
    }

    #[nonblocking]
    pub(super) fn clear(&mut self) {
        let diffusers = self.diffusers.iter_mut().flatten();
        for line in self.fed.iter_mut().chain(diffusers).chain(&mut self.lines) {
            line.clear();
        }
        self.low = [0.0; LINES];
    }
}
