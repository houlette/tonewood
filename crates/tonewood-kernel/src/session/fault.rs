//! Why a hardware session stopped, and the rules deciding that it must.
//!
//! A fault is final: the audio callback outputs silence from then on and the
//! only way forward is to build a new session, which reads the device's channel
//! counts and roles again.

use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use rtsan_standalone::nonblocking;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    DeviceRemoved,
    SampleRateChanged,
    BufferSizeChanged,
    StreamConfigChanged,
    FormatChanged,
    /// The device reported a processor overload after the warm-up.
    Overload,
    /// The computer slept.
    Slept,
    /// The operating system stopped IO.
    IoStopped,
    /// No audio callback arrived for too long.
    Stalled,
    CallbackPanicked,
}

const FAULTS: [Fault; 10] = [
    Fault::DeviceRemoved,
    Fault::SampleRateChanged,
    Fault::BufferSizeChanged,
    Fault::StreamConfigChanged,
    Fault::FormatChanged,
    Fault::Overload,
    Fault::Slept,
    Fault::IoStopped,
    Fault::Stalled,
    Fault::CallbackPanicked,
];

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Fault::DeviceRemoved => "the audio device was removed",
            Fault::SampleRateChanged => "the sample rate changed",
            Fault::BufferSizeChanged => "the buffer size changed",
            Fault::StreamConfigChanged => "the channel layout changed",
            Fault::FormatChanged => "the sample format changed",
            Fault::Overload => "the device reported an overload (dropout)",
            Fault::Slept => "the computer went to sleep",
            Fault::IoStopped => "the system stopped audio IO",
            Fault::Stalled => "the device stopped calling back",
            Fault::CallbackPanicked => "internal error in the audio callback",
        })
    }
}

/// The first fault of a session, set from any thread including the audio
/// thread.
#[derive(Debug, Default)]
pub struct FaultCell {
    code: AtomicU32,
    overloads: AtomicU32,
    frames_run: AtomicU64,
    callbacks: AtomicU64,
    /// Frames of start-up during which overloads are only counted.
    warmup_frames: u64,
}

impl FaultCell {
    /// Overloads in the first `warmup_frames` are counted but don't stop the
    /// session: devices commonly report one while starting.
    pub fn new(warmup_frames: u64) -> Self {
        Self {
            warmup_frames,
            ..Self::default()
        }
    }

    #[nonblocking]
    pub fn raise(&self, fault: Fault) {
        // Codes are positions in `FAULTS`, plus one.
        let code = fault as u32 + 1;
        let _ = self
            .code
            .compare_exchange(0, code, Ordering::AcqRel, Ordering::Relaxed);
    }

    #[nonblocking]
    pub fn get(&self) -> Option<Fault> {
        let code = self.code.load(Ordering::Acquire) as usize;
        FAULTS.get(code.wrapping_sub(1)).copied()
    }

    #[nonblocking]
    pub fn overload(&self) {
        self.overloads.fetch_add(1, Ordering::Relaxed);
        if self.frames_run.load(Ordering::Relaxed) >= self.warmup_frames {
            self.raise(Fault::Overload);
        }
    }

    pub fn overloads(&self) -> u32 {
        self.overloads.load(Ordering::Relaxed)
    }

    /// Records one callback of `frames`.
    #[nonblocking]
    pub(super) fn ran(&self, frames: usize) {
        self.frames_run.fetch_add(frames as u64, Ordering::Relaxed);
        self.callbacks.fetch_add(1, Ordering::Release);
    }

    /// Callbacks so far.
    pub fn callbacks(&self) -> u64 {
        self.callbacks.load(Ordering::Acquire)
    }
}

/// What a session was built for, and what the device says now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceState {
    pub sample_rate_hz: u32,
    pub buffer_frames: u32,
    pub input_channels: u32,
    pub output_channels: u32,
    /// Every stream still presents 32-bit float.
    pub float32: bool,
}

/// The fault `observed` calls for; `None` for the observed state means the
/// device is gone. Change notifications that leave everything as it was are not
/// faults.
pub fn device_change(expected: &DeviceState, observed: Option<&DeviceState>) -> Option<Fault> {
    let Some(now) = observed else {
        return Some(Fault::DeviceRemoved);
    };
    if now.sample_rate_hz != expected.sample_rate_hz {
        Some(Fault::SampleRateChanged)
    } else if now.input_channels != expected.input_channels
        || now.output_channels != expected.output_channels
    {
        Some(Fault::StreamConfigChanged)
    } else if !now.float32 {
        Some(Fault::FormatChanged)
    } else if now.buffer_frames != expected.buffer_frames {
        Some(Fault::BufferSizeChanged)
    } else {
        None
    }
}

/// Sleep shows as a jump between the clock that runs during sleep and the one
/// that doesn't. This is the jump that counts.
const SLEEP_JUMP_NS: u64 = 100_000_000;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SleepDetector {
    last_offset_ns: Option<u64>,
}

impl SleepDetector {
    /// `offset_ns` is (time including sleep) minus (time excluding it).
    #[nonblocking]
    pub(super) fn slept(&mut self, offset_ns: u64) -> bool {
        let slept = self
            .last_offset_ns
            .is_some_and(|last| offset_ns.saturating_sub(last) > SLEEP_JUMP_NS);
        self.last_offset_ns = Some(offset_ns);
        slept
    }
}

/// Detects a device that has stopped calling back without saying so. Polled
/// from the control thread.
#[derive(Debug, Clone, Copy)]
pub struct Watchdog {
    limit_ms: u64,
    last_count: u64,
    last_progress_ms: u64,
}

impl Watchdog {
    pub fn new(limit_ms: u64, now_ms: u64) -> Self {
        Self {
            limit_ms,
            last_count: 0,
            last_progress_ms: now_ms,
        }
    }

    /// Whether `callbacks` has not advanced for longer than the limit.
    pub fn stalled(&mut self, callbacks: u64, now_ms: u64) -> bool {
        if callbacks != self.last_count {
            self.last_count = callbacks;
            self.last_progress_ms = now_ms;
        }
        now_ms.saturating_sub(self.last_progress_ms) > self.limit_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_the_first_fault_wins() {
        for fault in FAULTS {
            let cell = FaultCell::new(0);
            assert_eq!(cell.get(), None);
            cell.raise(fault);
            cell.raise(Fault::Stalled);
            assert_eq!(cell.get(), Some(fault));
        }
    }

    #[test]
    fn overloads_stop_only_after_the_warm_up() {
        let cell = FaultCell::new(100);
        cell.overload();
        cell.ran(64);
        cell.overload();
        assert_eq!(cell.get(), None);
        cell.ran(64);
        cell.overload();
        assert_eq!(cell.get(), Some(Fault::Overload));
        assert_eq!(cell.overloads(), 3);
    }

    #[test]
    fn device_changes() {
        let expected = DeviceState {
            sample_rate_hz: 48_000,
            buffer_frames: 64,
            input_channels: 10,
            output_channels: 14,
            float32: true,
        };
        let check = |edit: fn(&mut DeviceState)| {
            let mut now = expected;
            edit(&mut now);
            device_change(&expected, Some(&now))
        };
        assert_eq!(check(|_| {}), None);
        assert_eq!(
            check(|d| d.sample_rate_hz = 44_100),
            Some(Fault::SampleRateChanged)
        );
        assert_eq!(
            check(|d| d.buffer_frames = 128),
            Some(Fault::BufferSizeChanged)
        );
        assert_eq!(
            check(|d| d.input_channels = 8),
            Some(Fault::StreamConfigChanged)
        );
        assert_eq!(
            check(|d| d.output_channels = 0),
            Some(Fault::StreamConfigChanged)
        );
        assert_eq!(check(|d| d.float32 = false), Some(Fault::FormatChanged));
        assert_eq!(device_change(&expected, None), Some(Fault::DeviceRemoved));
    }

    #[test]
    fn sleep_and_stall_detection() {
        let mut sleep = SleepDetector::default();
        // A large offset from earlier sleeps is the baseline, not a fault.
        assert!(!sleep.slept(7_000_000_000));
        assert!(!sleep.slept(7_000_004_000));
        assert!(!sleep.slept(7_000_001_000));
        assert!(sleep.slept(9_000_000_000));
        assert!(!sleep.slept(9_000_000_000));

        let mut dog = Watchdog::new(1_000, 0);
        assert!(!dog.stalled(0, 900));
        assert!(!dog.stalled(5, 1_500));
        assert!(!dog.stalled(5, 2_500));
        assert!(dog.stalled(5, 2_501));
    }
}
