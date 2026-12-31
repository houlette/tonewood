//! A device that exists only in memory, driving the same callback object as
//! CoreAudio does: for tests, previews and machines without hardware.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tonewood_dsp::SampleRate;
use tonewood_kernel::session::{
    build_session, BlockTime, CallbackCell, Fault, FaultCell, HalBuffer, PeakMeters,
    SessionCallback, SessionConfig, SessionController, SessionError,
};
use tonewood_kernel::{
    midi_input, IoAliases, MidiPortInput, MonitorSettings, RETROSPECTIVE_SECONDS,
};

pub(crate) const INPUTS: usize = 10;
pub(crate) const OUTPUTS: usize = 14;
pub(crate) const BUFFER_RANGE: (u32, u32) = (16, 4096);

/// Nanoseconds on the clock the status's transport time uses.
pub(crate) fn host_time_ns() -> u64 {
    if cfg!(target_os = "macos") {
        return tonewood_macos::host_time_ns();
    }
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// How the simulated device behaves.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimOptions {
    /// Inputs carry the outputs of the block before.
    pub loopback: bool,
    /// No thread drives the device; [`crate::TonewoodBridge::sim_step`] does.
    pub manual: bool,
    /// Makes opening take this long, as real hardware can.
    pub open_delay: Duration,
}

/// Interleaved buffers, as a device presents them.
struct Io {
    inputs: Box<[f32]>,
    outputs: Box<[f32]>,
    frames: usize,
    /// Frames rendered so far.
    position: u64,
}

/// What the audio "thread" uses.
pub(crate) struct SimAudio {
    /// Leaked, as a real device's callback state is.
    cell: &'static CallbackCell<SessionCallback>,
    io: Mutex<Io>,
    /// Its keyboard.
    midi: Mutex<Option<MidiPortInput>>,
    loopback: bool,
    stop: AtomicBool,
    faults: Arc<FaultCell>,
}

impl SimAudio {
    /// Runs one block. `input` supplies `(channel, frame)` samples; without it
    /// the inputs are silent or looped back.
    pub(crate) fn render(
        &self,
        host_ns: u64,
        input: Option<&mut dyn FnMut(usize, u64) -> f32>,
    ) -> bool {
        let mut io = self.io.lock().unwrap_or_else(PoisonError::into_inner);
        let Io {
            inputs,
            outputs,
            frames,
            position,
        } = &mut *io;
        match input {
            Some(input) => {
                for (i, sample) in inputs.iter_mut().enumerate() {
                    *sample = input(i % INPUTS, *position + (i / INPUTS) as u64);
                }
            }
            None if self.loopback => {
                for (to, from) in inputs
                    .chunks_exact_mut(INPUTS)
                    .zip(outputs.chunks_exact(OUTPUTS))
                {
                    to.copy_from_slice(&from[..INPUTS]);
                }
            }
            None => inputs.fill(0.0),
        }
        *position += *frames as u64;
        let buffer = |data: &mut [f32], channels: usize| HalBuffer {
            channels: channels as u32,
            byte_size: std::mem::size_of_val(data) as u32,
            data: data.as_mut_ptr().cast(),
        };
        let ins = [buffer(inputs, INPUTS)];
        let mut outs = [buffer(outputs, OUTPUTS)];
        let time = BlockTime {
            host_ns,
            sleep_offset_ns: 0,
        };
        self.cell
            // SAFETY: the two buffers are distinct and live for the call.
            .with(|callback| unsafe { callback.render(&ins, &mut outs, time) })
            .is_some()
    }

    /// Receives MIDI 1.0 bytes from the keyboard, as of now.
    pub(crate) fn receive(&self, bytes: &[u8]) {
        let mut midi = self.midi.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(midi) = midi.as_mut() {
            midi.push_bytes(host_time_ns(), bytes);
        }
    }

    pub(crate) fn raise(&self, fault: Fault) {
        self.faults.raise(fault);
    }
}

pub(crate) struct SimDevice {
    pub(crate) controller: SessionController,
    pub(crate) audio: Arc<SimAudio>,
    /// For what the app itself plays, until the bridge takes it.
    pub(crate) typed: Option<MidiPortInput>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) struct SimConfig<'a> {
    pub(crate) rate: SampleRate,
    pub(crate) buffer_frames: u32,
    pub(crate) capture_inputs: Vec<usize>,
    pub(crate) aliases: &'a IoAliases,
    pub(crate) meters: Arc<PeakMeters>,
}

impl SimDevice {
    pub(crate) fn open(
        config: SimConfig<'_>,
        options: SimOptions,
    ) -> Result<(Self, u32), SessionError> {
        std::thread::sleep(options.open_delay);
        let buffer = config.buffer_frames.clamp(BUFFER_RANGE.0, BUFFER_RANGE.1);
        let frames = buffer as usize;
        let settings = MonitorSettings::from_aliases(
            config.aliases,
            crate::TONEWOOD_SIMULATED_UID,
            INPUTS,
            OUTPUTS,
        );
        let (mut ports, merger) = midi_input(2, 1_024, 4_096, config.rate.as_hz());
        let typed = ports.pop();
        let session = SessionConfig {
            retrospective_seconds: RETROSPECTIVE_SECONDS,
            capture_inputs: config.capture_inputs,
            chunk_frames: frames,
            meters: config.meters,
            ..SessionConfig::new(config.rate, INPUTS, OUTPUTS)
        };
        let (callback, controller) = build_session(session, settings, Vec::new(), Some(merger))?;
        let audio = Arc::new(SimAudio {
            cell: CallbackCell::leak(callback),
            io: Mutex::new(Io {
                inputs: vec![0.0; INPUTS * frames].into(),
                outputs: vec![0.0; OUTPUTS * frames].into(),
                frames,
                position: 0,
            }),
            midi: Mutex::new(ports.pop()),
            loopback: options.loopback,
            stop: AtomicBool::new(false),
            faults: controller.faults(),
        });
        // macOS allocates a mutex when it is first locked, which must not fall to
        // the audio thread.
        drop(audio.io.lock());
        let thread = if options.manual {
            None
        } else {
            let audio = Arc::clone(&audio);
            let period = Duration::from_secs_f64(f64::from(buffer) / config.rate.as_f64());
            std::thread::Builder::new()
                .name("tw-sim".to_string())
                .spawn(move || pace(&audio, period))
                .ok()
        };
        Ok((
            Self {
                controller,
                audio,
                typed,
                thread,
            },
            buffer,
        ))
    }

    /// No block runs after this returns.
    pub(crate) fn stop(&mut self) {
        self.audio.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Drops the session side, which punches a take out.
        drop(self.audio.cell.close());
    }
}

impl Drop for SimDevice {
    fn drop(&mut self) {
        self.stop();
    }
}

fn pace(audio: &SimAudio, period: Duration) {
    let mut due = Instant::now();
    let mut host_ns = host_time_ns();
    while !audio.stop.load(Ordering::Acquire) {
        audio.render(host_ns, None);
        due += period;
        host_ns += period.as_nanos() as u64;
        match due.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            // Far behind (the machine stalled): don't race to catch up.
            None if due.elapsed() > Duration::from_millis(200) => {
                due = Instant::now();
                host_ns = host_time_ns();
            }
            None => {}
        }
    }
}
