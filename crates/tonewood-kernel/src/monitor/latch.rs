//! The Monitor Feedback Safety Latch gain (Spec Sections 2.3 and 3).
//!
//! One gain shared by every output that is not explicitly headphones, applied
//! sample by sample as the last thing done to those outputs. Because it
//! advances per sample, its timing does not depend on the block size.

use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;

/// Engage fade. Held below the 5 ms requirement so rounding can't exceed it.
const ENGAGE_SECS: f64 = 0.004;
/// Silence kept after the engage condition clears.
const HOLD_SECS: f64 = 0.25;
/// Fade back in after the hold.
const RELEASE_SECS: f64 = 0.02;

/// Latch envelope. Starts fully muted, as if just released from being engaged,
/// so the first opening also waits out the hold.
#[derive(Debug, Clone, Copy)]
pub(super) struct Latch {
    gain: f64,
    down_step: f64,
    up_step: f64,
    hold_len: u32,
    hold_left: u32,
}

impl Latch {
    pub(super) fn new(sample_rate: SampleRate) -> Self {
        let sr = sample_rate.as_f64();
        let hold_len = (HOLD_SECS * sr).round() as u32;
        Self {
            gain: 0.0,
            down_step: 1.0 / (ENGAGE_SECS * sr).floor(),
            up_step: 1.0 / (RELEASE_SECS * sr).round(),
            hold_len,
            hold_left: hold_len,
        }
    }

    /// Advances one sample and returns the gain for it. Exactly `0.0` while
    /// muted.
    #[inline]
    #[nonblocking]
    pub(super) fn next_gain(&mut self, engaged: bool) -> f32 {
        let muting = if engaged {
            self.hold_left = self.hold_len;
            true
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
            true
        } else {
            false
        };
        if muting {
            self.gain -= self.down_step;
            // Snap, so rounding never leaves a residue above zero.
            if self.gain < self.down_step * 0.5 {
                self.gain = 0.0;
            }
        } else {
            self.gain += self.up_step;
            if self.gain > 1.0 - self.up_step * 0.5 {
                self.gain = 1.0;
            }
        }
        self.gain as f32
    }

    pub(super) fn fully_muted(&self) -> bool {
        self.gain == 0.0
    }

    pub(super) fn holding(&self) -> bool {
        self.hold_left > 0
    }

    pub(super) fn fading_in(&self) -> bool {
        self.gain < 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engage_hold_and_release_timing_at_all_rates() {
        for rate in SampleRate::ALL {
            let sr = rate.as_f64();
            let mut latch = Latch::new(rate);
            assert!(latch.fully_muted());
            // Start-up counts as engaged: released at once, it still holds.
            let mut n = 0;
            while latch.next_gain(false) == 0.0 {
                n += 1;
            }
            assert_eq!(n, (0.25 * sr).round() as usize, "{rate:?} hold");
            // The sample that ended the loop above was already one step up.
            let mut rise = 2;
            while latch.next_gain(false) < 1.0 {
                rise += 1;
            }
            assert_eq!(rise, (0.02 * sr).round() as usize, "{rate:?} fade in");

            let mut fall = 1;
            while latch.next_gain(true) != 0.0 {
                fall += 1;
            }
            assert!(fall as f64 <= 0.005 * sr, "{rate:?} engage {fall}");
        }
    }
}
