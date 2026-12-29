//! Pre-allocated planar 32-bit float buffers and 64-bit double-precision
//! group/master bus accumulators (Spec Section 3).

use rtsan_standalone::nonblocking;

/// Contiguous, pre-allocated planar 32-bit float audio buffer.
///
/// Heap allocation happens exclusively in [`PlanarAudioBuffer::new`]; all
/// per-block accessors are real-time safe and marked `#[nonblocking]`.
pub struct PlanarAudioBuffer {
    data: Vec<f32>,
    num_channels: usize,
    max_frames: usize,
}

impl PlanarAudioBuffer {
    /// Pre-allocates storage for `num_channels` planar buffers of `max_frames`.
    pub fn new(num_channels: usize, max_frames: usize) -> Self {
        Self {
            data: vec![0.0_f32; num_channels * max_frames],
            num_channels,
            max_frames,
        }
    }

    #[inline]
    #[nonblocking]
    pub fn num_channels(&self) -> usize {
        self.num_channels
    }

    #[inline]
    #[nonblocking]
    pub fn max_frames(&self) -> usize {
        self.max_frames
    }

    /// Returns an immutable slice for `ch` truncated to `frames`.
    #[inline]
    #[nonblocking]
    pub fn channel(&self, ch: usize, frames: usize) -> &[f32] {
        debug_assert!(ch < self.num_channels);
        let n = frames.min(self.max_frames);
        let start = ch * self.max_frames;
        &self.data[start..start + n]
    }

    /// Returns a mutable slice for `ch` truncated to `frames`.
    #[inline]
    #[nonblocking]
    pub fn channel_mut(&mut self, ch: usize, frames: usize) -> &mut [f32] {
        debug_assert!(ch < self.num_channels);
        let n = frames.min(self.max_frames);
        let start = ch * self.max_frames;
        &mut self.data[start..start + n]
    }

    /// The first two channels at once. There must be at least two.
    #[inline]
    #[nonblocking]
    pub fn stereo_mut(&mut self, frames: usize) -> [&mut [f32]; 2] {
        debug_assert!(self.num_channels >= 2);
        let n = frames.min(self.max_frames);
        let (left, right) = self.data.split_at_mut(self.max_frames);
        [&mut left[..n], &mut right[..n]]
    }

    /// Zeroes the first `frames` samples across all channels.
    #[inline]
    #[nonblocking]
    pub fn clear(&mut self, frames: usize) {
        let n = frames.min(self.max_frames);
        for ch in 0..self.num_channels {
            let start = ch * self.max_frames;
            self.data[start..start + n].fill(0.0);
        }
    }

    /// Copies planar input slices into this buffer, zero-filling any missing
    /// channel or trailing samples up to `frames`.
    #[nonblocking]
    pub fn copy_from_slices(&mut self, inputs: &[&[f32]], frames: usize) {
        let n = frames.min(self.max_frames);
        for ch in 0..self.num_channels {
            let start = ch * self.max_frames;
            let dst = &mut self.data[start..start + n];
            if let Some(src) = inputs.get(ch) {
                let copy_len = src.len().min(n);
                dst[..copy_len].copy_from_slice(&src[..copy_len]);
                if copy_len < n {
                    dst[copy_len..].fill(0.0);
                }
            } else {
                dst.fill(0.0);
            }
        }
    }
}

/// Pre-allocated 64-bit double-precision summing bus accumulator.
///
/// Tonewood runs per-track processing at 32-bit float and performs group and
/// master bus summing at 64-bit double precision (Spec Section 3).
pub struct MasterBusAccumulator64 {
    data: Vec<f64>,
    num_channels: usize,
    max_frames: usize,
}

impl MasterBusAccumulator64 {
    /// Pre-allocates storage for `num_channels` planar `f64` summing lanes.
    pub fn new(num_channels: usize, max_frames: usize) -> Self {
        Self {
            data: vec![0.0_f64; num_channels * max_frames],
            num_channels,
            max_frames,
        }
    }

    #[inline]
    #[nonblocking]
    pub fn num_channels(&self) -> usize {
        self.num_channels
    }

    #[inline]
    #[nonblocking]
    pub fn max_frames(&self) -> usize {
        self.max_frames
    }

    /// Zeroes the first `frames` samples across all summing channels.
    #[inline]
    #[nonblocking]
    pub fn clear(&mut self, frames: usize) {
        let n = frames.min(self.max_frames);
        for ch in 0..self.num_channels {
            let start = ch * self.max_frames;
            self.data[start..start + n].fill(0.0);
        }
    }

    /// Accumulates `src_f32 * gain_f64` into channel `ch` in double precision.
    #[inline]
    #[nonblocking]
    pub fn accumulate_scaled(&mut self, ch: usize, src_f32: &[f32], gain_f64: f64) {
        debug_assert!(ch < self.num_channels);
        let n = src_f32.len().min(self.max_frames);
        let start = ch * self.max_frames;
        let dst = &mut self.data[start..start + n];
        for (acc, &s) in dst.iter_mut().zip(src_f32[..n].iter()) {
            *acc += (s as f64) * gain_f64;
        }
    }

    /// Accumulates a phase-aligned dry/wet parallel blend scaled by
    /// `master_gain_f64` into channel `ch` in double precision.
    #[inline]
    #[nonblocking]
    pub fn accumulate_parallel_blend(
        &mut self,
        ch: usize,
        dry_f32: &[f32],
        wet_f32: &[f32],
        wet_blend_f64: f64,
        master_gain_f64: f64,
    ) {
        debug_assert!(ch < self.num_channels);
        let n = dry_f32.len().min(wet_f32.len()).min(self.max_frames);
        let dry_blend = 1.0_f64 - wet_blend_f64;
        let start = ch * self.max_frames;
        let dst = &mut self.data[start..start + n];
        for i in 0..n {
            let mixed = dry_blend * (dry_f32[i] as f64) + wet_blend_f64 * (wet_f32[i] as f64);
            dst[i] += mixed * master_gain_f64;
        }
    }

    /// Accumulates a single sample index with per-sample smoothed parallel
    /// blend and master gain in double precision.
    #[inline]
    #[nonblocking]
    pub fn accumulate_parallel_blend_sample(
        &mut self,
        ch: usize,
        frame: usize,
        dry_sample: f32,
        wet_sample: f32,
        wet_blend_f64: f64,
        master_gain_f64: f64,
    ) {
        debug_assert!(ch < self.num_channels);
        debug_assert!(frame < self.max_frames);
        let dry_blend = 1.0_f64 - wet_blend_f64;
        let mixed = dry_blend * (dry_sample as f64) + wet_blend_f64 * (wet_sample as f64);
        self.data[ch * self.max_frames + frame] += mixed * master_gain_f64;
    }

    /// Returns the double-precision summing lane for `ch` truncated to `frames`.
    #[inline]
    #[nonblocking]
    pub fn channel_f64(&self, ch: usize, frames: usize) -> &[f64] {
        debug_assert!(ch < self.num_channels);
        let n = frames.min(self.max_frames);
        let start = ch * self.max_frames;
        &self.data[start..start + n]
    }

    /// Returns the mutable double-precision summing lane for `ch`.
    #[inline]
    #[nonblocking]
    pub fn channel_f64_mut(&mut self, ch: usize, frames: usize) -> &mut [f64] {
        debug_assert!(ch < self.num_channels);
        let n = frames.min(self.max_frames);
        let start = ch * self.max_frames;
        &mut self.data[start..start + n]
    }

    /// Reads an accumulated sample in double precision.
    #[inline]
    #[nonblocking]
    pub fn sample_f64(&self, ch: usize, frame: usize) -> f64 {
        self.data[ch * self.max_frames + frame]
    }

    /// Downcasts channel `ch` from 64-bit summing precision into `dst_f32`.
    #[inline]
    #[nonblocking]
    pub fn write_to_f32(&self, ch: usize, dst_f32: &mut [f32]) {
        debug_assert!(ch < self.num_channels);
        let n = dst_f32.len().min(self.max_frames);
        let start = ch * self.max_frames;
        let src = &self.data[start..start + n];
        for (out, &acc) in dst_f32.iter_mut().zip(src.iter()) {
            *out = acc as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{compute_null_report, DEFAULT_NULL_GATE_DBFS};

    #[test]
    fn accumulator_unity_and_parallel_blend_null_below_gate() {
        let frames = 256;
        let mut dry = PlanarAudioBuffer::new(2, frames);
        let mut wet = PlanarAudioBuffer::new(2, frames);
        for ch in 0..2 {
            let d = dry.channel_mut(ch, frames);
            let w = wet.channel_mut(ch, frames);
            for i in 0..frames {
                let s = ((i as f64) * 0.17 + ch as f64 * 0.9).sin() as f32 * 0.65;
                d[i] = s;
                w[i] = s;
            }
        }

        let mut bus = MasterBusAccumulator64::new(2, frames);
        let mut out = vec![0.0_f32; frames];

        for blend in [0.0_f64, 0.25, 0.5, 0.68, 1.0] {
            bus.clear(frames);
            bus.accumulate_parallel_blend(
                0,
                dry.channel(0, frames),
                wet.channel(0, frames),
                blend,
                1.0,
            );
            bus.write_to_f32(0, &mut out);
            let report = compute_null_report(dry.channel(0, frames), &out);
            assert!(
                report.passes_gate(DEFAULT_NULL_GATE_DBFS),
                "blend={blend} residual {} dBFS exceeded gate",
                report.peak_residual_dbfs
            );
        }
    }
}
