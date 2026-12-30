//! Whether two recordings of one performance add up (Spec Section 1.1): a neck
//! and a body microphone, or a DI and its amp.
//!
//! [`PhaseMeter`] takes windows of both, averages their cross-spectrum, and
//! [`PhaseMeter::report`] says how alike they are, which one is late, whether
//! one is upside down, and what their sum loses by it. It allocates and is
//! slow: it is not for the audio thread.
//!
//! * **Late** is looked for up to an eighth of a window, 43 ms, either way, and
//!   is where the most frequencies agree, each counting as much as the two have
//!   in common there. Loud low notes alone would leave it open by a cycle.
//! * **Lost** is the level of the sum below that of the same two sounds
//!   perfectly in step, both equally loud, so it does not depend on a blend.
//!   Two sounds that have nothing to do with each other lose about 3 dB.
//! * **Alike** compares them once they are lined up: 1 for copies, near 0 for
//!   two performances. Steady notes of the same pitch are alike whoever plays
//!   them, and leave open by how many cycles one is late.

use std::f64::consts::TAU;

use crate::sample_rate::SampleRate;
use crate::spectrum::fft::{Complex, Fft};

/// Nothing below this is looked at: rumble and offsets.
const LOWEST_HZ: f64 = 30.0;
const HIGHEST_HZ: f64 = 16_000.0;
/// What is this far below the loudest frequency of either is left out.
const FLOOR: f64 = 1e-7;
/// A window with either of them quieter than this, -70 dBFS, is passed over.
const QUIET: f64 = 3.2e-4;
/// Fewer independent windows than this say nothing.
const FEWEST_WINDOWS: f64 = 4.0;

/// At least this [`PhaseReport::alike`], two recordings are of one performance.
/// By judgment, as is [`IN_STEP_DB`].
const ALIKE: f64 = 0.5;
/// A loss that putting it right would make smaller by less than this is left
/// alone, in dB.
const IN_STEP_DB: f64 = 1.0;

/// What there is to do about two recordings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseVerdict {
    /// Two performances, or two that no single delay lines up.
    Unrelated,
    InStep,
    /// Turning one of them over is enough.
    TurnOver,
    /// Moving one of them by [`PhaseReport::late`] is enough.
    LineUp,
    /// It takes both.
    TurnOverAndLineUp,
}

/// How two recordings, `a` and `b`, go together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhaseReport {
    /// From 0 to 1, with `b` lined up.
    pub alike: f64,
    /// How much later than `a` the sound is in `b`, in frames.
    pub late: f64,
    /// Whether `b` pulls where `a` pushes.
    pub flipped: bool,
    /// What the sum loses as it is, in dB, 0 or more.
    pub lost_db: f64,
    /// The same with one of the two turned over.
    pub lost_turned_db: f64,
    /// The same with `b` lined up, and turned over if it is `flipped`.
    pub lost_lined_up_db: f64,
}

impl PhaseReport {
    /// The least that makes the two add up.
    pub fn verdict(&self) -> PhaseVerdict {
        let good_enough = self.lost_lined_up_db + IN_STEP_DB;
        if self.alike < ALIKE {
            PhaseVerdict::Unrelated
        } else if self.lost_db <= good_enough {
            PhaseVerdict::InStep
        } else if self.lost_turned_db <= good_enough {
            PhaseVerdict::TurnOver
        } else if self.flipped {
            PhaseVerdict::TurnOverAndLineUp
        } else {
            PhaseVerdict::LineUp
        }
    }
}

/// Compares two recordings, window by window.
pub struct PhaseMeter {
    fft: Fft,
    window: Box<[f64]>,
    data: Vec<Complex>,
    /// Power of each, and `conj(a) * b`, up to half the rate.
    a: Vec<f64>,
    b: Vec<f64>,
    cross: Vec<Complex>,
    /// The bins that count.
    bins: std::ops::Range<usize>,
    /// Of the windows' energies: their sum and that of their squares.
    energy: [f64; 2],
}

impl PhaseMeter {
    pub fn new(rate: SampleRate) -> Self {
        // 341 ms, or 372 at 44.1 kHz and its double.
        let size = if rate.as_hz() > 48_000 {
            32_768
        } else {
            16_384
        };
        let bin = |hz: f64| (hz * size as f64 / rate.as_f64()).ceil() as usize;
        Self {
            fft: Fft::new(size),
            window: (0..size)
                .map(|i| 0.5 - 0.5 * (TAU * i as f64 / size as f64).cos())
                .collect(),
            data: vec![[0.0; 2]; size],
            a: vec![0.0; size / 2],
            b: vec![0.0; size / 2],
            cross: vec![[0.0; 2]; size / 2],
            bins: bin(LOWEST_HZ)..bin(HIGHEST_HZ),
            energy: [0.0; 2],
        }
    }

    /// Frames in a window.
    pub fn window(&self) -> usize {
        self.window.len()
    }

    /// Adds a window of both, recorded at the same time. One in which either is
    /// silent, or has something that is not a number, is passed over.
    pub fn add(&mut self, a: &[f32], b: &[f32]) {
        let size = self.window.len();
        assert!(a.len() == size && b.len() == size);
        let level = |x: &[f32]| {
            let power: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
            (power / size as f64).sqrt()
        };
        let heard = |x: &[f32]| (QUIET..f64::INFINITY).contains(&level(x));
        if !heard(a) || !heard(b) {
            return;
        }
        // Both in one transform: `a` as the real part, `b` as the imaginary.
        for (((x, w), &a), &b) in self.data.iter_mut().zip(&self.window).zip(a).zip(b) {
            *x = [f64::from(a) * w, f64::from(b) * w];
        }
        self.fft.forward(&mut self.data);
        let mut powers = [0.0; 2];
        for k in self.bins.clone() {
            let (p, q) = (self.data[k], self.data[size - k]);
            let a = [(p[0] + q[0]) / 2.0, (p[1] - q[1]) / 2.0];
            let b = [(p[1] + q[1]) / 2.0, (q[0] - p[0]) / 2.0];
            let power = [a[0] * a[0] + a[1] * a[1], b[0] * b[0] + b[1] * b[1]];
            self.a[k] += power[0];
            self.b[k] += power[1];
            self.cross[k][0] += a[0] * b[0] + a[1] * b[1];
            self.cross[k][1] += a[0] * b[1] - a[1] * b[0];
            powers[0] += power[0];
            powers[1] += power[1];
        }
        let energy = (powers[0] * powers[1]).sqrt();
        self.energy[0] += energy;
        self.energy[1] += energy * energy;
    }

    /// `None` until there is enough of both at once.
    pub fn report(&self) -> Option<PhaseReport> {
        // As many equally loud windows would say as much.
        let [sum, squares] = self.energy;
        if squares <= 0.0 || sum * sum / squares < FEWEST_WINDOWS {
            return None;
        }
        let bins = self.bins.clone();
        let most = |of: &[f64]| of[bins.clone()].iter().copied().fold(0.0, f64::max);
        let floors = [most(&self.a) * FLOOR, most(&self.b) * FLOOR];
        let counted: Vec<usize> = bins
            .clone()
            .filter(|&k| self.a[k] > floors[0] && self.b[k] > floors[1])
            .collect();
        let sum = |of: &[f64]| counted.iter().map(|&k| of[k]).sum::<f64>();
        let (total_a, total_b) = (sum(&self.a), sum(&self.b));
        if total_a <= 0.0 || total_b <= 0.0 {
            return None;
        }

        let late = self.most_agreed(&counted);
        // How much the two have in common, `b` moved `late` frames earlier.
        let step = TAU / self.window.len() as f64;
        let in_common = |late: f64| {
            let each = counted.iter().map(|&k| {
                let (sin, cos) = (step * k as f64 * late).sin_cos();
                self.cross[k][0] * cos - self.cross[k][1] * sin
            });
            each.sum::<f64>() / (total_a * total_b).sqrt()
        };
        let both = |k: &usize| (self.a[*k] * self.b[*k]).sqrt();
        let at_best = counted.iter().map(both).sum::<f64>() / (total_a * total_b).sqrt();
        let lost_db = |in_common: f64| {
            let share = (1.0 + in_common) / (1.0 + at_best);
            (-10.0 * share.max(1e-10).log10()).max(0.0)
        };
        let (now, lined_up) = (in_common(0.0), in_common(late));
        Some(PhaseReport {
            alike: (lined_up.abs() / at_best).min(1.0),
            late,
            flipped: lined_up < 0.0,
            lost_db: lost_db(now),
            lost_turned_db: lost_db(-now),
            lost_lined_up_db: lost_db(lined_up.abs()),
        })
    }

    /// The delay of `b` at which the most frequencies agree, or are all upside
    /// down, in frames.
    fn most_agreed(&self, counted: &[usize]) -> f64 {
        let size = self.window.len();
        let mut data = vec![[0.0; 2]; size];
        for &k in counted {
            let height = (self.a[k] * self.b[k]).sqrt();
            // A forward transform of the conjugate is the inverse's, and only
            // the real part is needed.
            data[k] = [self.cross[k][0] / height, -self.cross[k][1] / height];
        }
        self.fft.forward(&mut data);
        let most = (size / 8) as i64;
        let at = |late: i64| data[late.rem_euclid(size as i64) as usize][0];
        let height = |late: i64| at(late).abs();
        // The least late of equals.
        let mut best = 0;
        for late in (1..=most).flat_map(|n| [n, -n]) {
            if height(late) > height(best) {
                best = late;
            }
        }
        // Between frames, by the parabola through the three around it.
        let sign = at(best).signum();
        let [before, peak, after] = [-1, 0, 1].map(|n| at(best + n) * sign);
        let bend = before - 2.0 * peak + after;
        let between = if bend < 0.0 {
            (0.5 * (before - after) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        best as f64 + between
    }
}
