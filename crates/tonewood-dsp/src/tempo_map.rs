//! Musical time to audio time: an immutable map built off the audio thread from
//! tempo and time-signature changes, then only read (Spec Section 4).
//!
//! Tick 0 is sample 0. Tempo counts quarter notes per minute, whatever the time
//! signature. A change holds its tempo until the next one, or bends towards
//! the next one's tempo along a quadratic Bezier over ticks: with `u` running
//! from 0 to 1 across the segment and `k = bend / MAX_BEND`,
//!
//! `tempo(u) = from + (to - from) * u * (1 + k * (1 - u))`
//!
//! so 0 is a straight line, a positive bend moves early and a negative one
//! late, and the tempo never leaves the range of its two ends.
//!
//! **Determinism.** Only `+ - * /`, `sqrt` and `ceil` on `f64` are used, which
//! give the same bits on every platform. The time a curve takes has no closed
//! form under that rule, so each curve is cut into pieces of whole ticks (one
//! per tick up to [`EXACT_TICKS`], otherwise one per [`PIECE_TICKS`] ticks,
//! from [`EXACT_TICKS`] to [`MAX_PIECES`] of them). Each piece's duration is
//! integrated by three-point Gauss-Legendre quadrature, and time inside it is
//! the cubic that matches the duration and the tempo at both ends.
//!
//! Every position is computed from its piece's anchor, never stepped from the
//! previous one, so nothing drifts. Before tick 0 the first tempo and signature
//! are extrapolated, past the last change the last ones.

use std::fmt;

use rtsan_standalone::nonblocking;

use crate::click::{MAX_BPM, MIN_BPM};
use crate::sample_rate::SampleRate;

/// Ticks per quarter note.
pub const TICKS_PER_QUARTER: i64 = 960;

/// Queries clamp ticks to `±MAX_MAP_TICK`, where every sample position is still
/// exact in an `f64` at the slowest tempo and highest rate.
pub const MAX_MAP_TICK: i64 = 1 << 44;

/// The largest bend of a curve, either way.
pub const MAX_BEND: i32 = 1000;

/// Curves this short get one piece per tick.
pub const EXACT_TICKS: i64 = 64;
/// Ticks per piece of a longer curve, within the two limits.
pub const PIECE_TICKS: i64 = 8;
pub const MAX_PIECES: i64 = 512;

/// A position this close above a whole sample counts as on it, so that rounding
/// noise on exact grid points does not push them to the next one.
const ON_SAMPLE: f64 = 1e-4;

/// The tempo from `tick` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TempoChange {
    pub tick: i64,
    pub milli_bpm: u32,
    /// `None` holds. `Some(bend)` moves to the next change's tempo; on the
    /// last change it holds.
    pub bend: Option<i32>,
}

/// A time signature from `tick` on, which starts a new bar there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeterChange {
    pub tick: i64,
    pub beats: u32,
    pub unit: u32,
}

/// One beat of the signature's unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beat {
    /// The first bar of the map is 1; bars before tick 0 count down from 0.
    pub bar: i64,
    /// 1 is the downbeat.
    pub beat: u32,
    pub beats: u32,
    pub unit: u32,
    /// Where the beat starts.
    pub tick: i64,
    /// Where its bar starts.
    pub bar_tick: i64,
    /// Where the following beat starts; less than a beat away when a new bar
    /// cuts this one short.
    pub next_tick: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempoMapError {
    /// No change at tick 0, or changes out of order or beyond [`MAX_MAP_TICK`].
    BadTicks,
    BadTempo,
    BadBend,
    BadSignature,
}

impl fmt::Display for TempoMapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadTicks => "tempo and signature changes must start at tick 0 and be in order",
            Self::BadTempo => "a tempo is out of range",
            Self::BadBend => "a curve's bend is out of range",
            Self::BadSignature => "a time signature is not valid",
        })
    }
}

impl std::error::Error for TempoMapError {}

/// A curve or a constant tempo, in milli-BPM.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ramp {
    tick: i64,
    len: f64,
    from: f64,
    delta: f64,
    k: f64,
}

impl Ramp {
    #[inline]
    #[nonblocking]
    fn milli_bpm(&self, tick: f64) -> f64 {
        let u = ((tick - self.tick as f64) / self.len).clamp(0.0, 1.0);
        self.from + self.delta * u * (1.0 + self.k * (1.0 - u))
    }
}

/// From `tick` to the next span, `x` ticks in: `pos + c1 x + c2 x² + c3 x³`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    tick: i64,
    pos: f64,
    /// [`TempoMap::sample_of`] `tick`.
    sample: i64,
    c1: f64,
    c2: f64,
    c3: f64,
    ramp: usize,
}

impl Span {
    #[inline]
    #[nonblocking]
    fn sample_at(&self, tick: i64) -> i64 {
        let x = (tick - self.tick) as f64;
        // Before tick 0 only the tempo itself is extrapolated.
        let pos = if x < 0.0 {
            self.pos + x * self.c1
        } else {
            self.pos + x * (self.c1 + x * (self.c2 + x * self.c3))
        };
        (pos - ON_SAMPLE).ceil() as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Meter {
    tick: i64,
    /// Number of the bar starting at `tick`.
    bar: i64,
    beats: u32,
    unit: u32,
}

impl Meter {
    #[inline]
    #[nonblocking]
    fn beat_ticks(&self) -> i64 {
        TICKS_PER_QUARTER * 4 / i64::from(self.unit)
    }

    #[inline]
    #[nonblocking]
    fn bar_ticks(&self) -> i64 {
        self.beat_ticks() * i64::from(self.beats)
    }
}

/// An immutable tempo and time-signature map at one sample rate. Queries are
/// allocation-free and cost a binary search; dropping it frees memory, so do
/// that off the audio thread.
#[derive(Debug, Clone, PartialEq)]
pub struct TempoMap {
    sample_rate: SampleRate,
    /// Never empty; the first is at tick 0, the last holds its tempo.
    spans: Box<[Span]>,
    ramps: Box<[Ramp]>,
    meters: Box<[Meter]>,
}

fn in_order(ticks: impl Iterator<Item = i64>) -> bool {
    let mut last = None;
    for tick in ticks {
        let ok = match last {
            None => tick == 0,
            Some(prev) => tick >= prev,
        };
        if !ok || tick > MAX_MAP_TICK {
            return false;
        }
        last = Some(tick);
    }
    last.is_some()
}

impl TempoMap {
    /// Builds the map. Both lists are sorted by tick and start at tick 0; of
    /// several changes at one tick the last applies from it, and a curve ending
    /// there aims at the first.
    pub fn new(
        sample_rate: SampleRate,
        tempo: &[TempoChange],
        meters: &[MeterChange],
    ) -> Result<Self, TempoMapError> {
        if !in_order(tempo.iter().map(|c| c.tick)) || !in_order(meters.iter().map(|m| m.tick)) {
            return Err(TempoMapError::BadTicks);
        }
        let (low, high) = ((MIN_BPM * 1000.0) as u32, (MAX_BPM * 1000.0) as u32);
        for c in tempo {
            if !(low..=high).contains(&c.milli_bpm) {
                return Err(TempoMapError::BadTempo);
            }
            if c.bend.is_some_and(|b| !(-MAX_BEND..=MAX_BEND).contains(&b)) {
                return Err(TempoMapError::BadBend);
            }
        }
        let valid =
            |m: &MeterChange| (1..=32).contains(&m.beats) && [1, 2, 4, 8, 16, 32].contains(&m.unit);
        if !meters.iter().all(valid) {
            return Err(TempoMapError::BadSignature);
        }

        // Samples per tick at one milli-BPM.
        let scale = sample_rate.as_f64() * (60_000.0 / TICKS_PER_QUARTER as f64);
        let mut spans = Vec::new();
        let mut ramps = Vec::new();
        let mut pos = 0.0_f64;
        let span = |tick, pos, c1, c2, c3, ramp| {
            let mut s = Span {
                tick,
                pos,
                sample: 0,
                c1,
                c2,
                c3,
                ramp,
            };
            s.sample = s.sample_at(tick);
            s
        };
        for (i, change) in tempo.iter().enumerate() {
            let next = tempo.get(i + 1);
            let len = next.map(|n| n.tick - change.tick);
            if len == Some(0) {
                continue;
            }
            let from = f64::from(change.milli_bpm);
            let (to, bend) = match (change.bend, next) {
                (Some(bend), Some(n)) => (f64::from(n.milli_bpm), bend),
                _ => (from, 0),
            };
            let ramp = Ramp {
                tick: change.tick,
                len: len.unwrap_or(1) as f64,
                from,
                delta: to - from,
                k: f64::from(bend) / f64::from(MAX_BEND),
            };
            let r = ramps.len();
            ramps.push(ramp);
            let len = len.unwrap_or(0);
            if ramp.delta == 0.0 {
                let spt = scale / from;
                spans.push(span(change.tick, pos, spt, 0.0, 0.0, r));
                pos += len as f64 * spt;
                continue;
            }
            let pieces = len.min((len / PIECE_TICKS).clamp(EXACT_TICKS, MAX_PIECES));
            // Boundaries in i128: `len * pieces` may not fit otherwise.
            let edge = |p: i64| (i128::from(len) * i128::from(p) / i128::from(pieces)) as i64;
            let node = 0.6_f64.sqrt();
            for p in 0..pieces {
                let (a, b) = (change.tick + edge(p), change.tick + edge(p + 1));
                let h = (b - a) as f64;
                let spt = |x: f64| scale / ramp.milli_bpm(a as f64 + x);
                let mid = 0.5 * h;
                let d = h / 18.0
                    * (5.0 * spt(mid - mid * node) + 8.0 * spt(mid) + 5.0 * spt(mid + mid * node));
                let (m0, m1, mean) = (spt(0.0), spt(h), d / h);
                let c2 = (3.0 * mean - 2.0 * m0 - m1) / h;
                let c3 = (m0 + m1 - 2.0 * mean) / (h * h);
                spans.push(span(a, pos, m0, c2, c3, r));
                pos += d;
            }
        }

        let mut bars: Vec<Meter> = Vec::new();
        let mut bar = 1;
        for (i, m) in meters.iter().enumerate() {
            let meter = Meter {
                tick: m.tick,
                bar,
                beats: m.beats,
                unit: m.unit,
            };
            if let Some(next) = meters.get(i + 1) {
                let len = next.tick - m.tick;
                if len == 0 {
                    continue;
                }
                // A short last bar is still a bar.
                bar += (len + meter.bar_ticks() - 1) / meter.bar_ticks();
            }
            bars.push(meter);
        }

        Ok(Self {
            sample_rate,
            spans: spans.into_boxed_slice(),
            ramps: ramps.into_boxed_slice(),
            meters: bars.into_boxed_slice(),
        })
    }

    pub fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    #[inline]
    #[nonblocking]
    fn span_of(&self, tick: i64) -> &Span {
        let after = self.spans.partition_point(|s| s.tick <= tick);
        &self.spans[after.saturating_sub(1)]
    }

    /// First sample at or after `tick`. Strictly increasing in `tick`: a tick
    /// is never shorter than six samples.
    #[inline]
    #[nonblocking]
    pub fn sample_of(&self, tick: i64) -> i64 {
        let tick = tick.clamp(-MAX_MAP_TICK, MAX_MAP_TICK);
        self.span_of(tick).sample_at(tick)
    }

    /// The tick sounding at `sample`: the last one whose [`Self::sample_of`] is
    /// not after it.
    #[nonblocking]
    pub fn tick_at(&self, sample: i64) -> i64 {
        let after = self.spans.partition_point(|s| s.sample <= sample);
        let span = &self.spans[after.saturating_sub(1)];
        let (mut low, mut high) = match after {
            0 => (-MAX_MAP_TICK, -1),
            _ => (
                span.tick,
                self.spans
                    .get(after)
                    .map_or(MAX_MAP_TICK, |next| next.tick - 1),
            ),
        };
        while low < high {
            let mid = low + (high - low + 1) / 2;
            if span.sample_at(mid) <= sample {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }

    /// Tempo at `tick`, in quarter notes per minute.
    #[nonblocking]
    pub fn bpm_at(&self, tick: i64) -> f64 {
        self.ramps[self.span_of(tick).ramp].milli_bpm(tick as f64) / 1000.0
    }

    /// The beat `tick` falls in.
    #[nonblocking]
    pub fn beat_at(&self, tick: i64) -> Beat {
        let tick = tick.clamp(-MAX_MAP_TICK, MAX_MAP_TICK);
        let after = self.meters.partition_point(|m| m.tick <= tick);
        let m = &self.meters[after.saturating_sub(1)];
        let (beat_ticks, bar_ticks) = (m.beat_ticks(), m.bar_ticks());
        let bars = (tick - m.tick).div_euclid(bar_ticks);
        let bar_tick = m.tick + bars * bar_ticks;
        let beat = (tick - bar_tick) / beat_ticks;
        let start = bar_tick + beat * beat_ticks;
        // Before the first change its own bar lines carry on backwards.
        let cut = self.meters.get(after.max(1)).map(|next| next.tick);
        let next_tick = start + beat_ticks;
        Beat {
            bar: m.bar + bars,
            beat: beat as u32 + 1,
            beats: m.beats,
            unit: m.unit,
            tick: start,
            bar_tick,
            next_tick: cut.map_or(next_tick, |c| next_tick.min(c)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(tick: i64, bpm: u32, bend: Option<i32>) -> TempoChange {
        TempoChange {
            tick,
            milli_bpm: bpm * 1000,
            bend,
        }
    }

    const COMMON: [MeterChange; 1] = [MeterChange {
        tick: 0,
        beats: 4,
        unit: 4,
    }];

    /// Samples up to `x` ticks of a curve, by Simpson's rule on a far finer
    /// grid than the map's.
    fn reference(from: f64, to: f64, bend: f64, len: f64, x: f64) -> f64 {
        const N: u32 = 100_000;
        let spt = |t: f64| {
            let u = t / len;
            96_000.0 * 62.5 / (1000.0 * (from + (to - from) * u * (1.0 + bend * (1.0 - u))))
        };
        let h = x / f64::from(N);
        let mut sum = spt(0.0) + spt(x);
        for i in 1..N {
            sum += spt(f64::from(i) * h) * if i % 2 == 1 { 4.0 } else { 2.0 };
        }
        sum * h / 3.0
    }

    /// The error of the fixed subdivision, at the highest rate.
    #[test]
    fn curves_agree_with_a_much_finer_integration() {
        // (from, to, bend, ticks, allowed error in samples)
        let cases = [
            (60.0, 120.0, 0, 3840, 0.001),
            (120.0, 70.0, -1000, 8 * 3840, 0.001),
            (90.0, 140.0, 600, 960, 0.001),
            // Far past anything musical: the whole tempo range in a hurry, and
            // over a hundred bars.
            (20.0, 400.0, 1000, 960, 0.1),
            (20.0, 400.0, 1000, 100 * 3840, 2.0),
            (400.0, 20.0, -1000, 100 * 3840, 2.0),
        ];
        for (from, to, bend, len, allowed) in cases {
            let map = TempoMap::new(
                SampleRate::Hz96000,
                &[
                    change(0, from as u32, Some(bend)),
                    change(len, to as u32, None),
                ],
                &COMMON,
            )
            .unwrap();
            let k = f64::from(bend) / 1000.0;
            let mut worst = 0.0_f64;
            for x in [1, len / 1000 + 1, len / 7, len / 2 + 3, len - 1, len] {
                let exact = reference(from, to, k, len as f64, x as f64);
                let got = map.sample_of(x) as f64;
                // `sample_of` is the first whole sample at or after.
                worst = worst.max((got - exact).abs() - 1.0);
            }
            assert!(
                worst <= allowed,
                "{from}->{to} {bend} over {len}: {worst} samples"
            );
        }
    }
}
