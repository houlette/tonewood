//! Something played on a keyboard or pads, timed in frames as it was heard:
//! what the audio side hands over for a song to keep in ticks.

/// A key held down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerformedNote {
    /// From the start of the performance.
    pub frame: u64,
    /// At least 1.
    pub frames: u64,
    /// As in MIDI: 60 is middle C.
    pub key: u8,
    /// 1 to 127.
    pub velocity: u8,
}

/// A pedal, wheel or knob moving, as a MIDI controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerformedControl {
    /// From the start of the performance.
    pub frame: u64,
    pub controller: u8,
    pub value: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Performance {
    /// Until the last key and the pedal are let go.
    pub frames: u64,
    /// In the order they were struck.
    pub notes: Vec<PerformedNote>,
    /// In order.
    pub controls: Vec<PerformedControl>,
}
