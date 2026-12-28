//! "+ Make Room For..." as a node of the graph. Like the studio room, it is
//! shared by every plan that has it, so an edit elsewhere does not disturb it.

use std::cell::UnsafeCell;
use std::fmt;
use std::sync::atomic::Ordering;

use rtsan_standalone::nonblocking;
use tonewood_dsp::{Carve, ClearBand, PlanarAudioBuffer, SampleRate};
use tonewood_kernel::{AtomicF32, SharedProcessor};

pub(crate) struct SharedCarve {
    amount: AtomicF32,
    /// Touched only by the audio thread, or the worker it has given the node.
    carve: UnsafeCell<Carve>,
}

// SAFETY: `amount` is atomic, and `carve` is only used through the unsafe
// functions below, whose callers keep to one thread at a time.
unsafe impl Sync for SharedCarve {}

impl fmt::Debug for SharedCarve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SharedCarve({})", self.amount.load(Ordering::Relaxed))
    }
}

impl SharedCarve {
    /// Starts at `amount`.
    pub fn new(band: ClearBand, amount: f32, rate: SampleRate) -> Self {
        Self {
            amount: AtomicF32::new(amount),
            carve: UnsafeCell::new(Carve::new(band, amount, rate)),
        }
    }

    pub fn set(&self, amount: f32) {
        self.amount.store(amount, Ordering::Relaxed);
    }

    /// Forgets what it has heard and settles where it is set.
    ///
    /// # Safety
    /// Audio thread only, between blocks.
    #[nonblocking]
    pub unsafe fn clear(&self) {
        // SAFETY: no graph is being processed, so nothing else uses it.
        unsafe { (*self.carve.get()).reset(self.amount.load(Ordering::Relaxed)) };
    }
}

impl SharedProcessor for SharedCarve {
    #[nonblocking]
    unsafe fn process(
        &self,
        input: &PlanarAudioBuffer,
        sidechain: &PlanarAudioBuffer,
        output: &mut PlanarAudioBuffer,
        frames: usize,
    ) {
        // SAFETY: the caller runs this node on one thread at a time.
        let carve = unsafe { &mut *self.carve.get() };
        let [left, right] = output.stereo_mut(frames);
        let input = [input.channel(0, frames), input.channel(1, frames)];
        let key = [sidechain.channel(0, frames), sidechain.channel(1, frames)];
        let amount = self.amount.load(Ordering::Relaxed);
        carve.process(amount, input, key, [left, right]);
    }
}
