//! A single-producer, single-consumer ring of stereo frames addressed by
//! **timeline frame**: frame `f` always lives in slot `f mod capacity`.
//!
//! The audio thread owns the [`Cursor`]: a generation, bumped by every locate,
//! and the next frame it will play, in one atomic word. The disk side fills
//! each ring from the cursor onwards and publishes, again in one word, the
//! generation it filled for and the frame it has reached.
//!
//! The consumer reads a frame only if the ring was filled for its generation
//! and has reached past that frame. The producer writes a frame only if it is
//! less than one capacity ahead of the cursor, so the slot it reuses has been
//! played. A producer that fell behind jumps to the cursor: the frames it
//! missed were silent and nothing later moves.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU64, Ordering};

use rtsan_standalone::nonblocking;

const POSITION_BITS: u32 = 44;
const POSITION_MASK: u64 = (1 << POSITION_BITS) - 1;
const GENERATIONS: u32 = 1 << (64 - POSITION_BITS);

/// Locates are clamped to this, far beyond any song (years of audio).
pub(crate) const MAX_POSITION: i64 = 1 << 42;

#[inline]
#[nonblocking]
fn pack(generation: u32, position: i64) -> u64 {
    (u64::from(generation) << POSITION_BITS) | (position as u64 & POSITION_MASK)
}

#[inline]
#[nonblocking]
fn unpack(word: u64) -> (u32, i64) {
    let shift = 64 - POSITION_BITS;
    let position = ((word << shift) as i64) >> shift;
    ((word >> POSITION_BITS) as u32, position)
}

/// The generation after `generation`. 0 is never used: it marks a ring that
/// nothing has been written to.
#[inline]
#[nonblocking]
pub(crate) fn next_generation(generation: u32) -> u32 {
    match (generation + 1) % GENERATIONS {
        0 => 1,
        n => n,
    }
}

/// Where the audio thread is. Written by it alone.
pub(crate) struct Cursor(AtomicU64);

impl Cursor {
    pub fn new() -> Self {
        Self(AtomicU64::new(pack(1, 0)))
    }

    /// `(generation, next frame to play)`.
    #[nonblocking]
    pub fn load(&self) -> (u32, i64) {
        unpack(self.0.load(Ordering::Acquire))
    }

    /// Frames before `position` are done with.
    #[nonblocking]
    pub fn store(&self, generation: u32, position: i64) {
        self.0.store(pack(generation, position), Ordering::Release);
    }
}

pub(crate) struct Ring {
    slots: Box<[UnsafeCell<[f32; 2]>]>,
    filled: AtomicU64,
}

// SAFETY: one producer and one consumer, which by the protocol above never
// touch a slot at the same time.
unsafe impl Sync for Ring {}
unsafe impl Send for Ring {}

impl Ring {
    /// `capacity` is rounded up to a power of two.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(2).next_power_of_two();
        Self {
            slots: (0..capacity).map(|_| UnsafeCell::new([0.0; 2])).collect(),
            filled: AtomicU64::new(pack(0, 0)),
        }
    }

    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// `(generation, frame reached)`.
    #[nonblocking]
    pub fn filled(&self) -> (u32, i64) {
        unpack(self.filled.load(Ordering::Acquire))
    }

    /// Whether `frames` from the cursor on are ready.
    #[nonblocking]
    pub fn holds(&self, generation: u32, position: i64, frames: usize) -> bool {
        let (filled, end) = self.filled();
        filled == generation && end - position >= frames as i64
    }

    #[inline]
    #[nonblocking]
    fn slot(&self, frame: i64) -> *mut [f32; 2] {
        self.slots[(frame as u64 as usize) & (self.slots.len() - 1)].get()
    }

    /// Producer: writes the frames from `from` on and announces them.
    ///
    /// # Safety
    /// Only the one producer may call this, with every frame written at or
    /// after the cursor it last read and less than a capacity ahead of it.
    pub unsafe fn write(&self, generation: u32, from: i64, frames: &[[f32; 2]]) {
        for (i, &frame) in frames.iter().enumerate() {
            // SAFETY: the slot's previous frame has been played.
            unsafe { *self.slot(from + i as i64) = frame };
        }
        let end = from + frames.len() as i64;
        self.filled.store(pack(generation, end), Ordering::Release);
    }

    /// Consumer: copies the frames from `position` on, silencing those not
    /// ready, and returns how many were not.
    ///
    /// # Safety
    /// Only the one consumer may call this, for frames at or after the cursor
    /// it has stored in the current generation.
    #[nonblocking]
    pub unsafe fn read(
        &self,
        generation: u32,
        position: i64,
        left: &mut [f32],
        right: &mut [f32],
    ) -> usize {
        let wanted = left.len().min(right.len());
        let (filled, end) = self.filled();
        let ready = if filled == generation {
            (end - position).clamp(0, wanted as i64) as usize
        } else {
            0
        };
        for i in 0..ready {
            // SAFETY: published, and not reusable until the cursor passes it.
            let [l, r] = unsafe { *self.slot(position + i as i64) };
            left[i] = l;
            right[i] = r;
        }
        left[ready..wanted].fill(0.0);
        right[ready..wanted].fill(0.0);
        wanted - ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_negative_positions_and_generation_zero_is_skipped() {
        for position in [0, -1, 1, -MAX_POSITION, MAX_POSITION] {
            assert_eq!(unpack(pack(7, position)), (7, position));
        }
        assert_eq!(next_generation(GENERATIONS - 1), 1);
        assert_eq!(next_generation(1), 2);
    }

    #[test]
    fn frames_are_read_by_position_and_only_in_their_generation() {
        let ring = Ring::new(8);
        let (mut l, mut r) = ([9.0_f32; 4], [9.0_f32; 4]);
        // Nothing written, even at a negative position.
        assert_eq!(unsafe { ring.read(1, -100, &mut l, &mut r) }, 4);
        assert_eq!(l, [0.0; 4]);
        let frames: Vec<[f32; 2]> = (-3..3).map(|i| [i as f32, -i as f32]).collect();
        unsafe { ring.write(1, -3, &frames) };
        assert_eq!(unsafe { ring.read(1, -2, &mut l, &mut r) }, 0);
        assert_eq!(l, [-2.0, -1.0, 0.0, 1.0]);
        assert_eq!(r, [2.0, 1.0, 0.0, -1.0]);
        assert_eq!(unsafe { ring.read(1, 1, &mut l, &mut r) }, 2);
        assert_eq!(l, [1.0, 2.0, 0.0, 0.0]);
        assert_eq!(unsafe { ring.read(2, -2, &mut l, &mut r) }, 4);
    }
}
