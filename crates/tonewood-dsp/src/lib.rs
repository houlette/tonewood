//! Real-time-safe DSP primitives, 64-bit summing buses, Broadcast WAV (BWF)
//! I/O, deterministic signal generators, and automated null-cancellation
//! verification utilities for Tonewood.

pub mod buffer;
pub mod delay;
pub mod sample_rate;
pub mod signal;
pub mod smoothing;
pub mod verify;
pub mod wav;

pub use buffer::{MasterBusAccumulator64, PlanarAudioBuffer};
pub use delay::DelayLine;
pub use sample_rate::{InvalidSampleRateError, SampleRate};
pub use signal::{write_dirac_impulse, FolkChordSynthesizer, SineGenerator};
pub use smoothing::OnePoleSmoother;
pub use verify::{
    compute_null_report, compute_peak_dbfs, compute_rms_dbfs, NullReport, DEFAULT_NULL_GATE_DBFS,
};
pub use wav::{read_bwf_wav, write_bwf_wav, DecodedWav, WavBitDepth, WavError, WavSpec};
