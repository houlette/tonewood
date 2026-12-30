//! What the electric piano and the synth are played with.

/// From a keyboard or a sequence. Keys and velocities are as in MIDI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    /// A velocity of 0 lets go of the key.
    NoteOn {
        key: u8,
        velocity: u8,
    },
    NoteOff {
        key: u8,
    },
    /// The sustain pedal, down or up.
    Sustain(bool),
    /// Lets go of every key and the pedal. Notes end as they do by themselves.
    AllOff,
}

/// An event `offset` frames into the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedKeyEvent {
    pub offset: u32,
    pub event: KeyEvent,
}
