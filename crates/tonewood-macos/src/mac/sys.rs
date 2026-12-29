//! libSystem functions not covered by the framework bindings.

use std::ffi::c_void;
use std::sync::OnceLock;

use rtsan_standalone::nonblocking;
use tonewood_kernel::HostClock;

#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

extern "C" {
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
    /// Reads the commpage and counter; no kernel trap on Apple Silicon.
    pub fn mach_absolute_time() -> u64;
    /// Like `mach_absolute_time`, but also advances during sleep.
    pub fn mach_continuous_time() -> u64;
    pub fn os_release(object: *mut c_void);
}

pub fn host_clock() -> HostClock {
    static CLOCK: OnceLock<HostClock> = OnceLock::new();
    *CLOCK.get_or_init(|| {
        let mut info = MachTimebaseInfo { numer: 1, denom: 1 };
        // SAFETY: a valid out pointer.
        unsafe { mach_timebase_info(&mut info) };
        HostClock::new(info.numer, info.denom)
    })
}

/// The host clock in nanoseconds, the time base of MIDI timestamps.
#[nonblocking]
pub fn now_ns(clock: HostClock) -> u64 {
    // SAFETY: no preconditions.
    clock.to_ns(unsafe { mach_absolute_time() })
}

pub fn host_time_ns() -> u64 {
    now_ns(host_clock())
}
