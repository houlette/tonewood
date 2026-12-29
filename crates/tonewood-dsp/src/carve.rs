//! "+ Make Room For..." (Spec Section 3.4): one band of a sound steps back
//! while another sound, the key, is heard in that band.
//!
//! The output is `x - depth * bandpass(x)`, a bell-shaped cut whose depth moves
//! without its filter ever changing. It adds no latency, and at depth 0 it is
//! the input, bit for bit.

use rtsan_standalone::nonblocking;

use crate::{OnePoleSmoother, SampleRate};

/// What room is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ClearBand {
    /// The presence of a voice, 1 to 3.5 kHz.
    Vocal,
    /// The weight of a kick drum, 50 to 110 Hz.
    Kick,
}

struct Design {
    /// Where the cut is at half power relative to its centre.
    hz: [f64; 2],
    /// Peak level of the key within the band, as an amplitude, where the cut
    /// starts and where it is complete.
    level: [f64; 2],
    /// Time constant of the level's decay between the peaks of the key.
    hold_ms: f64,
    attack_ms: f64,
    release_ms: f64,
}

/// How long a change of the amount takes to settle (time constant).
const AMOUNT_MS: f32 = 10.0;

impl ClearBand {
    pub const ALL: [Self; 2] = [Self::Vocal, Self::Kick];

    /// The name stored in song files.
    pub fn name(self) -> &'static str {
        match self {
            Self::Vocal => "vocal",
            Self::Kick => "kick",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.name() == name)
    }

    /// The edges of the band in Hz.
    pub fn range_hz(self) -> [f64; 2] {
        self.design().hz
    }

    fn design(self) -> Design {
        match self {
            // -50 and -32 dBFS: under the presence of a sung line, over the
            // spill and breath between lines.
            Self::Vocal => Design {
                hz: [1000.0, 3500.0],
                level: [0.003_162, 0.025_12],
                hold_ms: 20.0,
                attack_ms: 8.0,
                release_ms: 160.0,
            },
            // -40 and -24 dBFS: over the spill of bass and toms.
            Self::Kick => Design {
                hz: [50.0, 110.0],
                level: [0.01, 0.063_1],
                hold_ms: 30.0,
                attack_ms: 2.0,
                release_ms: 80.0,
            },
        }
    }
}

/// Keeps decayed state out of the denormal range, and bad input out of it.
#[inline]
#[nonblocking]
fn flush(v: f64) -> f64 {
    if v.is_finite() && v.abs() > 1.0e-20 {
        v
    } else {
        0.0
    }
}

/// Second-order band-pass, exactly 1 with no phase shift at its centre and
/// 3 dB down at both edges.
#[derive(Debug, Clone, Copy)]
struct BandPass {
    k: f64,
    a: [f64; 3],
    state: [f64; 2],
}

impl BandPass {
    fn new([low, high]: [f64; 2], rate: SampleRate) -> Self {
        let warp = |hz: f64| (std::f64::consts::PI * hz / rate.as_f64()).tan();
        let (low, high) = (warp(low), warp(high));
        let g = (low * high).sqrt();
        let k = (high - low) / g;
        let a1 = 1.0 / (1.0 + g * (g + k));
        Self {
            k,
            a: [a1, g * a1, g * g * a1],
            state: [0.0; 2],
        }
    }

    #[inline]
    #[nonblocking]
    fn next(&mut self, x: f64) -> f64 {
        let [a1, a2, a3] = self.a;
        let [s1, s2] = self.state;
        let v3 = x - s2;
        let v1 = a1 * s1 + a2 * v3;
        let v2 = s2 + a2 * s1 + a3 * v3;
        self.state = [flush(2.0 * v1 - s1), flush(2.0 * v2 - s2)];
        self.k * v1
    }
}

/// Makes room in one stereo sound for another. Both sides are cut alike, so
/// the stereo image stays put.
#[derive(Debug)]
pub struct Carve {
    level: [f64; 2],
    hold: f64,
    cut: [BandPass; 2],
    key: [BandPass; 2],
    envelope: f64,
    /// How far the key has pushed the cut, 0 to 1.
    active: f64,
    attack: f64,
    release: f64,
    amount: OnePoleSmoother,
    /// Nothing is left of what was processed before.
    clear: bool,
}

impl Carve {
    pub fn new(band: ClearBand, amount: f32, rate: SampleRate) -> Self {
        let design = band.design();
        let filter = BandPass::new(design.hz, rate);
        let decay = |ms: f64| (-1000.0 / (ms * rate.as_f64())).exp();
        Self {
            level: design.level,
            hold: decay(design.hold_ms),
            cut: [filter; 2],
            key: [filter; 2],
            envelope: 0.0,
            active: 0.0,
            attack: decay(design.attack_ms),
            release: decay(design.release_ms),
            amount: OnePoleSmoother::new(amount, AMOUNT_MS, rate),
            clear: true,
        }
    }

    /// Forgets everything heard so far and settles at `amount`.
    #[nonblocking]
    pub fn reset(&mut self, amount: f32) {
        self.amount.set_target_immediate(amount);
        if !self.clear {
            self.forget();
        }
    }

    #[nonblocking]
    fn forget(&mut self) {
        for filter in self.cut.iter_mut().chain(&mut self.key) {
            filter.state = [0.0; 2];
        }
        self.envelope = 0.0;
        self.active = 0.0;
        self.clear = true;
    }

    /// Fills `out` with `input`, less up to `amount` (0 to 1) of the band as
    /// long as `key` is heard in it. All slices are equally long.
    #[nonblocking]
    pub fn process(
        &mut self,
        amount: f32,
        input: [&[f32]; 2],
        key: [&[f32]; 2],
        out: [&mut [f32]; 2],
    ) {
        let [left, right] = out;
        if amount == 0.0 && self.amount.current() == 0.0 {
            left.copy_from_slice(input[0]);
            right.copy_from_slice(input[1]);
            if !self.clear {
                self.forget();
            }
            return;
        }
        self.clear = false;
        let [start, full] = self.level;
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let heard = self.key[0]
                .next(f64::from(key[0][i]))
                .abs()
                .max(self.key[1].next(f64::from(key[1][i])).abs());
            // Capped, so that after a very loud key it lets go no later.
            self.envelope = flush(heard.min(2.0 * full).max(self.envelope * self.hold));
            let want = ((self.envelope - start) / (full - start)).clamp(0.0, 1.0);
            let decay = if want > self.active {
                self.attack
            } else {
                self.release
            };
            self.active = want + (self.active - want) * decay;
            if self.active < 1.0e-6 {
                self.active = 0.0;
            }
            let depth = f64::from(self.amount.next_value(amount)) * self.active;
            let x = [input[0][i], input[1][i]];
            let band = [
                self.cut[0].next(f64::from(x[0])),
                self.cut[1].next(f64::from(x[1])),
            ];
            if depth == 0.0 {
                // Not even the sign of a zero changes.
                (*l, *r) = (x[0], x[1]);
            } else {
                *l = (f64::from(x[0]) - depth * band[0]) as f32;
                *r = (f64::from(x[1]) - depth * band[1]) as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: SampleRate = SampleRate::Hz48000;

    fn tone(hz: f64, level: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
        let step = std::f64::consts::TAU * hz / rate.as_f64();
        (0..frames)
            .map(|i| (level * (step * i as f64).sin()) as f32)
            .collect()
    }

    fn run(carve: &mut Carve, amount: f32, input: &[f32], key: &[f32]) -> Vec<f32> {
        let mut out = [vec![0.0; input.len()], vec![0.0; input.len()]];
        let [l, r] = &mut out;
        carve.process(amount, [input, input], [key, key], [l, r]);
        assert_eq!(out[0], out[1]);
        let [l, _] = out;
        l
    }

    fn db(out: &[f32], input: &[f32]) -> f64 {
        let e = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        10.0 * (e(out) / e(input)).log10()
    }

    /// The settled change in level of a tone at `hz` with the key sounding.
    fn cut(band: ClearBand, amount: f32, hz: f64, rate: SampleRate) -> f64 {
        let second = rate.as_hz() as usize;
        let [low, high] = band.range_hz();
        let key = tone((low * high).sqrt(), 0.5, 2 * second, rate);
        let x = tone(hz, 0.25, 2 * second, rate);
        let out = run(&mut Carve::new(band, amount, rate), amount, &x, &key);
        db(&out[second..], &x[second..])
    }

    #[test]
    fn the_cut_is_the_amount_at_its_centre_and_stays_in_its_band() {
        for rate in [SampleRate::Hz44100, SampleRate::Hz96000] {
            for band in ClearBand::ALL {
                let [low, high] = band.range_hz();
                for amount in [0.2_f32, 0.6] {
                    let centre = cut(band, amount, (low * high).sqrt(), rate);
                    let want = 20.0 * (1.0 - f64::from(amount)).log10();
                    assert!((centre - want).abs() < 0.1, "{band:?} {amount}: {centre}");
                    // At the edges `1 - amount * (1 +- j) / 2`.
                    let a = f64::from(amount) / 2.0;
                    let edge = 10.0 * ((1.0 - a).powi(2) + a * a).log10();
                    for hz in [low, high] {
                        let got = cut(band, amount, hz, rate);
                        assert!((got - edge).abs() < 0.1, "{band:?} {hz} Hz: {got}");
                    }
                }
                for hz in [low / 5.0, high * 5.0] {
                    let got = cut(band, 0.6, hz, rate);
                    assert!(got.abs() < 0.3, "{band:?} {hz} Hz: {got}");
                }
            }
        }
    }

    #[test]
    fn without_a_key_in_its_band_or_at_amount_0_it_is_the_input() {
        let x = tone(700.0, 0.5, 48_000, RATE);
        for band in ClearBand::ALL {
            let [low, high] = band.range_hz();
            let loud = tone((low * high).sqrt(), 1.0, 48_000, RATE);
            let quiet = tone((low * high).sqrt(), 0.002, 48_000, RATE);
            let away = tone(if low > 500.0 { 60.0 } else { 3000.0 }, 0.05, 48_000, RATE);
            let silent = vec![0.0; 48_000];
            let new = || Carve::new(band, 0.6, RATE);
            for key in [&silent, &quiet, &away] {
                assert_eq!(run(&mut new(), 0.6, &x, key), x, "{band:?}");
            }
            let mut off = Carve::new(band, 0.0, RATE);
            assert_eq!(run(&mut off, 0.0, &x, &loud), x, "{band:?}");
        }
    }

    #[test]
    fn it_follows_the_key_and_lets_go_completely() {
        for (band, down, up) in [(ClearBand::Vocal, 0.05, 0.6), (ClearBand::Kick, 0.03, 0.4)] {
            let [low, high] = band.range_hz();
            let hz = (low * high).sqrt();
            let mut key = tone(hz, 0.5, 48_000, RATE);
            key.resize(48_000 * 4, 0.0);
            let x = tone(hz, 0.25, key.len(), RATE);
            let out = run(&mut Carve::new(band, 0.6, RATE), 0.6, &x, &key);
            let at = |s: f64| (s * 48_000.0) as usize;
            // Two whole periods or more of either centre.
            let level = |s: f64| db(&out[at(s)..at(s) + 1300], &x[at(s)..at(s) + 1300]);
            assert!(level(down) < -6.5, "{band:?}: {}", level(down));
            assert!(level(1.0 + up) > -1.0, "{band:?}: {}", level(1.0 + up));
            assert!(out[at(3.5)..] == x[at(3.5)..], "{band:?} never let go");
        }
    }

    #[test]
    fn block_size_does_not_matter_and_reset_leaves_nothing() {
        let x = tone(2000.0, 0.5, 20_000, RATE);
        let key = tone(1500.0, 0.3, 20_000, RATE);
        let mut carve = Carve::new(ClearBand::Vocal, 0.5, RATE);
        let whole = run(&mut carve, 0.5, &x, &key);
        for block in [1, 63, 1000] {
            carve.reset(0.5);
            let blocks = x.chunks(block).zip(key.chunks(block));
            let out: Vec<f32> = blocks
                .flat_map(|(x, key)| run(&mut carve, 0.5, x, key))
                .collect();
            assert_eq!(out, whole, "blocks of {block}");
        }
    }

    #[test]
    fn non_finite_input_does_not_stay() {
        let mut carve = Carve::new(ClearBand::Kick, 0.6, RATE);
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX];
        run_unchecked(&mut carve, &bad);
        run_unchecked(&mut carve, &[0.0; 96_000]);
        let x = tone(80.0, 0.5, 4800, RATE);
        let out = run(&mut carve, 0.6, &x, &[0.0; 4800]);
        assert!(out == x, "something was left");
    }

    fn run_unchecked(carve: &mut Carve, x: &[f32]) {
        let (mut l, mut r) = (vec![0.0; x.len()], vec![0.0; x.len()]);
        carve.process(0.6, [x, x], [x, x], [&mut l, &mut r]);
    }
}
