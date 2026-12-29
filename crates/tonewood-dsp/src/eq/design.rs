//! Coefficients of the EQ's filters.
//!
//! The usual bilinear design squeezes everything towards half the sample rate:
//! at 48 kHz a bell at 12 kHz comes out visibly narrower than drawn. Here the
//! poles are those of the analog filter, sampled, and the zeros are chosen so
//! that the gain is the analog one at 0 Hz, at the band's frequency and at half
//! the sample rate (after M. Vicanek, "Matched Second Order Digital Filters",
//! 2016). A cut is the exact inverse of the boost, so the two cancel.
//!
//! The result is expressed as a state variable filter, whose coefficients can
//! be moved while audio passes.

use std::f64::consts::PI;

use rtsan_standalone::nonblocking;

/// A state variable filter: `g` and `k` are its tuning and damping, and the
/// output is `m[0] * input + m[1] * band + m[2] * low`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Coefs {
    pub g: f64,
    pub k: f64,
    pub m: [f64; 3],
}

impl Coefs {
    /// Passes the input on.
    pub const THROUGH: Self = Self {
        g: 1.0,
        k: 1.0,
        m: [1.0, 0.0, 0.0],
    };

    #[inline]
    #[nonblocking]
    fn scaled(mut self, by: f64) -> Self {
        self.m = self.m.map(|m| m * by);
        self
    }

    /// The gain at `w` radians per sample, as a power.
    pub fn power_at(&self, w: f64) -> f64 {
        // At exactly half the sample rate only the input is left.
        let s = (w / 2.0).tan() / self.g;
        if !s.is_finite() || s > 1.0e12 {
            return self.m[0] * self.m[0];
        }
        let (re, im) = (1.0 - s * s, self.k * s);
        let [m0, m1, m2] = self.m;
        let (top_re, top_im) = (m0 * re + m2, m0 * im + m1 * s);
        (top_re * top_re + top_im * top_im) / (re * re + im * im)
    }
}

/// `(b0 + b1/z + b2/z^2) / (1 + a1/z + a2/z^2)`.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    #[nonblocking]
    fn inverse(self) -> Self {
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        Self {
            b: [1.0 / b0, a1 / b0, a2 / b0],
            a: [b1 / b0, b2 / b0],
        }
    }

    #[nonblocking]
    fn coefs(self) -> Coefs {
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        // Values of the denominator at 0 Hz and at half the sample rate.
        let (low, high) = (1.0 + a1 + a2, 1.0 - a1 + a2);
        let g = (low / high).sqrt();
        let m0 = (b0 - b1 + b2) / high;
        Coefs {
            g,
            k: 2.0 * (1.0 - a2) / (g * high),
            m: [
                m0,
                2.0 * (b0 - b2 - m0 * (1.0 - a2)) / (g * high),
                (b0 + b1 + b2) / low - m0,
            ],
        }
    }
}

/// The denominator of a resonance at `w` radians per sample.
#[nonblocking]
fn poles(w: f64, q: f64) -> [f64; 2] {
    let damping = 0.5 / q;
    let a1 = if damping < 1.0 {
        -2.0 * (-damping * w).exp() * ((1.0 - damping * damping).sqrt() * w).cos()
    } else {
        let split = (damping * damping - 1.0).sqrt();
        -(-(damping - split) * w).exp() - (-(damping + split) * w).exp()
    };
    [a1, (-2.0 * damping * w).exp()]
}

/// The denominator's power at `w`, with the weights it is made of.
#[nonblocking]
fn pole_power([a1, a2]: [f64; 2], w: f64) -> (f64, [f64; 3]) {
    let high = (w / 2.0).sin().powi(2);
    let weights = [1.0 - high, high, 4.0 * high * (1.0 - high)];
    let a = [(1.0 + a1 + a2).powi(2), (1.0 - a1 + a2).powi(2), -4.0 * a2];
    let power = a[0] * weights[0] + a[1] * weights[1] + a[2] * weights[2];
    (power, weights)
}

/// Zeros that give the powers `at` 0 Hz, `w` and half the sample rate.
#[nonblocking]
fn matched(a: [f64; 2], w: f64, at: [f64; 3]) -> Biquad {
    let [a1, a2] = a;
    let (power, weights) = pole_power(a, w);
    let low = (1.0 + a1 + a2).abs() * at[0].sqrt();
    let high = (1.0 - a1 + a2).abs() * at[2].sqrt();
    let rest = (at[1] * power - low * low * weights[0] - high * high * weights[1]) / weights[2];
    let half = 0.5 * (low + high);
    let b0 = 0.5 * (half + (half * half + rest).max(0.0).sqrt());
    Biquad {
        b: [b0, 0.5 * (low - high), -rest / (4.0 * b0)],
        a,
    }
}

/// A bell or shelf of 0 dB: it passes the input on, tuned and ready to move.
#[nonblocking]
fn at_rest(w: f64, q: f64) -> Coefs {
    let a = poles(w, q);
    let mut coefs = Biquad {
        b: [1.0, a[0], a[1]],
        a,
    }
    .coefs();
    coefs.m = [1.0, 0.0, 0.0];
    coefs
}

/// A bell `gain_db` high at `w` radians per sample.
#[nonblocking]
pub(super) fn bell(w: f64, gain_db: f64, q: f64) -> Coefs {
    if gain_db == 0.0 {
        return at_rest(w, q);
    }
    let a = 10.0_f64.powf(gain_db.abs() / 40.0);
    let end = PI / w;
    let around = (1.0 - end * end).powi(2);
    let power = (around + (end * a / q).powi(2)) / (around + (end / (a * q)).powi(2));
    let boost = matched(poles(w, a * q), w, [1.0, a.powi(4), power]);
    if gain_db > 0.0 {
        boost
    } else {
        boost.inverse()
    }
    .coefs()
}

/// A shelf `gain_db` high above `w` and 0 dB below, half of it (in dB) at `w`.
#[nonblocking]
pub(super) fn high_shelf(w: f64, gain_db: f64, q: f64) -> Coefs {
    if gain_db == 0.0 {
        return at_rest(w, q);
    }
    let a = 10.0_f64.powf(gain_db.abs() / 40.0);
    let end = (PI / w).powi(2);
    let across = a / (q * q) * end;
    let power = ((a - end).powi(2) + across) / ((1.0 - a * end).powi(2) + across) / (a * a);
    // The cut's poles lie below `w`; the boost's could be out of reach.
    let cut = matched(poles(w / a.sqrt(), q), w, [1.0, 1.0 / (a * a), power]);
    if gain_db > 0.0 { cut.inverse() } else { cut }.coefs()
}

#[nonblocking]
pub(super) fn low_shelf(w: f64, gain_db: f64, q: f64) -> Coefs {
    high_shelf(w, -gain_db, q).scaled(10.0_f64.powf(gain_db / 20.0))
}

/// `gain_db` up above `w` and as much down below it.
#[nonblocking]
pub(super) fn tilt(w: f64, gain_db: f64, q: f64) -> Coefs {
    high_shelf(w, 2.0 * gain_db, q).scaled(10.0_f64.powf(-gain_db / 20.0))
}

#[nonblocking]
pub(super) fn low_pass(w: f64, q: f64) -> Coefs {
    let end = (PI / w).powi(2);
    let power = 1.0 / ((1.0 - end).powi(2) + end / (q * q));
    matched(poles(w, q), w, [1.0, q * q, power]).coefs()
}

#[nonblocking]
pub(super) fn high_pass(w: f64, q: f64) -> Coefs {
    let a = poles(w, q);
    let (power, weights) = pole_power(a, w);
    let b = q * power.sqrt() / (4.0 * weights[1]);
    let mut coefs = Biquad {
        b: [b, -2.0 * b, b],
        a,
    }
    .coefs();
    // Exactly nothing at 0 Hz.
    coefs.m[2] = -coefs.m[0];
    coefs
}

/// Silent at `w` and 3 dB down at the edges of `w / q`.
#[nonblocking]
pub(super) fn notch(w: f64, q: f64) -> Coefs {
    let k = 1.0 / q;
    Coefs {
        g: (w / 2.0).tan(),
        k,
        m: [1.0, -k, 0.0],
    }
}

/// Exactly 1 at `w`, falling off to both sides.
#[nonblocking]
pub(super) fn band_pass(w: f64, q: f64) -> Coefs {
    let k = 1.0 / q;
    Coefs {
        g: (w / 2.0).tan(),
        k,
        m: [0.0, k, 0.0],
    }
}

/// Resonance of stage `i` of `stages` that together are maximally flat.
#[nonblocking]
pub(super) fn butterworth_q(i: usize, stages: usize) -> f64 {
    0.5 / (PI * (2 * i + 1) as f64 / (4 * stages) as f64).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: [f64; 2] = [44_100.0, 96_000.0];

    fn db(power: f64) -> f64 {
        10.0 * power.log10()
    }

    /// The largest difference in dB from `analog`, a power by frequency
    /// relative to `hz`, from 10 Hz to 20 kHz.
    fn error(coefs: Coefs, hz: f64, rate: f64, analog: &dyn Fn(f64) -> f64) -> f64 {
        (0..=400)
            .map(|i| 10.0 * 2000.0_f64.powf(f64::from(i) / 400.0))
            .map(|f| (db(coefs.power_at(2.0 * PI * f / rate)) - db(analog(f / hz))).abs())
            .fold(0.0, f64::max)
    }

    fn analog_bell(x: f64, gain_db: f64, q: f64) -> f64 {
        let a = 10.0_f64.powf(gain_db / 40.0);
        let d = (1.0 - x * x).powi(2);
        (d + (x * a / q).powi(2)) / (d + (x / (a * q)).powi(2))
    }

    fn analog_shelf(x: f64, gain_db: f64, q: f64) -> f64 {
        let a = 10.0_f64.powf(gain_db / 40.0);
        let (x, c) = (x * x, a / (q * q) * x * x);
        a * a * ((1.0 - a * x).powi(2) + c) / ((a - x).powi(2) + c)
    }

    #[test]
    fn curves_follow_the_analog_ones() {
        for (rate, most) in RATES.into_iter().zip([1.6, 0.7]) {
            for hz in [20.0, 100.0, 1000.0, 5000.0, 10_000.0, 16_000.0] {
                let w = 2.0 * PI * hz / rate;
                // The lowest bands are as good as exact.
                let most = if hz <= 100.0 { 0.01 } else { most };
                for db in [-12.0, -3.0, 3.0, 12.0] {
                    for q in [0.3, 0.7, 2.0, 10.0] {
                        let e = error(bell(w, db, q), hz, rate, &|x| analog_bell(x, db, q));
                        assert!(e < most, "bell {hz} Hz {db} dB q {q} at {rate}: {e}");
                        if q <= 2.0 {
                            let shelf = high_shelf(w, db, q);
                            let e = error(shelf, hz, rate, &|x| analog_shelf(x, db, q));
                            assert!(e < most, "shelf {hz} Hz {db} dB q {q} at {rate}: {e}");
                        }
                    }
                }
                for q in [0.5, 0.707, 2.6] {
                    let e = error(high_pass(w, q), hz, rate, &|x| {
                        x.powi(4) / ((1.0 - x * x).powi(2) + (x / q).powi(2))
                    });
                    assert!(e < most, "high-pass {hz} Hz q {q} at {rate}: {e}");
                    let e = error(low_pass(w, q), hz, rate, &|x| {
                        1.0 / ((1.0 - x * x).powi(2) + (x / q).powi(2))
                    });
                    assert!(e < 1.6, "low-pass {hz} Hz q {q} at {rate}: {e}");
                }
            }
        }
    }

    #[test]
    fn filters_are_stable_wherever_they_are_set() {
        for rate in RATES {
            for hz in [10.0, 700.0, 9000.0, 20_000.0] {
                let w = 2.0 * PI * hz / rate;
                for q in [0.1, 0.7, 40.0] {
                    let mut all = vec![low_pass(w, q), high_pass(w, q), notch(w, q)];
                    for db in [-30.0, -0.001, 0.001, 30.0] {
                        all.extend([bell(w, db, q), high_shelf(w, db, q)]);
                        all.extend([low_shelf(w, db, q), tilt(w, db, q)]);
                    }
                    for c in all {
                        let fine = c.g > 0.0 && c.k > 0.0 && c.g.is_finite() && c.k.is_finite();
                        assert!(fine && c.m.iter().all(|m| m.is_finite()), "{hz} {q}: {c:?}");
                    }
                }
            }
        }
    }
}
