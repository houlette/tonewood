//! Two devices as one: headphones, and the mic beside them. The system keeps the
//! mic in step with the headphones' clock.

use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use objc2_core_audio::*;
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use tonewood_dsp::SampleRate;

use super::hal::{self, INPUT, OUTPUT};
use super::io::set_rate;
use crate::{Error, Result};

const TIMEOUT: Duration = Duration::from_secs(3);

/// Seen by this process alone, and gone when dropped.
pub struct Pair {
    pub device: AudioObjectID,
}

type Description = CFDictionary<CFString, CFType>;

fn describe(entries: &[(&CStr, &CFType)]) -> CFRetained<Description> {
    let keys: Vec<_> = (entries.iter())
        .map(|(key, _)| CFString::from_str(&key.to_string_lossy()))
        .collect();
    let keys: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
    let values: Vec<&CFType> = entries.iter().map(|(_, value)| *value).collect();
    CFDictionary::from_slices(&keys, &values)
}

impl Pair {
    pub fn join(output: &str, mic: &str, rate: SampleRate) -> Result<Self> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let (out_id, mic_id) = (hal::find(output)?, hal::find(mic)?);
        let outputs = hal::channels(out_id, OUTPUT)?;
        if outputs == 0 {
            return Err(Error::NoOutputs);
        }
        let inputs = hal::channels(mic_id, INPUT)?;
        // Else the mic's inputs would not be the first.
        if inputs == 0 || hal::channels(out_id, INPUT)? != 0 {
            return Err(Error::NotAPair);
        }
        for device in [out_id, mic_id] {
            if !hal::info(device)?.sample_rates.contains(&rate.as_hz()) {
                return Err(Error::UnsupportedRate(rate.as_hz()));
            }
            set_rate(device, rate.as_hz())?;
        }

        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let uid = format!("{}{}.{number}", hal::PRIVATE, std::process::id());
        let (uid, name) = (
            CFString::from_str(&uid),
            CFString::from_static_str("Tonewood"),
        );
        let (output, mic) = (CFString::from_str(output), CFString::from_str(mic));
        let yes = CFNumber::new_i32(1);
        let output_part = describe(&[(kAudioSubDeviceUIDKey, &output)]);
        let mic_part = describe(&[
            (kAudioSubDeviceUIDKey, &mic),
            (kAudioSubDeviceDriftCompensationKey, &yes),
        ]);
        let parts = CFArray::from_objects(&[&*output_part, &*mic_part]);
        let whole = describe(&[
            (kAudioAggregateDeviceUIDKey, &uid),
            (kAudioAggregateDeviceNameKey, &name),
            (kAudioAggregateDeviceIsPrivateKey, &yes),
            (kAudioAggregateDeviceMainSubDeviceKey, &output),
            (kAudioAggregateDeviceSubDeviceListKey, &parts),
        ]);
        let mut device = 0;
        // SAFETY: strings to the types these keys stand for, and a live pointer.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(whole.as_opaque(), NonNull::from(&mut device))
        };
        hal::check("AudioHardwareCreateAggregateDevice", status)?;
        let pair = Self { device };
        // Its streams turn up a little later.
        let start = Instant::now();
        while hal::channels(device, OUTPUT).unwrap_or(0) < outputs
            || hal::channels(device, INPUT).unwrap_or(0) < inputs
            || hal::sample_rate(device).is_err()
        {
            if start.elapsed() > TIMEOUT {
                return Err(Error::Timeout("microphone and output to be joined"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(pair)
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        // SAFETY: ours, and nothing runs on it any more. Nothing is left to do
        // about an error.
        unsafe { AudioHardwareDestroyAggregateDevice(self.device) };
    }
}
