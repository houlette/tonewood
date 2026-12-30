//! The stereo imager (Spec Section 8): narrows or widens by turning the side
//! signal down or up.
//!
//! Width 0 is mono, 1 leaves the audio bit for bit, 2 doubles the side. What
//! it adds to the left it takes from the right, so the mono sum, L + R, is the
//! same at every width, to the rounding of the samples. No filter and no
//! latency. Widening raises peaks: put it before the limiter.

use rtsan_standalone::nonblocking;

use crate::compressor::within;
use crate::glide::Glide;
use crate::SampleRate;

/// Widths outside these are moved to the nearest one inside.
pub const IMAGER_WIDTH: [f64; 2] = [0.0, 2.0];

const GLIDE_SECS: f64 = 0.003;

/// The imager. It allocates nothing, and all of it may be called on the audio
/// thread. A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct StereoImager {
    width: Glide,
}

impl StereoImager {
    /// A width that is not a number counts as 1.
    pub fn new(rate: SampleRate, width: f64) -> Self {
        Self {
            width: Glide::new(within(width, IMAGER_WIDTH, 1.0), GLIDE_SECS, rate.as_f64()),
        }
    }

    /// Changes the width from the next frame on.
    #[nonblocking]
    pub fn set_width(&mut self, width: f64) {
        self.width.target = within(width, IMAGER_WIDTH, 1.0);
    }

    #[nonblocking]
    pub fn width(&self) -> f64 {
        self.width.target
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            for x in [&mut *l, &mut *r] {
                if !x.is_finite() {
                    *x = 0.0;
                }
            }
            self.width.step();
            let side = (f64::from(*l) - f64::from(*r)) * 0.5;
            let more = (self.width.value - 1.0) * side;
            if more != 0.0 {
                *l = (f64::from(*l) + more) as f32;
                *r = (f64::from(*r) - more) as f32;
            }
        }
    }

    /// Settles at the current width.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.width.settle();
    }
}
