//! The master bus (Spec Section 8), in this order:
//!
//! 1. channel EQ, mid/side per band;
//! 2. mono-maker;
//! 3. multiband dynamics;
//! 4. Bus Glue compressor;
//! 5. stereo imager, after the dynamics so that they do not chase the width,
//!    and after the mono-maker, whose lows stay mono at any width;
//! 6. true-peak limiter, last, so that nothing can lift a peak over it.
//!
//! The ceiling is the limiter's: music stays under it, but material with much
//! energy close to half the sample rate, such as loud white noise, can read a
//! few tenths of a dB over on the meter. `daw-cli master` measures its result
//! and trims what is left over, which needs the whole file.
//!
//! Only the limiter is late. With everything off and no limiter, the audio
//! passes bit for bit.

use rtsan_standalone::nonblocking;

use crate::{
    Character, Compression, Compressor, MonoMaker, MonoMaking, Multiband, MultibandSettings,
    ParametricEq, SampleRate, StereoImager, TruePeakLimiter,
};

/// What a [`MasterChain`] is set to, apart from the EQ's bands, which are set
/// through [`MasterChain::eq_mut`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MasterSettings {
    pub mono: MonoMaking,
    pub multiband: MultibandSettings,
    pub glue: Compression,
    /// Stereo width; 1 is unchanged.
    pub width: f64,
}

impl Default for MasterSettings {
    /// Everything off.
    fn default() -> Self {
        Self {
            mono: MonoMaking {
                on: false,
                ..MonoMaking::default()
            },
            multiband: MultibandSettings {
                on: false,
                ..MultibandSettings::default()
            },
            glue: Compression {
                on: false,
                ..Character::BusGlue.starting_point()
            },
            width: 1.0,
        }
    }
}

/// The master chain. All memory is allocated by [`Self::new`], and everything
/// else may be called on the audio thread. The result does not depend on the
/// block size.
///
/// The output is [`Self::latency_frames`] late.
pub struct MasterChain {
    eq: ParametricEq,
    mono: MonoMaker,
    multiband: Multiband,
    glue: Compressor,
    imager: StereoImager,
    limiter: Option<TruePeakLimiter>,
}

impl MasterChain {
    /// The number of multiband `bands` (3 or 4) and the limiter, with its
    /// ceiling in dBTP, stay as made: the limiter's presence sets the latency.
    pub fn new(
        rate: SampleRate,
        settings: MasterSettings,
        bands: usize,
        ceiling_dbtp: Option<f64>,
    ) -> Self {
        Self {
            eq: ParametricEq::new(rate),
            mono: MonoMaker::new(rate, settings.mono),
            multiband: Multiband::new(rate, bands, settings.multiband),
            glue: Compressor::new(rate, settings.glue),
            imager: StereoImager::new(rate, settings.width),
            limiter: ceiling_dbtp.map(|db| TruePeakLimiter::new(rate, db)),
        }
    }

    /// Changes the settings from the next frame on.
    #[nonblocking]
    pub fn set(&mut self, settings: MasterSettings) {
        self.mono.set(settings.mono);
        self.multiband.set(settings.multiband);
        self.glue.set(settings.glue);
        self.imager.set_width(settings.width);
    }

    /// The EQ, to set its bands. They are stereo, mid or side each.
    #[nonblocking]
    pub fn eq_mut(&mut self) -> &mut ParametricEq {
        &mut self.eq
    }

    /// Frames from a sample going in to it coming out.
    #[nonblocking]
    pub fn latency_frames(&self) -> usize {
        match &self.limiter {
            Some(limiter) => limiter.latency_frames(),
            None => 0,
        }
    }

    /// Processes the next frames in place: as many as the shorter side has.
    #[nonblocking]
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = left.len().min(right.len());
        let (left, right) = (&mut left[..len], &mut right[..len]);
        for x in left.iter_mut().chain(right.iter_mut()) {
            if !x.is_finite() {
                *x = 0.0;
            }
        }
        self.eq.process(left, right);
        self.mono.process(left, right);
        self.multiband.process(left, right);
        self.glue.process(left, right);
        self.imager.process(left, right);
        if let Some(limiter) = &mut self.limiter {
            limiter.process(left, right);
        }
    }

    /// The most each stage turned the sound down since this was last asked:
    /// the multiband's bands, the glue, and the limiter, in dB, 0 or below.
    #[nonblocking]
    pub fn take_reductions_db(&mut self) -> ([f64; 4], f64, f64) {
        let bands = [0, 1, 2, 3].map(|band| self.multiband.take_reduction_db(band));
        let limited = match &mut self.limiter {
            Some(limiter) => limiter.take_reduction_db(),
            None => 0.0,
        };
        (bands, self.glue.take_reduction_db(), limited)
    }

    /// Forgets all audio and settles at the current settings.
    #[nonblocking]
    pub fn reset(&mut self) {
        self.eq.reset();
        self.mono.reset();
        self.multiband.reset();
        self.glue.reset();
        self.imager.reset();
        if let Some(limiter) = &mut self.limiter {
            limiter.reset();
        }
    }
}
