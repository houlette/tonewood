//! A live hardware session, independent of any operating system API: one audio
//! callback object and the controller that drives it.
//!
//! # Signal flow of one block
//!
//! raw inputs -> [`crate::CaptureTap`] (untouched by any monitoring);
//! [`crate::StreamVoice`]s -> [`crate::GraphEngine`] -> playback bus; the
//! [`SongAudio`] on top of it; the click; the MIDI merger; and last the [`crate::MonitorEngine`], the **only**
//! writer of device outputs. Live input never enters the playback bus: the
//! graph's inputs are the streamed voices alone. What is played on the MIDI
//! keyboards ([`LiveAudio`]) is added to the bus once the block's MIDI is known.
//!
//! # Songs
//!
//! With a song ([`SessionController::set_song`]) the transport stands still
//! while the song waits for the disk ([`TransportClock::waiting`]), and the
//! click with it. Streamed voices do not wait, so do not use both. A song that
//! is replaced fades out first; the next one takes up the transport as it is.
//!
//! # Recording and the safety latch
//!
//! [`SessionController::arm`] record-arms every captured input in the monitor
//! settings. [`SessionController::punch_in`] is refused until the engine has
//! applied that configuration and, if any captured input is Mic or Unknown, the
//! latch reports the speakers fully muted. Inputs can only be disarmed after
//! punch-out. [`SessionController::start_take`] starts the take and the
//! transport on the same frame, after a count-in.
//!
//! # Retrospective Capture
//!
//! With [`SessionConfig::retrospective_seconds`] the captured inputs and all
//! MIDI are kept from the first block on, armed or not, playing or not
//! ([`crate::retrospective`]). What was kept can still be taken after a fault.
//!
//! # Faults
//!
//! After any [`Fault`] the callback outputs silence and ends the take. Nothing
//! clears a fault: build a new session.

mod callback;
mod fault;
mod hal;
mod live;
mod meters;
mod probe;
mod song;

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{
    ClickConfig, ClickGenerator, ClickRouting, CueVoice, MapClick, SampleRate, SectionCues,
    TempoMap, WavError, WavLayout, WavSpec,
};

pub use callback::CallbackCell;
pub use fault::{device_change, DeviceState, Fault, FaultCell, Watchdog};
pub use hal::{HalBuffer, SessionCallback};
pub use live::{LiveAudio, LivePlace};
pub use meters::PeakMeters;
pub use probe::{detect_ping, ping_signal, Detection, PING_LEN};
pub use song::SongAudio;

use crate::capture::{capture_channel, CaptureConfig, CaptureStatus, CaptureTap, CaptureWriter};
use crate::graph::{GraphError, GraphReport, GraphSpec, NodeKind};
use crate::graph_engine::{
    build_graph_engine, GraphController, GraphEngine, GraphEngineConfig, GraphPublishError,
};
use crate::midi::{BlockMidiEvent, ClockAnchor, MidiMerger};
use crate::monitor::{
    build_monitor, MonitorBlock, MonitorConfig, MonitorController, MonitorEngine, MonitorError,
    MonitorProbe, MonitorSettings, MonitorStatus, MonitoringMode, MAX_MONITOR_CHANNELS,
    MAX_PROBE_LEVEL,
};
use crate::queue::{spsc_channel, SpscConsumer, SpscProducer};
use crate::rcu::{swap_channel, SwapPublisher, SwapReceiver, DEFAULT_SWAP_CAPACITY};
use crate::retrospective::{
    retrospective, RetrospectiveConfig, RetrospectiveReader, RetrospectiveTap,
};
use crate::sample_ring::{sample_ring, SampleRingConsumer, SampleRingProducer};
use crate::scheduler::WorkgroupHandle;
use crate::seqlock::SeqCell;
use crate::streaming::StreamVoice;
use fault::SleepDetector;
use probe::Tone;

/// Most streamed voices one session plays.
pub const MAX_SESSION_VOICES: usize = 128;
const COMMANDS: usize = 64;
const MIDI_QUEUE: usize = 4096;

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub sample_rate: SampleRate,
    /// Device channel counts.
    pub num_inputs: usize,
    pub num_outputs: usize,
    /// Internal block size; larger callbacks are processed in pieces.
    pub chunk_frames: usize,
    /// Device input channels recorded by a take, in file channel order. If the
    /// device lacks any of them, the session runs but does not capture.
    pub capture_inputs: Vec<usize>,
    pub capture_ring_frames: usize,
    /// How much of the captured inputs and MIDI to keep without recording; 0
    /// for none. Costs about 25 MB a channel for 120 seconds at 48 kHz.
    pub retrospective_seconds: u32,
    /// Extra DSP threads of the graph scheduler.
    pub worker_threads: usize,
    /// The device's IO thread workgroup, for those threads. Must outlive the
    /// [`SessionCallback`].
    pub workgroup: Option<WorkgroupHandle>,
    /// Longest ping window.
    pub ping_frames: usize,
    /// Raw input and final output peaks. Shared so that a reader can outlive
    /// the session.
    pub meters: Arc<PeakMeters>,
}

impl SessionConfig {
    pub fn new(sample_rate: SampleRate, num_inputs: usize, num_outputs: usize) -> Self {
        Self {
            sample_rate,
            num_inputs,
            num_outputs,
            chunk_frames: 512,
            capture_inputs: Vec::new(),
            capture_ring_frames: 1 << 17,
            retrospective_seconds: 0,
            worker_threads: 0,
            workgroup: None,
            ping_frames: sample_rate.as_hz() as usize / 2,
            meters: Arc::default(),
        }
    }
}

#[derive(Debug)]
pub enum SessionError {
    ChannelOutOfRange,
    TooManyVoices,
    Graph(GraphError),
    Monitor(MonitorError),
    /// The tempo map was made for another sample rate.
    WrongRate,
    /// The audio thread has not taken earlier commands; nothing changed.
    Busy,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::ChannelOutOfRange => f.write_str("channel out of range"),
            SessionError::TooManyVoices => f.write_str("too many voices"),
            SessionError::Graph(e) => write!(f, "{e}"),
            SessionError::Monitor(e) => write!(f, "{e}"),
            SessionError::WrongRate => f.write_str("the tempo map has another sample rate"),
            SessionError::Busy => f.write_str("the audio command queue is full"),
        }
    }
}

impl std::error::Error for SessionError {}

/// Why a recording step was refused.
#[derive(Debug)]
pub enum RecordError {
    Faulted(Fault),
    /// No input was chosen for capture.
    NoCaptureInputs,
    /// The device does not have every input chosen for capture.
    MissingCaptureInput,
    /// Not possible in the current state of the take.
    NotArmed,
    AlreadyArmed,
    /// The engine has not applied the arm yet, or the song is still waiting for
    /// the disk; try again.
    NotApplied,
    /// A microphone is armed and the speakers are not fully muted yet.
    NotMuted,
    /// Punch-out first.
    Recording,
    /// The audio thread did not start the take.
    Refused,
    Busy,
    Monitor(MonitorError),
    Wav(WavError),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordError::Faulted(fault) => write!(f, "session stopped: {fault}"),
            RecordError::NoCaptureInputs => f.write_str("no input chosen for recording"),
            RecordError::MissingCaptureInput => {
                f.write_str("the device doesn't have an input chosen for recording")
            }
            RecordError::NotArmed => f.write_str("not armed"),
            RecordError::AlreadyArmed => f.write_str("already armed"),
            RecordError::NotApplied => f.write_str("the engine is not ready to record yet"),
            RecordError::NotMuted => f.write_str("the speakers are not muted yet"),
            RecordError::Recording => f.write_str("still recording"),
            RecordError::Refused => f.write_str("the audio thread refused the punch-in"),
            RecordError::Busy => f.write_str("the audio command queue is full"),
            RecordError::Monitor(e) => write!(f, "arming failed: {e}"),
            RecordError::Wav(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RecordError {}

/// When a block's first input frame was captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlockTime {
    /// Host time, on the clock MIDI timestamps use.
    pub host_ns: u64,
    /// Time including sleep minus time excluding it.
    pub sleep_offset_ns: u64,
}

#[derive(Debug, Clone, Copy)]
enum Command {
    Play,
    Stop,
    Locate(u64),
    Bpm(f64),
    PunchIn {
        revision: u64,
        needs_mute: bool,
    },
    PunchOut,
    /// Starts the transport at `from`, after `count_in` frames of click, and
    /// with it the armed take, if there is to be one.
    Start {
        take: Option<Armed>,
        from: u64,
        count_in: u64,
    },
    Tone {
        outputs: u64,
        hz: f64,
        amplitude: f32,
        frames: u64,
    },
    Ping {
        outputs: u64,
        input: usize,
        amplitude: f32,
        seq: u64,
    },
    StopProbe,
}

/// The transport position and the host time it was valid at, read as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransportClock {
    /// Transport frame of the first sample of a block.
    pub frame: u64,
    /// [`BlockTime::host_ns`] of that block, or when within it the song began
    /// to move.
    pub host_ns: u64,
    pub playing: bool,
    /// Told to play, but the song is not ready: the position stands still.
    pub waiting: bool,
}

/// A song as it is handed over; `None` plays none.
pub type SessionSong = Option<Box<dyn SongAudio>>;

/// What plays the MIDI keyboards, as it is handed over.
pub type SessionLive = Option<Box<dyn LiveAudio>>;

#[derive(Debug, Default)]
struct Shared {
    clock: SeqCell<4>,
    position: AtomicU64,
    playing: AtomicBool,
    recording: AtomicBool,
    waiting: AtomicBool,
    song_underruns: AtomicU64,
    commands_done: AtomicU64,
    /// The transport is to start, with a take or without, and has not yet.
    starting: AtomicBool,
    /// Frames of its count-in to come.
    count_in: AtomicU64,
    refused_punch_ins: AtomicU64,
    ping_done: AtomicU64,
    tone_on: AtomicBool,
    /// Bit per input that has carried a non-zero sample.
    live_inputs: AtomicU64,
    input_frames: AtomicU64,
    midi_dropped: AtomicU64,
    workgroup_threads: AtomicU64,
}

/// What a take needs in force before it starts.
#[derive(Debug, Clone, Copy)]
struct Armed {
    revision: u64,
    needs_mute: bool,
}

/// What happens when the transport starts.
struct Starting {
    take: Option<Armed>,
    /// Frames of count-in to come.
    count_in: u64,
}

enum Probe {
    Idle,
    Tone {
        outputs: u64,
        tone: Tone,
    },
    Ping {
        outputs: u64,
        input: usize,
        elapsed: usize,
        seq: u64,
    },
}

/// Audio-thread side of a session. See the module documentation.
pub struct SessionAudio {
    rate: SampleRate,
    chunk: usize,
    faults: Arc<FaultCell>,
    shared: Arc<Shared>,
    commands: SpscConsumer<Command>,
    tap: CaptureTap,
    retrospective: Option<RetrospectiveTap>,
    capture_inputs: Box<[usize]>,
    voices: Box<[StreamVoice]>,
    /// Two channels per voice, `chunk` frames each.
    voice_buffer: Box<[f32]>,
    graph: GraphEngine,
    playback: [Box<[f32]>; 2],
    song: Box<SessionSong>,
    songs: SwapReceiver<SessionSong>,
    /// The song was told to fade out, for the one that waits to replace it.
    song_leaving: bool,
    song_buffer: [Box<[f32]>; 2],
    live: Box<SessionLive>,
    new_live: SwapReceiver<SessionLive>,
    click: ClickGenerator,
    map_click: MapClick,
    /// What the click follows, if there is one, instead of its own tempo.
    tempo_map: Box<Option<TempoMap>>,
    tempo_maps: SwapReceiver<Option<TempoMap>>,
    click_buffer: Box<[f32]>,
    cues: Box<Option<SectionCues>>,
    new_cues: SwapReceiver<Option<SectionCues>>,
    cue_voice: CueVoice,
    cue_buffer: Box<[f32]>,
    midi: Option<MidiMerger>,
    midi_out: SpscProducer<BlockMidiEvent>,
    monitor: MonitorEngine,
    probe: Probe,
    ping_table: [f32; PING_LEN],
    probe_buffer: Box<[f32]>,
    ping_ring: SampleRingProducer,
    ping_frames: usize,
    sleep: SleepDetector,
    meters: Arc<PeakMeters>,
    playing: bool,
    position: u64,
    /// See [`TransportClock::waiting`].
    waiting: bool,
    starting: Option<Starting>,
    /// Sample clock of the device since the session started.
    device_frames: u64,
}

/// Where a take is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Take {
    Disarmed,
    /// Inputs armed by `revision`, file ready.
    Armed {
        revision: u64,
    },
    /// Punch-in sent as command number `command`.
    In {
        command: u64,
    },
    /// Punch-out sent as command number `command`; inputs still armed.
    Out {
        command: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionStatus {
    pub fault: Option<Fault>,
    pub monitor: MonitorStatus,
    pub position: u64,
    pub playing: bool,
    pub recording: bool,
    pub overloads: u32,
    pub callbacks: u64,
    pub refused_punch_ins: u64,
    /// Bit per input that has ever been non-zero.
    pub live_inputs: u64,
    pub input_frames: u64,
    /// MIDI events the control side did not take in time.
    pub midi_dropped: u64,
    /// Frames the song missed because the disk was late.
    pub song_underruns: u64,
    /// Scheduler threads that joined the device's workgroup.
    pub workgroup_threads: usize,
}

/// Non-real-time side of a session.
pub struct SessionController {
    rate: SampleRate,
    monitor: MonitorController,
    graph: GraphController,
    writer: CaptureWriter,
    retrospective: Option<RetrospectiveReader>,
    commands: SpscProducer<Command>,
    tempo_maps: SwapPublisher<Option<TempoMap>>,
    cues: SwapPublisher<Option<SectionCues>>,
    songs: SwapPublisher<SessionSong>,
    has_song: bool,
    live: SwapPublisher<SessionLive>,
    sent: u64,
    shared: Arc<Shared>,
    faults: Arc<FaultCell>,
    midi: SpscConsumer<BlockMidiEvent>,
    ping: SampleRingConsumer,
    ping_seq: u64,
    capture_inputs: Vec<usize>,
    missing_capture_input: bool,
    num_inputs: usize,
    num_outputs: usize,
    take: Take,
}

/// One input node per voice (channels `2n, 2n + 1`) into the master.
fn voice_graph(voices: usize) -> GraphSpec {
    let mut spec = GraphSpec::new();
    let master = spec.add_node(NodeKind::MasterOutput);
    for voice in 0..voices {
        let input = spec.add_node(NodeKind::Input {
            first_channel: 2 * voice,
        });
        spec.connect(input, master);
    }
    spec
}

/// Builds the callback object and its controller. `settings` gives the channel
/// kinds, roles and monitoring choices; nothing in it may be record-armed.
/// `voices` play through the graph, voice `n` on graph input channels `2n` and
/// `2n + 1`.
pub fn build_session(
    mut config: SessionConfig,
    settings: MonitorSettings,
    voices: Vec<StreamVoice>,
    midi: Option<MidiMerger>,
) -> Result<(SessionCallback, SessionController), SessionError> {
    // An interface can have fewer inputs at a higher sample rate.
    let inputs = config.num_inputs.min(MAX_MONITOR_CHANNELS);
    let missing_capture_input = config.capture_inputs.iter().any(|&c| c >= inputs);
    if missing_capture_input {
        config.capture_inputs.clear();
        config.retrospective_seconds = 0;
    }
    if voices.len() > MAX_SESSION_VOICES {
        return Err(SessionError::TooManyVoices);
    }
    let rate = config.sample_rate;
    let chunk = config.chunk_frames.max(1);
    let buffer = || vec![0.0_f32; chunk].into_boxed_slice();

    let (monitor, mut monitor_ctl) = build_monitor(MonitorConfig {
        sample_rate: rate,
        num_inputs: config.num_inputs,
        num_outputs: config.num_outputs,
        max_frames: chunk,
    });
    let mut settings = settings;
    settings.inputs.truncate(MAX_MONITOR_CHANNELS);
    settings.outputs.truncate(MAX_MONITOR_CHANNELS);
    for input in &mut settings.inputs {
        input.armed = false;
    }
    monitor_ctl
        .configure(settings)
        .map_err(SessionError::Monitor)?;

    let (graph, graph_ctl) = build_graph_engine(
        GraphEngineConfig {
            sample_rate: rate,
            num_channels: 2,
            max_frames: chunk,
            worker_threads: config.worker_threads,
            workgroup: config.workgroup,
            ..GraphEngineConfig::default()
        },
        &voice_graph(voices.len()),
    )
    .map_err(SessionError::Graph)?;

    let (tap, writer) = capture_channel(CaptureConfig {
        channels: config.capture_inputs.len().max(1),
        ring_frames: config.capture_ring_frames,
        max_block_frames: chunk,
    });
    let (kept_tap, kept) = (config.retrospective_seconds > 0)
        .then(|| {
            retrospective(RetrospectiveConfig {
                seconds: config.retrospective_seconds,
                ..RetrospectiveConfig::new(rate, config.capture_inputs.len())
            })
        })
        .unzip();
    let (command_tx, command_rx) = spsc_channel(COMMANDS);
    let (map_tx, map_rx) = swap_channel(DEFAULT_SWAP_CAPACITY);
    let (cue_tx, cue_rx) = swap_channel(DEFAULT_SWAP_CAPACITY);
    let (song_tx, song_rx) = swap_channel(DEFAULT_SWAP_CAPACITY);
    let (live_tx, live_rx) = swap_channel(DEFAULT_SWAP_CAPACITY);
    let (midi_tx, midi_rx) = spsc_channel(MIDI_QUEUE);
    let (ping_tx, ping_rx) = sample_ring(config.ping_frames.max(PING_LEN));
    let shared = Arc::new(Shared::default());
    let faults = Arc::new(FaultCell::default());

    let controller = SessionController {
        rate,
        monitor: monitor_ctl,
        graph: graph_ctl,
        writer,
        retrospective: kept,
        commands: command_tx,
        tempo_maps: map_tx,
        cues: cue_tx,
        songs: song_tx,
        has_song: false,
        live: live_tx,
        sent: 0,
        shared: Arc::clone(&shared),
        faults: Arc::clone(&faults),
        midi: midi_rx,
        ping: ping_rx,
        ping_seq: 0,
        capture_inputs: config.capture_inputs.clone(),
        missing_capture_input,
        num_inputs: config.num_inputs.min(MAX_MONITOR_CHANNELS),
        num_outputs: config.num_outputs.min(MAX_MONITOR_CHANNELS),
        take: Take::Disarmed,
    };
    let voice_buffer = vec![0.0_f32; voices.len() * 2 * chunk].into_boxed_slice();
    let click = ClickConfig {
        sample_rate: rate,
        ..ClickConfig::default()
    };
    let audio = SessionAudio {
        rate,
        chunk,
        faults,
        shared,
        commands: command_rx,
        tap,
        retrospective: kept_tap,
        capture_inputs: config.capture_inputs.into_boxed_slice(),
        voices: voices.into_boxed_slice(),
        voice_buffer,
        graph,
        playback: [buffer(), buffer()],
        song: Box::new(None),
        songs: song_rx,
        song_leaving: false,
        song_buffer: [buffer(), buffer()],
        live: Box::new(None),
        new_live: live_rx,
        click: ClickGenerator::new(click),
        map_click: MapClick::new(click),
        tempo_map: Box::new(None),
        tempo_maps: map_rx,
        click_buffer: buffer(),
        cues: Box::new(None),
        new_cues: cue_rx,
        cue_voice: CueVoice::new(rate),
        cue_buffer: buffer(),
        midi,
        midi_out: midi_tx,
        monitor,
        probe: Probe::Idle,
        ping_table: [0.0; PING_LEN],
        probe_buffer: buffer(),
        ping_ring: ping_tx,
        ping_frames: config.ping_frames.max(PING_LEN),
        sleep: SleepDetector::default(),
        meters: config.meters,
        playing: false,
        position: 0,
        waiting: false,
        starting: None,
        device_frames: 0,
    };
    let callback = SessionCallback::new(audio, config.num_inputs, config.num_outputs, chunk);
    Ok((callback, controller))
}

/// Which frame of the song is played at `position`, and for how many frames it
/// goes on from there.
#[nonblocking]
fn place(song: &SessionSong, position: u64) -> (u64, u64) {
    song.as_ref()
        .map_or((position, u64::MAX), |song| song.place(position))
}

impl SessionAudio {
    #[nonblocking]
    pub fn rate_hz(&self) -> u32 {
        self.rate.as_hz()
    }

    #[nonblocking]
    pub fn raise(&self, fault: Fault) {
        self.faults.raise(fault);
    }

    /// Processes `frames` of planar audio. `outputs` is silent after a fault.
    #[nonblocking]
    pub fn process(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        frames: usize,
        time: BlockTime,
    ) {
        if self.sleep.slept(time.sleep_offset_ns) {
            self.faults.raise(Fault::Slept);
        }
        if self.faults.get().is_some() {
            for out in outputs.iter_mut() {
                out.fill(0.0);
            }
            self.tap.punch_out();
            self.starting = None;
            self.probe = Probe::Idle;
            self.shared.tone_on.store(false, Ordering::Release);
            self.publish();
            return;
        }
        self.apply_commands();
        self.watch_inputs(inputs, frames);
        self.meters.inputs(inputs, frames);

        let position = self.position;
        let mut start = 0;
        let mut moved = 0;
        while start < frames {
            let mut n = (frames - start).min(self.chunk);
            // The transport starts on the frame the count-in ends.
            if let Some(left) = self.counting_in() {
                n = n.min(usize::try_from(left).unwrap_or(n));
            }
            moved += self.chunk(inputs, outputs, start, n, time);
            start += n;
        }
        if frames > 0 {
            self.waiting = self.playing && moved == 0;
        }
        // The frames that moved the position are the block's last.
        let still = if moved > 0 { frames - moved } else { 0 };
        self.shared.clock.write([
            position,
            time.host_ns.saturating_add(self.nanoseconds(still)),
            u64::from(self.playing),
            u64::from(self.waiting),
        ]);
        for out in outputs.iter_mut() {
            if let Some(rest) = out.get_mut(frames..) {
                rest.fill(0.0);
            }
        }
        self.meters.outputs(outputs, frames);
        self.faults.ran();
        self.publish();
    }

    #[nonblocking]
    fn nanoseconds(&self, frames: usize) -> u64 {
        frames as u64 * 1_000_000_000 / u64::from(self.rate.as_hz())
    }

    #[nonblocking]
    fn publish(&mut self) {
        self.shared.waiting.store(self.waiting, Ordering::Relaxed);
        if let Some(song) = self.song.as_ref() {
            self.shared
                .song_underruns
                .store(song.underrun_frames(), Ordering::Relaxed);
        }
        self.shared.position.store(self.position, Ordering::Relaxed);
        self.shared.playing.store(self.playing, Ordering::Relaxed);
        self.shared
            .recording
            .store(self.tap.is_recording(), Ordering::Release);
        // After `recording`, for `SessionController::service_capture`.
        self.shared
            .starting
            .store(self.starting.is_some(), Ordering::Release);
        self.shared
            .count_in
            .store(self.counting_in().unwrap_or(0), Ordering::Relaxed);
        self.shared.workgroup_threads.store(
            self.graph.scheduler().workgroup_joined_workers() as u64,
            Ordering::Relaxed,
        );
    }

    /// Swaps in the latest song, once the one before it has faded out.
    #[nonblocking]
    fn take_song(&mut self) {
        if self.songs.is_empty() {
            return;
        }
        // Whichever song there is next has yet to move.
        self.waiting = self.playing;
        if let Some(song) = self.song.as_mut() {
            if !song.is_silent() {
                if !self.song_leaving {
                    self.song_leaving = true;
                    song.stop();
                }
                return;
            }
        }
        self.song_leaving = false;
        self.songs.take_latest(&mut self.song);
        self.shared.song_underruns.store(0, Ordering::Relaxed);
        let plays = self.playing && self.counting_in().is_none();
        if let Some(song) = self.song.as_mut() {
            song.locate(self.position);
            self.position = song.position();
            if plays {
                song.play();
            }
        }
    }

    /// Frames left of a count-in, if one is running.
    #[nonblocking]
    fn counting_in(&self) -> Option<u64> {
        self.starting
            .as_ref()
            .map(|s| s.count_in)
            .filter(|&n| n > 0)
    }

    #[nonblocking]
    fn play_song_and_voices(&mut self) {
        if let Some(song) = (*self.song).as_mut().filter(|_| !self.song_leaving) {
            song.play();
        }
        for voice in self.voices.iter_mut() {
            voice.resume();
        }
    }

    #[nonblocking]
    fn halt(&mut self) {
        self.playing = false;
        self.waiting = false;
        if let Some(song) = self.song.as_mut() {
            song.stop();
        }
        for voice in self.voices.iter_mut() {
            voice.pause();
        }
    }

    #[nonblocking]
    fn locate(&mut self, frame: u64) {
        self.position = frame;
        if let Some(song) = self.song.as_mut() {
            song.locate(frame);
            self.position = song.position();
            self.waiting = self.playing;
        }
        self.graph.reset();
        for voice in self.voices.iter_mut() {
            voice.locate(frame);
            if self.playing {
                voice.resume();
            }
        }
    }

    /// Stops a take that was to start, and the transport with it.
    #[nonblocking]
    fn cancel_start(&mut self) {
        if self.starting.take().is_some() {
            self.halt();
            self.refuse_take();
        }
    }

    #[nonblocking]
    fn refuse_take(&self) {
        self.shared
            .refused_punch_ins
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Starts the armed take at `position`, or counts a refusal.
    #[nonblocking]
    fn begin_take(&mut self, revision: u64, needs_mute: bool) -> bool {
        // The controller checked this; refuse rather than record with open
        // speakers should that ever be wrong.
        let safe =
            self.monitor.applied_now() >= revision && (!needs_mute || self.monitor.muted_now());
        let begun = safe && self.tap.punch_in(self.position);
        if begun {
            // Visible to the controller before the command count.
            self.shared.recording.store(true, Ordering::Release);
        } else {
            self.refuse_take();
        }
        begun
    }

    #[nonblocking]
    fn apply_commands(&mut self) {
        self.tempo_maps.take_latest(&mut self.tempo_map);
        self.new_cues.take_latest(&mut self.cues);
        self.new_live.take_latest(&mut self.live);
        self.take_song();
        let mut done = 0;
        while let Some(command) = self.commands.try_pop() {
            match command {
                Command::Play => {
                    // Until the song has moved it is not known to be ready.
                    self.waiting |= !self.playing && self.song.is_some();
                    self.playing = true;
                    // Else the end of the count-in does it.
                    if self.counting_in().is_none() {
                        self.play_song_and_voices();
                    }
                }
                Command::Stop => {
                    self.cancel_start();
                    self.halt();
                }
                Command::Locate(frame) => {
                    self.cancel_start();
                    self.locate(frame);
                }
                Command::Bpm(bpm) => self.click.set_bpm(bpm),
                Command::PunchIn {
                    revision,
                    needs_mute,
                } => {
                    // Not before the song moves: the take would start early.
                    if self.waiting {
                        self.refuse_take();
                    } else {
                        self.begin_take(revision, needs_mute);
                    }
                }
                Command::PunchOut => {
                    self.cancel_start();
                    self.tap.punch_out();
                }
                Command::Start {
                    take,
                    from,
                    count_in,
                } => {
                    if self.playing {
                        if take.is_some() {
                            self.refuse_take();
                        }
                    } else {
                        self.locate(from);
                        self.starting = Some(Starting { take, count_in });
                        self.playing = true;
                        self.waiting = true;
                        if count_in == 0 {
                            self.play_song_and_voices();
                        }
                    }
                }
                Command::Tone {
                    outputs,
                    hz,
                    amplitude,
                    frames,
                } => {
                    self.probe = Probe::Tone {
                        outputs,
                        tone: Tone::new(self.rate, hz, amplitude, frames),
                    };
                    self.shared.tone_on.store(true, Ordering::Release);
                }
                Command::Ping {
                    outputs,
                    input,
                    amplitude,
                    seq,
                } => {
                    self.ping_table = ping_signal(amplitude);
                    self.probe = Probe::Ping {
                        outputs,
                        input,
                        elapsed: 0,
                        seq,
                    };
                    self.shared.tone_on.store(false, Ordering::Release);
                }
                Command::StopProbe => match &mut self.probe {
                    Probe::Tone { tone, .. } => tone.stop(),
                    _ => self.probe = Probe::Idle,
                },
            }
            done += 1;
        }
        if done > 0 {
            // Before the count, for `SessionController::settled`.
            self.shared.waiting.store(self.waiting, Ordering::Relaxed);
            self.shared.playing.store(self.playing, Ordering::Relaxed);
            self.shared.position.store(self.position, Ordering::Relaxed);
            self.shared
                .starting
                .store(self.starting.is_some(), Ordering::Release);
            self.shared.commands_done.fetch_add(done, Ordering::Release);
        }
    }

    /// Notes which inputs carry a signal, to recognise a denied microphone
    /// permission (all zeros).
    #[nonblocking]
    fn watch_inputs(&mut self, inputs: &[&[f32]], frames: usize) {
        let mut live = self.shared.live_inputs.load(Ordering::Relaxed);
        for (ch, input) in inputs.iter().enumerate().take(MAX_MONITOR_CHANNELS) {
            if live & (1 << ch) == 0 && input.iter().take(frames).any(|&s| s != 0.0) {
                live |= 1 << ch;
            }
        }
        self.shared.live_inputs.store(live, Ordering::Relaxed);
        self.shared
            .input_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
    }

    /// Returns by how many frames the transport moved: the last ones.
    #[nonblocking]
    fn chunk(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        start: usize,
        n: usize,
        time: BlockTime,
    ) -> usize {
        let raw: [&[f32]; MAX_MONITOR_CHANNELS] = std::array::from_fn(|ch| {
            inputs
                .get(ch)
                .and_then(|c| c.get(start..c.len().min(start + n)))
                .unwrap_or(&[])
        });
        // 1. What a take records.
        let chosen: [&[f32]; MAX_MONITOR_CHANNELS] = std::array::from_fn(|i| {
            self.capture_inputs
                .get(i)
                .and_then(|&ch| raw.get(ch).copied())
                .unwrap_or(&[])
        });
        let counting = self.counting_in();

        // 2. Streamed voices through the graph to the playback bus.
        let voice_count = self.voices.len();
        let chunk = self.chunk;
        for (voice, pair) in self
            .voices
            .iter_mut()
            .zip(self.voice_buffer.chunks_exact_mut(2 * chunk))
        {
            let (left, right) = pair.split_at_mut(chunk);
            if let (Some(left), Some(right)) = (left.get_mut(..n), right.get_mut(..n)) {
                voice.render(&mut [left, right], n);
            }
        }
        {
            let mut channels = self.voice_buffer.chunks_exact(chunk);
            let graph_in: [&[f32]; 2 * MAX_SESSION_VOICES] =
                std::array::from_fn(|_| channels.next().and_then(|c| c.get(..n)).unwrap_or(&[]));
            let [left, right] = &mut self.playback;
            if let (Some(left), Some(right)) = (left.get_mut(..n), right.get_mut(..n)) {
                self.graph.process_block(
                    graph_in.get(..2 * voice_count).unwrap_or(&[]),
                    &mut [left, right],
                    n,
                );
            }
        }

        // 3. The song, which says how far the transport moves.
        let mut next = self.position;
        if let Some(song) = self.song.as_mut() {
            let [left, right] = &mut self.song_buffer;
            if let (Some(left), Some(right)) = (left.get_mut(..n), right.get_mut(..n)) {
                song.process(left, right, n);
                for (bus, side) in self.playback.iter_mut().zip([left, right]) {
                    for (sum, s) in bus.iter_mut().zip(side.iter()) {
                        *sum += s;
                    }
                }
            }
            next = song.position();
        } else if self.playing && counting.is_none() {
            next = next.saturating_add(n as u64);
        }
        let moved = (next.saturating_sub(self.position) as usize).min(n);

        // 4. Capture. A take that starts with the transport has the frames that
        // move it, so its first is the one heard at its place.
        let starting = if moved > 0 {
            self.starting.take()
        } else {
            None
        };
        if let Some(start) = starting.and_then(|s| s.take) {
            if self.begin_take(start.revision, start.needs_mute) {
                let moving: [&[f32]; MAX_MONITOR_CHANNELS] = std::array::from_fn(|i| {
                    let input = chosen.get(i).and_then(|c| c.get(n - moved..));
                    input.unwrap_or(&[])
                });
                self.tap.push(&moving, moved);
            } else {
                self.halt();
            }
        } else if self.tap.is_recording() {
            self.tap.push(&chosen, n);
        }

        // 5. Click, for the frames that move it, or before them the count-in.
        if let Some(click) = self.click_buffer.get_mut(..n) {
            let (still, moving) = click.split_at_mut(n - moved);
            still.fill(0.0);
            match self.tempo_map.as_ref() {
                Some(map) if counting.is_some() => {
                    let from = self.position as i64 - counting.unwrap_or(0) as i64;
                    self.map_click.render(map, from, still);
                }
                _ if moving.is_empty() => {}
                Some(map) => {
                    let mut done = 0;
                    while done < moving.len() {
                        let (frame, run) = place(&self.song, self.position + done as u64);
                        let n = usize::try_from(run).map_or(moving.len(), |run| run.max(1));
                        let end = moving.len().min(done.saturating_add(n));
                        if let Some(moving) = moving.get_mut(done..end) {
                            self.map_click.render(map, frame as i64, moving);
                        }
                        done = end;
                    }
                }
                None => self.click.process(self.position, moving),
            }
        }

        // The section cues go along with it.
        if let Some(heard) = self.cue_buffer.get_mut(..n) {
            heard.fill(0.0);
            let cues = self.cues.as_ref().as_ref();
            let (still, moving) = heard.split_at_mut(n - moved);
            match counting {
                Some(left) => {
                    let from = self.position as i64 - left as i64;
                    self.cue_voice.render(cues, from, still);
                }
                None => self.cue_voice.rest(cues, still),
            }
            let mut done = 0;
            while done < moving.len() {
                let (frame, run) = place(&self.song, self.position + done as u64);
                let n = usize::try_from(run).map_or(moving.len(), |run| run.max(1));
                let end = moving.len().min(done.saturating_add(n));
                if let Some(moving) = moving.get_mut(done..end) {
                    self.cue_voice.render(cues, frame as i64, moving);
                }
                done = end;
            }
        }

        // 6. MIDI.
        let offset_ns = self.nanoseconds(start);
        let mut events: &[BlockMidiEvent] = &[];
        if let Some(midi) = self.midi.as_mut() {
            let anchor = ClockAnchor {
                host_ns: time.host_ns.saturating_add(offset_ns),
                sample_time: self.device_frames,
            };
            events = midi.collect(anchor, self.device_frames, n);
            for &event in events {
                if self.midi_out.try_push(event).is_err() {
                    self.shared.midi_dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        // What is played on the keyboards, on top of the song.
        if let Some(live) = self.live.as_mut() {
            let [left, right] = &mut self.playback;
            let mut done = 0;
            while done < n {
                let into = done.saturating_sub(n - moved);
                let moving = done >= n - moved;
                let (frame, run) = self::place(&self.song, self.position + into as u64);
                let end = if moving {
                    let run = usize::try_from(run).map_or(n, |run| run.max(1));
                    n.min(done.saturating_add(run))
                } else {
                    n - moved
                };
                if let (Some(left), Some(right)) =
                    (left.get_mut(done..end), right.get_mut(done..end))
                {
                    let place = LivePlace {
                        offset: done,
                        frame,
                        moving,
                    };
                    live.process(place, events, left, right);
                }
                done = end;
            }
        }

        // Where a loop starts over within a block, that is noted with the next.
        let (place, _) = place(&self.song, self.position);
        if let Some(kept) = self.retrospective.as_mut() {
            let live = self.live.as_ref().as_ref();
            kept.heard_live(live.and_then(|live| live.late()));
            kept.push(&chosen, events, n, moved, place);
        }

        // 7. Test signal.
        let probe_outputs = self.generate_probe(&raw, n);

        // 8. Monitoring: the only writer of the outputs.
        let count = outputs.len().min(MAX_MONITOR_CHANNELS);
        let mut channels = outputs.iter_mut();
        let mut out: [&mut [f32]; MAX_MONITOR_CHANNELS] = std::array::from_fn(|_| {
            channels
                .next()
                .and_then(|c| {
                    let end = c.len().min(start + n);
                    c.get_mut(start..end)
                })
                .unwrap_or_default()
        });
        let [left, right] = &self.playback;
        self.monitor.process_with_probe(
            MonitorBlock {
                inputs: &raw,
                playback: &[left.get(..n).unwrap_or(&[]), right.get(..n).unwrap_or(&[])],
                click: self.click_buffer.get(..n).unwrap_or(&[]),
                cues: self.cue_buffer.get(..n).unwrap_or(&[]),
            },
            probe_outputs.map(|outputs| MonitorProbe {
                outputs,
                signal: self.probe_buffer.get(..n).unwrap_or(&[]),
            }),
            out.get_mut(..count).unwrap_or_default(),
            n,
        );

        self.position = next;
        self.device_frames += n as u64;
        if let Some(start) = self.starting.as_mut().filter(|s| s.count_in > 0) {
            start.count_in = start.count_in.saturating_sub(n as u64);
            if start.count_in == 0 {
                self.play_song_and_voices();
            }
        }
        moved
    }

    /// Fills the probe buffer and records the ping's return. Returns the
    /// outputs the probe drives.
    #[nonblocking]
    fn generate_probe(&mut self, raw: &[&[f32]], n: usize) -> Option<u64> {
        let buffer = self.probe_buffer.get_mut(..n)?;
        match &mut self.probe {
            Probe::Idle => None,
            Probe::Tone { outputs, tone } => {
                for s in buffer.iter_mut() {
                    *s = tone.next_sample();
                }
                let outputs = *outputs;
                if tone.finished() {
                    self.probe = Probe::Idle;
                    self.shared.tone_on.store(false, Ordering::Release);
                }
                Some(outputs)
            }
            Probe::Ping {
                outputs,
                input,
                elapsed,
                seq,
            } => {
                for (i, s) in buffer.iter_mut().enumerate() {
                    *s = self.ping_table.get(*elapsed + i).copied().unwrap_or(0.0);
                }
                // Output frame and input frame of this block share an index:
                // the delay found is the round trip.
                let take = n.min(self.ping_frames - *elapsed);
                if let Some(x) = raw.get(*input).and_then(|c| c.get(..take)) {
                    self.ping_ring.write(x);
                }
                *elapsed += take;
                let (outputs, seq, done) = (*outputs, *seq, *elapsed >= self.ping_frames);
                if done {
                    self.probe = Probe::Idle;
                    self.shared.ping_done.store(seq, Ordering::Release);
                }
                Some(outputs)
            }
        }
    }
}

impl Drop for SessionAudio {
    fn drop(&mut self) {
        // The tap punches out as it drops.
        self.shared.recording.store(false, Ordering::Release);
        self.shared.starting.store(false, Ordering::Release);
    }
}

impl SessionController {
    fn send(&mut self, command: Command) -> Result<u64, SessionError> {
        self.commands
            .try_push(command)
            .map_err(|_| SessionError::Busy)?;
        self.sent += 1;
        Ok(self.sent)
    }

    fn done(&self, command: u64) -> bool {
        self.shared.commands_done.load(Ordering::Acquire) >= command
    }

    pub fn play(&mut self) -> Result<(), SessionError> {
        self.send(Command::Play).map(drop)
    }

    pub fn stop(&mut self) -> Result<(), SessionError> {
        self.send(Command::Stop).map(drop)
    }

    pub fn locate(&mut self, frame: u64) -> Result<(), SessionError> {
        self.send(Command::Locate(frame)).map(drop)
    }

    /// The click's tempo while it follows no map.
    pub fn set_bpm(&mut self, bpm: f64) -> Result<(), SessionError> {
        self.send(Command::Bpm(bpm)).map(drop)
    }

    /// Makes the click follow `map` from the next block on, or with `None` its
    /// own steady tempo again. The map's sample rate must be the session's.
    pub fn set_tempo_map(&mut self, map: Option<TempoMap>) -> Result<(), SessionError> {
        if map.as_ref().is_some_and(|m| m.sample_rate() != self.rate) {
            return Err(SessionError::WrongRate);
        }
        self.tempo_maps.publish(map).map_err(|_| SessionError::Busy)
    }

    /// Announces the sections in the headphones, and only there, from the next
    /// block on; `None` announces nothing. Built from the map of
    /// [`SessionController::set_tempo_map`], at the session's sample rate.
    pub fn set_section_cues(&mut self, cues: Option<SectionCues>) -> Result<(), SessionError> {
        if cues.as_ref().is_some_and(|c| c.sample_rate() != self.rate) {
            return Err(SessionError::WrongRate);
        }
        self.cues.publish(cues).map_err(|_| SessionError::Busy)
    }

    /// Plays `song` with the transport from the next block on, or with `None`
    /// nothing. One that is sounding fades out first. Gives the song back if the
    /// audio thread has not taken earlier ones; try again later.
    pub fn set_song(&mut self, song: SessionSong) -> Result<(), SessionSong> {
        let has_song = song.is_some();
        self.songs.publish(song)?;
        self.has_song = has_song;
        Ok(())
    }

    /// Has `live` play the MIDI keyboards from the next block on, or with `None`
    /// nothing. The one before stops at once, so set one up for good and let it
    /// see to its own changes.
    pub fn set_live(&mut self, live: SessionLive) -> Result<(), SessionError> {
        self.live.publish(live).map_err(|_| SessionError::Busy)
    }

    /// Frees songs the audio thread has finished with. Call it now and then.
    pub fn free_songs(&mut self) {
        self.songs.collect_garbage();
    }

    /// Settings in force (or queued for the next block).
    pub fn settings(&self) -> Option<&MonitorSettings> {
        self.monitor.settings()
    }

    pub fn set_monitored(&mut self, channel: usize, on: bool) -> Result<(), SessionError> {
        self.monitor
            .set_monitored(channel, on)
            .map_err(SessionError::Monitor)
    }

    /// Takes every input out of the software mix in one update, so a full
    /// queue delays all of them or none.
    pub fn stop_monitoring(&mut self) -> Result<(), SessionError> {
        self.monitor
            .update(|s| s.inputs.iter_mut().for_each(|i| i.monitored = false))
            .map_err(SessionError::Monitor)
    }

    pub fn set_mode(&mut self, mode: MonitoringMode) -> Result<(), SessionError> {
        self.monitor.set_mode(mode).map_err(SessionError::Monitor)
    }

    pub fn set_click_routing(&mut self, click: ClickRouting) -> Result<(), SessionError> {
        self.monitor
            .update(|s| s.click = click)
            .map_err(SessionError::Monitor)
    }

    pub fn set_tilt(&self, tilt: f32) {
        self.monitor.set_tilt(tilt);
    }

    pub fn set_reverb_level(&self, level: f32) {
        self.monitor.set_reverb_level(level);
    }

    /// Replaces the playback graph. Its inputs are the voices only.
    pub fn publish_graph(&mut self, spec: &GraphSpec) -> Result<GraphReport, GraphPublishError> {
        self.graph.publish(spec)
    }

    pub fn status(&self) -> SessionStatus {
        SessionStatus {
            fault: self.faults.get(),
            monitor: self.monitor.status(),
            position: self.shared.position.load(Ordering::Relaxed),
            playing: self.shared.playing.load(Ordering::Relaxed),
            recording: self.shared.recording.load(Ordering::Acquire),
            overloads: self.faults.overloads(),
            callbacks: self.faults.callbacks(),
            refused_punch_ins: self.shared.refused_punch_ins.load(Ordering::Relaxed),
            live_inputs: self.shared.live_inputs.load(Ordering::Relaxed),
            input_frames: self.shared.input_frames.load(Ordering::Relaxed),
            midi_dropped: self.shared.midi_dropped.load(Ordering::Relaxed),
            song_underruns: self.shared.song_underruns.load(Ordering::Relaxed),
            workgroup_threads: self.shared.workgroup_threads.load(Ordering::Relaxed) as usize,
        }
    }

    /// The last block's transport clock; `None` if the audio thread was
    /// writing it for the whole time.
    pub fn transport_clock(&self) -> Option<TransportClock> {
        let [frame, host_ns, playing, waiting] = self.shared.clock.read()?;
        Some(TransportClock {
            frame,
            host_ns,
            playing: playing != 0,
            waiting: waiting != 0,
        })
    }

    /// Whether a take is armed, punched in, or punched out and not disarmed,
    /// or the inputs are armed for the latch test.
    pub fn armed(&self) -> bool {
        self.take != Take::Disarmed
            || self
                .monitor
                .settings()
                .is_some_and(|s| s.inputs.iter().any(|i| i.armed))
    }

    /// Whether punch-in was sent and punch-out was not.
    pub fn punched_in(&self) -> bool {
        matches!(self.take, Take::In { .. })
    }

    /// Whether the take file is armed and was never punched in.
    pub fn awaiting_punch_in(&self) -> bool {
        matches!(self.take, Take::Armed { .. })
    }

    /// Whether there is a take file that is not finalized or removed.
    pub fn has_take_file(&self) -> bool {
        self.writer.has_file()
    }

    /// Frames lost to a full capture ring since the session started.
    pub fn capture_dropped_frames(&self) -> u64 {
        self.writer.dropped_frames()
    }

    /// Takes what was played without recording, if the session keeps it. Clone
    /// it to another thread to copy and write there.
    pub fn retrospective(&self) -> Option<&RetrospectiveReader> {
        self.retrospective.as_ref()
    }

    /// Shared with device listeners, which raise faults on it.
    pub fn faults(&self) -> Arc<FaultCell> {
        Arc::clone(&self.faults)
    }

    /// The next MIDI event the audio thread placed.
    pub fn next_midi_event(&mut self) -> Option<BlockMidiEvent> {
        self.midi.try_pop()
    }

    /// Opens the take file and record-arms every captured input. On any error
    /// nothing is armed for this take, and punch-in stays refused.
    pub fn arm(&mut self, path: impl AsRef<Path>, spec: &WavSpec) -> Result<(), RecordError> {
        if let Some(fault) = self.faults.get() {
            return Err(RecordError::Faulted(fault));
        }
        if self.missing_capture_input {
            return Err(RecordError::MissingCaptureInput);
        }
        if self.capture_inputs.is_empty() {
            return Err(RecordError::NoCaptureInputs);
        }
        match self.take {
            Take::Disarmed => {}
            Take::Out { command } if self.done(command) => {}
            _ => return Err(RecordError::AlreadyArmed),
        }
        self.writer.arm(path, spec).map_err(RecordError::Wav)?;
        if let Err(e) = self.set_captured_armed(true) {
            // Best effort: the file is empty and the take never started.
            let _ = self.writer.disarm();
            return Err(RecordError::Monitor(e));
        }
        self.take = Take::Armed {
            revision: self.monitor.revision(),
        };
        Ok(())
    }

    /// Arms the captured inputs without a take file, for the latch test.
    pub fn arm_without_recording(&mut self) -> Result<(), RecordError> {
        if self.take != Take::Disarmed {
            return Err(RecordError::AlreadyArmed);
        }
        self.set_captured_armed(true).map_err(RecordError::Monitor)
    }

    fn set_captured_armed(&mut self, armed: bool) -> Result<(), MonitorError> {
        let inputs = &self.capture_inputs;
        self.monitor.update(|s| {
            for &ch in inputs {
                if let Some(input) = s.inputs.get_mut(ch) {
                    input.armed = armed;
                }
            }
        })
    }

    /// Whether any captured input could be picking up the speakers.
    fn captures_a_microphone(&self) -> bool {
        self.monitor.settings().is_some_and(|s| {
            self.capture_inputs
                .iter()
                .any(|&ch| s.inputs.get(ch).is_some_and(|i| i.kind.can_feed_back()))
        })
    }

    /// Starts the armed take at the transport position. See the module
    /// documentation for when this is refused.
    pub fn punch_in(&mut self) -> Result<(), RecordError> {
        let (revision, needs_mute) = self.ready_to_record()?;
        // A take starts at the transport position, so the song must be moving.
        if self.has_song && !self.settled() {
            return Err(RecordError::NotApplied);
        }
        self.send_take(Command::PunchIn {
            revision,
            needs_mute,
        })
    }

    /// Starts the armed take together with the transport, which must stand
    /// still, at frame `from`: after `count_in` frames in which only the click
    /// runs, towards `from`, if there is a tempo map. The take's first frame is
    /// the one captured as the transport moves off `from`. Stop, locate and
    /// punch-out before that call it off, which [`Self::service_capture`] then
    /// reports as refused; the take stays armed. Refused like
    /// [`Self::punch_in`], and until earlier commands are done.
    pub fn start_take(&mut self, from: u64, count_in: u64) -> Result<(), RecordError> {
        let (revision, needs_mute) = self.ready_to_record()?;
        if !self.settled() || self.shared.playing.load(Ordering::Relaxed) {
            return Err(RecordError::NotApplied);
        }
        self.send_take(Command::Start {
            take: Some(Armed {
                revision,
                needs_mute,
            }),
            from,
            count_in,
        })
    }

    /// As [`Self::start_take`], without a take: nothing need be armed. Once the
    /// session is [`Self::settled`] and plays, it is under way.
    pub fn start_counted(&mut self, from: u64, count_in: u64) -> Result<(), SessionError> {
        if !self.settled() || self.shared.playing.load(Ordering::Relaxed) {
            return Err(SessionError::Busy);
        }
        let take = None;
        self.send(Command::Start {
            take,
            from,
            count_in,
        })
        .map(drop)
    }

    /// Whether the audio thread has done all it was told, and the transport is
    /// not waiting for the song.
    pub fn settled(&self) -> bool {
        self.done(self.sent) && !self.shared.waiting.load(Ordering::Relaxed)
    }

    /// Frames of count-in still to come before a take starts.
    pub fn count_in_frames(&self) -> u64 {
        self.shared.count_in.load(Ordering::Relaxed)
    }

    fn send_take(&mut self, command: Command) -> Result<(), RecordError> {
        let command = self.send(command).map_err(|_| RecordError::Busy)?;
        self.take = Take::In { command };
        Ok(())
    }

    /// The arm's revision and whether the speakers must stay muted, once both
    /// are in force.
    fn ready_to_record(&self) -> Result<(u64, bool), RecordError> {
        if let Some(fault) = self.faults.get() {
            return Err(RecordError::Faulted(fault));
        }
        let Take::Armed { revision } = self.take else {
            return Err(RecordError::NotArmed);
        };
        // A disarm that failed halfway has given up the file.
        if !self.writer.awaits_punch_in() {
            return Err(RecordError::NotArmed);
        }
        if self.monitor.applied_revision() < revision {
            return Err(RecordError::NotApplied);
        }
        let needs_mute = self.captures_a_microphone();
        if needs_mute && !self.monitor.status().fully_muted {
            return Err(RecordError::NotMuted);
        }
        Ok((revision, needs_mute))
    }

    /// Ends the take. Also valid after a fault.
    pub fn punch_out(&mut self) -> Result<(), RecordError> {
        if !matches!(self.take, Take::In { .. }) {
            return Err(RecordError::NotArmed);
        }
        let command = self
            .send(Command::PunchOut)
            .map_err(|_| RecordError::Busy)?;
        self.take = Take::Out { command };
        Ok(())
    }

    /// Disarms the captured inputs. Refused while recording: punch out and
    /// wait for the audio thread to take it. Can be repeated if it fails.
    pub fn disarm(&mut self) -> Result<(), RecordError> {
        let faulted = self.faults.get().is_some();
        let recording = self.shared.recording.load(Ordering::Acquire);
        let pending = match self.take {
            Take::In { .. } => !faulted || recording,
            // A faulted or removed device takes no more commands.
            Take::Out { command } => recording || !(faulted || self.done(command)),
            Take::Disarmed | Take::Armed { .. } => false,
        };
        if pending {
            return Err(RecordError::Recording);
        }
        // Also a take called off before it began. Not one that is armed no
        // more, as after a disarm that failed below.
        if matches!(self.take, Take::Armed { .. } | Take::Out { .. })
            && self.writer.awaits_punch_in()
        {
            self.writer.disarm().map_err(RecordError::Wav)?;
        }
        self.set_captured_armed(false)
            .map_err(RecordError::Monitor)?;
        self.take = Take::Disarmed;
        Ok(())
    }

    /// Writes captured audio to disk; call every few milliseconds while a take
    /// runs. Returns the file layout once the take is finalized.
    pub fn service_capture(&mut self) -> Result<Option<WavLayout>, RecordError> {
        match self.writer.service().map_err(RecordError::Wav)? {
            CaptureStatus::Finished(layout) => Ok(Some(layout)),
            CaptureStatus::Running(_) => {
                let sent = match self.take {
                    // Refused, or called off before it began. Without a file
                    // waiting, it is over: writing it failed.
                    Take::In { command } | Take::Out { command }
                        if self.writer.awaits_punch_in() =>
                    {
                        Some(command)
                    }
                    _ => None,
                };
                if let Some(command) = sent {
                    if self.done(command)
                        && !self.shared.starting.load(Ordering::Acquire)
                        && !self.shared.recording.load(Ordering::Acquire)
                        && self.faults.get().is_none()
                    {
                        self.take = Take::Armed {
                            revision: self.monitor.revision(),
                        };
                        return Err(RecordError::Refused);
                    }
                }
                Ok(None)
            }
        }
    }

    fn output_mask(&self, outputs: &[usize]) -> Result<u64, SessionError> {
        outputs.iter().try_fold(0, |mask, &ch| {
            if ch < self.num_outputs {
                Ok(mask | 1 << ch)
            } else {
                Err(SessionError::ChannelOutOfRange)
            }
        })
    }

    /// Plays a sine on `outputs` for `frames`, faded in and out, never above
    /// -20 dBFS.
    pub fn start_tone(
        &mut self,
        outputs: &[usize],
        hz: f64,
        amplitude: f32,
        frames: u64,
    ) -> Result<(), SessionError> {
        let outputs = self.output_mask(outputs)?;
        // Set before sending: afterwards it could overwrite the audio thread's
        // "finished".
        let was_on = self.shared.tone_on.swap(true, Ordering::AcqRel);
        let sent = self.send(Command::Tone {
            outputs,
            hz,
            amplitude: amplitude.clamp(0.0, MAX_PROBE_LEVEL),
            frames,
        });
        // Only ever clear it here, so an earlier tone that has just finished
        // stays finished.
        if sent.is_err() && !was_on {
            self.shared.tone_on.store(false, Ordering::Release);
        }
        sent.map(drop)
    }

    pub fn tone_playing(&self) -> bool {
        self.shared.tone_on.load(Ordering::Acquire)
    }

    /// Fades the tone out, or cancels a ping.
    pub fn stop_probe(&mut self) -> Result<(), SessionError> {
        self.send(Command::StopProbe).map(drop)
    }

    /// Sends one ping to `output` and records `input`. Collect the recording
    /// with [`Self::ping_capture`] and search it with [`detect_ping`].
    pub fn start_ping(
        &mut self,
        output: usize,
        input: usize,
        amplitude: f32,
    ) -> Result<(), SessionError> {
        let outputs = self.output_mask(&[output])?;
        if input >= self.num_inputs {
            return Err(SessionError::ChannelOutOfRange);
        }
        let stale = self.ping.available_read();
        self.ping.skip(stale);
        self.send(Command::Ping {
            outputs,
            input,
            amplitude,
            seq: self.ping_seq + 1,
        })?;
        self.ping_seq += 1;
        Ok(())
    }

    /// The recording of the last ping, once complete (and only once).
    pub fn ping_capture(&mut self) -> Option<Vec<f32>> {
        if self.ping_seq == 0 || self.shared.ping_done.load(Ordering::Acquire) != self.ping_seq {
            return None;
        }
        let mut out = vec![0.0; self.ping.available_read()];
        if out.is_empty() {
            return None;
        }
        let read = self.ping.read(&mut out);
        out.truncate(read);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_that_could_not_be_written_can_be_punched_out_and_disarmed() {
        let config = SessionConfig {
            capture_inputs: vec![0],
            chunk_frames: 64,
            ..SessionConfig::new(SampleRate::Hz48000, 1, 2)
        };
        let mut settings = MonitorSettings::new(1, 2);
        settings.inputs[0].kind = crate::monitor::InputKind::Line;
        let (mut callback, mut ctl) =
            build_session(config, settings, Vec::new(), None).expect("session");
        let mut run = || {
            let mut input = [0.1_f32; 64];
            let mut output = [0.0_f32; 128];
            let buffer = |channels: u32, data: &mut [f32]| HalBuffer {
                channels,
                byte_size: (data.len() * 4) as u32,
                data: data.as_mut_ptr().cast(),
            };
            let inputs = [buffer(1, &mut input)];
            let mut outputs = [buffer(2, &mut output)];
            // SAFETY: the buffers outlive the call.
            unsafe { callback.render(&inputs, &mut outputs, BlockTime::default()) };
        };
        let path =
            std::env::temp_dir().join(format!("tonewood_unwritten_{}.wav", std::process::id()));
        let spec = WavSpec::new(SampleRate::Hz48000, 1, tonewood_dsp::WavBitDepth::Float32);
        ctl.arm(&path, &spec).expect("arm");
        run();
        ctl.punch_in().expect("punch in");
        run();
        ctl.writer.fail_write_after_frames = Some(0);
        assert!(matches!(ctl.service_capture(), Err(RecordError::Wav(_))));
        ctl.writer.fail_write_after_frames = None;
        run();
        // It is over, not armed again.
        assert!(matches!(ctl.service_capture(), Ok(None)));
        assert!(!ctl.awaiting_punch_in());
        ctl.punch_out().expect("punch out");
        run();
        ctl.disarm().expect("disarm");
        std::fs::remove_file(&path).expect("the take that failed");
        ctl.arm(&path, &spec).expect("arm again");
        ctl.disarm().expect("disarm");
    }
}
