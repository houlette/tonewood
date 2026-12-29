//! The springs of a guitar amp's reverb tank: four loops in which high notes
//! travel slower than low ones, which bends every echo into a "drip".
//!
//! The bend comes from a long chain of all-pass filters. Each hands its sound
//! to the next one a sample later, so that all of them can be worked out at
//! once; the loops are shorter by as much.

use std::f64::consts::TAU;

use rtsan_standalone::nonblocking;

use super::tank::{flush, Line, Loss, Ring};
use crate::compressor::LowCut;
use crate::SampleRate;

const SPRINGS: usize = 4;
const STAGES: usize = 64;
const ALL: usize = SPRINGS * STAGES;
/// Springs carry hardly anything above this, where the bend is strongest.
const TOP_HZ: f64 = 4300.0;
/// Seconds that low notes take there and back.
const LOOP_SECS: [f64; SPRINGS] = [0.0523, 0.0617, 0.0571, 0.0669];
/// How strongly each spring bends.
const BEND: [f64; SPRINGS] = [0.60, 0.57, 0.62, 0.58];
/// See the loudness test.
const LEVEL: f64 = 1.48;

pub(super) struct Springs {
    rate: f64,
    ring: Option<Ring>,
    /// Three filters in a row, against what a spring does not carry.
    top: [LowCut; 3],
    /// How far each stage delays inside, in frames.
    stretch: f64,
    bend: [f32; ALL],
    /// The whole frames of `stretch`, and a filter for the rest of it.
    rows: Box<[[f32; ALL]]>,
    row: usize,
    part: f32,
    part_state: [f32; ALL],
    passed: [f32; ALL],
    /// The rest of each loop, and half of it, where it is picked up.
    lines: [Line; SPRINGS],
    half: [usize; SPRINGS],
    gain: [f32; SPRINGS],
    loss: [Loss; SPRINGS],
    low: [f32; SPRINGS],
}

impl Springs {
    pub(super) fn new(rate: SampleRate) -> Self {
        let rate = rate.as_f64();
        let stretch = rate / (2.0 * TOP_HZ);
        let whole = (stretch - 0.5).floor().max(1.0);
        let part = stretch - whole;
        let mut bend = [0.0; ALL];
        for (i, bend) in bend.iter_mut().enumerate() {
            *bend = BEND[i % SPRINGS] as f32;
        }
        let lines = [0, 1, 2, 3].map(|i| {
            let rest = LOOP_SECS[i] * rate - chain_frames(stretch, BEND[i], 0.0, rate);
            rest.round().max(2.0) as usize
        });
        Self {
            rate,
            ring: None,
            top: [LowCut::new(TOP_HZ.log2(), rate); 3],
            stretch,
            bend,
            rows: vec![[0.0; ALL]; whole as usize].into_boxed_slice(),
            row: 0,
            part: ((1.0 - part) / (1.0 + part)) as f32,
            part_state: [0.0; ALL],
            passed: [0.0; ALL],
            half: lines.map(|frames| frames / 2),
            lines: lines.map(Line::new),
            gain: [0.0; SPRINGS],
            loss: [Loss::default(); SPRINGS],
            low: [0.0; SPRINGS],
        }
    }

    /// For this many frames without a sound anywhere, nothing can come back.
    pub(super) fn longest(&self) -> usize {
        let secs = LOOP_SECS.iter().fold(0.0_f64, |p, &x| p.max(x));
        (2.0 * secs * self.rate) as usize
    }

    #[nonblocking]
    fn tune(&mut self, ring: Ring) {
        self.ring = Some(ring);
        // Above the top the bend is not that of a spring any more.
        let at = ring.damping_hz.min(TOP_HZ);
        for i in 0..SPRINGS {
            let [low, damped] =
                [0.0, at].map(|hz| chain_frames(self.stretch, BEND[i], hz, self.rate));
            let secs = LOOP_SECS[i];
            let damped_secs = secs + (damped - low) / self.rate;
            self.loss[i] = Loss::new(ring, secs, damped_secs, self.rate);
            let gain = self.loss[i].gain;
            self.gain[i] = (LEVEL * (1.0 - gain * gain).sqrt()) as f32;
        }
    }

    /// The next frame, and whether anything still sounds inside.
    #[inline]
    #[nonblocking]
    pub(super) fn next(&mut self, input: [f32; 2], ring: Ring) -> ([f32; 2], bool) {
        if self.ring != Some(ring) {
            self.tune(ring);
        }
        let mut sides = [0.0_f32; 2];
        for side in 0..2 {
            let mut x = f64::from(input[side]);
            for filter in &mut self.top {
                let [corner, above] = filter.split(side, x);
                x -= corner + above;
            }
            sides[side] = flush(x as f32);
        }
        // Two springs belong to a side each and two to both, one for each side
        // to hear: so a sound on the left is heard mostly there.
        let middle = 0.5 * (sides[0] + sides[1]);
        let feed = [sides[0], sides[1], middle, middle];

        let mut input = [0.0_f32; ALL];
        input[SPRINGS..].copy_from_slice(&self.passed[..ALL - SPRINGS]);
        let mut out = [0.0_f32; 2];
        for i in 0..SPRINGS {
            let line = &self.lines[i];
            out[i & 1] += line.aged(self.half[i]);
            let loss = self.loss[i];
            self.low[i] = flush(loss.feed * line.oldest() + loss.keep * self.low[i]);
            input[i] = feed[i] * self.gain[i] - self.low[i];
        }

        let row = &mut self.rows[self.row];
        let state = &mut self.part_state;
        pass_all(&input, &self.bend, self.part, row, state, &mut self.passed);
        self.row += 1;
        if self.row == self.rows.len() {
            self.row = 0;
        }
        let mut stored = 0.0_f32;
        for (i, line) in self.lines.iter_mut().enumerate() {
            let y = self.passed[ALL - SPRINGS + i];
            stored = stored.max(y.abs()).max(input[i].abs());
            line.push(y);
        }
        (out, stored > 0.0)
    }

    #[nonblocking]
    pub(super) fn clear(&mut self) {
        for line in &mut self.lines {
            line.clear();
        }
        self.rows.fill([0.0; ALL]);
        self.part_state = [0.0; ALL];
        self.passed = [0.0; ALL];
        self.low = [0.0; SPRINGS];
        self.top = [LowCut::new(TOP_HZ.log2(), self.rate); 3];
    }
}

/// One frame of every stage at once. `flush` keeps what is stored from being so
/// small that it is slow to work with.
#[inline]
#[nonblocking]
fn pass_all(
    input: &[f32; ALL],
    bend: &[f32; ALL],
    part: f32,
    row: &mut [f32; ALL],
    state: &mut [f32; ALL],
    passed: &mut [f32; ALL],
) {
    for i in 0..ALL {
        let held = part * row[i] + state[i];
        state[i] = flush(row[i] - part * held);
        row[i] = flush(input[i] - bend[i] * held);
        passed[i] = bend[i] * row[i] + held;
    }
}

/// How many frames the chain delays a note.
#[nonblocking]
fn chain_frames(stretch: f64, bend: f64, hz: f64, rate: f64) -> f64 {
    let cos = (TAU * hz / rate * stretch).cos();
    let each = stretch * (1.0 - bend * bend) / (1.0 + 2.0 * bend * cos + bend * bend);
    STAGES as f64 * (each + 1.0)
}
