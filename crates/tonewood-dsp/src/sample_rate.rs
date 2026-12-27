//! Supported Tonewood studio sample rates (44.1, 48, 88.2, and 96 kHz).

use std::fmt;

/// Error returned when an unsupported sample rate is supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSampleRateError(pub u32);

impl fmt::Display for InvalidSampleRateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unsupported sample rate {} Hz (supported: 44100, 48000, 88200, 96000)",
            self.0
        )
    }
}

impl std::error::Error for InvalidSampleRateError {}

/// Nominal audio sample rate supported by the Tonewood engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum SampleRate {
    Hz44100 = 44_100,
    #[default]
    Hz48000 = 48_000,
    Hz88200 = 88_200,
    Hz96000 = 96_000,
}

impl SampleRate {
    /// All supported Tonewood sample rates in ascending order.
    pub const ALL: [SampleRate; 4] = [
        SampleRate::Hz44100,
        SampleRate::Hz48000,
        SampleRate::Hz88200,
        SampleRate::Hz96000,
    ];

    /// Parses an integer sample rate in Hz.
    pub const fn try_from_hz(hz: u32) -> Result<Self, InvalidSampleRateError> {
        match hz {
            44_100 => Ok(Self::Hz44100),
            48_000 => Ok(Self::Hz48000),
            88_200 => Ok(Self::Hz88200),
            96_000 => Ok(Self::Hz96000),
            other => Err(InvalidSampleRateError(other)),
        }
    }

    #[inline]
    pub const fn as_hz(self) -> u32 {
        self as u32
    }

    #[inline]
    pub const fn as_f32(self) -> f32 {
        self.as_hz() as f32
    }

    #[inline]
    pub const fn as_f64(self) -> f64 {
        self.as_hz() as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_rate_round_trip() {
        for rate in SampleRate::ALL {
            assert_eq!(SampleRate::try_from_hz(rate.as_hz()), Ok(rate));
        }
        assert!(SampleRate::try_from_hz(32_000).is_err());
        assert_eq!(SampleRate::default(), SampleRate::Hz48000);
    }
}
