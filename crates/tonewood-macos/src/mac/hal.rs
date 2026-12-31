//! HAL property access and device enumeration.

use std::ffi::c_void;
use std::mem::{size_of, MaybeUninit};
use std::ptr::NonNull;

use objc2_core_audio::*;
use objc2_core_audio_types::{AudioStreamBasicDescription, AudioValueRange};
use objc2_core_foundation::{CFRetained, CFString};

use crate::{is_float32, supported_rates, DeviceInfo, Error, Latency, Result};

/// `kAudioHardwarePropertyRunLoop`, declared only with the deprecated API.
const RUN_LOOP: u32 = u32::from_be_bytes(*b"rnlp");

/// How the UIDs start of the devices that this process puts together.
pub const PRIVATE: &str = "com.houlette.tonewood.pair.";

pub const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
pub const GLOBAL: u32 = kAudioObjectPropertyScopeGlobal;
pub const INPUT: u32 = kAudioObjectPropertyScopeInput;
pub const OUTPUT: u32 = kAudioObjectPropertyScopeOutput;

pub fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

pub fn check(call: &'static str, status: i32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Os { call, status })
    }
}

/// Reads a fixed-size property.
///
/// # Safety
/// The property's value must be a `T`, and any bit pattern the system writes a
/// valid one.
pub unsafe fn get<T: Copy>(object: AudioObjectID, selector: u32, scope: u32) -> Result<T> {
    let address = address(selector, scope);
    let mut value = MaybeUninit::<T>::zeroed();
    let mut size = size_of::<T>() as u32;
    // SAFETY: the out buffer holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::new_unchecked(value.as_mut_ptr().cast::<c_void>()),
        )
    };
    check("AudioObjectGetPropertyData", status)?;
    // SAFETY: zeroed and then written; `T` accepts it per the caller.
    Ok(unsafe { value.assume_init() })
}

/// Reads a variable-size property into 8-byte aligned storage and returns it
/// with its size in bytes.
fn get_bytes(object: AudioObjectID, selector: u32, scope: u32) -> Result<(Vec<u64>, usize)> {
    let address = address(selector, scope);
    let mut size = 0_u32;
    // SAFETY: valid pointers, no qualifier.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    check("AudioObjectGetPropertyDataSize", status)?;
    let mut data = vec![0_u64; (size as usize).div_ceil(8).max(1)];
    // SAFETY: `data` holds at least `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::new_unchecked(data.as_mut_ptr().cast::<c_void>()),
        )
    };
    check("AudioObjectGetPropertyData", status)?;
    Ok((data, size as usize))
}

/// Reads an array property.
///
/// # Safety
/// The property must be an array of `T`, any bit pattern of which is valid.
unsafe fn get_array<T: Copy>(object: AudioObjectID, selector: u32, scope: u32) -> Result<Vec<T>> {
    let (data, size) = get_bytes(object, selector, scope)?;
    let base = data.as_ptr().cast::<T>();
    Ok((0..size / size_of::<T>())
        // SAFETY: within the `size` bytes written; `T` is at most 8-aligned.
        .map(|i| unsafe { base.add(i).read() })
        .collect())
}

fn get_string(object: AudioObjectID, selector: u32) -> Result<String> {
    // SAFETY: CFString properties are a CFStringRef.
    let raw: *mut CFString = unsafe { get(object, selector, GLOBAL)? };
    let Some(raw) = NonNull::new(raw) else {
        return Ok(String::new());
    };
    // SAFETY: the caller of the property owns one reference.
    let string = unsafe { CFRetained::from_raw(raw) };
    Ok(string.to_string())
}

/// Writes a fixed-size property.
pub fn set<T: Copy>(object: AudioObjectID, selector: u32, scope: u32, value: T) -> Result<()> {
    let address = address(selector, scope);
    // SAFETY: the in buffer is one `T` of the stated size.
    let status = unsafe {
        AudioObjectSetPropertyData(
            object,
            NonNull::from(&address),
            0,
            std::ptr::null(),
            size_of::<T>() as u32,
            NonNull::from(&value).cast::<c_void>(),
        )
    };
    check("AudioObjectSetPropertyData", status)
}

/// Makes the HAL deliver notifications on its own thread; a command line tool
/// runs no run loop for them.
pub fn use_own_notification_thread() {
    let none: *const c_void = std::ptr::null();
    // Best effort: modern systems already default to this.
    let _ = set(SYSTEM, RUN_LOOP, GLOBAL, none);
}

pub fn channels(device: AudioObjectID, scope: u32) -> Result<u32> {
    let (data, size) = get_bytes(device, kAudioDevicePropertyStreamConfiguration, scope)?;
    // An AudioBufferList: a count, padding, then 16-byte buffers that start
    // with their channel count.
    if size < 4 {
        return Ok(0);
    }
    let words = data.as_ptr().cast::<u32>();
    // SAFETY: the count lies within `size`.
    let count = unsafe { words.read() } as usize;
    Ok((0..count)
        .take_while(|i| 8 + 16 * (i + 1) <= size)
        // SAFETY: buffer `i` lies within `size`.
        .map(|i| unsafe { words.add(2 + 4 * i).read() })
        .sum())
}

pub fn streams(device: AudioObjectID, scope: u32) -> Result<Vec<AudioObjectID>> {
    // SAFETY: an array of AudioStreamID.
    unsafe { get_array(device, kAudioDevicePropertyStreams, scope) }
}

/// Whether every stream of the device presents 32-bit float.
pub fn all_float32(device: AudioObjectID) -> Result<bool> {
    for scope in [INPUT, OUTPUT] {
        for stream in streams(device, scope)? {
            // SAFETY: the property is an AudioStreamBasicDescription.
            let format: AudioStreamBasicDescription =
                unsafe { get(stream, kAudioStreamPropertyVirtualFormat, GLOBAL)? };
            if !is_float32(
                format.mFormatID,
                format.mFormatFlags,
                format.mBitsPerChannel,
            ) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub fn sample_rate(device: AudioObjectID) -> Result<u32> {
    // SAFETY: the property is a Float64.
    let hz: f64 = unsafe { get(device, kAudioDevicePropertyNominalSampleRate, GLOBAL)? };
    Ok(hz.round() as u32)
}

pub fn buffer_frames(device: AudioObjectID) -> Result<u32> {
    // SAFETY: the property is a UInt32.
    unsafe { get(device, kAudioDevicePropertyBufferFrameSize, GLOBAL) }
}

pub fn is_alive(device: AudioObjectID) -> Result<bool> {
    // SAFETY: the property is a UInt32.
    let alive: u32 = unsafe { get(device, kAudioDevicePropertyDeviceIsAlive, GLOBAL)? };
    Ok(alive != 0)
}

fn latency(device: AudioObjectID, scope: u32) -> Latency {
    // Devices may omit any of these; zero then.
    // SAFETY: each property is a UInt32.
    let frames =
        |object, selector, scope| -> u32 { unsafe { get(object, selector, scope) }.unwrap_or(0) };
    Latency {
        device: frames(device, kAudioDevicePropertyLatency, scope),
        safety_offset: frames(device, kAudioDevicePropertySafetyOffset, scope),
        stream: streams(device, scope)
            .unwrap_or_default()
            .into_iter()
            .map(|s| frames(s, kAudioStreamPropertyLatency, GLOBAL))
            .max()
            .unwrap_or(0),
    }
}

pub fn info(device: AudioObjectID) -> Result<DeviceInfo> {
    // SAFETY: an array of AudioValueRange (two f64).
    let ranges: Vec<AudioValueRange> = unsafe {
        get_array(
            device,
            kAudioDevicePropertyAvailableNominalSampleRates,
            GLOBAL,
        )?
    };
    let ranges: Vec<(f64, f64)> = ranges.iter().map(|r| (r.mMinimum, r.mMaximum)).collect();
    // SAFETY: an AudioValueRange.
    let buffer: AudioValueRange =
        unsafe { get(device, kAudioDevicePropertyBufferFrameSizeRange, GLOBAL)? };
    Ok(DeviceInfo {
        uid: get_string(device, kAudioDevicePropertyDeviceUID)?,
        name: get_string(device, kAudioObjectPropertyName)?,
        input_channels: channels(device, INPUT)?,
        output_channels: channels(device, OUTPUT)?,
        sample_rates: supported_rates(&ranges),
        buffer_range: (buffer.mMinimum as u32, buffer.mMaximum as u32),
        sample_rate: sample_rate(device)?,
        buffer_frames: buffer_frames(device)?,
        input_latency: latency(device, INPUT),
        output_latency: latency(device, OUTPUT),
    })
}

fn device_ids() -> Result<Vec<AudioObjectID>> {
    // SAFETY: an array of AudioDeviceID.
    unsafe { get_array(SYSTEM, kAudioHardwarePropertyDevices, GLOBAL) }
}

/// Every audio device. One that fails to describe itself (for instance while
/// being unplugged) is left out.
pub fn devices() -> Result<Vec<DeviceInfo>> {
    use_own_notification_thread();
    Ok(device_ids()?
        .into_iter()
        .filter_map(|id| info(id).ok())
        .filter(|device| !device.uid.starts_with(PRIVATE))
        .collect())
}

pub fn find(uid: &str) -> Result<AudioObjectID> {
    device_ids()?
        .into_iter()
        .find(|&id| get_string(id, kAudioDevicePropertyDeviceUID).is_ok_and(|u| u == uid))
        .ok_or_else(|| Error::NoSuchDevice(uid.to_string()))
}
