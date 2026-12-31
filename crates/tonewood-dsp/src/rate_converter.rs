//! Reads a recording at another sample rate than it was made at, from any
//! frame on. For the thread that reads the disk, not the audio thread.
//!
//! With the filter of [`crate::export_resample`], but nothing is kept from one
//! frame to the next: a frame depends only on where it is. So playing from
//! anywhere sounds as playing through does, and a recording that was cut and
//! put together again as it was has no seam.

use std::sync::OnceLock;

use crate::export_resample::{gcd, sinc_filter};
use crate::sample_rate::SampleRate;

const RATES: usize = SampleRate::ALL.len();
/// Added up side by side, which the compiler turns into vector instructions.
const LANES: usize = 8;

#[derive(Debug)]
pub struct RateConverter {
    from: SampleRate,
    to: SampleRate,
    up: i64,
    down: i64,
    reach: usize,
    /// `2 * reach` weights for each of the `up` places between two frames.
    weights: Vec<f32>,
}

impl PartialEq for RateConverter {
    fn eq(&self, other: &Self) -> bool {
        (self.from, self.to) == (other.from, other.to)
    }
}

impl RateConverter {
    /// `None` if the rates are equal. Worked out the first time, which takes
    /// some milliseconds, and kept.
    pub fn between(from: SampleRate, to: SampleRate) -> Option<&'static Self> {
        static MADE: [OnceLock<RateConverter>; RATES * RATES] =
            [const { OnceLock::new() }; RATES * RATES];
        let index = |rate| SampleRate::ALL.iter().position(|&r| r == rate);
        let at = index(from)? * RATES + index(to)?;
        (from != to).then(|| MADE[at].get_or_init(|| Self::new(from, to)))
    }

    fn new(from: SampleRate, to: SampleRate) -> Self {
        let (a, b) = (u64::from(from.as_hz()), u64::from(to.as_hz()));
        let shared = gcd(a, b);
        let (up, down) = ((b / shared) as usize, (a / shared) as usize);
        let filter = sinc_filter(a, b, up as u64);
        let half = filter.len() / 2;
        let reach = half.div_ceil(up).next_multiple_of(LANES / 2);
        let mut weights = Vec::with_capacity(2 * reach * up);
        for phase in 0..up {
            for i in 0..2 * reach {
                // How far the place is past input frame `i`, which is
                // `reach - 1 - i` before the one at or before the place.
                let past = phase as i64 + (reach as i64 - 1 - i as i64) * up as i64;
                let at = usize::try_from(past + half as i64).ok();
                weights.push(at.and_then(|at| filter.get(at)).map_or(0.0, |&w| w as f32));
            }
        }
        Self {
            from,
            to,
            up: up as i64,
            down: down as i64,
            reach,
            weights,
        }
    }

    /// The first frame at the new rate that is not before frame `input`.
    pub fn first_from(&self, input: i64) -> i64 {
        -(-input * self.up).div_euclid(self.down)
    }

    /// Where frame `output` lies in the input: at or after which frame, and how
    /// many of [`Self::places`] parts of a frame past it.
    pub fn place(&self, output: i64) -> (i64, usize) {
        let at = output * self.down;
        (at.div_euclid(self.up), at.rem_euclid(self.up) as usize)
    }

    pub fn places(&self) -> usize {
        self.up as usize
    }

    /// How many input frames it takes on each side of a place: with the place
    /// at or after frame `n`, those from `n + 1 - reach` to `n + reach`.
    pub fn reach(&self) -> usize {
        self.reach
    }

    /// The sound `place` parts past the middle of `around`, which holds the
    /// `2 * reach` frames named above.
    ///
    /// # Panics
    /// If `around` is shorter, or `place` is not less than [`Self::places`].
    pub fn sample(&self, place: usize, around: &[f32]) -> f32 {
        let taps = 2 * self.reach;
        let weights = &self.weights[place * taps..][..taps];
        let mut sums = [0.0_f64; LANES];
        let pairs = around[..taps]
            .chunks_exact(LANES)
            .zip(weights.chunks_exact(LANES));
        for (x, w) in pairs {
            for ((sum, &x), &w) in sums.iter_mut().zip(x).zip(w) {
                *sum += f64::from(x) * f64::from(w);
            }
        }
        sums.iter().sum::<f64>() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExportResampler;

    fn pairs() -> impl Iterator<Item = (SampleRate, SampleRate)> {
        let all = SampleRate::ALL.into_iter();
        all.flat_map(|a| SampleRate::ALL.into_iter().map(move |b| (a, b)))
            .filter(|(a, b)| a != b)
    }

    #[test]
    fn it_sounds_as_an_export_does() {
        let mut seed = 1_u32;
        let x: Vec<f32> = (0..3_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                seed as f32 / u32::MAX as f32 - 0.5
            })
            .collect();
        for (from, to) in pairs() {
            let converter = RateConverter::between(from, to).expect("differ");
            let mut export = ExportResampler::new(from, to, 1);
            let mut want = [Vec::new()];
            export.push(&[&x], &mut want);
            export.finish(&mut want);
            assert_eq!(converter.first_from(3_000), want[0].len() as i64);
            let reach = converter.reach();
            let mut padded = vec![0.0; reach];
            padded.extend(&x);
            padded.resize(x.len() + 2 * reach, 0.0);
            for (n, &want) in want[0].iter().enumerate() {
                let (at, place) = converter.place(n as i64);
                let got = converter.sample(place, &padded[at as usize + 1..]);
                assert!(
                    (got - want).abs() < 3e-7,
                    "{from:?} {to:?} {n}: {got} {want}"
                );
            }
        }
    }

    #[test]
    fn places_go_on_through_frame_0() {
        for (from, to) in pairs() {
            let c = RateConverter::between(from, to).expect("differ");
            for input in -500..500 {
                let first = c.first_from(input);
                assert!(c.place(first).0 >= input);
                assert!(c.place(first - 1).0 < input);
            }
        }
        assert!(RateConverter::between(SampleRate::Hz48000, SampleRate::Hz48000).is_none());
    }
}
