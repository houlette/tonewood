//! The handle: what any app thread may touch.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use tonewood_kernel::session::{Fault, PeakMeters};
use tonewood_kernel::{MidiPortInput, MonitoringMode};
use tonewood_playback::LivePart;

use crate::control::{Control, KeptKeys};
use crate::player::SongRef;
use crate::publish::{event, Events, ListCell, StatusCell};
use crate::sim::{host_time_ns, SimAudio, SimOptions};
use crate::types::{
    TonewoodStatus, TONEWOOD_CODE_INTERNAL, TONEWOOD_EVENT_BRIDGE_FAILED,
    TONEWOOD_STATE_BRIDGE_FAILED,
};

/// Commands waiting for the control thread.
pub(crate) const COMMAND_QUEUE: usize = 64;

pub(crate) enum Command {
    Open {
        uid: String,
        rate_hz: u32,
        buffer_frames: u32,
        capture_inputs: Vec<usize>,
    },
    Close,
    Play,
    Stop,
    Locate(u64),
    Bpm(f64),
    /// The song whose active arrangement plays and leads the click.
    Song(Option<SongRef>),
    /// The part of it whose instrument the MIDI keyboards play.
    LivePart(Option<LivePart>),
    /// One of `TONEWOOD_CUES_*`.
    Cues(u32),
    CueWord {
        text: String,
        rate_hz: u32,
        samples: Vec<f32>,
    },
    Arm(PathBuf),
    PunchIn,
    /// Starts the armed take with the transport, after this many beats.
    StartTake(u32),
    /// Starts the transport after this many beats, to record what is played on
    /// keys.
    StartNotes(u32),
    EndNotes,
    PunchOut,
    Disarm,
    /// Writes what the capture inputs heard last to this new file.
    KeepPlayed(PathBuf),
    Monitored {
        channel: usize,
        on: bool,
    },
    Mode(MonitoringMode),
    Click {
        to_mains: bool,
        to_cue: bool,
        mains_gain: f32,
        cue_gain: f32,
    },
    Tilt(f32),
    Reverb(f32),
    Refresh,
    InputAlias {
        uid: String,
        channel: u32,
        name: String,
        kind: tonewood_kernel::InputKind,
    },
    OutputAlias {
        uid: String,
        channel: u32,
        name: String,
        role: tonewood_kernel::OutputRole,
    },
    LoadAliases(PathBuf),
    SaveAliases(PathBuf),
    /// Test hook.
    Panic,
}

/// What the control thread and the app's threads share.
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) status: StatusCell,
    pub(crate) events: Events,
    pub(crate) lists: ListCell,
    pub(crate) meters: Arc<PeakMeters>,
    /// What was played on a keyboard in what was kept last.
    pub(crate) kept: Mutex<Option<KeptKeys>>,
    /// What was played on a keyboard while that was recorded last.
    pub(crate) recorded: Mutex<Option<KeptKeys>>,
    /// The open device's port for what the app itself plays.
    pub(crate) typed: Mutex<Option<MidiPortInput>>,
    pub(crate) stop: AtomicBool,
    /// The open simulated device, for stepping it.
    pub(crate) sim: Mutex<Option<Arc<SimAudio>>>,
}

/// How to build a bridge.
#[derive(Debug, Clone, Copy, Default)]
pub struct BridgeOptions {
    /// List and allow the simulated device.
    pub simulated: Option<SimOptions>,
}

/// One engine and its control thread. Every method may be called from any
/// thread; dropping it stops audio, finalizes a take and joins the thread.
pub struct TonewoodBridge {
    pub(crate) shared: Arc<Shared>,
    commands: Option<SyncSender<(u64, Command)>>,
    next_id: AtomicU64,
    thread: Option<JoinHandle<()>>,
}

// The app calls in from any thread.
const _: fn() = || {
    fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<TonewoodBridge>();
};

impl TonewoodBridge {
    /// `None` if the control thread could not be started.
    pub fn new(options: BridgeOptions) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let (commands, receiver) = sync_channel(COMMAND_QUEUE);
        let control_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("tw-bridge".to_string())
            .spawn(move || {
                let shared = control_shared;
                let mut control = Control::new(Arc::clone(&shared), options);
                if catch_unwind(AssertUnwindSafe(|| control.run(&receiver))).is_err() {
                    // Stop audio and finalize a take if that still works.
                    let _ = catch_unwind(AssertUnwindSafe(|| control.shut_down()));
                    let mut status = shared.status.read().unwrap_or_else(empty_status);
                    status.sequence += 1;
                    status.state = TONEWOOD_STATE_BRIDGE_FAILED;
                    status.playing = 0;
                    status.recording = 0;
                    shared.status.publish(status);
                    shared.events.push(event(
                        TONEWOOD_EVENT_BRIDGE_FAILED,
                        0,
                        TONEWOOD_CODE_INTERNAL,
                        [0; 2],
                        "the engine bridge stopped after an internal error",
                    ));
                }
            })
            .ok()?;
        Some(Self {
            shared,
            commands: Some(commands),
            next_id: AtomicU64::new(1),
            thread: Some(thread),
        })
    }

    /// Queues a command. Returns its request id, or 0 if it was not queued.
    pub(crate) fn submit(&self, command: Command) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        match &self.commands {
            Some(commands) if commands.try_send((id, command)).is_ok() => id,
            _ => 0,
        }
    }

    pub(crate) fn status(&self) -> Option<TonewoodStatus> {
        let mut status = self.shared.status.read()?;
        status.events_dropped = self.shared.events.dropped.load(Ordering::Relaxed);
        for (ch, peak) in status.input_peak.iter_mut().enumerate() {
            *peak = self.shared.meters.take_input(ch);
        }
        for (ch, peak) in status.output_peak.iter_mut().enumerate() {
            *peak = self.shared.meters.take_output(ch);
        }
        Some(status)
    }

    fn sim_audio(&self) -> Option<Arc<SimAudio>> {
        self.shared
            .sim
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Runs one block of a manually clocked simulated device, as if captured at
    /// `host_ns`, with `input(channel, frame)` as its input. `false` if none is
    /// open.
    pub fn sim_step(&self, host_ns: u64, mut input: impl FnMut(usize, u64) -> f32) -> bool {
        self.sim_audio()
            .is_some_and(|audio| audio.render(host_ns, Some(&mut input)))
    }

    /// Sends MIDI 1.0 bytes from the open simulated device's keyboard.
    pub fn sim_midi(&self, bytes: &[u8]) -> bool {
        self.sim_audio().is_some_and(|audio| {
            audio.receive(bytes);
            true
        })
    }

    /// Plays MIDI 1.0 bytes on the open device, as of now, as one more keyboard.
    /// `false` if none is open.
    pub(crate) fn play_midi(&self, bytes: &[u8]) -> bool {
        let mut typed = self
            .shared
            .typed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        typed.as_mut().is_some_and(|port| {
            port.push_bytes(host_time_ns(), bytes);
            true
        })
    }

    /// Raises `fault` on the open simulated device.
    pub fn sim_fault(&self, fault: Fault) {
        if let Some(audio) = self.sim_audio() {
            audio.raise(fault);
        }
    }

    /// Makes the control thread panic, to test what the app then sees.
    #[doc(hidden)]
    pub fn debug_panic(&self) -> u64 {
        self.submit(Command::Panic)
    }
}

pub(crate) fn empty_status() -> TonewoodStatus {
    // SAFETY: integers and floats only, for which zero is valid.
    unsafe { std::mem::zeroed() }
}

impl Drop for TonewoodBridge {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        // Wakes the thread.
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
