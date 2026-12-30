//! How one control moves over the song, worked out off the audio thread. Any
//! frame's value follows from the frame alone, so block sizes, locates and
//! where playback started cannot change it.

use std::rc::Rc;

use rtsan_standalone::nonblocking;

/// Smaller differences between two settings are not worth a ramp.
const SAME: f64 = 1.0e-9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Knot {
    pub frame: i64,
    pub value: f64,
}

/// From `start` on the control follows `knots`, plus `offset`: in straight
/// lines between them, held before the first and after the last.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stretch {
    pub start: i64,
    /// Never empty, and no two on one frame.
    pub knots: Rc<[Knot]>,
    pub offset: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    at: f64,
    value: f64,
    slope: f64,
}

impl Line {
    #[inline]
    #[nonblocking]
    fn value(&self, frame: i64) -> f64 {
        self.value + self.slope * (frame as f64 - self.at)
    }
}

/// On the way to the next stretch.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ramp {
    to: Line,
    start: i64,
    frames: f64,
}

/// A span with no corner in it, up to the start of the next.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Segment {
    start: i64,
    line: Line,
    ramp: Option<Ramp>,
    low: f64,
    high: f64,
}

impl Segment {
    /// Whether the value is the same throughout.
    #[inline]
    #[nonblocking]
    pub fn is_flat(&self) -> bool {
        self.ramp.is_none() && self.line.slope == 0.0
    }

    #[inline]
    #[nonblocking]
    pub fn value(&self, frame: i64) -> f64 {
        let from = self.line.value(frame).clamp(self.low, self.high);
        let Some(ramp) = &self.ramp else { return from };
        let to = ramp.to.value(frame).clamp(self.low, self.high);
        let x = (frame - ramp.start) as f64 / ramp.frames;
        from + (to - from) * (x * x * (3.0 - 2.0 * x))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Envelope {
    /// Never empty; the first starts at `i64::MIN`.
    segments: Box<[Segment]>,
}

impl Stretch {
    fn line(&self, frame: i64) -> Line {
        let after = self.knots.partition_point(|k| k.frame <= frame);
        let flat = |k: Knot| Line {
            at: 0.0,
            value: k.value + self.offset,
            slope: 0.0,
        };
        match (after.checked_sub(1), self.knots.get(after)) {
            (None, _) => flat(self.knots[0]),
            (Some(last), None) => flat(self.knots[last]),
            (Some(before), Some(b)) => {
                let a = self.knots[before];
                Line {
                    at: a.frame as f64,
                    value: a.value + self.offset,
                    slope: (b.value - a.value) / (b.frame - a.frame) as f64,
                }
            }
        }
    }

    fn corners(&self, from: i64, to: i64) -> impl Iterator<Item = i64> + '_ {
        let frames = self.knots.iter().map(|k| k.frame);
        frames.filter(move |&f| f > from && f < to)
    }
}

impl Envelope {
    pub fn constant(value: f64) -> Self {
        let line = Line {
            at: 0.0,
            value,
            slope: 0.0,
        };
        Self {
            segments: Box::new([Segment {
                start: i64::MIN,
                line,
                ramp: None,
                low: value,
                high: value,
            }]),
        }
    }

    /// Follows `stretches`, in order, the first starting at `i64::MIN`, kept
    /// within `range`. Where one leaves off elsewhere than the next begins, the
    /// `ramp` frames before lead over, so the new value is there on the frame
    /// the next one starts at. Less time than that between two such changes
    /// shortens the ramp.
    pub fn new(stretches: &[Stretch], [low, high]: [f64; 2], ramp: i64) -> Self {
        let mut segments = Vec::new();
        for (i, stretch) in stretches.iter().enumerate() {
            let next = stretches.get(i + 1);
            let end = next.map_or(i64::MAX, |n| n.start);
            let value = |s: &Stretch| s.line(end).value(end).clamp(low, high);
            let into = next.filter(|n| (value(n) - value(stretch)).abs() > SAME);
            let frames = ramp.min(end.saturating_sub(stretch.start)).max(1);
            let from = into.map_or(i64::MAX, |_| end - frames);
            let mut starts = vec![stretch.start];
            starts.extend(stretch.corners(stretch.start, end));
            if let Some(next) = into {
                starts.push(from);
                starts.extend(next.corners(from, end));
            }
            starts.sort_unstable();
            starts.dedup();
            segments.extend(starts.into_iter().map(|start| Segment {
                start,
                line: stretch.line(start),
                ramp: into.filter(|_| start >= from).map(|next| Ramp {
                    to: next.line(start),
                    start: from,
                    frames: frames as f64,
                }),
                low,
                high,
            }));
        }
        Self {
            segments: segments.into(),
        }
    }

    /// The segment `frame` is in, and the frame the next one starts at.
    #[inline]
    #[nonblocking]
    pub fn at(&self, frame: i64) -> (&Segment, i64) {
        let after = self.segments.partition_point(|s| s.start <= frame);
        let end = self.segments.get(after).map_or(i64::MAX, |s| s.start);
        (&self.segments[after.saturating_sub(1)], end)
    }

    /// The lowest and the highest value it takes.
    pub fn range(&self) -> [f64; 2] {
        let mut range = [f64::INFINITY, f64::NEG_INFINITY];
        for (i, s) in self.segments.iter().enumerate() {
            let end = self.segments.get(i + 1).map_or(i64::MAX, |n| n.start);
            for frame in [s.start, end] {
                let value = s.line.value(frame).clamp(s.low, s.high);
                range = [range[0].min(value), range[1].max(value)];
            }
        }
        range
    }

    /// Writes the values from `frame` on through `gain`.
    #[nonblocking]
    pub fn fill(&self, frame: i64, out: &mut [f32], gain: impl Fn(f64) -> f32) {
        let mut done = 0;
        while done < out.len() {
            let at = frame + done as i64;
            let (segment, end) = self.at(at);
            let left = out.len() - done;
            let n = usize::try_from(end.saturating_sub(at)).map_or(left, |n| n.min(left));
            let part = &mut out[done..done + n];
            if segment.is_flat() {
                part.fill(gain(segment.value(at)));
            } else {
                for (x, frame) in part.iter_mut().zip(at..) {
                    *x = gain(segment.value(frame));
                }
            }
            done += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stretch(start: i64, knots: &[(i64, f64)], offset: f64) -> Stretch {
        Stretch {
            start,
            knots: knots
                .iter()
                .map(|&(frame, value)| Knot { frame, value })
                .collect(),
            offset,
        }
    }

    fn values(e: &Envelope, from: i64, to: i64) -> Vec<f64> {
        (from..to).map(|f| e.at(f).0.value(f)).collect()
    }

    #[test]
    fn a_change_arrives_on_its_frame_and_a_short_stretch_shortens_the_ramp() {
        let flat = |start, value| stretch(start, &[(0, value)], 0.0);
        let e = Envelope::new(
            &[flat(i64::MIN, 0.0), flat(100, 8.0), flat(104, 0.0)],
            [-10.0, 10.0],
            10,
        );
        let got = values(&e, 80, 110);
        assert!(got[..=10].iter().all(|&v| v == 0.0), "{got:?}");
        assert_eq!(got[15], 4.0, "half way");
        assert!(got[19] < 8.0);
        assert_eq!(got[20], 8.0, "on the frame");
        assert_eq!(got[22], 4.0, "half way back, in the four frames there are");
        assert!(got[24..].iter().all(|&v| v == 0.0));
        assert_eq!(e.range(), [0.0, 8.0]);
    }

    #[test]
    fn a_curve_that_carries_on_is_not_ramped_and_an_offset_moves_with_it() {
        let knots = [(0, 0.0), (1000, 1000.0)];
        let whole = [stretch(i64::MIN, &knots, 0.0), stretch(500, &knots, 0.0)];
        let e = Envelope::new(&whole, [0.0, 2000.0], 50);
        for (f, v) in values(&e, -10, 1010).into_iter().enumerate() {
            assert_eq!(v, (f as f64 - 10.0).clamp(0.0, 1000.0));
        }
        let raised = [stretch(i64::MIN, &knots, 0.0), stretch(500, &knots, 100.0)];
        let e = Envelope::new(&raised, [0.0, 800.0], 50);
        for f in 440..1100_i64 {
            let x = ((f as f64 - 450.0) / 50.0).clamp(0.0, 1.0);
            let want = (f.min(1000) as f64 + 100.0 * x * x * (3.0 - 2.0 * x)).min(800.0);
            let got = e.at(f).0.value(f);
            assert!((got - want).abs() < 1e-9, "{f}: {got} {want}");
        }
        assert_eq!(e.range(), [0.0, 800.0]);
    }
}
