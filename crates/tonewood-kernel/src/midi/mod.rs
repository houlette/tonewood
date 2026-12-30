//! MIDI input (Spec Section 2.2): timestamped events, MIDI 1.0 byte-stream and
//! Universal MIDI Packet parsing, and lock-free per-port queues merged into
//! sample-accurate per-block events.
//!
//! The CoreMIDI binding that feeds these lives in `tonewood-macos`; its
//! platform-independent parts (port identity, packet walking, host time) are
//! here.

mod parse;
mod ports;
mod queue;

pub use parse::{decode_ump_word, MidiStreamParser, UmpDecoder};
pub use ports::{for_each_event_packet, HostClock, PortAction, PortRegistry, SourceId, SourceInfo};
pub use queue::{
    midi_input, BlockMidiEvent, ClockAnchor, MidiMerger, MidiPortInput, PortResetHandle,
    DEFAULT_BLOCK_EVENTS, MAX_MIDI_PORTS,
};

/// Index of an input port, in the order given to [`midi_input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct PortId(pub u8);

/// A decoded MIDI 1.0 message. Channels are `0..=15`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiMessage {
    /// Also produced by note-on with velocity 0 (with velocity 64).
    NoteOff {
        channel: u8,
        key: u8,
        velocity: u8,
    },
    /// Velocity is never 0.
    NoteOn {
        channel: u8,
        key: u8,
        velocity: u8,
    },
    PolyPressure {
        channel: u8,
        key: u8,
        pressure: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
    ProgramChange {
        channel: u8,
        program: u8,
    },
    ChannelPressure {
        channel: u8,
        pressure: u8,
    },
    /// 14-bit value, centre `0x2000`.
    PitchBend {
        channel: u8,
        value: u16,
    },
    TimeCode(u8),
    SongPosition(u16),
    SongSelect(u8),
    TuneRequest,
    Clock,
    Start,
    Continue,
    Stop,
    ActiveSensing,
    SystemReset,
}

impl MidiMessage {
    /// Builds a channel voice message from a status byte `0x80..=0xEF`.
    #[rtsan_standalone::nonblocking]
    pub(crate) fn channel_voice(status: u8, d1: u8, d2: u8) -> Option<Self> {
        let channel = status & 0x0f;
        Some(match status & 0xf0 {
            0x90 if d2 > 0 => MidiMessage::NoteOn {
                channel,
                key: d1,
                velocity: d2,
            },
            0x80 | 0x90 => MidiMessage::NoteOff {
                channel,
                key: d1,
                velocity: if status & 0xf0 == 0x80 { d2 } else { 64 },
            },
            0xa0 => MidiMessage::PolyPressure {
                channel,
                key: d1,
                pressure: d2,
            },
            0xb0 => MidiMessage::ControlChange {
                channel,
                controller: d1,
                value: d2,
            },
            0xc0 => MidiMessage::ProgramChange {
                channel,
                program: d1,
            },
            0xd0 => MidiMessage::ChannelPressure {
                channel,
                pressure: d1,
            },
            0xe0 => MidiMessage::PitchBend {
                channel,
                value: u16::from(d1) | (u16::from(d2) << 7),
            },
            _ => return None,
        })
    }
}

/// A message as it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiEvent {
    /// Host time in nanoseconds.
    pub time_ns: u64,
    pub port: PortId,
    pub message: MidiMessage,
}
