//! Comfort Reverb: a small algorithmic stereo reverb for the headphone cue
//! (Spec Section 2.3). Four damped feedback combs in parallel followed by two
//! all-pass diffusers per side (the public-domain Freeverb topology).
//!
//! It only produces the *wet* signal. The dry monitor path never runs through
//! it, so enabling it adds no latency to what the performer hears.
//!
//! Every comb has a loop gain below one, so the tail always decays; state below
//! `FLUSH` is zeroed, so it reaches exact silence and never runs on denormals.

use rtsan_standalone::nonblocking;

use crate::sample_rate::SampleRate;

const COMBS: [usize; 4] = [1116, 1277, 1422, 1617];
const ALLPASSES: [usize; 2] = [556, 441];
/// Extra samples on the right side, which decorrelates the two outputs.
const STEREO_SPREAD: usize = 23;
/// Sample rate the lengths above are given for.
const TUNING_HZ: f64 = 44_100.0;
const FEEDBACK: f32 = 0.82;
const DAMPING: f32 = 0.3;
const ALLPASS_GAIN: f32 = 0.5;
const INPUT_GAIN: f32 = 0.06;
/// Feed limit; keeps the state finite whatever arrives.
const MAX_FEED: f32 = 16.0;
const FLUSH: f32 = 1.0e-18;

#[inline]
#[nonblocking]
fn flush(v: f32) -> f32 {
    if v.abs() < FLUSH {
        0.0
    } else {
        v
    }
}

struct Line {
    buf: Box<[f32]>,
    pos: usize,
    /// Damping low-pass state (combs only).
    low: f32,
}

impl Line {
    fn new(tuned: usize, sr: f64) -> Self {
        let len = ((tuned as f64 * sr / TUNING_HZ).round() as usize).max(1);
        Self {
            buf: vec![0.0; len].into_boxed_slice(),
            pos: 0,
            low: 0.0,
        }
    }

    #[inline]
    #[nonblocking]
    fn advance(&mut self) {
        self.pos += 1;
        if self.pos >= self.buf.len() {
            self.pos = 0;
        }
    }

    #[inline]
    #[nonblocking]
    fn comb(&mut self, x: f32) -> f32 {
        let Some(slot) = self.buf.get_mut(self.pos) else {
            return 0.0;
        };
        let out = *slot;
        self.low = flush(out * (1.0 - DAMPING) + self.low * DAMPING);
        *slot = flush(x + self.low * FEEDBACK);
        self.advance();
        out
    }

    #[inline]
    #[nonblocking]
    fn allpass(&mut self, x: f32) -> f32 {
        let Some(slot) = self.buf.get_mut(self.pos) else {
            return x;
        };
        let held = *slot;
        *slot = flush(x + held * ALLPASS_GAIN);
        self.advance();
        held - x
    }
}

struct Side {
    combs: [Line; 4],
    allpasses: [Line; 2],
}

impl Side {
    fn new(spread: usize, sr: f64) -> Self {
        Self {
            combs: COMBS.map(|n| Line::new(n + spread, sr)),
            allpasses: ALLPASSES.map(|n| Line::new(n + spread, sr)),
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f32) -> f32 {
        let mut y = 0.0;
        for comb in &mut self.combs {
            y += comb.comb(x);
        }
        for allpass in &mut self.allpasses {
            y = allpass.allpass(y);
        }
        flush(y)
    }
}

/// Mono-in, stereo-wet-out reverb. All memory is allocated by [`Self::new`].
pub struct ComfortReverb {
    left: Side,
    right: Side,
}

impl ComfortReverb {
    pub fn new(sample_rate: SampleRate) -> Self {
        let sr = sample_rate.as_f64();
        Self {
            left: Side::new(0, sr),
            right: Side::new(STEREO_SPREAD, sr),
        }
    }

    /// Feeds one sample and returns the wet `(left, right)` pair. Non-finite
    /// input is treated as silence.
    #[inline]
    #[nonblocking]
    pub fn next_wet(&mut self, input: f32) -> (f32, f32) {
        let x = if input.is_finite() {
            input.clamp(-MAX_FEED, MAX_FEED) * INPUT_GAIN
        } else {
            0.0
        };
        (self.left.next(x), self.right.next(x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_under_full_scale_and_decays_to_exact_silence_at_all_rates() {
        for rate in SampleRate::ALL {
            let mut verb = ComfortReverb::new(rate);
            let sr = rate.as_hz() as usize;
            let mut peak = 0.0_f32;
            // Worst case drive: full-scale DC, then a full-scale square.
            for i in 0..sr * 4 {
                let x = if i < sr * 2 || (i / 50) % 2 == 0 {
                    1.0
                } else {
                    -1.0
                };
                let (l, r) = verb.next_wet(x);
                assert!(l.is_finite() && r.is_finite());
                peak = peak.max(l.abs()).max(r.abs());
            }
            assert!(peak > 0.01 && peak < 4.0, "{rate:?}: peak {peak}");

            let mut last_nonzero = 0;
            for i in 0..sr * 12 {
                let (l, r) = verb.next_wet(0.0);
                if l != 0.0 || r != 0.0 {
                    last_nonzero = i;
                }
                assert!(l == 0.0 || l.is_normal(), "{rate:?}: denormal {l}");
                assert!(r == 0.0 || r.is_normal(), "{rate:?}: denormal {r}");
            }
            assert!(last_nonzero < sr * 10, "{rate:?}: still ringing");
            for line in verb.left.combs.iter().chain(&verb.right.allpasses) {
                assert!(line.buf.iter().all(|&s| s == 0.0));
            }
        }
    }

    #[test]
    fn non_finite_input_does_not_poison_the_tail() {
        let mut verb = ComfortReverb::new(SampleRate::Hz48000);
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            verb.next_wet(x);
        }
        for _ in 0..48_000 {
            let (l, r) = verb.next_wet(0.0);
            assert!(l.is_finite() && r.is_finite());
        }
    }
}
