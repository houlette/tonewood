//! Retrospective Capture (Spec Section 4, "Always Listening"): the last two
//! minutes of the recording inputs and MIDI, kept while stopped or playing so
//! that something played without recording can still be taken.
//!
//! [`RetrospectiveTap`] lives on the audio thread and overwrites the oldest
//! audio forever. [`RetrospectiveReader`] copies the latest part out from any
//! other thread, as often as wanted, while the tap keeps writing. Neither waits
//! for the other.
//!
//! * **Two threads, one ring.** Every word is an atomic. A reader copies first
//!   and then asks how far the writer has got, and gives up whatever may have
//!   been overwritten meanwhile (see [`Overwriting`]). The ring is
//!   [`SPARE_SECONDS`] longer than asked for, so that a copy that takes less
//!   than that loses nothing.
//! * **Where it belongs in the song.** The tap notes each time the transport
//!   starts, stops or jumps. [`Retrospective::spans`] says which frames were
//!   played along with what.
//! * **MIDI** is cut to the same window. A key already down as it starts is left
//!   out, but pedals, controllers, program and bend are set as they were. What
//!   is still down as it ends is let go.

use std::path::Path;
use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{BwfStreamWriter, SampleRate, WavBitDepth, WavError, WavLayout, WavSpec};

use crate::cache_padded::CachePadded;
use crate::midi::{BlockMidiEvent, MidiMessage, PortId, MAX_MIDI_PORTS};

/// What the spec asks for.
pub const RETROSPECTIVE_SECONDS: u32 = 120;
/// How long a copy may take before it loses its oldest audio.
const SPARE_SECONDS: u32 = 5;
/// Transport starts, stops and jumps remembered.
const MARKS: usize = 4096;
/// Frame, song position (each in two halves).
const MARK_WORDS: usize = 4;
/// Frame (in two halves), message, port with [`late_bits`].
const EVENT_WORDS: usize = 4;
/// What counts as playing: -50 dBFS, above a quiet room and below soft picking.
const HEARD: f32 = 0.003_162;
/// A stretch with this many tenths of a second of sound is something played,
/// and not a guitar being put down.
const PLAYED_TENTHS: usize = 30;
/// Song position of a mark while the transport stands still.
const STILL: u64 = u64::MAX;

const SUSTAIN: u8 = 64;
const ALL_SOUND_OFF: u8 = 120;
/// Lets go of the pedals and puts the wheels back.
pub const RESET_CONTROLLERS: u8 = 121;
/// This and the channel modes above it let go of every key.
const ALL_NOTES_OFF: u8 = 123;
/// The velocity that says nothing about how fast a key came up.
const RELEASE: u8 = 64;

/// A ring of items of `width` words that one writer overwrites forever.
struct Overwriting {
    words: Box<[AtomicU32]>,
    width: usize,
    capacity: u64,
    /// Items whose slots the writer may have begun to overwrite.
    begun: CachePadded<AtomicU64>,
    /// Items written.
    done: CachePadded<AtomicU64>,
}

impl Overwriting {
    fn new(capacity: usize, width: usize) -> Self {
        let words: Box<[AtomicU32]> = (0..capacity * width).map(|_| AtomicU32::new(0)).collect();
        // Fresh zeros may not be real memory yet, and the first write to each
        // page would then stop the audio thread.
        for word in &words {
            word.store(0, Ordering::Relaxed);
        }
        Self {
            words,
            width,
            capacity: capacity as u64,
            begun: CachePadded::new(AtomicU64::new(0)),
            done: CachePadded::new(AtomicU64::new(0)),
        }
    }

    /// Appends `items` (at most the capacity), `word(item, w)` each. Only one
    /// thread may call this.
    #[nonblocking]
    fn write(&self, items: usize, word: impl Fn(usize, usize) -> u32) {
        let from = self.done.load(Ordering::Relaxed);
        let to = from + items as u64;
        self.begun.store(to, Ordering::Relaxed);
        // `begun` must be visible before any new word is.
        fence(Ordering::Release);
        let mut slot = (from % self.capacity) as usize;
        for item in 0..items {
            let at = slot * self.width;
            if let Some(words) = self.words.get(at..at + self.width) {
                for (w, stored) in words.iter().enumerate() {
                    stored.store(word(item, w), Ordering::Relaxed);
                }
            }
            slot += 1;
            if slot as u64 == self.capacity {
                slot = 0;
            }
        }
        self.done.store(to, Ordering::Release);
    }

    fn done(&self) -> u64 {
        self.done.load(Ordering::Acquire)
    }

    /// Copies items `from..to`, which must have been written, as far as they
    /// are still there. Returns the first item copied and the words from it on.
    fn read(&self, from: u64, to: u64) -> (u64, Vec<u32>) {
        let from = from.max(self.done().saturating_sub(self.capacity)).min(to);
        let count = (to - from) as usize;
        let mut out = Vec::with_capacity(count * self.width);
        let mut left = count;
        let mut slot = (from % self.capacity) as usize;
        while left > 0 {
            let n = left.min(self.capacity as usize - slot);
            let run = &self.words[slot * self.width..(slot + n) * self.width];
            out.extend(run.iter().map(|word| word.load(Ordering::Relaxed)));
            left -= n;
            slot = 0;
        }
        // Pairs with the writer's fence: a word from a later item means that
        // `begun` has moved past it.
        fence(Ordering::Acquire);
        let intact = self
            .begun
            .load(Ordering::Relaxed)
            .saturating_sub(self.capacity)
            .clamp(from, to);
        out.drain(..(intact - from) as usize * self.width);
        (intact, out)
    }
}

#[nonblocking]
fn halves(value: u64) -> [u32; 2] {
    [value as u32, (value >> 32) as u32]
}

fn whole(low: u32, high: u32) -> u64 {
    u64::from(low) | u64::from(high) << 32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetrospectiveConfig {
    pub sample_rate: SampleRate,
    /// Audio channels; 0 keeps only MIDI.
    pub channels: usize,
    pub seconds: u32,
    /// MIDI events kept, whatever their age.
    pub midi_events: usize,
}

impl RetrospectiveConfig {
    pub fn new(sample_rate: SampleRate, channels: usize) -> Self {
        Self {
            sample_rate,
            channels,
            seconds: RETROSPECTIVE_SECONDS,
            midi_events: 1 << 17,
        }
    }
}

struct Shared {
    config: RetrospectiveConfig,
    /// Its count is the clock of the other two, which are written before it.
    audio: Overwriting,
    marks: Overwriting,
    midi: Overwriting,
}

/// Audio-thread side.
pub struct RetrospectiveTap {
    shared: Arc<Shared>,
    frame: u64,
    /// Song position the next frame has if the transport goes on as it is;
    /// `None` before the first mark.
    expected: Option<u64>,
    /// As in [`Self::heard_live`].
    late: Option<usize>,
}

/// Copies out what was played. Cheap to clone, and usable after the tap has
/// gone.
#[derive(Clone)]
pub struct RetrospectiveReader {
    shared: Arc<Shared>,
}

/// Allocates everything: 4 bytes a channel and frame (24 MB a channel for 120
/// seconds at 48 kHz) and 16 a MIDI event.
pub fn retrospective(config: RetrospectiveConfig) -> (RetrospectiveTap, RetrospectiveReader) {
    let config = RetrospectiveConfig {
        seconds: config.seconds.max(1),
        ..config
    };
    let seconds = config.seconds as usize + SPARE_SECONDS as usize;
    let shared = Arc::new(Shared {
        config,
        audio: Overwriting::new(
            seconds * config.sample_rate.as_hz() as usize,
            config.channels,
        ),
        marks: Overwriting::new(MARKS, MARK_WORDS),
        midi: Overwriting::new(config.midi_events.max(1), EVENT_WORDS),
    });
    let tap = RetrospectiveTap {
        shared: Arc::clone(&shared),
        frame: 0,
        expected: None,
        late: None,
    };
    (tap, RetrospectiveReader { shared })
}

/// How late a key was heard, above the eight bits of its port.
#[nonblocking]
fn late_bits(late: Option<usize>) -> u32 {
    late.map_or(0, |late| (late.min(0xFF_FFFE) as u32 + 1) << 8)
}

impl RetrospectiveTap {
    /// Says how many frames after its event a key pushed from now on was heard
    /// from an instrument played live, or that none played it.
    #[nonblocking]
    pub fn heard_live(&mut self, late: Option<usize>) {
        self.late = late;
    }

    /// Keeps `frames` of planar `inputs` (missing channels are silent) and the
    /// `events` within them. The last `moved` frames were played along with the
    /// song from `position` on; before them it stood still.
    #[nonblocking]
    pub fn push(
        &mut self,
        inputs: &[&[f32]],
        events: &[BlockMidiEvent],
        frames: usize,
        moved: usize,
        position: u64,
    ) {
        let moved = moved.min(frames);
        let still = frames - moved;
        if still > 0 {
            self.mark(0, STILL);
        }
        if moved > 0 {
            self.mark(still, position);
            self.expected = Some(position.saturating_add(moved as u64));
        }
        for event in events {
            // The rest would only push out what can be played.
            let Some(message) = pack(event.message) else {
                continue;
            };
            let offset = (event.offset as usize).min(frames.saturating_sub(1));
            let [low, high] = halves(self.frame + offset as u64);
            let port = u32::from(event.port.0) | late_bits(self.late);
            let words = [low, high, message, port];
            self.shared
                .midi
                .write(1, |_, w| words.get(w).copied().unwrap_or(0));
        }
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(self.shared.audio.capacity as usize);
            self.shared.audio.write(n, |frame, channel| {
                inputs
                    .get(channel)
                    .and_then(|c| c.get(done + frame))
                    .map_or(0, |s| s.to_bits())
            });
            done += n;
        }
        self.frame += frames as u64;
    }

    /// Notes that the song is at `position`, `offset` frames from here, unless
    /// that was to be expected.
    #[nonblocking]
    fn mark(&mut self, offset: usize, position: u64) {
        if self.expected == Some(position) {
            return;
        }
        self.expected = Some(position);
        let [low, high] = halves(self.frame + offset as u64);
        let [at_low, at_high] = halves(position);
        let words = [low, high, at_low, at_high];
        self.shared
            .marks
            .write(1, |_, w| words.get(w).copied().unwrap_or(0));
    }
}

/// Frames that were played along with one stretch of the song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// First frame, counted from the start of the capture.
    pub start: usize,
    pub frames: usize,
    /// Song position of the first frame; `None` while the transport stood
    /// still, or if that is no longer known.
    pub position: Option<u64>,
}

/// The part of a capture in which something was played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Played {
    /// First frame, counted from the start of the capture.
    pub start: usize,
    pub frames: usize,
    /// Song position of the first frame; `None` if it was played while the
    /// transport stood still.
    pub position: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedMidi {
    /// Frame, counted from the start of the capture. A release added at the
    /// end is at its length.
    pub frame: usize,
    pub port: PortId,
    pub message: MidiMessage,
    /// How many frames later an instrument played live let it be heard; `None`
    /// if none did.
    pub late: Option<usize>,
}

/// An event with its frame since the tap began.
type Kept = (u64, PortId, MidiMessage, Option<usize>);

/// MIDI's channel 10, counted from 0.
const DRUMS: u8 = 9;

/// A key that was held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedKey {
    /// The keyboard it is on: a port, and a channel from 0.
    pub port: PortId,
    pub channel: u8,
    /// Frame, counted from the start of the capture.
    pub frame: usize,
    pub frames: usize,
    pub key: u8,
    pub velocity: u8,
    /// As in [`CapturedMidi`].
    pub late: Option<usize>,
}

/// What was played, copied out.
#[derive(Debug, Clone, PartialEq)]
pub struct Retrospective {
    pub sample_rate: SampleRate,
    pub channels: usize,
    pub frames: usize,
    /// Interleaved.
    pub audio: Vec<f32>,
    /// All of the capture, in order, without gaps.
    pub spans: Vec<Span>,
    /// In order. Channel messages only.
    pub midi: Vec<CapturedMidi>,
    /// There was so much MIDI that the start of it is gone.
    pub midi_cut_short: bool,
}

impl RetrospectiveReader {
    pub fn sample_rate(&self) -> SampleRate {
        self.shared.config.sample_rate
    }

    /// Frames there are to take: all since the tap began, up to the configured
    /// length.
    pub fn available(&self) -> u64 {
        self.shared.audio.done().min(self.longest())
    }

    /// Frames since the tap began, for [`Self::take_midi`].
    pub fn now(&self) -> u64 {
        self.shared.audio.done()
    }

    /// Copies only the MIDI, from frame `since` on, counted as by
    /// [`Self::now`]: it is kept for far longer than the audio. Allocates.
    pub fn take_midi(&self, since: u64) -> Retrospective {
        let end = self.now();
        let start = since.min(end);
        let (midi, midi_cut_short) = self.midi(start, end);
        Retrospective {
            sample_rate: self.sample_rate(),
            channels: 0,
            frames: (end - start) as usize,
            audio: Vec::new(),
            spans: self.spans(start, end),
            midi,
            midi_cut_short,
        }
    }

    fn longest(&self) -> u64 {
        u64::from(self.shared.config.seconds) * u64::from(self.sample_rate().as_hz())
    }

    /// Copies the last `frames`, or as many as are [`available`](Self::available).
    /// Nothing is removed, so the same can be taken again. Allocates, and takes
    /// a while: not for the audio thread, nor one that draws.
    pub fn take(&self, frames: u64) -> Retrospective {
        let shared = &*self.shared;
        // Everything the tap wrote before this count is visible from here on.
        let end = shared.audio.done();
        let wanted = end - frames.min(self.longest()).min(end);
        let (start, words) = shared.audio.read(wanted, end);
        let (midi, midi_cut_short) = self.midi(start, end);
        let frames = (end - start) as usize;
        Retrospective {
            sample_rate: self.sample_rate(),
            channels: shared.config.channels,
            frames,
            audio: words.into_iter().map(f32::from_bits).collect(),
            spans: self.spans(start, end),
            midi,
            midi_cut_short,
        }
    }

    /// What was played from frame `start` to `end`, and whether the start of it
    /// is gone.
    fn midi(&self, start: u64, end: u64) -> (Vec<CapturedMidi>, bool) {
        let midi = &self.shared.midi;
        let (first_event, events) = midi.read(0, midi.done());
        let events: Vec<Kept> = events
            .chunks_exact(EVENT_WORDS)
            .filter_map(|w| {
                let late = (w[3] >> 8).checked_sub(1).map(|late| late as usize);
                Some((whole(w[0], w[1]), PortId(w[3] as u8), unpack(w[2])?, late))
            })
            .collect();
        let cut_short =
            first_event > 0 && events.first().map_or(true, |&(frame, ..)| frame >= start);
        (cut_midi(&events, start, end), cut_short)
    }

    fn spans(&self, start: u64, end: u64) -> Vec<Span> {
        let (_, marks) = self.shared.marks.read(0, self.shared.marks.done());
        // Where the song is from `at` on; unknown until the first mark.
        let (mut at, mut position) = (0, STILL);
        let mut spans = Vec::new();
        let mut close = |at: u64, position: u64, until: u64| {
            let (from, until) = (at.max(start), until.min(end));
            if from < until {
                spans.push(Span {
                    start: (from - start) as usize,
                    frames: (until - from) as usize,
                    position: (position != STILL).then(|| position + (from - at)),
                });
            }
        };
        for mark in marks.chunks_exact(MARK_WORDS) {
            let next = whole(mark[0], mark[1]);
            close(at, position, next);
            (at, position) = (next, whole(mark[2], mark[3]));
        }
        close(at, position, end);
        spans
    }
}

impl Retrospective {
    /// Song position of the first frame if this is to line up with the last
    /// stretch that was played along with the song. Negative if it starts
    /// before the song does; `None` if the transport stood still throughout.
    pub fn position(&self) -> Option<i64> {
        self.spans
            .iter()
            .rev()
            .find_map(|span| Some(span.position? as i64 - span.start as i64))
    }

    /// What was just played: the last stretch, with the song or without, that
    /// holds three seconds of sound or of keys held down, or else the one that
    /// holds most. Silence before and after is left out, but for half a second.
    /// `None` if there is no sound in the audio at all, nor a key played.
    pub fn played(&self) -> Option<Played> {
        let rate = self.sample_rate.as_hz() as usize;
        let (tenth, margin) = (rate / 10, rate / 2);
        let keys = self.keys();
        let mut most: Option<(usize, Played)> = None;
        for span in self.spans.iter().rev() {
            let end = span.start + span.frames;
            let audio = self
                .audio
                .get(span.start * self.channels..end * self.channels)?;
            let mut busy: Vec<bool> = if self.channels == 0 {
                Vec::new()
            } else {
                audio
                    .chunks(tenth * self.channels)
                    .map(|part| part.iter().any(|s| s.abs() >= HEARD))
                    .collect()
            };
            busy.resize(span.frames.div_ceil(tenth), false);
            // Those struck in it; one held from before has no start here.
            let struck = |k: &&CapturedKey| (span.start..end).contains(&k.frame);
            for key in keys.iter().filter(struck) {
                let last = (key.frame + key.frames.max(1)).min(end) - 1;
                let held = (key.frame - span.start) / tenth..=(last - span.start) / tenth;
                if let Some(held) = busy.get_mut(held) {
                    held.fill(true);
                }
            }
            let mut heard = (0..).zip(busy).filter(|(_, busy)| *busy).map(|(n, _)| n);
            let Some(first) = heard.next() else {
                continue;
            };
            let (mut tenths, mut last) = (1, first);
            for n in heard {
                (tenths, last) = (tenths + 1, n);
            }
            if most.is_some_and(|(before, _)| before >= tenths) {
                continue;
            }
            let skipped = (first * tenth).saturating_sub(margin);
            let until = ((last + 1) * tenth + margin).min(span.frames);
            let played = Played {
                start: span.start + skipped,
                frames: until - skipped,
                position: span.position.map(|p| p + skipped as u64),
            };
            most = Some((tenths, played));
            if tenths >= PLAYED_TENTHS {
                break;
            }
        }
        most.map(|(_, played)| played)
    }

    /// Whether the audio sounds anywhere in `played`.
    pub fn sounds_in(&self, played: &Played) -> bool {
        let end = played.start + played.frames;
        self.audio
            .get(played.start * self.channels..end * self.channels)
            .is_some_and(|audio| audio.iter().any(|s| s.abs() >= HEARD))
    }

    /// The keys that were played, in the order in which they were struck. Not
    /// the pads of a drum kit, which sends on channel 10: they are no pitches.
    pub fn keys(&self) -> Vec<CapturedKey> {
        let mut keys: Vec<CapturedKey> = Vec::new();
        // Which of them is still down, for each port, channel and key.
        let mut down: Vec<(PortId, u8, u8, usize)> = Vec::new();
        for event in &self.midi {
            let released = match event.message {
                MidiMessage::NoteOn {
                    channel,
                    key,
                    velocity,
                } if channel != DRUMS => {
                    down.push((event.port, channel, key, keys.len()));
                    keys.push(CapturedKey {
                        port: event.port,
                        channel,
                        frame: event.frame,
                        frames: 0,
                        key,
                        velocity,
                        late: event.late,
                    });
                    continue;
                }
                MidiMessage::NoteOff { channel, key, .. } => (down.iter())
                    .position(|d| (d.0, d.1, d.2) == (event.port, channel, key))
                    .map(|at| down.remove(at))
                    .into_iter()
                    .collect(),
                // All of its keys at once.
                MidiMessage::ControlChange {
                    channel,
                    controller,
                    ..
                } if controller == ALL_SOUND_OFF || controller >= ALL_NOTES_OFF => {
                    let (gone, left): (Vec<_>, Vec<_>) =
                        (down.iter().copied()).partition(|d| (d.0, d.1) == (event.port, channel));
                    down = left;
                    gone
                }
                _ => continue,
            };
            for (.., at) in released {
                keys[at].frames = event.frame.saturating_sub(keys[at].frame);
            }
        }
        for (.., at) in down {
            keys[at].frames = self.frames.saturating_sub(keys[at].frame);
        }
        keys
    }

    /// Writes the audio to a new Broadcast WAV, stamped with
    /// [`Self::position`] (0 if there is none, or it is negative). Fails if the
    /// file exists or there is no audio. After an error there is no file, and
    /// this can be tried again elsewhere.
    pub fn write_wav(
        &self,
        path: impl AsRef<Path>,
        bit_depth: WavBitDepth,
    ) -> Result<WavLayout, WavError> {
        if self.frames == 0 || self.channels == 0 {
            return Err(WavError::InvalidHeader("nothing was captured"));
        }
        let channels = u16::try_from(self.channels).map_err(|_| WavError::ChannelMismatch)?;
        let path = path.as_ref();
        let spec = WavSpec::new(self.sample_rate, channels, bit_depth);
        let mut writer = BwfStreamWriter::create_new(path, &spec)?;
        writer.set_time_reference(self.position().unwrap_or(0).max(0) as u64);
        let written = self
            .audio
            .chunks(8192 * self.channels)
            .try_for_each(|part| writer.write_interleaved(part))
            .and_then(|()| writer.finalize());
        if written.is_err() {
            let _ = std::fs::remove_file(path);
        }
        written
    }
}

/// A channel message as `status, data, data` in the low three bytes.
#[nonblocking]
fn pack(message: MidiMessage) -> Option<u32> {
    let (status, channel, d1, d2) = match message {
        MidiMessage::NoteOff {
            channel,
            key,
            velocity,
        } => (0x80, channel, key, velocity),
        MidiMessage::NoteOn {
            channel,
            key,
            velocity,
        } => (0x90, channel, key, velocity),
        MidiMessage::PolyPressure {
            channel,
            key,
            pressure,
        } => (0xa0, channel, key, pressure),
        MidiMessage::ControlChange {
            channel,
            controller,
            value,
        } => (0xb0, channel, controller, value),
        MidiMessage::ProgramChange { channel, program } => (0xc0, channel, program, 0),
        MidiMessage::ChannelPressure { channel, pressure } => (0xd0, channel, pressure, 0),
        MidiMessage::PitchBend { channel, value } => {
            (0xe0, channel, (value & 0x7f) as u8, (value >> 7) as u8)
        }
        _ => return None,
    };
    Some(u32::from_le_bytes([
        status | (channel & 0x0f),
        d1 & 0x7f,
        d2 & 0x7f,
        0,
    ]))
}

fn unpack(word: u32) -> Option<MidiMessage> {
    let [status, d1, d2, _] = word.to_le_bytes();
    MidiMessage::channel_voice(status, d1, d2)
}

/// What one channel of one port was set to.
#[derive(Clone)]
struct Channel {
    controllers: [Option<u8>; ALL_SOUND_OFF as usize],
    program: Option<u8>,
    pressure: Option<u8>,
    bend: Option<u16>,
    /// Times each key was pressed within the window and not let go.
    down: [u32; 128],
}

impl Channel {
    const NEW: Self = Self {
        controllers: [None; ALL_SOUND_OFF as usize],
        program: None,
        pressure: None,
        bend: None,
        down: [0; 128],
    };

    fn set(&mut self, message: MidiMessage) {
        match message {
            MidiMessage::ControlChange {
                controller: RESET_CONTROLLERS,
                ..
            } => {
                // Those that MIDI's recommended practice 15 resets.
                for controller in [1, 2, 4, 11, 64, 65, 66, 67] {
                    self.controllers[controller] = None;
                }
                self.pressure = None;
                self.bend = None;
            }
            MidiMessage::ControlChange {
                controller, value, ..
            } => {
                if let Some(kept) = self.controllers.get_mut(usize::from(controller)) {
                    *kept = Some(value);
                }
            }
            MidiMessage::ProgramChange { program, .. } => self.program = Some(program),
            MidiMessage::ChannelPressure { pressure, .. } => self.pressure = Some(pressure),
            MidiMessage::PitchBend { value, .. } => self.bend = Some(value),
            _ => {}
        }
    }

    /// The messages that set a channel to this. The bank controllers (0 and 32)
    /// come before the program they choose from.
    fn messages(&self, channel: u8) -> Vec<MidiMessage> {
        let mut out: Vec<MidiMessage> = (0_u8..)
            .zip(&self.controllers)
            .filter_map(|(controller, value)| {
                Some(MidiMessage::ControlChange {
                    channel,
                    controller,
                    value: (*value)?,
                })
            })
            .collect();
        out.extend(
            self.program
                .map(|program| MidiMessage::ProgramChange { channel, program }),
        );
        out.extend(
            self.pressure
                .map(|pressure| MidiMessage::ChannelPressure { channel, pressure }),
        );
        out.extend(
            self.bend
                .map(|value| MidiMessage::PitchBend { channel, value }),
        );
        out
    }
}

fn channel_of(message: MidiMessage) -> Option<u8> {
    Some((pack(message)? & 0x0f) as u8)
}

/// The events of `start..end` as something that can be played by itself.
fn cut_midi(events: &[Kept], start: u64, end: u64) -> Vec<CapturedMidi> {
    let mut channels = vec![Channel::NEW; MAX_MIDI_PORTS * 16];
    let index = |port: PortId, channel: u8| {
        usize::from(port.0) % MAX_MIDI_PORTS * 16 + usize::from(channel)
    };
    let first = events.partition_point(|&(frame, ..)| frame < start);
    let (before, within) = events.split_at(first);
    for &(_, port, message, _) in before {
        if let Some(channel) = channel_of(message) {
            channels[index(port, channel)].set(message);
        }
    }
    let each = || (0..MAX_MIDI_PORTS as u8).flat_map(|p| (0..16).map(move |c| (PortId(p), c)));
    let mut out = Vec::new();
    let mut add = |frame: usize, port, message, late| {
        out.push(CapturedMidi {
            frame,
            port,
            message,
            late,
        });
    };
    for (port, channel) in each() {
        for message in channels[index(port, channel)].messages(channel) {
            add(0, port, message, None);
        }
    }
    // Anything at `end` or later was played after the audio was counted.
    for &(frame, port, message, late) in within.iter().take_while(|&&(frame, ..)| frame < end) {
        let Some(channel) = channel_of(message) else {
            continue;
        };
        let state = &mut channels[index(port, channel)];
        state.set(message);
        match message {
            MidiMessage::NoteOn { key, .. } => state.down[usize::from(key)] += 1,
            MidiMessage::NoteOff { key, .. } => {
                let down = &mut state.down[usize::from(key)];
                if *down == 0 {
                    continue;
                }
                *down -= 1;
            }
            MidiMessage::PolyPressure { key, .. } if state.down[usize::from(key)] == 0 => continue,
            MidiMessage::ControlChange { controller, .. }
                if controller == ALL_SOUND_OFF || controller >= ALL_NOTES_OFF =>
            {
                state.down = [0; 128];
            }
            _ => {}
        }
        add((frame - start) as usize, port, message, late);
    }
    let length = (end - start) as usize;
    for (port, channel) in each() {
        let state = &channels[index(port, channel)];
        for (key, &down) in (0_u8..).zip(&state.down) {
            for _ in 0..down {
                let velocity = RELEASE;
                add(
                    length,
                    port,
                    MidiMessage::NoteOff {
                        channel,
                        key,
                        velocity,
                    },
                    None,
                );
            }
        }
        if state.controllers[usize::from(SUSTAIN)].is_some_and(|v| v > 0) {
            add(
                length,
                port,
                MidiMessage::ControlChange {
                    channel,
                    controller: SUSTAIN,
                    value: 0,
                },
                None,
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_copy_that_was_overtaken_keeps_only_what_is_intact() {
        // A ring small enough to be lapped many times during a copy.
        let ring = Arc::new(Overwriting::new(4096, 2));
        let done = Arc::new(AtomicBool::new(false));
        let writer = {
            let (ring, done) = (Arc::clone(&ring), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut next = 0_u32;
                while !done.load(Ordering::Relaxed) {
                    let n = 1 + (next as usize * 7) % 300;
                    ring.write(n, |i, w| (next + i as u32).wrapping_mul(w as u32 + 1));
                    next = next.wrapping_add(n as u32);
                }
            })
        };
        let (mut items, mut overtaken) = (0, 0);
        while items < 2_000_000 || overtaken == 0 {
            let to = ring.done();
            let from = to.saturating_sub(4096);
            let (first, words) = ring.read(from, to);
            assert_eq!(words.len() as u64, (to - first) * 2);
            for (i, pair) in (first..to).zip(words.chunks_exact(2)) {
                assert_eq!(pair, [i as u32, (i as u32).wrapping_mul(2)], "item {i}");
            }
            items += to - first;
            overtaken += u32::from(first > from);
        }
        done.store(true, Ordering::Relaxed);
        writer.join().expect("writer");
    }

    #[test]
    fn channel_messages_survive_packing() {
        for status in 0x80..=0xef_u8 {
            for (d1, d2) in [(0, 1), (127, 127), (64, 3), (5, 0)] {
                let message = MidiMessage::channel_voice(status, d1, d2).expect("message");
                assert_eq!(pack(message).and_then(unpack), Some(message));
            }
        }
        assert_eq!(pack(MidiMessage::Clock), None);
    }
}
