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
use tonewood_dsp::{
    BwfStreamWriter, Performance, PerformedControl, PerformedNote, SampleRate, WavBitDepth,
    WavError, WavLayout, WavSpec,
};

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
/// Frame (in two halves), message, port.
const EVENT_WORDS: usize = 4;
/// What counts as playing: -50 dBFS, above a quiet room and below soft picking.
const HEARD: f32 = 0.003_162;
/// A stretch with this many tenths of a second of sound is something played,
/// and not a guitar being put down.
const PLAYED_TENTHS: usize = 30;
/// A stretch with this many notes is something played, and not a key brushed.
const PLAYED_NOTES: usize = 8;
/// Song position of a mark while the transport stands still.
const STILL: u64 = u64::MAX;

const MODULATION: u8 = 1;
const SUSTAIN: u8 = 64;
const ALL_SOUND_OFF: u8 = 120;
const RESET_CONTROLLERS: u8 = 121;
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
    };
    (tap, RetrospectiveReader { shared })
}

impl RetrospectiveTap {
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
            let words = [low, high, message, u32::from(event.port.0)];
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
}

/// The part of a capture in which notes were played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayedNotes {
    /// Frame of the first note, counted from the start of the capture.
    pub start: usize,
    /// Song position of that; `None` if it was played while the transport stood
    /// still.
    pub position: Option<u64>,
    pub performance: Performance,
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
        let (first_event, events) = shared.midi.read(0, shared.midi.done());
        let events: Vec<(u64, PortId, MidiMessage)> = events
            .chunks_exact(EVENT_WORDS)
            .filter_map(|w| Some((whole(w[0], w[1]), PortId(w[3] as u8), unpack(w[2])?)))
            .collect();
        let midi_cut_short =
            first_event > 0 && events.first().map_or(true, |&(frame, ..)| frame >= start);
        let frames = (end - start) as usize;
        Retrospective {
            sample_rate: self.sample_rate(),
            channels: shared.config.channels,
            frames,
            audio: words.into_iter().map(f32::from_bits).collect(),
            spans: self.spans(start, end),
            midi: cut_midi(&events, start, end),
            midi_cut_short,
        }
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
    /// holds three seconds of sound, or else the one that holds most. Silence
    /// before and after is left out, but for half a second. `None` if there is
    /// no sound in the audio at all.
    pub fn played(&self) -> Option<Played> {
        let rate = self.sample_rate.as_hz() as usize;
        let (tenth, margin) = (rate / 10, rate / 2);
        let mut most: Option<(usize, Played)> = None;
        for span in self.spans.iter().rev() {
            let end = span.start + span.frames;
            let audio = self
                .audio
                .get(span.start * self.channels..end * self.channels)?;
            let mut heard = audio
                .chunks((tenth * self.channels).max(1))
                .enumerate()
                .filter(|(_, part)| part.iter().any(|s| s.abs() >= HEARD))
                .map(|(n, _)| n);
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

    /// The notes that were just played: those of the last stretch, with the
    /// song or without, that has eight, or else of the one that has most. From
    /// the first of them until the last key and the pedal are let go, or the
    /// stretch ends. All ports and channels together, but pedals and
    /// controllers only from those that notes came from. `None` without notes.
    pub fn played_notes(&self) -> Option<PlayedNotes> {
        let mut most: Option<(usize, usize, Span)> = None;
        for &span in self.spans.iter().rev() {
            let within = span.start..span.start + span.frames;
            let mut strikes = self
                .midi
                .iter()
                .filter(|e| matches!(e.message, MidiMessage::NoteOn { .. }))
                .map(|e| e.frame)
                .filter(|frame| within.contains(frame));
            let Some(first) = strikes.next() else {
                continue;
            };
            let count = 1 + strikes.count();
            if most.is_some_and(|(before, ..)| before >= count) {
                continue;
            }
            most = Some((count, first, span));
            if count >= PLAYED_NOTES {
                break;
            }
        }
        let (_, start, span) = most?;
        let events: Vec<_> = self
            .midi
            .iter()
            .map(|e| (e.frame as u64, e.port, e.message))
            .collect();
        let end = (span.start + span.frames) as u64;
        Some(PlayedNotes {
            start,
            position: span.position.map(|p| p + (start - span.start) as u64),
            performance: perform(&cut_midi(&events, start as u64, end)),
        })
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
fn cut_midi(events: &[(u64, PortId, MidiMessage)], start: u64, end: u64) -> Vec<CapturedMidi> {
    let mut channels = vec![Channel::NEW; MAX_MIDI_PORTS * 16];
    let index = |port: PortId, channel: u8| {
        usize::from(port.0) % MAX_MIDI_PORTS * 16 + usize::from(channel)
    };
    let first = events.partition_point(|&(frame, ..)| frame < start);
    let (before, within) = events.split_at(first);
    for &(_, port, message) in before {
        if let Some(channel) = channel_of(message) {
            channels[index(port, channel)].set(message);
        }
    }
    let each = || (0..MAX_MIDI_PORTS as u8).flat_map(|p| (0..16).map(move |c| (PortId(p), c)));
    let mut out = Vec::new();
    let mut add = |frame: usize, port, message| {
        out.push(CapturedMidi {
            frame,
            port,
            message,
        });
    };
    for (port, channel) in each() {
        for message in channels[index(port, channel)].messages(channel) {
            add(0, port, message);
        }
    }
    // Anything at `end` or later was played after the audio was counted.
    for &(frame, port, message) in within.iter().take_while(|&&(frame, ..)| frame < end) {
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
        add((frame - start) as usize, port, message);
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
            );
        }
    }
    out
}

/// Whether a controller belongs to the playing. Those that choose a sound (0,
/// 32, 6, 38 and 96 to 101), that MIDI gives no meaning (102 to 119, where
/// keyboards have their transport buttons) and the channel modes do not.
fn is_playing(controller: u8) -> bool {
    controller < 96 && !matches!(controller, 0 | 6 | 32 | 38)
}

/// The notes and controllers of `events`, which start with a note and let go of
/// everything at the end.
fn perform(events: &[CapturedMidi]) -> Performance {
    let source = |e: &CapturedMidi| Some((e.port, channel_of(e.message)?));
    let mut sources = Vec::new();
    for event in events {
        if matches!(event.message, MidiMessage::NoteOn { .. }) && !sources.contains(&source(event))
        {
            sources.push(source(event));
        }
    }
    let mut played = Performance::default();
    // Where each key that is down came from, and its note.
    let mut down = Vec::new();
    for event in events.iter().filter(|e| sources.contains(&source(e))) {
        let (from, frame) = (source(event), event.frame as u64);
        let mut control = |controller, value| {
            played.controls.push(PerformedControl {
                frame,
                controller,
                value,
            });
        };
        let mut let_go = |note: usize| {
            if let Some(note) = played.notes.get_mut(note) {
                note.frames = (frame - note.frame).max(1);
            }
        };
        match event.message {
            MidiMessage::NoteOn { key, velocity, .. } => {
                down.push((from, key, played.notes.len()));
                played.notes.push(PerformedNote {
                    frame,
                    frames: 1,
                    key,
                    velocity,
                });
            }
            MidiMessage::NoteOff { key, .. } => {
                let held = down.iter().position(|d| (d.0, d.1) == (from, key));
                if let Some(held) = held {
                    let_go(down.remove(held).2);
                }
            }
            MidiMessage::ControlChange {
                controller: RESET_CONTROLLERS,
                ..
            } => {
                control(SUSTAIN, 0);
                control(MODULATION, 0);
            }
            MidiMessage::ControlChange { controller, .. }
                if controller == ALL_SOUND_OFF || controller >= ALL_NOTES_OFF =>
            {
                down.retain(|d| {
                    if d.0 == from {
                        let_go(d.2);
                    }
                    d.0 != from
                });
            }
            MidiMessage::ControlChange {
                controller, value, ..
            } if is_playing(controller) => control(controller, value),
            _ => {}
        }
    }
    let ends = played.notes.iter().map(|n| n.frame + n.frames);
    let last = ends.max().unwrap_or(0);
    // A pedal that is down as the last key comes up goes on holding it.
    let pedal = |c: &&PerformedControl| c.controller == SUSTAIN;
    let mut pedals = played.controls.iter().filter(pedal);
    let held = pedals.clone().take_while(|c| c.frame <= last).last();
    played.frames = match held {
        Some(c) if c.value >= 64 => pedals
            .find(|c| c.frame > last && c.value < 64)
            .map_or(last, |c| c.frame),
        _ => last,
    };
    let frames = played.frames;
    played.controls.retain(|c| c.frame < frames);
    played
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
