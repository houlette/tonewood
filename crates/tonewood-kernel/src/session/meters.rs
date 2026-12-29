//! Peak meters of the device channels: the audio thread raises them, one
//! reader takes them. Each holds the highest sample since it was last taken.

use std::sync::atomic::{AtomicU32, Ordering};

use rtsan_standalone::nonblocking;

use crate::monitor::MAX_MONITOR_CHANNELS;

/// Bits of a non-negative `f32` order like the numbers, so `fetch_max` works on
/// them.
#[derive(Debug)]
pub struct PeakMeters {
    inputs: [AtomicU32; MAX_MONITOR_CHANNELS],
    outputs: [AtomicU32; MAX_MONITOR_CHANNELS],
}

impl Default for PeakMeters {
    fn default() -> Self {
        Self {
            inputs: std::array::from_fn(|_| AtomicU32::new(0)),
            outputs: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }
}

#[inline]
#[nonblocking]
fn raise(meter: &AtomicU32, samples: &[f32]) {
    // `max` skips NaN.
    let peak = samples.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
    meter.fetch_max(peak.to_bits(), Ordering::Relaxed);
}

impl PeakMeters {
    #[nonblocking]
    pub(super) fn inputs(&self, channels: &[&[f32]], frames: usize) {
        for (meter, channel) in self.inputs.iter().zip(channels) {
            raise(meter, channel.get(..frames).unwrap_or(channel));
        }
    }

    #[nonblocking]
    pub(super) fn outputs(&self, channels: &[&mut [f32]], frames: usize) {
        for (meter, channel) in self.outputs.iter().zip(channels) {
            raise(meter, channel.get(..frames).unwrap_or(channel));
        }
    }

    /// Peak of input `channel` since the last call, and starts over.
    pub fn take_input(&self, channel: usize) -> f32 {
        take(self.inputs.get(channel))
    }

    /// Peak of output `channel` since the last call, and starts over.
    pub fn take_output(&self, channel: usize) -> f32 {
        take(self.outputs.get(channel))
    }
}

fn take(meter: Option<&AtomicU32>) -> f32 {
    meter.map_or(0.0, |m| f32::from_bits(m.swap(0, Ordering::Relaxed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_hold_until_taken_and_skip_nan() {
        let meters = PeakMeters::default();
        meters.inputs(&[&[0.1, -0.7, f32::NAN, 0.3], &[]], 4);
        meters.inputs(&[&[0.2]], 4);
        assert_eq!(meters.take_input(0), 0.7);
        assert_eq!((meters.take_input(0), meters.take_input(1)), (0.0, 0.0));
        let mut out = [0.4_f32, -0.9, 2.0];
        meters.outputs(&[&mut out], 2);
        assert_eq!(
            meters.take_output(0),
            0.9,
            "frames past the block don't count"
        );
        assert_eq!(meters.take_output(MAX_MONITOR_CHANNELS), 0.0);
    }
}
