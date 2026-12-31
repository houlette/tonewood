//! The song's studio room as a node of the graph. Every plan holds the same
//! one, so the room goes on ringing when an edit swaps the plan.

use std::cell::UnsafeCell;
use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};

use rtsan_standalone::nonblocking;
use tonewood_dsp::{PlanarAudioBuffer, SampleRate, StudioRoom, StudioRooms};
use tonewood_kernel::SharedProcessor;

pub(crate) struct SharedRoom {
    /// Index into [`StudioRoom::ALL`].
    selected: AtomicU8,
    /// Touched only by the audio thread, or the worker it has given the node.
    rooms: UnsafeCell<StudioRooms>,
}

// SAFETY: `selected` is atomic, and `rooms` is only used through the unsafe
// functions below, whose callers keep to one thread at a time.
unsafe impl Sync for SharedRoom {}

impl fmt::Debug for SharedRoom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SharedRoom({:?})", self.selected())
    }
}

fn index(room: StudioRoom) -> u8 {
    let at = StudioRoom::ALL.iter().position(|&r| r == room);
    at.unwrap_or_default() as u8
}

impl SharedRoom {
    pub fn new(room: StudioRoom, rate: SampleRate) -> Self {
        Self {
            selected: AtomicU8::new(index(room)),
            rooms: UnsafeCell::new(StudioRooms::new(room, rate)),
        }
    }

    pub fn select(&self, room: StudioRoom) {
        self.selected.store(index(room), Ordering::Relaxed);
    }

    #[nonblocking]
    pub fn selected(&self) -> StudioRoom {
        StudioRoom::ALL[usize::from(self.selected.load(Ordering::Relaxed))]
    }

    /// Overwrites `out` with what the room makes of `feed`.
    ///
    /// # Safety
    /// One thread at a time, as for [`SharedProcessor::process`].
    #[nonblocking]
    pub unsafe fn run(&self, feed: [&[f32]; 2], out: [&mut [f32]; 2]) {
        // SAFETY: the caller sees to it that nothing else uses it.
        let rooms = unsafe { &mut *self.rooms.get() };
        rooms.process(self.selected(), feed, out);
    }

    /// Silences the room at once.
    ///
    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn clear(&self) {
        // SAFETY: no graph is being processed, so nothing else uses it.
        unsafe { (*self.rooms.get()).clear(self.selected()) };
    }
}

impl SharedProcessor for SharedRoom {
    #[nonblocking]
    unsafe fn process(
        &self,
        input: &PlanarAudioBuffer,
        _sidechain: &PlanarAudioBuffer,
        output: &mut PlanarAudioBuffer,
        frames: usize,
    ) {
        let feed = [input.channel(0, frames), input.channel(1, frames)];
        // SAFETY: the caller runs this node on one thread at a time.
        unsafe { self.run(feed, output.stereo_mut(frames)) };
    }
}
