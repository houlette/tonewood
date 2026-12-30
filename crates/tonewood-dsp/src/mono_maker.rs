//! The low-end mono-maker (Spec Section 8): takes the side signal out below a
//! frequency and leaves the middle as it was.
//!
//! The side goes through a second-order Butterworth high-pass, 12 dB per
//! octave, so "removed" is a slope: the side is 3 dB down at the frequency,
//! 12 dB an octave under it and 24 dB two octaves under.
//!
//! **The filter is minimum phase, not linear phase.** It adds no latency, but
//! the side's phase turns against the middle's: by 90 degrees at the
//! frequency, about 43 an octave above and about 8 at ten times it. Above the
//! frequency the two keep their levels, not quite their timing.
//!
//! A mono signal has no side, so it passes bit for bit, and so does anything
//! while it is off.

use rtsan_standalone::nonblocking;

use crate::compressor::{within, LowCut};
use crate::glide::Glide;
use crate::SampleRate;

/// Settings outside these are moved to the nearest one inside.
pub const MONO_HZ: [f64; 2] = [20.0, 500.0];

const GLIDE_SECS: f64 = 0.005;

/// What a [`MonoMaker`] is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonoMaking {
    pub on: bool,
    /// The side is taken out below this.
    pub hz: f64,
}

impl Default for MonoMaking {
    fn default() -> Self {
        Self {
            on: true,
            hz: 120.0,
        }
    }
}

impl MonoMaking {
    #[nonblocking]
    fn sane(self) -> Self {
        Self {
            hz: within(self.hz, MONO_HZ, 120.0),
            ..self
        }
    }
}

/// The mono-maker. It allocates nothing, and all of it may be called on the
/// audio thread. A sample that is not a number, or infinite, counts as silence.
#[derive(Debug, Clone)]
pub struct MonoMaker {
    rate: SampleRate,
    settings: MonoMaking,
    /// 0 is off and 1 is on.
    amount: Glide,
    /// Base-2 logarithm of the frequency.
    octave: Glide,
    high: LowCut,
}

impl MonoMaker {
    pub fn new(rate: SampleRate, settings: MonoMaking) -> Self {
        let sr = rate.as_f64();
        let settings = settings.sane();
        let octave = settings.hz.log2();
        Self {
            rate,
            settings,
            amount: Glide::new(f64::from(settings.on), GLIDE_SECS, sr),
            octave: Glide::new(octave, GLIDE_SECS, sr),
            high: LowCut::new(octave, sr),
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: MonoMaking) {
        self.settings = settings.sane();
        self.amount.target = f64::from(self.settings.on);
        self.octave.target = self.settings.hz.log2();
    }

    #[nonblocking]
    pub fn settings(&self) -> MonoMaking {
        self.settings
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
            self.amount.step();
            if self.octave.step() {
                self.high.tune(self.octave.value, self.rate.as_f64());
            }
            // The filter hears the side even while off, so that it is ready.
            let side = (f64::from(*l) - f64::from(*r)) * 0.5;
            let removed = (side - self.high.next(0, side)) * self.amount.value;
            if removed != 0.0 {
                *l = (f64::from(*l) - removed) as f32;
                *r = (f64::from(*r) + removed) as f32;
            }
        }
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.amount.settle();
        self.octave.settle();
        self.high = LowCut::new(self.octave.value, self.rate.as_f64());
    }
}
