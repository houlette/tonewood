//! Lock-free C ABI bridge for connecting Tonewood's Rust real-time audio
//! kernel to the native macOS SwiftUI / AppKit / Metal host layer.

use std::ptr;

use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;
use tonewood_kernel::{
    build_engine, EngineCommand, EngineConfig, KernelController, KernelEngine, MeterSnapshot,
    ParamId,
};

/// Maximum number of planar channels accepted per FFI callback invocation
/// without heap allocation.
pub const MAX_FFI_CHANNELS: usize = 64;

/// C-compatible metering snapshot returned by [`tonewood_engine_poll_meter`].
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TonewoodMeterSnapshot {
    pub transport_frame: u64,
    pub peak_linear: f32,
    pub rms_linear: f32,
    pub frames_processed: u32,
    pub playing: u8,
    pub bypassed: u8,
    pub commands_drained: u32,
}

impl From<MeterSnapshot> for TonewoodMeterSnapshot {
    fn from(s: MeterSnapshot) -> Self {
        Self {
            transport_frame: s.transport_frame,
            peak_linear: s.peak_linear,
            rms_linear: s.rms_linear,
            frames_processed: s.frames_processed,
            playing: u8::from(s.playing),
            bypassed: u8::from(s.bypassed),
            commands_drained: s.commands_drained,
        }
    }
}

/// Opaque handle owning both the real-time engine and non-RT controller.
pub struct TonewoodEngineHandle {
    engine: KernelEngine,
    controller: KernelController,
}

/// Creates a new Tonewood kernel engine handle. Returns null if `sample_rate_hz`
/// is unsupported or `num_channels` is outside `1..=MAX_FFI_CHANNELS`.
#[no_mangle]
pub extern "C" fn tonewood_engine_create(
    sample_rate_hz: u32,
    num_channels: u32,
    max_frames: u32,
) -> *mut TonewoodEngineHandle {
    let Ok(sample_rate) = SampleRate::try_from_hz(sample_rate_hz) else {
        return ptr::null_mut();
    };
    let channels = num_channels as usize;
    if channels == 0 || channels > MAX_FFI_CHANNELS || max_frames == 0 {
        return ptr::null_mut();
    }

    let config = EngineConfig {
        sample_rate,
        num_channels: channels,
        max_frames: max_frames as usize,
        ..EngineConfig::default()
    };
    let (engine, controller) = build_engine(config);
    Box::into_raw(Box::new(TonewoodEngineHandle { engine, controller }))
}

/// Destroys a handle previously returned by [`tonewood_engine_create`].
///
/// # Safety
/// `handle` must be either null or a valid pointer returned by
/// `tonewood_engine_create` that is not accessed concurrently or freed twice.
#[no_mangle]
pub unsafe extern "C" fn tonewood_engine_destroy(handle: *mut TonewoodEngineHandle) {
    if !handle.is_null() {
        unsafe {
            drop(Box::from_raw(handle));
        }
    }
}

/// Sets a parameter target on the engine handle.
/// Returns `0` on success, `-1` for null handle, `-2` if command queue is full.
///
/// # Safety
/// `handle` must be null or a valid pointer to a live `TonewoodEngineHandle`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_engine_set_param(
    handle: *mut TonewoodEngineHandle,
    param_id: u16,
    value: f32,
    immediate: u8,
) -> i32 {
    if handle.is_null() {
        return -1;
    }
    let handle = unsafe { &*handle };
    let cmd = if immediate != 0 {
        EngineCommand::SetParamImmediate {
            id: ParamId(param_id),
            value,
        }
    } else {
        EngineCommand::SetParamSmoothed {
            id: ParamId(param_id),
            value,
        }
    };
    if handle.controller.send_command(cmd).is_ok() {
        0
    } else {
        -2
    }
}

/// Starts or stops transport playback.
/// Returns `0` on success, `-1` for null handle, `-2` if command queue is full.
///
/// # Safety
/// `handle` must be null or a valid pointer to a live `TonewoodEngineHandle`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_engine_set_transport(
    handle: *mut TonewoodEngineHandle,
    playing: u8,
) -> i32 {
    if handle.is_null() {
        return -1;
    }
    let handle = unsafe { &*handle };
    if handle
        .controller
        .send_command(EngineCommand::SetTransportPlaying(playing != 0))
        .is_ok()
    {
        0
    } else {
        -2
    }
}

/// Polls the next queued meter snapshot without blocking.
/// Returns `1` if a snapshot was written to `out_snapshot`, `0` if queue was
/// empty, or `-1` on null pointer arguments.
///
/// # Safety
/// `handle` and `out_snapshot` must be null or valid pointers; `handle` must
/// not be polled concurrently from multiple consumer threads.
#[no_mangle]
pub unsafe extern "C" fn tonewood_engine_poll_meter(
    handle: *mut TonewoodEngineHandle,
    out_snapshot: *mut TonewoodMeterSnapshot,
) -> i32 {
    if handle.is_null() || out_snapshot.is_null() {
        return -1;
    }
    let handle = unsafe { &mut *handle };
    if let Some(snapshot) = handle.controller.poll_meter() {
        unsafe {
            *out_snapshot = snapshot.into();
        }
        1
    } else {
        0
    }
}

/// Processes a planar `32-bit float` audio block strictly without allocation.
///
/// Returns `0` on success, `-1` for invalid arguments (null handle, null channel
/// pointers, or `num_channels > MAX_FFI_CHANNELS`).
///
/// # Safety
/// `handle` must be exclusively accessible on the calling audio thread.
/// `inputs` must point to `num_channels` valid `*const f32` pointers each
/// readable for `num_frames` samples, and `outputs` must point to `num_channels`
/// distinct valid `*mut f32` pointers each writable for `num_frames` samples.
#[nonblocking]
#[no_mangle]
pub unsafe extern "C" fn tonewood_engine_process_planar_f32(
    handle: *mut TonewoodEngineHandle,
    inputs: *const *const f32,
    outputs: *const *mut f32,
    num_channels: u32,
    num_frames: u32,
) -> i32 {
    if handle.is_null() || outputs.is_null() {
        return -1;
    }
    let ch = num_channels as usize;
    if ch == 0 || ch > MAX_FFI_CHANNELS {
        return -1;
    }
    let frames = num_frames as usize;
    let handle = unsafe { &mut *handle };

    let mut in_slices: [&[f32]; MAX_FFI_CHANNELS] = [&[]; MAX_FFI_CHANNELS];
    let mut out_slices: [&mut [f32]; MAX_FFI_CHANNELS] = core::array::from_fn(|_| &mut [][..]);

    if !inputs.is_null() {
        for (i, slot) in in_slices.iter_mut().enumerate().take(ch) {
            let ptr = unsafe { *inputs.add(i) };
            if ptr.is_null() {
                return -1;
            }
            *slot = unsafe { core::slice::from_raw_parts(ptr, frames) };
        }
    }

    for (i, slot) in out_slices.iter_mut().enumerate().take(ch) {
        let ptr = unsafe { *outputs.add(i) };
        if ptr.is_null() {
            return -1;
        }
        *slot = unsafe { core::slice::from_raw_parts_mut(ptr, frames) };
    }

    handle
        .engine
        .process_block(&in_slices[..ch], &mut out_slices[..ch], frames);
    0
}
