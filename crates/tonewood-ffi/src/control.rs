//! The control thread: the only owner of the device, the session controller
//! and MIDI. The session's own rules decide what is allowed; this only carries
//! commands to them and their answers back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tonewood_dsp::{
    cue_word, ClickRouting, SampleRate, SectionCues, SpokenCues, TempoMap, WavBitDepth, WavError,
    WavSpec,
};
use tonewood_kernel::session::{
    Fault, RecordError, SessionController, SessionError, SessionSong, TransportClock,
};
use tonewood_kernel::{
    midi_input, BlockMidiEvent, InputAlias, IoAliases, LatchReason, MidiMessage, MidiPortInput,
    MonitorError, MonitorSettings, OutputAlias, Played, PortAction, PortId, Retrospective,
    RetrospectiveReader, SourceInfo, MAX_MIDI_PORTS, RESET_CONTROLLERS, RETROSPECTIVE_SECONDS,
};
use tonewood_macos::{Error, HardwareConfig, HardwareSession, MidiHub};
use tonewood_playback::{LiveKeys, LivePart};
use tonewood_project::model::{MODULATION_WHEEL, SUSTAIN_PEDAL};
use tonewood_project::{PlayedControl, PlayedKey, PlayedKeys, Timeline};

use crate::bridge::{empty_status, BridgeOptions, Command, Shared};
use crate::player::{Audio, Failure, Key, Loader, News, Opening, SongRef};
use crate::publish::{event, Lists};
use crate::sim::{self, SimConfig, SimDevice};
use crate::types::*;

/// The highest beat that is counted aloud.
const MOST_COUNTED: u32 = 32;
const TICK: Duration = Duration::from_millis(3);
/// How often a hardware device is examined for changes it did not announce.
const DEVICE_POLL: Duration = Duration::from_millis(50);
/// How long a punch-in waits for the mute, and a punch-out for the file.
const PUNCH_WAIT: Duration = Duration::from_secs(2);
/// How long closing waits for the audio thread before stopping the device.
const CLOSE_WAIT: Duration = Duration::from_millis(500);

/// A request's outcome: code, values and text.
struct Outcome {
    code: i32,
    values: [u64; 2],
    text: String,
}

fn ok() -> Outcome {
    refused(TONEWOOD_CODE_OK, "")
}

fn refused(code: i32, text: impl ToString) -> Outcome {
    Outcome {
        code,
        values: [0; 2],
        text: text.to_string(),
    }
}

fn not_open() -> Outcome {
    refused(TONEWOOD_CODE_NOT_OPEN, "no device is open")
}

fn reopen_first() -> Outcome {
    refused(
        TONEWOOD_CODE_ALIASES_PENDING,
        "the input or output labels changed; close and reopen the device",
    )
}

/// Whether the table gives any channel another kind or role than the session
/// was built with.
fn labels_differ(aliases: &IoAliases, uid: &str, in_force: &MonitorSettings) -> bool {
    let mut inputs = (0..).zip(&in_force.inputs);
    let mut outputs = (0..).zip(&in_force.outputs);
    inputs.any(|(ch, input)| aliases.input_kind(uid, ch) != input.kind)
        || outputs.any(|(ch, &role)| aliases.output_role(uid, ch) != role)
}

fn timeline_of(song: Option<&SongRef>, rate_hz: u32) -> Result<Option<Timeline>, String> {
    let Some(SongRef { song, .. }) = song else {
        return Ok(None);
    };
    let rate = SampleRate::try_from_hz(rate_hz).map_err(|e| e.to_string())?;
    Timeline::new(song, song.header.active_arrangement, rate).map(Some)
}

/// The tempo of `song`'s active arrangement.
fn map_of(song: Option<&SongRef>, rate_hz: u32) -> Result<Option<TempoMap>, String> {
    let timeline = timeline_of(song, rate_hz)?;
    Ok(timeline.map(|t| t.map().clone()))
}

/// Something the app had the system's voice say.
struct Word {
    samples: Vec<f32>,
    rate_hz: u32,
    /// As last asked for: at this rate, and nothing if it is silent.
    made: Option<(SampleRate, Option<Arc<[f32]>>)>,
}

/// What announces the sections in the headphones.
#[derive(Default)]
struct Announcer {
    kind: u32,
    words: HashMap<String, Word>,
}

impl Announcer {
    fn say(&mut self, text: &str, rate: SampleRate) -> Option<Arc<[f32]>> {
        let word = self.words.get_mut(text)?;
        if !matches!(&word.made, Some((at, _)) if *at == rate) {
            word.made = Some((rate, cue_word(&word.samples, word.rate_hz, rate)));
        }
        word.made.as_ref().and_then(|(_, sound)| sound.clone())
    }

    fn cues(&mut self, song: &SongRef, timeline: &Timeline) -> Option<SectionCues> {
        if self.kind == TONEWOOD_CUES_OFF {
            return None;
        }
        let map = timeline.map();
        let rate = map.sample_rate();
        let mut starts = timeline.section_starts();
        if let Some(looped) = song.looped {
            // What follows a loop is not what comes next.
            starts.retain(|&tick| map.sample_of(tick) < looped.to());
        }
        let spoken = (self.kind == TONEWOOD_CUES_SPOKEN).then(|| SpokenCues {
            names: (timeline.sections().iter())
                .map(|placed| {
                    let section = song.song.section(placed.section)?;
                    self.say(&section.name, rate)
                })
                .collect(),
            counts: (2..=MOST_COUNTED)
                .map(|n| self.say(&n.to_string(), rate))
                .collect(),
        });
        let mut cues = SectionCues::new(map, &starts, spoken.as_ref());
        cues.set_enabled(true);
        Some(cues)
    }
}

fn monitor_code(error: MonitorError) -> i32 {
    match error {
        MonitorError::Busy => TONEWOOD_CODE_BUSY,
        MonitorError::ChannelOutOfRange => TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE,
        _ => TONEWOOD_CODE_MONITOR_ERROR,
    }
}

fn session_error(error: &SessionError) -> Outcome {
    let code = match error {
        SessionError::ChannelOutOfRange => TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE,
        SessionError::Busy => TONEWOOD_CODE_BUSY,
        SessionError::Monitor(e) => monitor_code(*e),
        SessionError::TooManyVoices | SessionError::Graph(_) | SessionError::WrongRate => {
            TONEWOOD_CODE_SESSION_ERROR
        }
    };
    refused(code, error)
}

fn record_error(error: &RecordError) -> Outcome {
    let code = match error {
        RecordError::Faulted(_) => TONEWOOD_CODE_FAULTED,
        RecordError::NoCaptureInputs => TONEWOOD_CODE_NO_CAPTURE_INPUTS,
        RecordError::MissingCaptureInput => TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE,
        RecordError::NotArmed => TONEWOOD_CODE_NOT_ARMED,
        RecordError::AlreadyArmed => TONEWOOD_CODE_ALREADY_ARMED,
        RecordError::NotApplied => TONEWOOD_CODE_NOT_APPLIED,
        RecordError::NotMuted => TONEWOOD_CODE_NOT_MUTED,
        RecordError::Recording => TONEWOOD_CODE_RECORDING,
        RecordError::Refused => TONEWOOD_CODE_REFUSED,
        RecordError::Busy => TONEWOOD_CODE_BUSY,
        RecordError::Monitor(e) => monitor_code(*e),
        RecordError::Wav(WavError::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            TONEWOOD_CODE_FILE_EXISTS
        }
        RecordError::Wav(_) => TONEWOOD_CODE_FILE_ERROR,
    };
    refused(code, error)
}

fn open_error(error: &Error) -> Outcome {
    let code = match error {
        Error::Unsupported => TONEWOOD_CODE_UNSUPPORTED,
        Error::NoSuchDevice(_) => TONEWOOD_CODE_NO_SUCH_DEVICE,
        Error::NoOutputs => TONEWOOD_CODE_NO_OUTPUTS,
        Error::NotAPair => TONEWOOD_CODE_NO_SUCH_DEVICE,
        Error::UnsupportedRate(_) => TONEWOOD_CODE_UNSUPPORTED_RATE,
        Error::UnsupportedFormat => TONEWOOD_CODE_UNSUPPORTED_FORMAT,
        Error::Timeout(_) => TONEWOOD_CODE_TIMEOUT,
        Error::Os { .. } => TONEWOOD_CODE_DEVICE_ERROR,
        Error::Session(e) => return session_error(e),
    };
    refused(code, error)
}

fn fault_code(fault: Fault) -> u32 {
    match fault {
        Fault::DeviceRemoved => TONEWOOD_FAULT_DEVICE_REMOVED,
        Fault::SampleRateChanged => TONEWOOD_FAULT_SAMPLE_RATE_CHANGED,
        Fault::BufferSizeChanged => TONEWOOD_FAULT_BUFFER_SIZE_CHANGED,
        Fault::StreamConfigChanged => TONEWOOD_FAULT_STREAM_CONFIG_CHANGED,
        Fault::FormatChanged => TONEWOOD_FAULT_FORMAT_CHANGED,
        Fault::Slept => TONEWOOD_FAULT_SLEPT,
        Fault::IoStopped => TONEWOOD_FAULT_IO_STOPPED,
        Fault::Stalled => TONEWOOD_FAULT_STALLED,
        Fault::CallbackPanicked => TONEWOOD_FAULT_CALLBACK_PANICKED,
    }
}

fn latch_code(reason: LatchReason) -> u32 {
    match reason {
        LatchReason::NoConfiguration => TONEWOOD_LATCH_NO_CONFIGURATION,
        LatchReason::MicArmed => TONEWOOD_LATCH_MIC_ARMED,
        LatchReason::UnknownInputArmed => TONEWOOD_LATCH_UNKNOWN_INPUT_ARMED,
        LatchReason::ReleaseHold => TONEWOOD_LATCH_RELEASE_HOLD,
        LatchReason::FadingIn => TONEWOOD_LATCH_FADING_IN,
        LatchReason::Open => TONEWOOD_LATCH_OPEN,
    }
}

enum Device {
    Simulated(Box<SimDevice>),
    Hardware(Box<HardwareSession>),
}

impl Device {
    fn controller(&mut self) -> &mut SessionController {
        match self {
            Device::Simulated(d) => &mut d.controller,
            Device::Hardware(d) => d.controller(),
        }
    }

    fn poll(&mut self) -> Option<Fault> {
        match self {
            Device::Simulated(d) => {
                let fault = d.controller.faults().get();
                if fault.is_some() {
                    d.stop();
                }
                fault
            }
            Device::Hardware(d) => d.poll(),
        }
    }

    /// No audio runs after this; a take being recorded is punched out.
    fn stop(&mut self) {
        match self {
            Device::Simulated(d) => d.stop(),
            Device::Hardware(d) => d.stop(),
        }
    }
}

/// A punch-in that has not been answered yet.
struct Punch {
    id: u64,
    deadline: Instant,
    /// The session accepted it; the audio thread has not confirmed it.
    sent: bool,
    /// Beats to count before starting the transport with the take; `None`
    /// leaves the transport alone.
    count_in: Option<u32>,
    /// It is for what is played on keys, and nothing is armed.
    notes: bool,
}

/// Where a take starts, and the beats counted before it.
struct CountIn {
    from: u64,
    frames: u64,
    /// Frames left when each beat is over.
    ends: Vec<u64>,
}

/// `beats` before the bar line at or before `position`; without any, there.
fn count_in(map: &TempoMap, position: u64, beats: u32) -> CountIn {
    if beats == 0 {
        return CountIn {
            from: position,
            frames: 0,
            ends: Vec::new(),
        };
    }
    let position = i64::try_from(position).unwrap_or(i64::MAX);
    let mut tick = map.beat_at(map.tick_at(position)).bar_tick;
    let from = map.sample_of(tick).max(0);
    let left = |tick| u64::try_from(from - map.sample_of(tick)).unwrap_or(0);
    let mut ends = Vec::with_capacity(beats as usize);
    for _ in 0..beats {
        ends.push(left(tick));
        tick = map.beat_at(tick - 1).tick;
    }
    CountIn {
        from: from as u64,
        frames: left(tick),
        ends,
    }
}

/// Writes everything `kept` holds to a new file, and says which part of it was
/// just played.
fn keep(kept: &RetrospectiveReader, path: &Path, latency: Latency) -> Result<Kept, Outcome> {
    let all = kept.take(u64::MAX);
    let played = all.played().ok_or_else(|| {
        refused(
            TONEWOOD_CODE_NOTHING_PLAYED,
            "nothing was played in the last two minutes",
        )
    })?;
    let written = all.sounds_in(&played);
    if written {
        all.write_wav(path, WavBitDepth::Float32)
            .map_err(|e| record_error(&RecordError::Wav(e)))?;
    }
    Ok(Kept {
        file: written.then(|| path.to_path_buf()),
        keys: KeptKeys::of(&all, &played, latency),
        played,
    })
}

struct Kept {
    played: Played,
    /// Where the audio is, if there is any in it.
    file: Option<PathBuf>,
    keys: Option<KeptKeys>,
}

/// How late a device is, in frames, as it reports.
#[derive(Debug, Clone, Copy)]
struct Latency {
    /// From what is heard to what is recorded along with it.
    round_trip: u32,
    /// How much of that a sound takes to come in. MIDI does not.
    way_in: u32,
}

impl Latency {
    /// How many frames after a MIDI event the sound of it is in a recording: of
    /// the instrument that played it live and was heard this `late`, or else of
    /// the keyboard itself.
    fn of(self, late: Option<usize>) -> u64 {
        match late {
            Some(late) => u64::from(self.round_trip) + late as u64,
            None => u64::from(self.way_in),
        }
    }
}

/// What was played on a keyboard in what was kept last. Frames count from the
/// start of the capture, as those of its file do, and are those where a
/// microphone would have picked it up. So notes and audio go into a song alike.
pub(crate) struct KeptKeys {
    rate: SampleRate,
    /// How much later than its event anything here is at most.
    latest: u64,
    keys: Vec<PlayedKey>,
    /// In order.
    controls: Vec<PlayedControl>,
}

impl KeptKeys {
    /// How long before something begins a key may have been struck for it, and
    /// more: a 32nd note at any tempo.
    pub(crate) fn lead(&self) -> u64 {
        u64::from(self.rate.as_hz())
    }

    fn of(all: &Retrospective, played: &Played, latency: Latency) -> Option<Self> {
        let within = played.start..played.start + played.frames;
        let struck = all.keys();
        let struck = || struck.iter().filter(|k| within.contains(&k.frame));
        let keys: Vec<PlayedKey> = struck()
            .map(|k| PlayedKey {
                start: k.frame as u64 + latency.of(k.late),
                frames: k.frames as u64,
                key: k.key,
                velocity: k.velocity,
            })
            .collect();
        let mut controls = Vec::new();
        for event in &all.midi {
            let MidiMessage::ControlChange {
                channel,
                controller,
                value,
            } = event.message
            else {
                continue;
            };
            // Not the pedal of a keyboard that nobody played.
            if !struck().any(|k| (k.port, k.channel) == (event.port, channel)) {
                continue;
            }
            // The knobs of a keyboard are for the app, not for the instrument.
            let moved: &[(u8, u8)] = match controller {
                SUSTAIN_PEDAL | MODULATION_WHEEL => &[(controller, value)],
                RESET_CONTROLLERS => &[(SUSTAIN_PEDAL, 0), (MODULATION_WHEEL, 0)],
                _ => &[],
            };
            controls.extend(moved.iter().map(|&(controller, value)| PlayedControl {
                frame: event.frame as u64 + latency.of(event.late),
                controller,
                value,
            }));
        }
        let latest = struck().map(|k| latency.of(k.late)).max()?;
        Some(Self {
            rate: all.sample_rate,
            latest,
            keys,
            controls,
        })
    }

    /// `frames` of it from `first` on, to be played by `part` from transport
    /// frame `at` on, and a little more: what was played up to the end is later
    /// here.
    pub(crate) fn placed(&self, part: u64, at: u64, first: u64, frames: u64) -> PlayedKeys {
        let frames = frames.saturating_add(self.latest);
        let end = first.saturating_add(frames);
        let keys = (self.keys.iter())
            .filter(|k| k.start < end && k.start.saturating_add(k.frames) > first)
            .map(|k| {
                let start = k.start.max(first);
                let stop = k.start.saturating_add(k.frames).min(end);
                PlayedKey {
                    start: start - first,
                    frames: stop - start,
                    ..*k
                }
            })
            .collect();
        // A pedal or wheel starts as it was then.
        let mut controls: Vec<PlayedControl> = Vec::new();
        for c in self.controls.iter().filter(|c| c.frame < end) {
            let frame = c.frame.saturating_sub(first);
            if frame == 0 {
                controls.retain(|earlier| earlier.controller != c.controller);
            }
            controls.push(PlayedControl { frame, ..*c });
        }
        controls.retain(|c| c.frame > 0 || c.value > 0);
        PlayedKeys {
            part,
            rate: self.rate,
            at,
            frames,
            keys,
            controls,
        }
    }
}

/// The request to keep what was played that is being carried out, on a thread
/// of its own: it copies and writes some 50 MB.
struct Keeping {
    id: u64,
    thread: JoinHandle<Result<Kept, Outcome>>,
}

struct Open {
    device: Device,
    midi: Option<MidiHub>,
    /// The one for what the app itself plays.
    typed_port: Option<PortId>,
    uid: String,
    rate_hz: u32,
    buffer_frames: u32,
    inputs: u32,
    outputs: u32,
    capture_channels: usize,
    fault: Option<Fault>,
    /// The take file not yet finalized or removed.
    take_path: Option<PathBuf>,
    /// The audio thread was seen recording this take.
    recording_seen: bool,
    punch: Option<Punch>,
    /// The frame, as the inputs are kept, at which recording what is played on
    /// keys was asked for.
    notes_since: Option<u64>,
    /// Of the take that starts with the transport: see [`CountIn::ends`].
    count_in_ends: Vec<u64>,
    latency: Latency,
    /// Frames and start of the last finished take; `None` if writing it
    /// failed.
    finished: Option<[u64; 2]>,
    clock: TransportClock,
    aliases_pending: bool,
    /// Monitoring has to go off and the session has not taken the update yet.
    unmonitor: bool,
    midi_events: u64,
    keys: LiveKeys,
    polled: Instant,
}

pub(crate) struct Control {
    shared: Arc<Shared>,
    options: BridgeOptions,
    open: Option<Open>,
    /// Set while opening or closing.
    passing: Option<u32>,
    /// Played, and followed by the click, on whatever device is open.
    song: Option<SongRef>,
    /// Whose instrument the keyboards play, on whatever device is open.
    live_part: Option<LivePart>,
    loader: Loader,
    /// The song that the open session plays, or will once it is read.
    playing: Option<Key>,
    /// What the session has not had room for yet.
    song_due: Option<SessionSong>,
    /// The song is being read for the first time.
    loading: bool,
    /// Counts the songs started afresh; see [`Key`].
    turns: u64,
    /// The open session has not been given the song's tempo and cues yet.
    tempo_due: bool,
    announcer: Announcer,
    aliases: IoAliases,
    /// Canonical path of the file last loaded or saved, if it existed: the only
    /// existing file that may be replaced.
    alias_file: Option<PathBuf>,
    lists: Lists,
    sequence: u64,
    keeping: Option<Keeping>,
    /// What [`Command::EndNotes`] is to answer: the first frame, how many, and
    /// the transport's.
    notes: Option<[u64; 3]>,
}

/// Buttons, knobs and sliders moved since the last look: the port, the channel
/// times 256 plus the controller, and the value.
#[derive(Default)]
struct Controls(Vec<(PortId, u16, u8)>);

impl Controls {
    fn take(&mut self, event: BlockMidiEvent) {
        let MidiMessage::ControlChange {
            channel,
            controller,
            value,
        } = event.message
        else {
            return;
        };
        // Those from 120 on are commands, such as "all notes off".
        if event.reset || controller >= 120 {
            return;
        }
        let number = u16::from(channel) * 256 + u16::from(controller);
        let last = (self.0.iter_mut().rev()).find(|c| c.0 == event.port && c.1 == number);
        match last {
            // On its way; to and from 0 it may be a button.
            Some(last) if last.2 != 0 && value != 0 => last.2 = value,
            _ => self.0.push((event.port, number, value)),
        }
    }
}

impl Control {
    pub(crate) fn new(shared: Arc<Shared>, options: BridgeOptions) -> Self {
        Self {
            shared,
            options,
            open: None,
            passing: None,
            song: None,
            live_part: None,
            loader: Loader::new(),
            playing: None,
            song_due: None,
            loading: false,
            turns: 0,
            tempo_due: false,
            announcer: Announcer::default(),
            aliases: IoAliases::new(),
            alias_file: None,
            lists: Lists::default(),
            sequence: 0,
            keeping: None,
            notes: None,
        }
    }

    fn stopping(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
    }

    pub(crate) fn run(&mut self, commands: &Receiver<(u64, Command)>) {
        if let Err(e) = self.refresh() {
            self.emit(TONEWOOD_EVENT_DEVICES_CHANGED, 0, e);
        }
        self.publish();
        while !self.stopping() {
            match commands.recv_timeout(TICK) {
                Ok((id, command)) => {
                    // A bounded batch, so that a busy app cannot starve a take.
                    self.handle(id, command);
                    for _ in 0..crate::bridge::COMMAND_QUEUE {
                        if self.stopping() {
                            break;
                        }
                        let Ok((id, command)) = commands.try_recv() else {
                            break;
                        };
                        self.handle(id, command);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.tick();
        }
        // Edits to the user's labels must not be lost to a quit.
        while let Ok((id, command)) = commands.try_recv() {
            if matches!(
                command,
                Command::InputAlias { .. }
                    | Command::OutputAlias { .. }
                    | Command::LoadAliases(_)
                    | Command::SaveAliases(_)
            ) {
                self.handle(id, command);
            }
        }
        self.shut_down();
    }

    pub(crate) fn shut_down(&mut self) {
        self.close();
        self.answer_keeping(true);
        self.publish();
    }

    fn emit(&self, kind: u32, id: u64, outcome: Outcome) {
        self.shared
            .events
            .push(event(kind, id, outcome.code, outcome.values, &outcome.text));
    }

    fn reply(&self, id: u64, outcome: Outcome) {
        self.emit(TONEWOOD_EVENT_RESULT, id, outcome);
    }

    fn handle(&mut self, id: u64, command: Command) {
        let outcome = match command {
            Command::Open {
                uid,
                rate_hz,
                buffer_frames,
                capture_inputs,
            } => self.open(uid, rate_hz, buffer_frames, capture_inputs),
            Command::Close if self.open.is_some() => {
                self.close();
                ok()
            }
            Command::Close => not_open(),
            Command::Play => self.live(|c| c.play()),
            Command::Stop => self.live(|c| c.stop()),
            Command::Locate(frame) => self.live(|c| c.locate(frame)),
            Command::Bpm(bpm) => self.live(|c| c.set_bpm(bpm)),
            Command::Song(song) => {
                self.song = song;
                self.tempo_due = true;
                let outcome = self.send_tempo();
                self.load_song();
                match self.send_keys() {
                    keys if outcome.code == TONEWOOD_CODE_OK => keys,
                    _ => outcome,
                }
            }
            Command::LivePart(part) => {
                self.live_part = part;
                self.send_keys()
            }
            Command::Cues(kind) => {
                self.announcer.kind = kind;
                self.tempo_due = true;
                self.send_tempo()
            }
            Command::CueWord {
                text,
                rate_hz,
                samples,
            } => {
                let word = Word {
                    samples,
                    rate_hz,
                    made: None,
                };
                self.announcer.words.insert(text, word);
                // Once for all that come together, on the next tick.
                self.tempo_due |= self.announcer.kind == TONEWOOD_CUES_SPOKEN;
                ok()
            }
            Command::Arm(path) => self.arm(path),
            Command::PunchIn => match self.punch_in(id, None, false) {
                Some(outcome) => outcome,
                None => return,
            },
            Command::StartTake(beats) => match self.punch_in(id, Some(beats), false) {
                Some(outcome) => outcome,
                None => return,
            },
            Command::StartNotes(beats) => match self.punch_in(id, Some(beats), true) {
                Some(outcome) => outcome,
                None => return,
            },
            Command::EndNotes => match self.end_notes(id) {
                Some(outcome) => outcome,
                None => return,
            },
            Command::PunchOut => self.punch_out(),
            Command::Disarm => self.disarm(),
            Command::KeepPlayed(path) => match self.keep_played(id, path) {
                Some(outcome) => outcome,
                None => return,
            },
            Command::Monitored { on: true, .. } if self.aliases_pending() => reopen_first(),
            // Else a retry could later undo what this turns on.
            Command::Monitored { on: true, .. } if !self.unmonitor() => {
                refused(TONEWOOD_CODE_BUSY, "monitoring is still being switched off")
            }
            Command::Monitored { channel, on } => self.live(|c| c.set_monitored(channel, on)),
            Command::Mode(mode) => self.live(|c| c.set_mode(mode)),
            Command::Click {
                to_mains,
                to_cue,
                mains_gain,
                cue_gain,
            } => self.live(|c| {
                c.set_click_routing(ClickRouting {
                    to_cue,
                    to_mains,
                    cue_gain,
                    mains_gain,
                })
            }),
            Command::Tilt(tilt) => self.live(|c| {
                c.set_tilt(tilt);
                Ok(())
            }),
            Command::Reverb(level) => self.live(|c| {
                c.set_reverb_level(level);
                Ok(())
            }),
            Command::Refresh => match self.refresh() {
                Ok(()) => ok(),
                Err(e) => e,
            },
            Command::InputAlias {
                uid,
                channel,
                name,
                kind,
            } => {
                self.aliases
                    .set_input(&uid, channel, InputAlias { name, kind });
                self.aliases_changed(Some(&uid))
            }
            Command::OutputAlias {
                uid,
                channel,
                name,
                role,
            } => {
                self.aliases
                    .set_output(&uid, channel, OutputAlias { name, role });
                self.aliases_changed(Some(&uid))
            }
            Command::LoadAliases(path) => match IoAliases::load(&path) {
                Ok(aliases) => {
                    self.aliases = aliases;
                    self.alias_file = path.canonicalize().ok();
                    self.aliases_changed(None)
                }
                Err(e) => refused(TONEWOOD_CODE_ALIAS_FILE, e),
            },
            Command::SaveAliases(path) => self.save_aliases(path),
            Command::Panic => panic!("requested by a test"),
        };
        // So that the status is current when the app sees the answer.
        self.publish();
        self.reply(id, outcome);
    }

    /// Runs `f` on a session that is making sound.
    fn live(
        &mut self,
        f: impl FnOnce(&mut SessionController) -> Result<(), SessionError>,
    ) -> Outcome {
        let Some(open) = self.open.as_mut() else {
            return not_open();
        };
        if let Some(fault) = open.fault {
            return refused(TONEWOOD_CODE_FAULTED, fault);
        }
        match f(open.device.controller()) {
            Ok(()) => ok(),
            Err(e) => session_error(&e),
        }
    }

    /// Gives the open session the song's tempo map and section cues. A session that is too busy
    /// to take it gets it on a later tick; without one there is nothing to do.
    fn send_tempo(&mut self) -> Outcome {
        let Some(open) = self.open.as_mut().filter(|o| o.fault.is_none()) else {
            return ok();
        };
        if !std::mem::take(&mut self.tempo_due) {
            return ok();
        }
        let timeline = match timeline_of(self.song.as_ref(), open.rate_hz) {
            Ok(timeline) => timeline,
            Err(e) => return refused(TONEWOOD_CODE_SESSION_ERROR, e),
        };
        let cues = (self.song.as_ref().zip(timeline.as_ref()))
            .and_then(|(song, timeline)| self.announcer.cues(song, timeline));
        let map = timeline.map(|t| t.map().clone());
        let controller = open.device.controller();
        let sent = controller
            .set_tempo_map(map)
            .and_then(|()| controller.set_section_cues(cues));
        match sent {
            Ok(()) => ok(),
            Err(SessionError::Busy) => {
                self.tempo_due = true;
                ok()
            }
            Err(e) => session_error(&e),
        }
    }

    /// Has the keyboards play what the song now has on the chosen part.
    fn send_keys(&mut self) -> Outcome {
        let Some(open) = self.open.as_mut().filter(|o| o.fault.is_none()) else {
            return ok();
        };
        let song = self.song.as_ref();
        let looped = song.and_then(|s| s.looped);
        let song = song.map(|s| &*s.song);
        match open.keys.set(song, self.live_part, looped) {
            Ok(()) => ok(),
            Err(e) => refused(TONEWOOD_CODE_SESSION_ERROR, e),
        }
    }

    /// Has the song read for the open session, or read again after an edit.
    fn load_song(&mut self) {
        let Some(open) = self.open.as_ref().filter(|o| o.fault.is_none()) else {
            return;
        };
        let Ok(rate) = SampleRate::try_from_hz(open.rate_hz) else {
            return;
        };
        let Some(song) = self.song.clone() else {
            if self.playing.take().is_some() {
                self.loader.unload();
                self.loading = false;
                self.hand_over(None);
            }
            return;
        };
        let key = match self.playing {
            Some(key) if key.song == song.id && key.looped == song.looped => key,
            _ => {
                self.turns += 1;
                let key = Key {
                    song: song.id,
                    turn: self.turns,
                    looped: song.looped,
                };
                self.playing = Some(key);
                self.loading = true;
                self.hand_over(Some(Box::new(Opening(0))));
                key
            }
        };
        if !self.loader.load(key, song, rate) {
            self.on_news(News {
                key,
                audio: Audio::Nothing,
                outcome: Err(Failure::Other("the song could not be read".to_string())),
            });
        }
    }

    fn on_news(&mut self, news: News) {
        // Of a song or a device that has gone since.
        if self.playing != Some(news.key) {
            return;
        }
        self.loading = false;
        match news.audio {
            Audio::Same => {}
            Audio::New(audio) => self.hand_over(Some(audio)),
            Audio::Nothing => self.hand_over(None),
        }
        let mut libraries = 0;
        let outcome = match news.outcome {
            Ok(silent) => {
                libraries = silent.libraries;
                Outcome {
                    values: [silent.recordings, silent.missing],
                    ..refused(TONEWOOD_CODE_OK, silent.text)
                }
            }
            Err(Failure::Rate(why)) => refused(TONEWOOD_CODE_SONG_RATE, why),
            Err(Failure::Other(why)) => refused(TONEWOOD_CODE_SONG_ERROR, why),
        };
        let Outcome { code, values, text } = outcome;
        self.shared.events.push(TonewoodEvent {
            value2: libraries,
            ..event(TONEWOOD_EVENT_SONG, 0, code, values, &text)
        });
        // Its samples may be in memory now, for playing live too.
        self.send_keys();
    }

    fn hand_over(&mut self, song: SessionSong) {
        self.song_due = Some(song);
        self.send_song();
    }

    /// Frees songs that are over, and hands over the one that is due once there
    /// is room.
    fn send_song(&mut self) {
        let Some(open) = self.open.as_mut().filter(|o| o.fault.is_none()) else {
            return;
        };
        let samples = open.keys.maintain();
        let controller = open.device.controller();
        controller.free_songs();
        if let Some(song) = self.song_due.take() {
            self.song_due = controller.set_song(song).err();
        }
        if samples {
            self.send_keys();
        }
    }

    fn open(
        &mut self,
        uid: String,
        rate_hz: u32,
        buffer_frames: u32,
        capture_inputs: Vec<usize>,
    ) -> Outcome {
        match &self.open {
            Some(open) if open.fault.is_none() => {
                return refused(TONEWOOD_CODE_ALREADY_OPEN, "close the open device first");
            }
            Some(_) => self.close(),
            None => {}
        }
        let Ok(rate) = SampleRate::try_from_hz(rate_hz) else {
            return open_error(&Error::UnsupportedRate(rate_hz));
        };
        self.passing = Some(TONEWOOD_STATE_OPENING);
        self.publish();
        let opened = self.open_device(uid, rate, buffer_frames, capture_inputs);
        self.passing = None;
        match opened {
            Ok((open, midi_note)) => {
                let values = [u64::from(open.rate_hz), u64::from(open.buffer_frames)];
                self.open = Some(open);
                self.tempo_due = self.song.is_some();
                self.send_tempo();
                self.load_song();
                self.send_keys();
                Outcome {
                    values,
                    ..refused(TONEWOOD_CODE_OK, midi_note)
                }
            }
            Err(outcome) => outcome,
        }
    }

    fn open_device(
        &mut self,
        uid: String,
        rate: SampleRate,
        buffer_frames: u32,
        capture_inputs: Vec<usize>,
    ) -> Result<(Open, String), Outcome> {
        let capture_channels = capture_inputs.len();
        let meters = Arc::clone(&self.shared.meters);
        let mut midi = None;
        let typed;
        let mut midi_note = String::new();
        let (device, buffer_frames, inputs, outputs, device_latency) =
            if uid == TONEWOOD_SIMULATED_UID {
                let Some(options) = self.options.simulated else {
                    return Err(open_error(&Error::NoSuchDevice(uid)));
                };
                let config = SimConfig {
                    rate,
                    buffer_frames,
                    capture_inputs,
                    aliases: &self.aliases,
                    meters,
                };
                let (mut device, buffer) =
                    SimDevice::open(config, options).map_err(|e| session_error(&e))?;
                typed = device.typed.take();
                *self
                    .shared
                    .sim
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&device.audio));
                (
                    Device::Simulated(Box::new(device)),
                    buffer,
                    sim::INPUTS as u32,
                    sim::OUTPUTS as u32,
                    // The inputs carry the outputs of the block before.
                    Latency {
                        round_trip: buffer,
                        way_in: 0,
                    },
                )
            } else {
                let (mut ports, merger) = midi_input(MAX_MIDI_PORTS, 1_024, 4_096, rate.as_hz());
                typed = ports.pop();
                let config = HardwareConfig {
                    sample_rate: rate,
                    buffer_frames,
                    // Also without inputs: there is what is played on keys.
                    retrospective_seconds: RETROSPECTIVE_SECONDS,
                    capture_inputs,
                    aliases: self.aliases.clone(),
                    midi: Some(merger),
                    meters,
                    ..HardwareConfig::new(uid.clone())
                };
                // Audio is still worth having if MIDI cannot start.
                match MidiHub::start(ports) {
                    Ok(hub) => midi = Some(hub),
                    Err(Error::Unsupported) => {}
                    Err(e) => midi_note = format!("opened without MIDI keyboards: {e}"),
                }
                let device = HardwareSession::open(config).map_err(|e| open_error(&e))?;
                let info = device.info();
                let shape = (
                    info.buffer_frames,
                    info.input_channels,
                    info.output_channels,
                    Latency {
                        round_trip: info.reported_round_trip(info.buffer_frames),
                        way_in: info.reported_way_in(),
                    },
                );
                (
                    Device::Hardware(Box::new(device)),
                    shape.0,
                    shape.1,
                    shape.2,
                    shape.3,
                )
            };
        let (keys, live) = LiveKeys::new(rate);
        let mut device = device;
        let set = device.controller().set_live(Some(Box::new(live)));
        set.map_err(|e| session_error(&e))?;
        let open = Open {
            device,
            midi,
            typed_port: typed.as_ref().map(MidiPortInput::port),
            uid,
            rate_hz: rate.as_hz(),
            buffer_frames,
            inputs,
            outputs,
            capture_channels,
            fault: None,
            take_path: None,
            recording_seen: false,
            punch: None,
            notes_since: None,
            count_in_ends: Vec::new(),
            latency: device_latency,
            finished: None,
            clock: TransportClock::default(),
            aliases_pending: false,
            unmonitor: false,
            midi_events: 0,
            keys,
            polled: Instant::now(),
        };
        self.set_typed(typed);
        Ok((open, midi_note))
    }

    fn set_typed(&self, port: Option<MidiPortInput>) {
        *(self.shared.typed.lock()).unwrap_or_else(PoisonError::into_inner) = port;
    }

    /// Stops audio and finishes any take.
    fn close(&mut self) {
        if self.open.is_none() {
            return;
        }
        self.passing = Some(TONEWOOD_STATE_CLOSING);
        self.publish();
        self.cancel_punch_in(TONEWOOD_CODE_CANCELLED, "the device was closed");
        if let Some(open) = self.open.as_mut() {
            let controller = open.device.controller();
            if open.fault.is_none() && open.take_path.is_some() && !controller.awaiting_punch_in() {
                // Best effort: stopping the device punches out in any case.
                if controller.punched_in() {
                    let _ = controller.punch_out();
                }
                self.wait(CLOSE_WAIT, Self::take_settled);
            }
        }
        self.end_audio();
        self.keep_notes();
        self.set_typed(None);
        let had_midi = self.open.take().is_some_and(|o| o.midi.is_some());
        if had_midi {
            for port in &mut self.lists.midi_ports {
                port.port = -1;
            }
            self.publish_lists();
        }
        *self
            .shared
            .sim
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        // Clears what the last blocks left in the meters.
        for ch in 0..TONEWOOD_MAX_CHANNELS {
            self.shared.meters.take_input(ch);
            self.shared.meters.take_output(ch);
        }
        self.passing = None;
    }

    /// Stops the device, keeping the session object, and settles the take.
    fn end_audio(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        // An armed take with nothing in it: remove the empty file.
        if open.take_path.is_some()
            && open.device.controller().awaiting_punch_in()
            && open.device.controller().disarm().is_ok()
        {
            open.take_path = None;
        }
        open.device.stop();
        self.playing = None;
        self.loading = false;
        self.song_due = None;
        self.loader.unload();
        self.service();
    }

    fn take_path(&self) -> Option<&Path> {
        self.open.as_ref()?.take_path.as_deref()
    }

    /// Whether a punch-out is over: the take is finished, or never began.
    fn take_settled(&mut self) -> bool {
        self.open.as_mut().map_or(true, |o| {
            o.take_path.is_none() || o.device.controller().awaiting_punch_in()
        })
    }

    /// Keeps the take moving until `done` or the time is up.
    fn wait(&mut self, limit: Duration, done: impl Fn(&mut Self) -> bool) -> bool {
        let start = Instant::now();
        loop {
            self.service();
            self.drain_midi();
            self.publish();
            if done(self) {
                return true;
            }
            if start.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn aliases_pending(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.aliases_pending)
    }

    /// Applies an owed monitoring-off; `false` while it is still owed.
    fn unmonitor(&mut self) -> bool {
        let Some(open) = self.open.as_mut() else {
            return true;
        };
        if open.unmonitor && open.device.controller().stop_monitoring().is_ok() {
            open.unmonitor = false;
        }
        !open.unmonitor
    }

    fn save_aliases(&mut self, path: PathBuf) -> Outcome {
        // The table replaces the whole file, so it must hold what the file did.
        // A missing file has nothing to lose.
        let unread = path.symlink_metadata().is_ok()
            && (self.alias_file.is_none() || path.canonicalize().ok() != self.alias_file);
        if unread {
            return refused(
                TONEWOOD_CODE_ALIAS_NOT_LOADED,
                format!("load {} before saving over it", path.display()),
            );
        }
        match self.aliases.save(&path) {
            Ok(()) => {
                self.alias_file = path.canonicalize().ok();
                ok()
            }
            Err(e) => refused(TONEWOOD_CODE_ALIAS_FILE, e),
        }
    }

    fn arm(&mut self, path: PathBuf) -> Outcome {
        if self.aliases_pending() {
            return reopen_first();
        }
        let Some(open) = self.open.as_mut() else {
            return not_open();
        };
        // Also a link to nowhere, which creating the file would follow.
        if path.symlink_metadata().is_ok() {
            return refused(
                TONEWOOD_CODE_FILE_EXISTS,
                format!("{} already exists", path.display()),
            );
        }
        let Ok(rate) = SampleRate::try_from_hz(open.rate_hz) else {
            return open_error(&Error::UnsupportedRate(open.rate_hz));
        };
        let spec = WavSpec::new(rate, open.capture_channels as u16, WavBitDepth::Float32);
        match open.device.controller().arm(&path, &spec) {
            Ok(()) => {
                open.take_path = Some(path);
                open.recording_seen = false;
                open.finished = None;
                ok()
            }
            Err(e) => record_error(&e),
        }
    }

    /// `None` when the answer will come later.
    fn punch_in(&mut self, id: u64, count_in: Option<u32>, notes: bool) -> Option<Outcome> {
        if self.aliases_pending() {
            return Some(reopen_first());
        }
        let Some(open) = self.open.as_mut() else {
            return Some(not_open());
        };
        // It takes no song any more, so there is none to wait for.
        if let Some(fault) = open.fault {
            return Some(refused(TONEWOOD_CODE_FAULTED, fault));
        }
        if open.punch.is_some() {
            return Some(refused(TONEWOOD_CODE_BUSY, "a punch-in is already waiting"));
        }
        if open.notes_since.is_some() {
            return Some(refused(TONEWOOD_CODE_BUSY, "still recording notes"));
        }
        if notes {
            self.notes = None;
            if open.take_path.is_some() {
                return Some(refused(TONEWOOD_CODE_BUSY, "a take is armed"));
            }
            let kept = open.device.controller().retrospective();
            open.notes_since = kept.map(RetrospectiveReader::now);
        }
        open.punch = Some(Punch {
            notes,
            id,
            deadline: Instant::now() + PUNCH_WAIT,
            sent: false,
            count_in,
        });
        self.progress_punch();
        None
    }

    /// Retries a punch-in until the arm and the mute are in force, then waits
    /// for the audio thread to start the take.
    fn progress_punch(&mut self) {
        let song_due = self.loading || self.song_due.is_some() || self.tempo_due;
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(punch) = open.punch.as_mut() else {
            return;
        };
        if song_due && punch.count_in.is_some() && !punch.sent {
            // However long the disk takes.
            punch.deadline = Instant::now() + PUNCH_WAIT;
            return;
        }
        let late = Instant::now() > punch.deadline;
        let controller = open.device.controller();
        let outcome = if !punch.sent {
            let sent = match punch.count_in {
                None => controller.punch_in(),
                // The position is not known before that.
                Some(_) if !controller.settled() => Err(RecordError::NotApplied),
                Some(_) if controller.status().playing => {
                    return self.answer_punch(refused(
                        TONEWOOD_CODE_NOT_APPLIED,
                        "stop the transport first",
                    ));
                }
                Some(beats) => {
                    let position = controller.status().position;
                    let start = match map_of(self.song.as_ref(), open.rate_hz) {
                        Ok(Some(map)) => count_in(&map, position, beats),
                        Ok(None) if beats == 0 => CountIn {
                            from: position,
                            frames: 0,
                            ends: Vec::new(),
                        },
                        Ok(None) => {
                            return self.answer_punch(refused(
                                TONEWOOD_CODE_SONG_ERROR,
                                "there is no song to count in by",
                            ))
                        }
                        Err(e) => return self.answer_punch(refused(TONEWOOD_CODE_SONG_ERROR, e)),
                    };
                    let started = if punch.notes {
                        let started = controller.start_counted(start.from, start.frames);
                        started.map_err(|_| RecordError::NotApplied)
                    } else {
                        controller.start_take(start.from, start.frames)
                    };
                    started.map(|()| {
                        let seconds = start.frames as f64 / f64::from(open.rate_hz);
                        punch.deadline += Duration::from_secs_f64(seconds);
                        open.count_in_ends = start.ends;
                    })
                }
            };
            match sent {
                Ok(()) => {
                    punch.sent = true;
                    None
                }
                Err(RecordError::NotApplied | RecordError::NotMuted) if !late => None,
                Err(e) => Some(record_error(&e)),
            }
        } else if punch.notes && controller.settled() && controller.status().playing {
            Some(ok())
        } else if !punch.notes && controller.status().recording {
            open.recording_seen = true;
            Some(ok())
        } else if late {
            // Withdraw it, so it cannot start unannounced.
            if punch.notes {
                let _ = controller.stop();
            } else {
                let _ = controller.punch_out();
            }
            Some(refused(
                TONEWOOD_CODE_TIMEOUT,
                "the audio thread did not start the take",
            ))
        } else {
            None
        };
        if let Some(outcome) = outcome {
            if punch.notes && outcome.code != TONEWOOD_CODE_OK {
                open.notes_since = None;
            }
            self.answer_punch(outcome);
        }
    }

    fn answer_punch(&mut self, outcome: Outcome) {
        let punch = self.open.as_mut().and_then(|o| o.punch.take());
        if let Some(punch) = punch {
            self.publish();
            self.reply(punch.id, outcome);
        }
    }

    /// Answers a waiting punch-in and withdraws it from the session. `Some` if
    /// there was one, `true` if a punch-out went to the audio thread.
    fn cancel_punch_in(&mut self, code: i32, why: &str) -> Option<bool> {
        let open = self.open.as_mut()?;
        let punch = open.punch.take()?;
        let controller = open.device.controller();
        if punch.notes {
            open.notes_since = None;
            if punch.sent {
                let _ = controller.stop();
            }
            self.reply(punch.id, refused(code, why));
            return Some(false);
        }
        let withdrawn = punch.sent && controller.punch_out().is_ok();
        self.reply(punch.id, refused(code, why));
        Some(withdrawn)
    }

    /// `None` when it has answered by itself.
    fn end_notes(&mut self, id: u64) -> Option<Outcome> {
        let waiting = self.open.as_ref().and_then(|o| o.punch.as_ref());
        if waiting.is_some_and(|p| p.notes) {
            self.cancel_punch_in(TONEWOOD_CODE_CANCELLED, "ended before it began");
            return Some(ok());
        }
        self.keep_notes();
        let Some([first, frames, at]) = self.notes.take() else {
            return Some(match self.open {
                None => not_open(),
                Some(_) => refused(TONEWOOD_CODE_NOT_ARMED, "no notes are being recorded"),
            });
        };
        // So that the status is current when the app sees the answer.
        self.publish();
        self.shared.events.push(TonewoodEvent {
            value2: at,
            ..event(
                TONEWOOD_EVENT_RESULT,
                id,
                TONEWOOD_CODE_OK,
                [first, frames],
                "",
            )
        });
        None
    }

    /// Takes what was played on keys since [`Command::StartNotes`], if they are
    /// being recorded, before it is gone with the device.
    fn keep_notes(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let latency = open.latency;
        let Some(since) = open.notes_since.take() else {
            return;
        };
        let Some(kept) = open.device.controller().retrospective() else {
            return;
        };
        let all = kept.take_midi(since);
        let played = Played {
            start: 0,
            frames: all.frames,
            position: None,
        };
        let keys = KeptKeys::of(&all, &played, latency);
        *(self.shared.recorded.lock()).unwrap_or_else(PoisonError::into_inner) = keys;
        // From where the transport began to move.
        let mut moving = all.spans.iter().filter(|s| s.position.is_some());
        self.notes = Some([0; 3]);
        if let Some((first, at)) = moving.next().and_then(|s| Some((*s, s.position?))) {
            let last = moving.next_back().unwrap_or(&first);
            let frames = last.start + last.frames - first.start;
            self.notes = Some([first.start as u64, frames as u64, at]);
        }
    }

    fn punch_out(&mut self) -> Outcome {
        if self.open.is_none() {
            return not_open();
        }
        let cancelled = self.cancel_punch_in(TONEWOOD_CODE_CANCELLED, "punched out");
        let Some(open) = self.open.as_mut() else {
            return not_open();
        };
        let mut sent = cancelled == Some(true);
        if !sent {
            match open.device.controller().punch_out() {
                Ok(()) => sent = true,
                // Cancelling the wait was all there was to do.
                Err(_) if cancelled.is_some() => {}
                Err(e) => return record_error(&e),
            }
        }
        if !sent {
            return ok();
        }
        if !self.wait(PUNCH_WAIT, Self::take_settled) {
            return refused(TONEWOOD_CODE_TIMEOUT, "the take is not finalized yet");
        }
        if self.take_path().is_some() {
            // It was called off before it began.
            return ok();
        }
        match self.open.as_ref().and_then(|o| o.finished) {
            Some(values) => Outcome { values, ..ok() },
            None => refused(TONEWOOD_CODE_FILE_ERROR, "writing the take failed"),
        }
    }

    fn disarm(&mut self) -> Outcome {
        let cancelled = self.cancel_punch_in(TONEWOOD_CODE_CANCELLED, "disarmed");
        if cancelled == Some(true) {
            self.wait(PUNCH_WAIT, Self::take_settled);
        }
        let Some(open) = self.open.as_mut() else {
            return not_open();
        };
        let start = Instant::now();
        loop {
            let controller = open.device.controller();
            match controller.disarm() {
                Ok(()) => {
                    // The session removes an unused take's file.
                    if !controller.has_take_file() {
                        open.take_path = None;
                    }
                    return ok();
                }
                // The file can be finished just before the audio thread
                // reports the punch-out done.
                Err(RecordError::Recording)
                    if !controller.punched_in() && start.elapsed() < CLOSE_WAIT =>
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return record_error(&e),
            }
        }
    }

    /// `None` when the answer will come later.
    fn keep_played(&mut self, id: u64, path: PathBuf) -> Option<Outcome> {
        // Also after a fault: what was played before it is still there.
        let Some(open) = self.open.as_mut() else {
            return Some(not_open());
        };
        if self.keeping.is_some() {
            return Some(refused(TONEWOOD_CODE_BUSY, "still keeping the last one"));
        }
        let Some(kept) = open.device.controller().retrospective().cloned() else {
            return Some(record_error(&RecordError::NoCaptureInputs));
        };
        let latency = open.latency;
        let thread = std::thread::Builder::new()
            .name("tw-keep".to_string())
            .spawn(move || keep(&kept, &path, latency));
        match thread {
            Ok(thread) => {
                self.keeping = Some(Keeping { id, thread });
                None
            }
            Err(e) => Some(refused(TONEWOOD_CODE_INTERNAL, e)),
        }
    }

    /// Answers a request to keep what was played once that is done, or waits
    /// until it is.
    fn answer_keeping(&mut self, wait: bool) {
        let done = |k: &mut Keeping| wait || k.thread.is_finished();
        let Some(Keeping { id, thread }) = self.keeping.take_if(done) else {
            return;
        };
        match thread.join() {
            Ok(Ok(Kept { played, file, keys })) => {
                *(self.shared.kept.lock()).unwrap_or_else(PoisonError::into_inner) = keys;
                let file = file.map_or_else(String::new, |f| f.display().to_string());
                self.shared.events.push(TonewoodEvent {
                    value2: played.position.unwrap_or(TONEWOOD_NO_POSITION),
                    ..event(
                        TONEWOOD_EVENT_RESULT,
                        id,
                        TONEWOOD_CODE_OK,
                        [played.start as u64, played.frames as u64],
                        &file,
                    )
                });
            }
            Ok(Err(why)) => self.reply(id, why),
            Err(_) => self.reply(id, refused(TONEWOOD_CODE_INTERNAL, "keeping it failed")),
        }
    }

    /// Writes captured audio to disk and reports what became of the take.
    fn service(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let path = open
            .take_path
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        match open.device.controller().service_capture() {
            Ok(None) => {}
            Ok(Some(layout)) => {
                let values = [layout.frames, layout.spec.time_reference];
                open.finished = Some(values);
                open.take_path = None;
                let outcome = Outcome {
                    values,
                    ..refused(TONEWOOD_CODE_OK, path)
                };
                self.emit(TONEWOOD_EVENT_TAKE_FINISHED, 0, outcome);
            }
            Err(RecordError::Refused) => {
                if let Some(punch) = open.punch.take() {
                    self.reply(punch.id, record_error(&RecordError::Refused));
                }
            }
            Err(e) => {
                // The device stopped before the audio thread saw the
                // punch-in: nothing was lost, only an empty file is left.
                let never_started = !open.recording_seen
                    && matches!(e, RecordError::Wav(WavError::InvalidHeader(_)));
                if let Some(file) = open.take_path.take().filter(|_| never_started) {
                    let _ = std::fs::remove_file(file);
                }
                open.finished = None;
                // The session still counts the take as punched in.
                if open.device.controller().punched_in() {
                    let _ = open.device.controller().punch_out();
                }
                if !never_started {
                    let outcome = Outcome {
                        text: format!("{e}: {path}"),
                        ..record_error(&e)
                    };
                    self.emit(TONEWOOD_EVENT_TAKE_ERROR, 0, outcome);
                }
            }
        }
    }

    fn on_fault(&mut self, fault: Fault) {
        if let Some(open) = self.open.as_mut() {
            open.fault = Some(fault);
        }
        self.cancel_punch_in(TONEWOOD_CODE_FAULTED, "the session stopped");
        self.end_audio();
        self.publish();
        let outcome = Outcome {
            values: [u64::from(fault_code(fault)), 0],
            ..refused(TONEWOOD_CODE_FAULTED, fault)
        };
        self.emit(TONEWOOD_EVENT_FAULT, 0, outcome);
    }

    fn drain_midi(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let mut controls = Controls::default();
        while let Some(event) = open.device.controller().next_midi_event() {
            open.midi_events += 1;
            // The app knows what it played itself.
            if Some(event.port) != open.typed_port {
                controls.take(event);
            }
        }
        // First, so that a keyboard's name is known.
        let changes: Vec<PortAction> = (open.midi.iter())
            .flat_map(|hub| std::iter::from_fn(|| hub.next_change()))
            .collect();
        let simulated = matches!(open.device, Device::Simulated(_));
        for change in changes {
            let (port, source, connected) = match change {
                PortAction::Connect { port, source } => (port, source, true),
                PortAction::Disconnect { port, source } => (port, source, false),
            };
            self.set_midi_port(&source, i32::from(port.0), connected);
            self.publish_lists();
            let outcome = Outcome {
                values: [source.id as u64, u64::from(connected)],
                ..refused(TONEWOOD_CODE_OK, &source.name)
            };
            self.emit(TONEWOOD_EVENT_MIDI_CHANGED, 0, outcome);
        }
        for (port, number, value) in controls.0 {
            let mut ports = self.lists.midi_ports.iter();
            let source = ports.find(|p| p.connected == 1 && p.port == i32::from(port.0));
            let name = match source {
                _ if simulated => TONEWOOD_SIMULATED_KEYBOARD.to_string(),
                Some(source) => unfixed(&source.name),
                None => String::new(),
            };
            let outcome = Outcome {
                values: [u64::from(number), u64::from(value)],
                ..refused(TONEWOOD_CODE_OK, name)
            };
            self.emit(TONEWOOD_EVENT_CONTROL, 0, outcome);
        }
    }

    fn set_midi_port(&mut self, source: &SourceInfo, port: i32, connected: bool) {
        let entry = TonewoodMidiPort {
            source_id: source.id,
            port,
            connected: u32::from(connected),
            name: fixed(&source.name),
        };
        match self
            .lists
            .midi_ports
            .iter_mut()
            .find(|p| p.source_id == source.id)
        {
            Some(existing) => *existing = entry,
            None => self.lists.midi_ports.push(entry),
        }
    }

    fn tick(&mut self) {
        let fault = match self.open.as_mut() {
            Some(open) if open.fault.is_none() => {
                let due = matches!(open.device, Device::Simulated(_))
                    || open.polled.elapsed() >= DEVICE_POLL;
                if due {
                    open.polled = Instant::now();
                    open.device.poll()
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(fault) = fault {
            self.on_fault(fault);
        }
        self.service();
        self.progress_punch();
        self.unmonitor();
        self.send_tempo();
        while let Some(news) = self.loader.news() {
            self.on_news(news);
        }
        self.send_song();
        self.drain_midi();
        self.answer_keeping(false);
        self.publish();
    }

    fn publish(&mut self) {
        self.sequence += 1;
        let mut status = empty_status();
        status.sequence = self.sequence;
        status.snapshot_generation = self.lists.generation;
        if let Some(open) = self.open.as_mut() {
            let punch_pending = open.punch.is_some();
            let controller = open.device.controller();
            let session = controller.status();
            if let Some(clock) = controller.transport_clock() {
                open.clock = clock;
            }
            let faulted = open.fault.is_some();
            let left = if faulted {
                0
            } else {
                controller.count_in_frames()
            };
            status.state = if faulted {
                TONEWOOD_STATE_FAULTED
            } else {
                TONEWOOD_STATE_OPEN
            };
            status.fault = open.fault.map_or(TONEWOOD_FAULT_NONE, fault_code);
            status.transport_frame = open.clock.frame;
            status.transport_host_ns = open.clock.host_ns;
            status.callbacks = session.callbacks;
            status.capture_dropped_frames = controller.capture_dropped_frames();
            status.midi_events = open.midi_events;
            status.midi_dropped = session.midi_dropped;
            status.song_missed_frames = session.song_underruns;
            status.sample_rate_hz = open.rate_hz;
            status.buffer_frames = open.buffer_frames;
            status.input_channels = open.inputs;
            status.output_channels = open.outputs;
            status.overloads = session.overloads;
            status.latch_reason = latch_code(session.monitor.reason);
            // From the same read as the frame and its time.
            status.playing = u8::from(open.clock.playing && !faulted);
            status.waiting = u8::from(open.clock.waiting && !faulted);
            status.recording = u8::from(session.recording && !faulted);
            status.armed = u8::from(controller.armed());
            status.latch_engaged = u8::from(session.monitor.engaged);
            // A stopped device is silent whatever the last block reported.
            status.fully_muted = u8::from(session.monitor.fully_muted || faulted);
            status.hardware_direct_mic_risk = u8::from(session.monitor.hardware_direct_mic_risk);
            status.simulated = u8::from(matches!(open.device, Device::Simulated(_)));
            status.punch_in_pending = u8::from(punch_pending);
            status.aliases_pending = u8::from(open.aliases_pending);
            status.latency_frames = open.latency.round_trip;
            status.count_in = open.count_in_ends.iter().filter(|&&e| e < left).count() as u32;
        }
        if let Some(state) = self.passing {
            status.state = state;
        }
        self.shared.status.publish(status);
    }

    fn publish_lists(&mut self) {
        self.lists.generation += 1;
        self.shared.lists.set(self.lists.clone());
    }

    /// Rebuilds the device and MIDI lists.
    fn refresh(&mut self) -> Result<(), Outcome> {
        let mut failed = None;
        let mut devices = Vec::new();
        match tonewood_macos::devices() {
            Ok(found) => {
                devices.extend(found.iter().map(|d| {
                    let rates = d.sample_rates.iter().fold(0, |bits, &hz| {
                        bits | match hz {
                            44_100 => TONEWOOD_RATE_44100,
                            48_000 => TONEWOOD_RATE_48000,
                            88_200 => TONEWOOD_RATE_88200,
                            96_000 => TONEWOOD_RATE_96000,
                            _ => 0,
                        }
                    });
                    TonewoodDevice {
                        uid: fixed(&d.uid),
                        name: fixed(&d.name),
                        input_channels: d.input_channels,
                        output_channels: d.output_channels,
                        sample_rates: rates,
                        min_buffer_frames: d.buffer_range.0,
                        max_buffer_frames: d.buffer_range.1,
                        sample_rate_hz: d.sample_rate,
                        buffer_frames: d.buffer_frames,
                        simulated: 0,
                    }
                }));
            }
            Err(Error::Unsupported) => {}
            Err(e) => failed = Some(open_error(&e)),
        }
        if self.options.simulated.is_some() {
            devices.push(TonewoodDevice {
                uid: fixed(TONEWOOD_SIMULATED_UID),
                name: fixed("Simulated device (records nothing real)"),
                input_channels: sim::INPUTS as u32,
                output_channels: sim::OUTPUTS as u32,
                sample_rates: TONEWOOD_RATE_44100
                    | TONEWOOD_RATE_48000
                    | TONEWOOD_RATE_88200
                    | TONEWOOD_RATE_96000,
                min_buffer_frames: sim::BUFFER_RANGE.0,
                max_buffer_frames: sim::BUFFER_RANGE.1,
                sample_rate_hz: 48_000,
                buffer_frames: 64,
                simulated: 1,
            });
        }
        self.lists.devices = devices;
        // While MIDI runs, its changes keep the list current.
        if !self.open.as_ref().is_some_and(|o| o.midi.is_some()) {
            self.lists.midi_ports.clear();
            match tonewood_macos::midi_sources() {
                Ok(sources) => {
                    for source in sources {
                        self.set_midi_port(&source, -1, true);
                    }
                }
                Err(Error::Unsupported) => {}
                Err(e) => failed = Some(open_error(&e)),
            }
        }
        self.publish_lists();
        self.emit(TONEWOOD_EVENT_DEVICES_CHANGED, 0, ok());
        failed.map_or(Ok(()), Err)
    }

    /// Republishes the alias list. `uid` is the device edited, if only one.
    fn aliases_changed(&mut self, uid: Option<&str>) -> Outcome {
        self.lists.aliases = self
            .aliases
            .inputs()
            .map(|(uid, channel, a)| {
                alias(
                    uid,
                    channel,
                    &a.name,
                    TONEWOOD_ALIAS_INPUT,
                    input_word(a.kind),
                )
            })
            .chain(self.aliases.outputs().map(|(uid, channel, a)| {
                alias(
                    uid,
                    channel,
                    &a.name,
                    TONEWOOD_ALIAS_OUTPUT,
                    output_word(a.role),
                )
            }))
            .collect();
        self.publish_lists();
        let Some(open) = self.open.as_mut() else {
            return ok();
        };
        let controller = open.device.controller();
        let pending = controller
            .settings()
            .is_some_and(|s| labels_differ(&self.aliases, &open.uid, s));
        let recording = controller.status().recording;
        open.aliases_pending = pending;
        if !pending {
            return ok();
        }
        let concerns_open = uid.map_or(true, |uid| uid == open.uid);
        // The session still routes by the old labels, so nothing live may stay
        // in the mix. Changing the label back does not turn it on again.
        open.unmonitor = true;
        self.unmonitor();
        // A take already rolling carries on.
        if !recording {
            let why = reopen_first();
            self.cancel_punch_in(why.code, &why.text);
        }
        if !concerns_open {
            return ok();
        }
        Outcome {
            values: [1, 0],
            ..refused(
                TONEWOOD_CODE_OK,
                "applies when the device is next opened; software monitoring is off",
            )
        }
    }
}

fn alias(uid: &str, channel: u32, name: &str, direction: u32, word: u32) -> TonewoodAlias {
    TonewoodAlias {
        device_uid: fixed(uid),
        name: fixed(name),
        direction,
        channel,
        kind_or_role: word,
    }
}

fn input_word(kind: tonewood_kernel::InputKind) -> u32 {
    use tonewood_kernel::InputKind::*;
    match kind {
        Mic => TONEWOOD_INPUT_MIC,
        Instrument => TONEWOOD_INPUT_INSTRUMENT,
        Line => TONEWOOD_INPUT_LINE,
        Digital => TONEWOOD_INPUT_DIGITAL,
        Unknown => TONEWOOD_INPUT_UNKNOWN,
    }
}

fn output_word(role: tonewood_kernel::OutputRole) -> u32 {
    use tonewood_kernel::OutputRole::*;
    match role {
        Mains => TONEWOOD_OUTPUT_MAINS,
        Headphones => TONEWOOD_OUTPUT_HEADPHONES,
        Other => TONEWOOD_OUTPUT_OTHER,
        Unknown => TONEWOOD_OUTPUT_UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use tonewood_kernel::CapturedMidi;

    use super::*;

    #[test]
    fn only_the_pedals_of_what_was_played_are_kept() {
        let at = |frame, port, message| CapturedMidi {
            frame,
            port: PortId(port),
            message,
            late: None,
        };
        let cc = |controller, value| MidiMessage::ControlChange {
            channel: 0,
            controller,
            value,
        };
        let note = MidiMessage::NoteOn {
            channel: 0,
            key: 60,
            velocity: 90,
        };
        let all = Retrospective {
            sample_rate: SampleRate::Hz48000,
            channels: 0,
            frames: 1_000,
            audio: Vec::new(),
            spans: Vec::new(),
            midi: vec![
                at(0, 0, cc(SUSTAIN_PEDAL, 127)),
                // A keyboard that nobody plays, and a knob.
                at(10, 1, cc(SUSTAIN_PEDAL, 0)),
                at(20, 0, cc(21, 99)),
                at(100, 0, note),
                at(200, 1, cc(MODULATION_WHEEL, 80)),
                at(500, 0, cc(RESET_CONTROLLERS, 0)),
            ],
            midi_cut_short: false,
        };
        let played = Played {
            start: 0,
            frames: 1_000,
            position: None,
        };
        let none = Latency {
            round_trip: 0,
            way_in: 0,
        };
        let kept = KeptKeys::of(&all, &played, none).expect("a key");
        let controls: Vec<_> = (kept.controls.iter())
            .map(|c| (c.frame, c.controller, c.value))
            .collect();
        assert_eq!(
            controls,
            [
                (0, SUSTAIN_PEDAL, 127),
                (500, SUSTAIN_PEDAL, 0),
                (500, MODULATION_WHEEL, 0)
            ]
        );
    }

    #[test]
    fn notes_go_where_they_were_heard() {
        let note = |frame, key, late| CapturedMidi {
            frame,
            port: PortId(0),
            message: MidiMessage::NoteOn {
                channel: 0,
                key,
                velocity: 90,
            },
            late,
        };
        let all = Retrospective {
            sample_rate: SampleRate::Hz48000,
            channels: 0,
            frames: 1_000,
            audio: Vec::new(),
            spans: Vec::new(),
            // One heard from the keyboard itself, one through the song's
            // instrument, and one of those at the very end.
            midi: vec![
                note(300, 60, None),
                note(400, 62, Some(15)),
                note(990, 64, Some(15)),
            ],
            midi_cut_short: false,
        };
        let played = Played {
            start: 0,
            frames: 1_000,
            position: Some(5_000),
        };
        let latency = Latency {
            round_trip: 200,
            way_in: 30,
        };
        let kept = KeptKeys::of(&all, &played, latency).expect("keys");
        // As the app does with what was played along with the song.
        let placed = kept.placed(4, 5_000, 200, 800);
        let starts: Vec<_> = placed.keys.iter().map(|k| (k.key, k.start)).collect();
        // Struck to what had been heard 170 frames before, and heard with the
        // song 15 frames on.
        assert_eq!(starts, [(60, 130), (62, 415), (64, 1_005)]);
        assert!(placed.keys.iter().all(|k| k.frames > 0));
    }

    #[test]
    fn a_knob_tells_its_latest_value_and_a_button_every_press() {
        let mut controls = Controls::default();
        let mut take = |controller, value, reset| {
            controls.take(BlockMidiEvent {
                offset: 0,
                port: PortId(0),
                message: MidiMessage::ControlChange {
                    channel: 15,
                    controller,
                    value,
                },
                reset,
            });
        };
        for value in [3, 4, 9] {
            take(7, value, false);
        }
        for value in [127, 0, 127, 0] {
            take(118, value, false);
        }
        take(7, 12, false);
        take(64, 0, true);
        take(123, 0, false);
        let press = |value| (PortId(0), 15 * 256 + 118, value);
        assert_eq!(
            controls.0,
            [
                (PortId(0), 15 * 256 + 7, 12),
                press(127),
                press(0),
                press(127),
                press(0)
            ]
        );
    }
}
