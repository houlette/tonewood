//! The macOS side of a hardware session: CoreAudio HAL device IO and CoreMIDI
//! input, kept thin. All session logic is in `tonewood_kernel::session` and is
//! tested on every platform.
//!
//! Elsewhere every entry point returns [`Error::Unsupported`], and
//! [`HardwareSession`] and [`MidiHub`] cannot exist.

use std::fmt;
use std::sync::Arc;

use tonewood_dsp::SampleRate;
use tonewood_kernel::session::{PeakMeters, SessionError};
use tonewood_kernel::{IoAliases, MidiMerger, StreamVoice};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{devices, host_time_ns, midi_sources, HardwareSession, MidiHub};

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(target_os = "macos"))]
pub use unsupported::{devices, host_time_ns, midi_sources, HardwareSession, MidiHub};

#[derive(Debug)]
pub enum Error {
    /// Not macOS.
    Unsupported,
    NoSuchDevice(String),
    /// The device has no outputs.
    NoOutputs,
    /// The mic of a pair has no inputs, or its output has some of its own.
    NotAPair,
    UnsupportedRate(u32),
    /// A stream does not present 32-bit float samples.
    UnsupportedFormat,
    /// The device did not reach the requested state in time.
    Timeout(&'static str),
    /// A system call failed with this status.
    Os {
        call: &'static str,
        status: i32,
    },
    Session(SessionError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported => f.write_str("unsupported: audio and MIDI hardware needs macOS"),
            Error::NoSuchDevice(uid) => write!(f, "no audio device with UID {uid:?}"),
            Error::NoOutputs => f.write_str("the device has no outputs"),
            Error::NotAPair => f.write_str("these two can't be used as a microphone and an output"),
            Error::UnsupportedRate(hz) => write!(f, "sample rate {hz} Hz is not supported"),
            Error::UnsupportedFormat => f.write_str("the device does not present 32-bit float"),
            Error::Timeout(what) => write!(f, "timed out waiting for the {what}"),
            Error::Os { call, status } => {
                write!(
                    f,
                    "{call} failed with status {status} ({})",
                    four_cc(*status)
                )
            }
            Error::Session(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// CoreAudio statuses are often four printable characters.
fn four_cc(status: i32) -> String {
    let bytes = status.to_be_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        bytes.iter().map(|&b| b as char).collect()
    } else {
        "-".to_string()
    }
}

/// Latency a device reports for one direction, in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Latency {
    pub device: u32,
    pub safety_offset: u32,
    pub stream: u32,
}

impl Latency {
    pub fn total(&self) -> u32 {
        self.device
            .saturating_add(self.safety_offset)
            .saturating_add(self.stream)
    }
}

/// One audio device as CoreAudio describes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceInfo {
    pub uid: String,
    pub name: String,
    pub input_channels: u32,
    pub output_channels: u32,
    /// Those of 44.1, 48, 88.2 and 96 kHz the device offers.
    pub sample_rates: Vec<u32>,
    /// Smallest and largest buffer in frames.
    pub buffer_range: (u32, u32),
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub input_latency: Latency,
    pub output_latency: Latency,
}

impl DeviceInfo {
    /// The round trip the device itself reports at `buffer_frames`: both
    /// latencies and two buffers. The `latency` measurement is what counts.
    pub fn reported_round_trip(&self, buffer_frames: u32) -> u32 {
        self.input_latency
            .total()
            .saturating_add(self.output_latency.total())
            .saturating_add(buffer_frames.saturating_mul(2))
    }

    /// How much of that is the way in from the converters. The time a block of
    /// input is stamped with already allows for the safety offset.
    pub fn reported_way_in(&self) -> u32 {
        let Latency { device, stream, .. } = self.input_latency;
        device.saturating_add(stream)
    }
}

const PAIR: &str = "tonewood-pair:";

/// The UID to open `output` with that takes its inputs from another device,
/// `mic`: a headset is often two devices.
pub fn pair_uid(output: &str, mic: &str) -> String {
    format!("{PAIR}{output}\n{mic}")
}

/// The output and the mic of a [`pair_uid`].
pub fn pair_of(uid: &str) -> Option<(&str, &str)> {
    uid.strip_prefix(PAIR)?.split_once('\n')
}

/// What to open.
pub struct HardwareConfig {
    /// A device's, or a [`pair_uid`].
    pub uid: String,
    pub sample_rate: SampleRate,
    pub buffer_frames: u32,
    /// Device input channels a take records.
    pub capture_inputs: Vec<usize>,
    /// See [`tonewood_kernel::session::SessionConfig::retrospective_seconds`].
    pub retrospective_seconds: u32,
    /// Channel kinds and output roles.
    pub aliases: IoAliases,
    pub worker_threads: usize,
    pub voices: Vec<StreamVoice>,
    pub midi: Option<MidiMerger>,
    pub meters: Arc<PeakMeters>,
}

impl HardwareConfig {
    pub fn new(uid: impl Into<String>) -> Self {
        Self {
            uid: uid.into(),
            sample_rate: SampleRate::Hz48000,
            buffer_frames: 64,
            capture_inputs: Vec::new(),
            retrospective_seconds: 0,
            aliases: IoAliases::new(),
            worker_threads: 0,
            voices: Vec::new(),
            midi: None,
            meters: Arc::default(),
        }
    }
}

/// Whether a stream format is native-endian, 32-bit float linear PCM.
pub fn is_float32(format_id: u32, flags: u32, bits_per_channel: u32) -> bool {
    const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
    const IS_FLOAT: u32 = 1;
    const IS_BIG_ENDIAN: u32 = 1 << 1;
    format_id == LINEAR_PCM
        && flags & IS_FLOAT != 0
        && (flags & IS_BIG_ENDIAN != 0) == cfg!(target_endian = "big")
        && bits_per_channel == 32
}

/// The supported rates covered by a device's `(minimum, maximum)` ranges.
pub fn supported_rates(ranges: &[(f64, f64)]) -> Vec<u32> {
    SampleRate::ALL
        .into_iter()
        .filter(|rate| {
            let hz = rate.as_f64();
            ranges
                .iter()
                .any(|&(low, high)| hz >= low - 0.5 && hz <= high + 0.5)
        })
        .map(|rate| rate.as_hz())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_native_float32_is_accepted() {
        let lpcm = u32::from_be_bytes(*b"lpcm");
        assert!(is_float32(lpcm, 0b1001, 32));
        assert!(is_float32(lpcm, 0b10_1001, 32), "non-interleaved");
        assert!(!is_float32(lpcm, 0b1100, 32), "integer");
        assert!(!is_float32(lpcm, 0b1011, 32), "big endian");
        assert!(!is_float32(lpcm, 0b1001, 24));
        assert!(!is_float32(u32::from_be_bytes(*b"cac3"), 0b1001, 32));
    }

    #[test]
    fn a_pair_is_told_from_a_device() {
        let uid = pair_uid("Built-in: Headphones", "Built-in Mic");
        assert_eq!(
            pair_of(&uid),
            Some(("Built-in: Headphones", "Built-in Mic"))
        );
        assert_eq!(pair_of("Built-in: Headphones"), None);
    }

    #[test]
    fn rates_and_round_trip() {
        assert_eq!(
            supported_rates(&[(44_100.0, 44_100.0), (48_000.0, 48_000.0)]),
            [44_100, 48_000]
        );
        assert_eq!(
            supported_rates(&[(8_000.0, 192_000.0)]),
            [44_100, 48_000, 88_200, 96_000]
        );
        let latency = Latency {
            device: 10,
            safety_offset: 20,
            stream: 3,
        };
        let info = DeviceInfo {
            input_latency: latency,
            output_latency: latency,
            ..DeviceInfo::default()
        };
        assert_eq!(info.reported_round_trip(64), 194);
    }
}
