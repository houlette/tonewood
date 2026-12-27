//! Pre-allocated, sample-accurate integer delay lines used for Plugin Delay
//! Compensation (PDC) and for modelling fixed-latency (look-ahead) processors
//! (Spec Sections 2.1 and 3).

use rtsan_standalone::nonblocking;

/// Multi-channel integer-sample delay line.
///
/// All storage is allocated in [`DelayLine::new`]. A delay of `0` samples is a
/// zero-cost pass-through. Processing is real-time safe and `#[nonblocking]`.
pub struct DelayLine {
    data: Vec<f32>,
    num_channels: usize,
    delay_samples: usize,
    write_pos: usize,
}

impl DelayLine {
    /// Pre-allocates a delay of exactly `delay_samples` for `num_channels`.
    pub fn new(num_channels: usize, delay_samples: usize) -> Self {
        Self {
            data: vec![0.0_f32; num_channels * delay_samples],
            num_channels,
            delay_samples,
            write_pos: 0,
        }
    }

    /// Delay length in samples.
    #[inline]
    #[nonblocking]
    pub fn delay_samples(&self) -> usize {
        self.delay_samples
    }

    /// Number of channels this delay line was allocated for.
    #[inline]
    #[nonblocking]
    pub fn num_channels(&self) -> usize {
        self.num_channels
    }

    /// Zeroes the delay memory and rewinds the write head.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.data.fill(0.0);
        self.write_pos = 0;
    }

    /// Delays one sample on channel `ch` at block offset `frame`.
    ///
    /// Call [`DelayLine::commit_block`] exactly once per block after all
    /// channels/frames were processed.
    #[inline]
    #[nonblocking]
    pub fn process_sample(&mut self, ch: usize, frame: usize, input: f32) -> f32 {
        if self.delay_samples == 0 {
            return input;
        }
        self.tap(ch, frame, input)
    }

    #[inline]
    #[nonblocking]
    fn tap(&mut self, ch: usize, frame: usize, input: f32) -> f32 {
        let d = self.delay_samples;
        let idx = (self.write_pos + frame) % d;
        let slot = &mut self.data[ch * d + idx];
        let out = *slot;
        *slot = input;
        out
    }

    /// Advances the shared write head after all channels processed `frames`.
    #[inline]
    #[nonblocking]
    fn advance(&mut self, frames: usize) {
        if self.delay_samples > 0 {
            self.write_pos = (self.write_pos + frames) % self.delay_samples;
        }
    }

    /// Writes `src` delayed by `delay_samples` into `dst` for every channel.
    ///
    /// `src` and `dst` are per-channel closures over planar buffers so the
    /// caller can avoid any intermediate allocation.
    #[nonblocking]
    pub fn process_planar<'a, S, D>(&mut self, frames: usize, mut src: S, mut dst: D)
    where
        S: FnMut(usize) -> &'a [f32],
        D: FnMut(usize, usize, f32),
    {
        for ch in 0..self.num_channels {
            let input = src(ch);
            let n = frames.min(input.len());
            if self.delay_samples == 0 {
                for (frame, &x) in input[..n].iter().enumerate() {
                    dst(ch, frame, x);
                }
            } else {
                for (frame, &x) in input[..n].iter().enumerate() {
                    let y = self.tap(ch, frame, x);
                    dst(ch, frame, y);
                }
            }
        }
        self.advance(frames);
    }

    /// Delays a single channel slice in place (`buf` holds one block).
    ///
    /// For multi-channel use call this for every channel with the same
    /// `frames`, then call [`DelayLine::commit_block`] exactly once.
    #[inline]
    #[nonblocking]
    pub fn process_channel_in_place(&mut self, ch: usize, buf: &mut [f32]) {
        if self.delay_samples == 0 {
            return;
        }
        for (frame, x) in buf.iter_mut().enumerate() {
            *x = self.tap(ch, frame, *x);
        }
    }

    /// Commits a block processed with [`DelayLine::process_channel_in_place`].
    #[inline]
    #[nonblocking]
    pub fn commit_block(&mut self, frames: usize) {
        self.advance(frames);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_impulse_exactly_across_block_boundaries() {
        for delay in [0_usize, 1, 7, 64, 65, 1000] {
            let mut dl = DelayLine::new(2, delay);
            let total = 2048;
            let block = 37;
            let mut input = vec![0.0_f32; total];
            input[5] = 1.0;
            let mut out = vec![[0.0_f32; 2]; total];
            let mut pos = 0;
            while pos < total {
                let n = block.min(total - pos);
                let blk = &input[pos..pos + n];
                dl.process_planar(n, |_| blk, |ch, f, y| out[pos + f][ch] = y);
                pos += n;
            }
            for (i, s) in out.iter().enumerate() {
                let expected = if i == 5 + delay { 1.0 } else { 0.0 };
                assert_eq!(s[0], expected, "delay {delay} frame {i}");
                assert_eq!(s[1], expected, "delay {delay} frame {i}");
            }
        }
    }

    #[test]
    fn in_place_matches_planar() {
        let mut a = DelayLine::new(1, 13);
        let mut b = DelayLine::new(1, 13);
        let src: Vec<f32> = (0..200).map(|i| i as f32).collect();
        let mut planar = vec![0.0_f32; 200];
        let mut inplace = src.clone();
        for chunk in 0..(200 / 20) {
            let r = chunk * 20..chunk * 20 + 20;
            let s = &src[r.clone()];
            a.process_planar(20, |_| s, |_, f, y| planar[r.start + f] = y);
            b.process_channel_in_place(0, &mut inplace[r.clone()]);
            b.commit_block(20);
        }
        assert_eq!(planar, inplace);
    }
}
