//! CoreMIDI input: a thread that follows the sources coming and going, and one
//! input port per port slot, each owning its `MidiPortInput`.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2_core_foundation::{kCFRunLoopDefaultMode, CFRetained, CFRunLoop, CFString};
use objc2_core_midi::*;
use tonewood_kernel::session::CallbackCell;
use tonewood_kernel::{
    for_each_event_packet, HostClock, MidiPortInput, PortAction, PortRegistry, PortResetHandle,
    SourceInfo,
};

use super::sys::{self, host_clock};
use crate::{Error, Result};

const SCAN_SECS: f64 = 0.25;

fn check(call: &'static str, status: i32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Os { call, status })
    }
}

fn integer(object: MIDIObjectRef, property: &CFString) -> Option<i32> {
    let mut value = 0;
    // SAFETY: a valid out pointer.
    let status =
        unsafe { MIDIObjectGetIntegerProperty(object, property, NonNull::from(&mut value)) };
    (status == 0).then_some(value)
}

fn string(object: MIDIObjectRef, property: &CFString) -> Option<String> {
    let mut value: *const CFString = std::ptr::null();
    // SAFETY: a valid out pointer.
    let status =
        unsafe { MIDIObjectGetStringProperty(object, property, NonNull::from(&mut value)) };
    let value = NonNull::new(value.cast_mut()).filter(|_| status == 0)?;
    // SAFETY: the property hands over one reference.
    Some(unsafe { CFRetained::from_raw(value) }.to_string())
}

/// Sources that are online, with their endpoints.
fn sources() -> Vec<(MIDIEndpointRef, SourceInfo)> {
    // SAFETY: no preconditions.
    let count = unsafe { MIDIGetNumberOfSources() };
    (0..count)
        .filter_map(|index| {
            // SAFETY: a stale index only yields a null endpoint.
            let endpoint = unsafe { MIDIGetSource(index) };
            // SAFETY: reading CoreMIDI's constant property keys.
            let (unique_id, name, offline) = unsafe {
                (
                    kMIDIPropertyUniqueID,
                    kMIDIPropertyDisplayName,
                    kMIDIPropertyOffline,
                )
            };
            if endpoint == 0 || integer(endpoint, offline) == Some(1) {
                return None;
            }
            let info = SourceInfo {
                id: integer(endpoint, unique_id)?,
                name: string(endpoint, name).unwrap_or_else(|| format!("source {index}")),
            };
            Some((endpoint, info))
        })
        .collect()
}

pub fn midi_sources() -> Result<Vec<SourceInfo>> {
    Ok(sources().into_iter().map(|(_, info)| info).collect())
}

/// Runs on CoreMIDI's receive thread: no allocation, locks or logging.
#[rtsan_standalone::nonblocking]
fn receive(cell: &CallbackCell<MidiPortInput>, clock: HostClock, list: NonNull<MIDIEventList>) {
    cell.with(|input| {
        // SAFETY: CoreMIDI's event list, valid for this call and 4-byte
        // aligned.
        unsafe {
            for_each_event_packet(list.as_ptr().cast::<u32>(), |timestamp, words| {
                let now = sys::mach_absolute_time();
                input.push_ump(clock.midi_time_ns(timestamp, now), words);
            });
        }
    });
}

type ReceiveBlock = RcBlock<dyn Fn(NonNull<MIDIEventList>, *mut c_void)>;

/// One slot's input port, created when a source first needs it.
struct Slot {
    cell: &'static CallbackCell<MidiPortInput>,
    reset: PortResetHandle,
    port: MIDIPortRef,
    /// Kept alive for as long as the port.
    _block: Option<ReceiveBlock>,
    endpoint: MIDIEndpointRef,
}

impl Slot {
    fn create_port(&mut self, client: MIDIClientRef) -> Result<()> {
        if self.port != 0 {
            return Ok(());
        }
        let cell = self.cell;
        let clock = host_clock();
        let block = RcBlock::new(move |list: NonNull<MIDIEventList>, _source: *mut c_void| {
            // Unwinding must not cross into CoreMIDI.
            let _ = catch_unwind(AssertUnwindSafe(|| receive(cell, clock, list)));
        });
        let name = CFString::from_static_str("Tonewood input");
        // SAFETY: valid out pointer and block.
        let status = unsafe {
            MIDIInputPortCreateWithProtocol(
                client,
                &name,
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut self.port),
                RcBlock::as_ptr(&block),
            )
        };
        check("MIDIInputPortCreateWithProtocol", status)?;
        self._block = Some(block);
        Ok(())
    }
}

fn run(
    client: MIDIClientRef,
    mut slots: Vec<Slot>,
    stop: &AtomicBool,
    changes: &Sender<PortAction>,
) {
    let mut registry = PortRegistry::new(slots.len());
    while !stop.load(Ordering::Acquire) {
        let present = sources();
        let infos: Vec<SourceInfo> = present.iter().map(|(_, info)| info.clone()).collect();
        for action in registry.reconcile(&infos) {
            match &action {
                PortAction::Connect { port, source } => {
                    let Some(slot) = slots.get_mut(usize::from(port.0)) else {
                        continue;
                    };
                    let Some(&(endpoint, _)) = present.iter().find(|(_, i)| i.id == source.id)
                    else {
                        continue;
                    };
                    if slot.create_port(client).is_err() {
                        continue;
                    }
                    // SAFETY: a null refcon is allowed.
                    let status =
                        unsafe { MIDIPortConnectSource(slot.port, endpoint, std::ptr::null_mut()) };
                    if status == 0 {
                        slot.endpoint = endpoint;
                    }
                }
                PortAction::Disconnect { port, .. } => {
                    let Some(slot) = slots.get_mut(usize::from(port.0)) else {
                        continue;
                    };
                    // Fails harmlessly if the endpoint has already gone.
                    // SAFETY: our port.
                    unsafe { MIDIPortDisconnectSource(slot.port, slot.endpoint) };
                    // No stuck notes from a device that vanished mid-note.
                    slot.reset.request_reset();
                }
            }
            let _ = changes.send(action);
        }
        // CoreMIDI updates its view of the sources through this run loop.
        let started = Instant::now();
        // SAFETY: CoreFoundation's constant.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, SCAN_SECS, false);
        // It returns at once while the loop has nothing to watch.
        if let Some(rest) = Duration::from_secs_f64(SCAN_SECS).checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    for slot in &slots {
        if slot.port != 0 {
            // SAFETY: our port.
            unsafe { MIDIPortDispose(slot.port) };
        }
        // Nothing pushes once closed, even from a late receive.
        drop(slot.cell.close());
    }
}

/// Receives from every MIDI source, following hot-plugging. Dropping it stops
/// reception. The process's CoreMIDI client is left for process exit, as
/// disposing it prevents creating another.
pub struct MidiHub {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    changes: Receiver<PortAction>,
}

impl MidiHub {
    /// `ports` are the producers from `midi_input`, one per slot.
    pub fn start(ports: Vec<MidiPortInput>) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let (change_tx, changes) = channel();
        let (ready_tx, ready) = channel();
        let thread = std::thread::Builder::new()
            .name("tonewood-midi".to_string())
            .spawn(move || {
                let mut client = 0;
                let name = CFString::from_static_str("Tonewood");
                // SAFETY: valid out pointer; no notification block.
                let status = unsafe {
                    MIDIClientCreateWithBlock(
                        &name,
                        NonNull::from(&mut client),
                        std::ptr::null_mut(),
                    )
                };
                let created = check("MIDIClientCreateWithBlock", status);
                let ok = created.is_ok();
                let _ = ready_tx.send(created);
                if ok {
                    let slots = ports
                        .into_iter()
                        .map(|input| Slot {
                            reset: input.reset_handle(),
                            cell: CallbackCell::leak(input),
                            port: 0,
                            _block: None,
                            endpoint: 0,
                        })
                        .collect();
                    run(client, slots, &flag, &change_tx);
                }
            })
            .map_err(|_| Error::Timeout("MIDI thread"))?;
        ready.recv().map_err(|_| Error::Timeout("MIDI thread"))??;
        Ok(Self {
            stop,
            thread: Some(thread),
            changes,
        })
    }

    /// The next connection or disconnection.
    pub fn next_change(&self) -> Option<PortAction> {
        self.changes.try_recv().ok()
    }
}

impl Drop for MidiHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
