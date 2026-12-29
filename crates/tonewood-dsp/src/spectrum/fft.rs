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
        assert_eq!(data.len(), self.reversed.len());
        for (i, &j) in self.reversed.iter().enumerate() {
            if i < j as usize {
                data.swap(i, j as usize);
            }
        }
        for number in 0..self.passes() {
            self.pass(data, number);
        }
    }

    /// Where the input with this index goes before the first pass.
    #[inline]
    #[nonblocking]
    pub fn place(&self, index: usize) -> usize {
        self.reversed[index] as usize
    }

    /// How many passes there are.
    #[nonblocking]
    pub fn passes(&self) -> usize {
        self.reversed.len().trailing_zeros() as usize
    }

    /// One pass. All of them, one after the other, transform data whose inputs
    /// are at their [`Self::place`].
    #[nonblocking]
    fn pass(&self, data: &mut [Complex], number: usize) {
        for group in data.chunks_exact_mut(2 << number) {
            let (low, high) = group.split_at_mut(1 << number);
            self.combine(low, high, number, 0);
        }
    }

    /// A piece of a pass: one of `pieces`, a power of two, which may be done in
    /// any order, with other work in between.
    #[nonblocking]
    pub fn part_of_pass(&self, data: &mut [Complex], number: usize, piece: usize, pieces: usize) {
        let half = 1 << number;
        let width = self.twiddles.len() / pieces;
        if half <= width {
            self.pass(&mut data[2 * width * piece..][..2 * width], number);
        } else {
            let start = width * piece;
            let (group, first) = (start / half, start % half);
            let (low, high) = data[2 * half * group..][..2 * half].split_at_mut(half);
            let (low, high) = (&mut low[first..][..width], &mut high[first..][..width]);
            self.combine(low, high, number, first);
        }
    }

    #[inline]
    #[nonblocking]
    fn combine(&self, low: &mut [Complex], high: &mut [Complex], number: usize, first: usize) {
        let stride = self.twiddles.len() >> number;
        let twiddles = self.twiddles[first * stride..].iter().step_by(stride);
        for ((a, b), w) in low.iter_mut().zip(high).zip(twiddles) {
            let t = [b[0] * w[0] - b[1] * w[1], b[0] * w[1] + b[1] * w[0]];
            *b = [a[0] - t[0], a[1] - t[1]];
            *a = [a[0] + t[0], a[1] + t[1]];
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
