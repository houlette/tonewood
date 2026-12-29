//! Adds up a copy of a long impulse response for every sample, without delay
//! and at a steady cost.
//!
//! The first 64 frames of the response are added up one by one. The rest goes
//! by way of spectra, in blocks: short ones near the start, where there is no
//! time to wait for a long one to fill up, and longer ones, which cost far less
//! per frame, after that. The sums of a long block are due only one block
//! later, so the work on them is spread evenly over that time. Otherwise a
//! single callback would have to do it all.
//!
//! Blocks are counted from the first frame on, never by the size of those
//! handed in.

use rtsan_standalone::nonblocking;

use crate::spectrum::fft::{Complex, Fft};

/// How many frames are added up one by one, and how often other work is done.
const HEAD: usize = 64;

/// A stretch of the response that is dealt with in blocks of one size.
struct Stretch {
    block: usize,
    /// In frames from the start of the response. A stretch that starts at one
    /// block has its sums worked out at once, and one that starts at two has a
    /// block's time for it.
    from: usize,
    until: usize,
}

const STRETCHES: [Stretch; 3] = [
    Stretch {
        block: 64,
        from: 64,
        until: 2048,
    },
    Stretch {
        block: 1024,
        from: 2048,
        until: 16_384,
    },
    Stretch {
        block: 8192,
        from: 16_384,
        until: usize::MAX,
    },
];
/// So many frames after a response was handed in, its sums include everything
/// that came in before.
pub(crate) const WARM_UP: usize = 2 * 8192;
/// What has come in is kept for this long: as long as the longest spectrum, and
/// again so that taking it in need not happen all at once.
const KEPT: usize = 4 * 8192;
/// The work is done in pieces of about this many bins.
const PIECE: usize = 1024;

/// One side of a response, ready to be used by a [`Convolver`].
#[derive(Debug, Clone)]
pub(crate) struct Response {
    /// The first frames, last one first.
    head: [f64; HEAD],
    /// For each stretch the spectra of its blocks, one after the other: all
    /// real parts of the first, all its imaginary ones, and so on.
    spectra: [Box<[f32]>; STRETCHES.len()],
}

impl Response {
    /// `sides` times `height`. Takes time and memory.
    pub fn prepare(sides: &[Vec<f32>], height: f64) -> Box<[Self]> {
        let ffts = STRETCHES.map(|s| Fft::new(2 * s.block));
        sides
            .iter()
            .map(|side| {
                let mut head = [0.0; HEAD];
                for (to, x) in head.iter_mut().rev().zip(side) {
                    *to = f64::from(*x) * height;
                }
                let spectra = std::array::from_fn(|i| {
                    let Stretch { block, from, until } = STRETCHES[i];
                    let part = &side[from.min(side.len())..until.min(side.len())];
                    // Going back from a spectrum multiplies by its size.
                    let height = height / (2 * block) as f64;
                    let mut data = vec![[0.0; 2]; 2 * block];
                    let mut spectra = Vec::with_capacity(part.len().div_ceil(block) * size(block));
                    for part in part.chunks(block) {
                        data.fill([0.0; 2]);
                        for (to, x) in data.iter_mut().zip(part) {
                            to[0] = f64::from(*x) * height;
                        }
                        ffts[i].forward(&mut data);
                        for part in [0, 1] {
                            spectra.extend(data[..=block].iter().map(|x| x[part] as f32));
                        }
                    }
                    spectra.into()
                });
                Self { head, spectra }
            })
            .collect()
    }
}

/// How many numbers the spectrum for a block has. The other half of it is the
/// mirror image.
const fn size(block: usize) -> usize {
    2 * (block + 1)
}

/// Up to two responses, each with one side for both or one for each. The
/// first and the second are independent: both hear the same.
pub(crate) type Pair<'a> = [Option<&'a [Response]>; 2];

#[nonblocking]
fn side_of(responses: &[Response], side: usize) -> &Response {
    &responses[side % responses.len()]
}

/// The sums of one block, for one response and one side.
struct Sums {
    /// Only if this is set does `audio` count, or else they are all 0.
    sounds: bool,
    audio: Box<[f64]>,
}

/// Works on one stretch.
struct Stage {
    stretch: &'static Stretch,
    fft: Fft,
    /// For each side the spectra of each block that came in with the one
    /// before it, in a ring, as in [`Response::spectra`].
    history: [Box<[f32]>; 2],
    /// Which of them have anything in them.
    sounds: Box<[[bool; 2]]>,
    /// Which one is the latest, and how many there are yet.
    newest: usize,
    filled: usize,

    /// The work is cut into units of a similar size: how many of them are
    /// done, how many there are, and how many blocks each response has.
    done: usize,
    units: usize,
    /// How many units make a step, such as one pass of the transform.
    pieces: usize,
    /// Where the block being worked on begins in [`Input::kept`], with the one
    /// before it.
    start: usize,
    blocks: [usize; 2],
    data: Box<[Complex]>,
    /// The spectra of the sums, for each response and side.
    totals: [[Sums; 2]; 2],
    /// The sums that are being worked out, and the ones that are heard.
    coming: [[Sums; 2]; 2],
    heard: [[Sums; 2]; 2],
}

impl Stage {
    fn new(stretch: &'static Stretch, longest: usize) -> Self {
        let block = stretch.block;
        let blocks = (stretch.until.min(longest).saturating_sub(stretch.from))
            .div_ceil(block)
            .max(1);
        // Not 0: the system would put off finding the memory until its first
        // use, on the audio thread. What is in it does not matter.
        let history = || vec![1.0; blocks * size(block)].into_boxed_slice();
        let sums = |len: usize| {
            [0, 1].map(|_| {
                [0, 1].map(|_| Sums {
                    sounds: false,
                    audio: vec![1.0; len].into(),
                })
            })
        };
        Self {
            stretch,
            fft: Fft::new(2 * block),
            history: [history(), history()],
            sounds: vec![[false; 2]; blocks].into(),
            newest: 0,
            filled: 0,
            done: 0,
            units: 0,
            pieces: (block / PIECE).max(1),
            start: 0,
            blocks: [0; 2],
            data: vec![[1.0; 2]; 2 * block].into(),
            totals: sums(size(block)),
            coming: sums(block),
            heard: sums(block),
        }
    }

    #[nonblocking]
    fn forget(&mut self) {
        self.filled = 0;
        self.done = 0;
        self.units = 0;
        for sums in [&mut self.coming, &mut self.heard] {
            for sums in sums.iter_mut().flatten() {
                sums.sounds = false;
            }
        }
    }

    /// What this stretch adds to a frame, by its place in the block.
    #[inline]
    #[nonblocking]
    fn at(&self, which: usize, side: usize, place: usize) -> f64 {
        let sums = &self.heard[which][side];
        if sums.sounds {
            sums.audio[place]
        } else {
            0.0
        }
    }

    /// To be called every [`HEAD`] frames.
    #[nonblocking]
    fn work(&mut self, index: usize, input: &Input, pair: Pair) {
        let Stretch { block, from, .. } = *self.stretch;
        let at_once = from == block;
        let place = input.next % block;
        if place == 0 {
            if !at_once {
                std::mem::swap(&mut self.heard, &mut self.coming);
            }
            self.begin(index, input, pair);
        }
        let share = if at_once { 1 } else { block / HEAD };
        let due = (self.units * (place / HEAD + 1)).div_ceil(share);
        while self.done < due {
            let (step, piece) = (self.done / self.pieces, self.done % self.pieces);
            self.unit(index, step, piece, input, pair);
            self.done += 1;
        }
        if at_once {
            std::mem::swap(&mut self.heard, &mut self.coming);
        }
    }

    /// A block has come in.
    #[nonblocking]
    fn begin(&mut self, index: usize, input: &Input, pair: Pair) {
        let block = self.stretch.block;
        self.newest = (self.newest + 1) % self.sounds.len();
        self.filled = (self.filled + 1).min(self.sounds.len());
        self.sounds[self.newest] = input.silent_for.map(|frames| frames < 2 * block);
        self.start = input.next + KEPT - 2 * block;

        // A response without blocks here has no sums that replace these.
        for sums in [&mut self.coming, &mut self.totals] {
            for sums in sums.iter_mut().flatten() {
                sums.sounds = false;
            }
        }
        self.blocks = pair.map(|responses| {
            responses
                .map_or(0, |r| r[0].spectra[index].len() / size(block))
                .min(self.sounds.len())
        });
        let steps = self.steps();
        self.units = self.pieces * (steps[0] + steps[1] + steps[2]);
        self.done = 0;
    }

    /// How many steps it takes to get the spectrum of a block, and then the
    /// sums for each response.
    #[nonblocking]
    fn steps(&self) -> [usize; 3] {
        let there_and_back = self.fft.passes() + 2;
        let [a, b] = self
            .blocks
            .map(|n| if n == 0 { 0 } else { n + there_and_back });
        [there_and_back, a, b]
    }

    #[nonblocking]
    fn unit(&mut self, index: usize, step: usize, piece: usize, input: &Input, pair: Pair) {
        let passes = self.fft.passes();
        let steps = self.steps();
        if step < steps[0] {
            if self.sounds[self.newest] == [false; 2] {
                return;
            }
            match step {
                0 => self.take_in(piece, input),
                n if n <= passes => self.pass(n - 1, piece),
                _ => self.keep_spectra(piece),
            }
            return;
        }
        let step = step - steps[0];
        let (which, step) = if step < steps[1] {
            (0, step)
        } else {
            (1, step - steps[1])
        };
        let blocks = self.blocks[which];
        if step < blocks {
            if let Some(responses) = pair[which] {
                self.add(index, which, step, piece, responses);
            }
        } else if self.totals[which].iter().any(|total| total.sounds) {
            match step - blocks {
                0 => self.turn_back(which, piece),
                n if n <= passes => self.pass(n - 1, piece),
                _ => self.finish(which, piece),
            }
        }
    }

    #[nonblocking]
    fn pass(&mut self, number: usize, piece: usize) {
        self.fft
            .part_of_pass(&mut self.data, number, piece, self.pieces);
    }

    /// The share of a block, or of the bins of its spectrum, that a piece is
    /// about. The last one takes the bin that is left over.
    #[nonblocking]
    fn share(&self, piece: usize) -> [usize; 2] {
        let width = self.stretch.block / self.pieces;
        let end = (piece + 1) * width;
        [piece * width, end + usize::from(piece + 1 == self.pieces)]
    }

    /// Takes the block that has just come in, and the one before it. Left goes
    /// in as the real part and right as the imaginary one: two for one.
    #[nonblocking]
    fn take_in(&mut self, piece: usize, input: &Input) {
        let len = 2 * self.stretch.block / self.pieces;
        let [left, right] = &input.kept;
        for i in piece * len..(piece + 1) * len {
            let at = (self.start + i) % KEPT;
            self.data[self.fft.place(i)] = [left[at], right[at]];
        }
    }

    /// Separates the spectra of the two sides.
    #[nonblocking]
    fn keep_spectra(&mut self, piece: usize) {
        let block = self.stretch.block;
        let [from, to] = self.share(piece);
        let start = self.newest * size(block);
        let [left, right] = &mut self.history;
        let (lr, li) = left[start..start + size(block)].split_at_mut(block + 1);
        let (rr, ri) = right[start..start + size(block)].split_at_mut(block + 1);
        for k in from..to {
            let a = self.data[k];
            let b = self.data[(2 * block - k) % (2 * block)];
            lr[k] = (0.5 * (a[0] + b[0])) as f32;
            li[k] = (0.5 * (a[1] - b[1])) as f32;
            rr[k] = (0.5 * (a[1] + b[1])) as f32;
            ri[k] = (0.5 * (b[0] - a[0])) as f32;
        }
    }

    /// Adds what one block of a response makes of what came in that long ago.
    #[nonblocking]
    fn add(
        &mut self,
        index: usize,
        which: usize,
        block: usize,
        piece: usize,
        responses: &[Response],
    ) {
        if block >= self.filled {
            return;
        }
        let then = (self.newest + self.sounds.len() - block) % self.sounds.len();
        let size = size(self.stretch.block);
        let share = self.share(piece);
        for (side, total) in self.totals[which].iter_mut().enumerate() {
            if !self.sounds[then][side] {
                continue;
            }
            // The response may be another one than when this work began.
            let spectra = &side_of(responses, side).spectra[index];
            let Some(response) = spectra.get(block * size..(block + 1) * size) else {
                continue;
            };
            if !total.sounds {
                total.sounds = true;
                total.audio.fill(0.0);
            }
            let heard = &self.history[side][then * size..(then + 1) * size];
            add_product(&mut total.audio, heard, response, share);
        }
    }

    /// Puts the spectra of both sides together again. Backwards is forwards
    /// with the mirror image.
    #[nonblocking]
    fn turn_back(&mut self, which: usize, piece: usize) {
        let block = self.stretch.block;
        let [from, to] = self.share(piece);
        let [left, right] = &self.totals[which];
        let at = |sums: &Sums, k: usize| {
            if sums.sounds {
                [sums.audio[k], sums.audio[k + block + 1]]
            } else {
                [0.0; 2]
            }
        };
        for k in from..to {
            let (l, r) = (at(left, k), at(right, k));
            let mirrored = (2 * block - k) % (2 * block);
            self.data[self.fft.place(mirrored)] = [l[0] - r[1], l[1] + r[0]];
            self.data[self.fft.place(k)] = [l[0] + r[1], r[0] - l[1]];
        }
    }

    #[nonblocking]
    fn finish(&mut self, which: usize, piece: usize) {
        let block = self.stretch.block;
        let width = block / self.pieces;
        let share = piece * width..(piece + 1) * width;
        for (side, sums) in self.coming[which].iter_mut().enumerate() {
            sums.sounds = self.totals[which][side].sounds;
            if sums.sounds {
                let from = &self.data[block..][share.clone()];
                for (to, x) in sums.audio[share.clone()].iter_mut().zip(from) {
                    *to = x[side];
                }
            }
        }
    }
}

/// Adds some bins of the product of two spectra.
#[nonblocking]
fn add_product(total: &mut [f64], a: &[f32], b: &[f32], [from, to]: [usize; 2]) {
    let bins = total.len() / 2;
    let (re, im) = total.split_at_mut(bins);
    let (ar, ai) = a.split_at(bins);
    let (br, bi) = b.split_at(bins);
    let (re, im) = (&mut re[from..to], &mut im[from..to]);
    let (ar, ai) = (&ar[from..to], &ai[from..to]);
    let (br, bi) = (&br[from..to], &bi[from..to]);
    for k in 0..to - from {
        let (xr, xi) = (f64::from(ar[k]), f64::from(ai[k]));
        let (hr, hi) = (f64::from(br[k]), f64::from(bi[k]));
        re[k] += xr * hr - xi * hi;
        im[k] += xr * hi + xi * hr;
    }
}

/// What has come in.
struct Input {
    /// The last frames of each side, in a ring.
    kept: [Box<[f64]>; 2],
    /// Where in it the next frame goes.
    next: usize,
    /// For how many frames each side has been silent.
    silent_for: [usize; 2],
}

/// Plays two sides through up to two responses at once. All memory is
/// allocated by [`Self::new`].
pub(crate) struct Convolver {
    input: Input,
    /// The last few frames again, held twice over so that they are always in one
    /// piece.
    recent: [[f64; 2 * HEAD]; 2],
    stages: [Stage; STRETCHES.len()],
}

impl Convolver {
    /// For responses of up to `longest` frames.
    pub fn new(longest: usize) -> Self {
        let mut new = Self {
            input: Input {
                kept: [0, 1].map(|_| vec![1.0; KEPT].into()),
                next: 0,
                silent_for: [0; 2],
            },
            recent: [[0.0; 2 * HEAD]; 2],
            stages: std::array::from_fn(|i| Stage::new(&STRETCHES[i], longest)),
        };
        new.forget();
        new
    }

    /// Forgets all audio.
    #[nonblocking]
    pub fn forget(&mut self) {
        // The first blocks to come look back at the end of the ring.
        for kept in &mut self.input.kept {
            kept[KEPT - WARM_UP / 2..].fill(0.0);
        }
        self.input.next = 0;
        self.input.silent_for = [KEPT; 2];
        self.recent = [[0.0; 2 * HEAD]; 2];
        for stage in &mut self.stages {
            stage.forget();
        }
    }

    /// Takes the next frame, and returns both sides of what each response
    /// makes of everything so far, this frame included.
    #[inline]
    #[nonblocking]
    pub fn next(&mut self, input: [f64; 2], pair: Pair) -> [[f64; 2]; 2] {
        let next = self.input.next;
        let place = next % HEAD;
        for (side, x) in input.into_iter().enumerate() {
            self.input.kept[side][next] = x;
            let silent_for = &mut self.input.silent_for[side];
            *silent_for = if x == 0.0 {
                (*silent_for + 1).min(KEPT)
            } else {
                0
            };
            self.recent[side][place] = x;
            self.recent[side][place + HEAD] = x;
        }
        let mut out = [[0.0; 2]; 2];
        for (which, responses) in pair.into_iter().enumerate() {
            let Some(responses) = responses else {
                continue;
            };
            for (side, out) in out[which].iter_mut().enumerate() {
                let recent = &self.recent[side][place + 1..=place + HEAD];
                *out = dot(recent, &side_of(responses, side).head);
                for stage in &self.stages {
                    *out += stage.at(which, side, next % stage.stretch.block);
                }
            }
        }
        self.input.next = (next + 1) % KEPT;
        if self.input.next % HEAD == 0 {
            for (index, stage) in self.stages.iter_mut().enumerate() {
                stage.work(index, &self.input, pair);
            }
        }
        out
    }
}

/// The sum of the products, eight at a time so that the compiler can turn it
/// into SIMD.
#[inline]
#[nonblocking]
pub(crate) fn dot(a: &[f64], b: &[f64; HEAD]) -> f64 {
    let mut sums = [0.0; 8];
    for (a, b) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            *sum += a * b;
        }
    }
    sums.iter().sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: u32, frames: usize) -> Vec<f32> {
        let mut state = seed;
        (0..frames)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32
            })
            .collect()
    }

    /// The definition: every sample sets off its own copy of the response.
    fn by_hand(x: &[f32], ir: &[f32]) -> Vec<f64> {
        let mut out = vec![0.0; x.len()];
        for (n, x) in x.iter().enumerate().filter(|(_, x)| **x != 0.0) {
            for (out, h) in out[n..].iter_mut().zip(ir) {
                *out += f64::from(*x) * f64::from(*h);
            }
        }
        out
    }

    /// In dBFS, for what is about as loud as a full-scale sound.
    fn furthest(a: &[f64], b: &[f64]) -> f64 {
        assert_eq!(a.len(), b.len());
        let off = (a.iter().zip(b)).fold(0.0_f64, |p, (a, b)| p.max((a - b).abs()));
        20.0 * off.max(1.0e-30).log10()
    }

    fn run(
        convolver: &mut Convolver,
        [left, right]: [&[f32]; 2],
        which: usize,
        responses: &[Response],
    ) -> [Vec<f64>; 2] {
        let mut out = [Vec::new(), Vec::new()];
        for (l, r) in left.iter().zip(right) {
            let mut pair = [None, None];
            pair[which] = Some(responses);
            let y = convolver.next([f64::from(*l), f64::from(*r)], pair)[which];
            out[0].push(y[0]);
            out[1].push(y[1]);
        }
        out
    }

    /// Short bursts, so that adding up by hand does not take forever.
    fn bursts(seed: u32, frames: usize) -> Vec<f32> {
        let mut x = noise(seed, frames);
        for (i, x) in x.iter_mut().enumerate() {
            if i % 9001 > 400 {
                *x = 0.0;
            }
        }
        x
    }

    #[test]
    fn it_is_the_response_to_every_sample_added_up_at_once() {
        // Around the ends of every block and stretch.
        for frames in [
            1, 64, 65, 129, 2047, 2048, 2049, 3073, 16_384, 16_385, 24_577, 60_000,
        ] {
            let x = [1, 2].map(|seed| bursts(seed, frames + 30_000));
            // As loud as what goes in.
            let height = (frames as f32).sqrt().recip();
            let ir = [3, 4].map(|seed| -> Vec<f32> {
                let x = noise(seed, frames);
                x.iter().map(|x| x * height).collect()
            });
            let responses = Response::prepare(&ir, 1.0);
            let mut convolver = Convolver::new(frames);
            let y = run(&mut convolver, [&x[0], &x[1]], 0, &responses);
            for side in 0..2 {
                let off = furthest(&y[side], &by_hand(&x[side], &ir[side]));
                println!("{frames} frames, side {side}: {off:.0} dBFS off");
                assert!(off < -135.0, "{frames}, side {side}: {off}");
            }
        }
    }

    #[test]
    fn a_response_that_comes_later_catches_up_in_time() {
        let ir = [5, 6].map(|seed| Response::prepare(&[noise(seed, 50_000)], 0.005));
        let x = noise(7, 90_000);
        let want = run(&mut Convolver::new(50_000), [&x, &x], 0, &ir[1]);
        // Anywhere in a block, also right before and after its end.
        for at in [30_000, 32_767, 32_768, 32_769, 40_960] {
            let mut convolver = Convolver::new(50_000);
            for (i, x) in x.iter().enumerate() {
                let second = (i >= at).then_some(&ir[1][..]);
                let y = convolver.next([f64::from(*x); 2], [Some(&ir[0]), second])[1][0];
                if i >= at + WARM_UP {
                    assert_eq!(y, want[0][i], "from {at} on, at {i}");
                }
            }
        }
    }

    /// The place of a short response must not go on sounding like the long one
    /// that had it before.
    #[test]
    fn nothing_is_left_of_a_response_that_went() {
        let [long, short] =
            [40_000, 500].map(|frames| Response::prepare(&[noise(8, frames)], 0.01));
        let x = noise(9, 100_000);
        let mut convolver = Convolver::new(40_000);
        run(&mut convolver, [&x, &x], 0, &long);
        run(&mut convolver, [&x[..WARM_UP], &x[..WARM_UP]], 0, &short);
        let y = run(&mut convolver, [&[0.0; 3000]; 2], 0, &short);
        assert!(y[0][500 + 64 + 64..].iter().all(|y| *y == 0.0));
    }

    /// The point of cutting it up: no 64 frames cost much more than others.
    #[test]
    fn the_work_is_spread_evenly() {
        let mut stage = Stage::new(&STRETCHES[2], 480_000);
        let responses = Response::prepare(&[noise(10, 480_000)], 1.0);
        let mut input = Input {
            kept: [0, 1].map(|_| vec![0.5; KEPT].into()),
            next: 0,
            silent_for: [0; 2],
        };
        let pair = [Some(&responses[..]), None];
        let mut before = 0;
        for step in 0..512 {
            input.next = step * HEAD % KEPT;
            stage.work(2, &input, pair);
            let done = if step % 128 == 0 {
                stage.done
            } else {
                stage.done - before
            };
            before = stage.done;
            assert!(done <= stage.units.div_ceil(128), "step {step}: {done}");
            if step % 128 == 127 {
                assert_eq!(stage.done, stage.units);
            }
        }
    }
}
