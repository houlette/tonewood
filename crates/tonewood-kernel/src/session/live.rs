//! What a session plays from its MIDI keyboards as they are played.

use crate::midi::BlockMidiEvent;

/// Where some frames of a block belong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivePlace {
    /// Their first, counted as [`BlockMidiEvent::offset`] is.
    pub offset: usize,
    /// The frame of the song that is played there.
    pub frame: u64,
    /// Whether the song moves on with them, or stands at `frame`.
    pub moving: bool,
}

/// An instrument on the audio thread. It goes on through everything the
/// transport and the song do.
///
/// Everything but dropping it happens on the audio thread, so nothing here may
/// allocate, free, lock or do I/O. It is dropped off that thread.
pub trait LiveAudio: Send {
    /// Adds the next `left.len()` frames to `left` and `right`, which are as
    /// long as each other. `events` are those of the whole block, in order: the
    /// ones from `place.offset` on that fall on these frames are to be taken in,
    /// each once.
    fn process(
        &mut self,
        place: LivePlace,
        events: &[BlockMidiEvent],
        left: &mut [f32],
        right: &mut [f32],
    );

    /// How many frames after its event a key struck now sounds, or `None` if
    /// nothing plays it.
    fn late(&self) -> Option<usize>;
}
