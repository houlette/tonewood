//! One device driving one session. It needs outputs; without inputs, such as
//! the Mac's own speakers, it only plays.

use std::ffi::c_void;
use std::mem::{align_of, size_of};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::{addr_of, NonNull};
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2_core_audio::*;
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp};
use rtsan_standalone::nonblocking;
use tonewood_dsp::SampleRate;
use tonewood_kernel::session::{
    build_session, device_change, BlockTime, CallbackCell, DeviceState, Fault, FaultCell,
    HalBuffer, SessionCallback, SessionConfig, SessionController, Watchdog,
};
use tonewood_kernel::{HostClock, MonitorSettings, WorkgroupHandle, MAX_MONITOR_CHANNELS};

use super::hal::{self, GLOBAL, INPUT, OUTPUT};
use super::pair::Pair;
use super::sys::{self, host_clock};
use crate::{pair_of, DeviceInfo, Error, HardwareConfig, Result};

const CHANGE_TIMEOUT: Duration = Duration::from_secs(3);
const STALL_MS: u64 = 2_000;
/// `kAudioTimeStampHostTimeValid`.
const HOST_TIME_VALID: u32 = 1 << 1;

// `HalBuffer` is read in place of CoreAudio's `AudioBuffer`.
const _: () = assert!(size_of::<HalBuffer>() == size_of::<AudioBuffer>());
const _: () = assert!(align_of::<HalBuffer>() == align_of::<AudioBuffer>());

/// The IO thread's workgroup, released when dropped. It must outlive every
/// thread that joined it.
struct Workgroup(NonNull<c_void>);

impl Workgroup {
    /// The property hands over one reference.
    fn of(device: AudioObjectID) -> Option<Self> {
        // SAFETY: the property is an `os_workgroup_t`.
        let raw: *mut c_void =
            unsafe { hal::get(device, kAudioDevicePropertyIOThreadOSWorkgroup, GLOBAL) }.ok()?;
        NonNull::new(raw).map(Self)
    }
}

impl Drop for Workgroup {
    fn drop(&mut self) {
        // SAFETY: balances the reference the property returned.
        unsafe { sys::os_release(self.0.as_ptr()) };
    }
}

/// What the IOProc is handed. Leaked, so it is valid however late a call comes.
struct IoContext {
    cell: &'static CallbackCell<SessionCallback>,
    faults: Arc<FaultCell>,
    clock: HostClock,
}

/// What the property listeners are handed; leaked for the same reason.
struct ListenerContext {
    device: AudioObjectID,
    expected: DeviceState,
    faults: Arc<FaultCell>,
}

/// # Safety
/// `list` must be a valid `AudioBufferList`.
#[nonblocking]
unsafe fn buffers<'a>(list: NonNull<AudioBufferList>) -> &'a mut [HalBuffer] {
    let list = list.as_ptr();
    // SAFETY: `mNumberBuffers` buffers follow, laid out as `HalBuffer`.
    unsafe {
        let count = (*list).mNumberBuffers as usize;
        let first = addr_of!((*list).mBuffers).cast::<HalBuffer>().cast_mut();
        std::slice::from_raw_parts_mut(first, count)
    }
}

#[nonblocking]
fn silence(outputs: &[HalBuffer]) {
    for buffer in outputs {
        if !buffer.data.is_null() {
            // SAFETY: CoreAudio provides `byte_size` writable bytes.
            unsafe {
                std::ptr::write_bytes(buffer.data.cast::<u8>(), 0, buffer.byte_size as usize)
            };
        }
    }
}

#[nonblocking]
unsafe extern "C-unwind" fn io_proc(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    input_time: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: the lists and the timestamp are valid for this call, and
    // `client` is the leaked context.
    let (inputs, outputs, stamp, context) = unsafe {
        (
            buffers(input),
            buffers(output),
            input_time.as_ref(),
            &*client.cast::<IoContext>(),
        )
    };
    // Silent unless the session writes something, including after close.
    silence(outputs);
    let clock = context.clock;
    let now = sys::now_ns(clock);
    let time = BlockTime {
        host_ns: if stamp.mFlags.0 & HOST_TIME_VALID != 0 {
            clock.to_ns(stamp.mHostTime)
        } else {
            now
        },
        // SAFETY: no preconditions.
        sleep_offset_ns: clock
            .to_ns(unsafe { sys::mach_continuous_time() })
            .saturating_sub(now),
    };
    // Unwinding must not cross into CoreAudio.
    let ran = catch_unwind(AssertUnwindSafe(|| {
        context.cell.with(|callback| {
            // SAFETY: CoreAudio's buffers are valid and distinct for the call.
            unsafe { callback.render(inputs, outputs, time) };
        });
    }));
    if ran.is_err() {
        context.faults.raise(Fault::CallbackPanicked);
        silence(outputs);
    }
    0
}

fn observe(device: AudioObjectID) -> Option<DeviceState> {
    if !hal::is_alive(device).ok()? {
        return None;
    }
    Some(DeviceState {
        sample_rate_hz: hal::sample_rate(device).ok()?,
        buffer_frames: hal::buffer_frames(device).ok()?,
        input_channels: hal::channels(device, INPUT).ok()?,
        output_channels: hal::channels(device, OUTPUT).ok()?,
        float32: hal::all_float32(device).ok()?,
    })
}

/// The overload notification arrives on the IO thread; its path is atomics
/// only. The others arrive on a HAL thread.
unsafe extern "C-unwind" fn listener(
    _object: AudioObjectID,
    count: u32,
    addresses: NonNull<AudioObjectPropertyAddress>,
    client: *mut c_void,
) -> i32 {
    // SAFETY: `client` is the leaked context and `count` addresses follow.
    let (context, addresses) = unsafe {
        (
            &*client.cast::<ListenerContext>(),
            std::slice::from_raw_parts(addresses.as_ptr(), count as usize),
        )
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        for address in addresses {
            match address.mSelector {
                s if s == kAudioDeviceProcessorOverload => context.faults.overload(),
                s if s == kAudioDevicePropertyIOStoppedAbnormally => {
                    context.faults.raise(Fault::IoStopped);
                }
                _ => {
                    let now = observe(context.device);
                    if let Some(fault) = device_change(&context.expected, now.as_ref()) {
                        context.faults.raise(fault);
                    }
                }
            }
        }
    }));
    0
}

/// Objects and addresses listened to.
fn watched(device: AudioObjectID) -> Vec<(AudioObjectID, AudioObjectPropertyAddress)> {
    let mut list: Vec<_> = [
        (kAudioDevicePropertyDeviceIsAlive, GLOBAL),
        (kAudioDevicePropertyNominalSampleRate, GLOBAL),
        (kAudioDevicePropertyBufferFrameSize, GLOBAL),
        (kAudioDevicePropertyStreamConfiguration, INPUT),
        (kAudioDevicePropertyStreamConfiguration, OUTPUT),
        (kAudioDevicePropertyStreams, INPUT),
        (kAudioDevicePropertyStreams, OUTPUT),
        (kAudioDevicePropertyDeviceHasChanged, GLOBAL),
        (kAudioDeviceProcessorOverload, GLOBAL),
        (kAudioDevicePropertyIOStoppedAbnormally, GLOBAL),
    ]
    .into_iter()
    .map(|(selector, scope)| (device, hal::address(selector, scope)))
    .collect();
    for scope in [INPUT, OUTPUT] {
        for stream in hal::streams(device, scope).unwrap_or_default() {
            list.push((
                stream,
                hal::address(kAudioStreamPropertyVirtualFormat, GLOBAL),
            ));
        }
    }
    list
}

fn required(address: &AudioObjectPropertyAddress, inputs: usize) -> bool {
    let selector = address.mSelector;
    selector == kAudioDevicePropertyDeviceIsAlive
        || selector == kAudioDevicePropertyNominalSampleRate
        || (selector == kAudioDevicePropertyStreamConfiguration
            // A device without inputs need not have it for them.
            && (inputs > 0 || address.mScope != INPUT))
}

/// Polls until `read` returns `want`.
fn wait_for(what: &'static str, want: u32, read: impl Fn() -> Result<u32>) -> Result<()> {
    let start = Instant::now();
    while read()? != want {
        if start.elapsed() > CHANGE_TIMEOUT {
            return Err(Error::Timeout(what));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

pub fn set_rate(device: AudioObjectID, want: u32) -> Result<()> {
    if hal::sample_rate(device)? != want {
        hal::set(
            device,
            kAudioDevicePropertyNominalSampleRate,
            GLOBAL,
            f64::from(want),
        )?;
        // The change is asynchronous.
        wait_for("sample rate change", want, || hal::sample_rate(device))?;
    }
    Ok(())
}

/// Sets the rate and buffer size and returns what the device then uses.
fn configure(device: AudioObjectID, rate: SampleRate, buffer: u32) -> Result<(SampleRate, u32)> {
    set_rate(device, rate.as_hz())?;
    let range = hal::info(device)?.buffer_range;
    let buffer = buffer.clamp(range.0, range.1.max(range.0));
    if hal::buffer_frames(device)? != buffer {
        hal::set(device, kAudioDevicePropertyBufferFrameSize, GLOBAL, buffer)?;
        // A device may settle on another size; the read back below is used.
        let _ = wait_for("buffer size change", buffer, || hal::buffer_frames(device));
    }
    let actual = hal::sample_rate(device)?;
    let rate = SampleRate::try_from_hz(actual).map_err(|_| Error::UnsupportedRate(actual))?;
    Ok((rate, hal::buffer_frames(device)?))
}

/// A running device and its session. Dropping it stops the device.
pub struct HardwareSession {
    device: AudioObjectID,
    info: DeviceInfo,
    controller: SessionController,
    proc_id: AudioDeviceIOProcID,
    context: &'static IoContext,
    listening: Vec<(AudioObjectID, AudioObjectPropertyAddress)>,
    listener_context: &'static ListenerContext,
    watchdog: Watchdog,
    started: Instant,
    running: bool,
    /// Dropped after the callback object, whose threads joined it.
    workgroup: Option<Workgroup>,
    /// Taken apart last of all.
    _pair: Option<Pair>,
}

impl HardwareSession {
    /// Configures the device and starts IO. A fault stops the session for good;
    /// open a new one to restart.
    pub fn open(config: HardwareConfig) -> Result<Self> {
        hal::use_own_notification_thread();
        let pair = pair_of(&config.uid)
            .map(|(output, mic)| Pair::join(output, mic, config.sample_rate))
            .transpose()?;
        let device = match &pair {
            Some(pair) => pair.device,
            None => hal::find(&config.uid)?,
        };
        if hal::channels(device, OUTPUT)? == 0 {
            return Err(Error::NoOutputs);
        }
        let (rate, buffer) = configure(device, config.sample_rate, config.buffer_frames)?;
        if !hal::all_float32(device)? {
            return Err(Error::UnsupportedFormat);
        }
        // Read after the rate change: channel counts can depend on the rate.
        // Known by what it was opened as, also if it is a pair.
        let info = DeviceInfo {
            uid: config.uid,
            ..hal::info(device)?
        };
        let (inputs, outputs) = (info.input_channels as usize, info.output_channels as usize);
        let settings = MonitorSettings::from_aliases(
            &config.aliases,
            &info.uid,
            inputs.min(MAX_MONITOR_CHANNELS),
            outputs.min(MAX_MONITOR_CHANNELS),
        );
        let workgroup = Workgroup::of(device);
        let session = SessionConfig {
            capture_inputs: config.capture_inputs,
            retrospective_seconds: config.retrospective_seconds,
            chunk_frames: (buffer as usize).clamp(16, 4096),
            worker_threads: config.worker_threads,
            meters: config.meters,
            // SAFETY: released only after the scheduler is gone (see `stop`).
            workgroup: workgroup
                .as_ref()
                .map(|w| unsafe { WorkgroupHandle::from_raw(w.0.as_ptr()) }),
            ..SessionConfig::new(rate, inputs, outputs)
        };
        let (callback, controller) =
            build_session(session, settings, config.voices, config.midi).map_err(Error::Session)?;

        let faults = controller.faults();
        let context: &'static IoContext = Box::leak(Box::new(IoContext {
            cell: CallbackCell::leak(callback),
            faults: Arc::clone(&faults),
            clock: host_clock(),
        }));
        let listener_context: &'static ListenerContext = Box::leak(Box::new(ListenerContext {
            device,
            expected: DeviceState {
                sample_rate_hz: rate.as_hz(),
                buffer_frames: buffer,
                input_channels: info.input_channels,
                output_channels: info.output_channels,
                float32: true,
            },
            faults,
        }));
        // From here on, dropping `session` undoes whatever was done.
        let mut session = Self {
            device,
            info,
            controller,
            proc_id: None,
            context,
            listening: Vec::new(),
            listener_context,
            watchdog: Watchdog::new(STALL_MS, 0),
            started: Instant::now(),
            running: true,
            workgroup,
            _pair: pair,
        };
        // SAFETY: the context outlives the IOProc, being leaked.
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                device,
                Some(io_proc),
                std::ptr::from_ref(context).cast_mut().cast(),
                NonNull::from(&mut session.proc_id),
            )
        };
        hal::check("AudioDeviceCreateIOProcID", status)?;
        for (object, address) in watched(device) {
            // SAFETY: the context is leaked and the listener matches the type.
            let status = unsafe {
                AudioObjectAddPropertyListener(
                    object,
                    NonNull::from(&address),
                    Some(listener),
                    std::ptr::from_ref(session.listener_context)
                        .cast_mut()
                        .cast(),
                )
            };
            match hal::check("AudioObjectAddPropertyListener", status) {
                Ok(()) => session.listening.push((object, address)),
                // Without these a removal or layout change could go unnoticed
                // until the next `poll`.
                Err(e) if required(&address, inputs) => return Err(e),
                Err(_) => {}
            }
        }
        // SAFETY: the IOProc created above.
        let status = unsafe { AudioDeviceStart(device, session.proc_id) };
        hal::check("AudioDeviceStart", status)?;
        Ok(session)
    }

    pub fn controller(&mut self) -> &mut SessionController {
        &mut self.controller
    }

    /// The device as configured.
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Call every 100 ms or so: catches changes that sent no notification and a
    /// device that stopped calling back, and stops IO after any fault.
    pub fn poll(&mut self) -> Option<Fault> {
        let faults = self.controller.faults();
        if self.running {
            let now = observe(self.device);
            if let Some(fault) = device_change(&self.listener_context.expected, now.as_ref()) {
                faults.raise(fault);
            }
            let elapsed = self.started.elapsed().as_millis() as u64;
            if self.watchdog.stalled(faults.callbacks(), elapsed) {
                faults.raise(Fault::Stalled);
            }
        }
        let fault = faults.get();
        if fault.is_some() {
            self.stop();
        }
        fault
    }

    /// Stops IO and frees the callback object. No callback is running, or will
    /// run it, once this returns. A take being recorded is punched out; call
    /// `service_capture` to finish its file.
    pub fn stop(&mut self) {
        if !std::mem::replace(&mut self.running, false) {
            return;
        }
        // Waits out a running callback; later ones only write silence.
        let callback = self.context.cell.close();
        for (object, address) in self.listening.drain(..) {
            // SAFETY: the same listener and context that were added. A late
            // notification finds the leaked context.
            unsafe {
                AudioObjectRemovePropertyListener(
                    object,
                    NonNull::from(&address),
                    Some(listener),
                    std::ptr::from_ref(self.listener_context).cast_mut().cast(),
                );
            }
        }
        if self.proc_id.is_some() {
            // SAFETY: our IOProc. Errors (device gone) leave nothing to do.
            unsafe {
                AudioDeviceStop(self.device, self.proc_id);
                AudioDeviceDestroyIOProcID(self.device, self.proc_id);
            }
            self.proc_id = None;
        }
        // Joins the scheduler threads before the workgroup is released.
        drop(callback);
        self.workgroup = None;
    }
}

impl Drop for HardwareSession {
    fn drop(&mut self) {
        self.stop();
    }
}
