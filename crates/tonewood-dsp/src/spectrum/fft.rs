//! A complex FFT of a fixed power-of-two size.

use std::f64::consts::TAU;

use rtsan_standalone::nonblocking;

/// `[re, im]`.
pub type Complex = [f64; 2];

pub struct Fft {
    /// `exp(-2 pi i k / size)` for the first half of the circle.
    twiddles: Box<[Complex]>,
    /// Where each input goes: its index with the bits reversed.
    reversed: Box<[u32]>,
}

impl Fft {
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 2);
        let bits = size.trailing_zeros();
        Self {
            twiddles: (0..size / 2)
                .map(|k| {
                    let (sin, cos) = (TAU * k as f64 / size as f64).sin_cos();
                    [cos, -sin]
                })
                .collect(),
            reversed: (0..size as u32)
                .map(|i| i.reverse_bits() >> (32 - bits))
                .collect(),
        }
    }

    /// Transforms `data`, as long as the size given to `new`, in place.
    #[nonblocking]
    pub fn forward(&self, data: &mut [Complex]) {
        let size = self.reversed.len();
        assert_eq!(data.len(), size);
        for (i, &j) in self.reversed.iter().enumerate() {
            if i < j as usize {
                data.swap(i, j as usize);
            }
        }
        let mut half = 1;
        while half < size {
            let stride = size / (2 * half);
            for group in data.chunks_exact_mut(2 * half) {
                let (low, high) = group.split_at_mut(half);
                let twiddles = self.twiddles.iter().step_by(stride);
                for ((a, b), w) in low.iter_mut().zip(high).zip(twiddles) {
                    let t = [b[0] * w[0] - b[1] * w[1], b[0] * w[1] + b[1] * w[0]];
                    *b = [a[0] - t[0], a[1] - t[1]];
                    *a = [a[0] + t[0], a[1] + t[1]];
                }
            }
            half *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_definition() {
        for size in [2, 8, 64, 256] {
            let input: Vec<Complex> = (0..size)
                .map(|i| [(i as f64 * 1.7).sin(), (i as f64 * i as f64 * 0.3).cos()])
                .collect();
            let mut fast = input.clone();
            Fft::new(size).forward(&mut fast);
            for (k, got) in fast.iter().enumerate() {
                let mut want = [0.0; 2];
                for (i, x) in input.iter().enumerate() {
                    let (s, c) = (-TAU * (k * i % size) as f64 / size as f64).sin_cos();
                    want[0] += x[0] * c - x[1] * s;
                    want[1] += x[0] * s + x[1] * c;
                }
                let error = (got[0] - want[0]).hypot(got[1] - want[1]);
                assert!(error < 1e-11, "size {size}, bin {k}: off by {error:e}");
            }
        }
    }
}
