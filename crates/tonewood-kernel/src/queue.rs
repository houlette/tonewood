//! Pre-allocated, lock-free SPSC and bounded MPSC ring buffers for
//! zero-allocation cross-thread communication with the audio render thread.

use std::cell::{Cell, UnsafeCell};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;

use crate::cache_padded::CachePadded;

struct SpscInner<T> {
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
    mask: usize,
    head: CachePadded<AtomicUsize>,
    tail: CachePadded<AtomicUsize>,
}

// SAFETY: Slots are accessed exclusively via Acquire/Release handoff between a
// single SpscProducer and a single SpscConsumer; T: Send guarantees ownership
// transfer across threads is sound.
unsafe impl<T: Send> Send for SpscInner<T> {}
unsafe impl<T: Send> Sync for SpscInner<T> {}

impl<T> Drop for SpscInner<T> {
    fn drop(&mut self) {
        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Relaxed);
        while head != tail {
            let slot = &self.buffer[head & self.mask];
            // SAFETY: Every slot in `[head, tail)` holds an initialized `T`.
            unsafe { (*slot.get()).assume_init_drop() };
            head = head.wrapping_add(1);
        }
    }
}

/// Producer endpoint of a bounded wait-free SPSC ring buffer.
pub struct SpscProducer<T> {
    inner: Arc<SpscInner<T>>,
    cached_head: Cell<usize>,
}

/// Consumer endpoint of a bounded wait-free SPSC ring buffer.
pub struct SpscConsumer<T> {
    inner: Arc<SpscInner<T>>,
    cached_tail: Cell<usize>,
}

// SAFETY: Only one producer and one consumer exist per ring; `T: Send` permits
// moving values across threads. Neither endpoint is `Sync`.
unsafe impl<T: Send> Send for SpscProducer<T> {}
unsafe impl<T: Send> Send for SpscConsumer<T> {}

/// Allocates a bounded, power-of-two wait-free SPSC ring buffer.
///
/// The full capacity `cap = capacity.max(2).next_power_of_two()` is usable
/// because `head` and `tail` are monotonically wrapping counters.
pub fn spsc_channel<T>(capacity: usize) -> (SpscProducer<T>, SpscConsumer<T>) {
    let cap = capacity.max(2).next_power_of_two();
    let buffer: Box<[UnsafeCell<MaybeUninit<T>>]> = (0..cap)
        .map(|_| UnsafeCell::new(MaybeUninit::uninit()))
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let inner = Arc::new(SpscInner {
        buffer,
        mask: cap - 1,
        head: CachePadded::new(AtomicUsize::new(0)),
        tail: CachePadded::new(AtomicUsize::new(0)),
    });
    (
        SpscProducer {
            inner: Arc::clone(&inner),
            cached_head: Cell::new(0),
        },
        SpscConsumer {
            inner,
            cached_tail: Cell::new(0),
        },
    )
}

impl<T> SpscProducer<T> {
    #[inline]
    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.inner.buffer.len()
    }

    /// Attempts to enqueue `value` without blocking or allocating.
    /// Returns `Err(value)` if the buffer is full.
    #[inline]
    #[nonblocking]
    pub fn try_push(&mut self, value: T) -> Result<(), T> {
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let cap = self.inner.buffer.len();
        let mut head = self.cached_head.get();
        if tail.wrapping_sub(head) >= cap {
            head = self.inner.head.load(Ordering::Acquire);
            self.cached_head.set(head);
            if tail.wrapping_sub(head) >= cap {
                return Err(value);
            }
        }
        let slot = &self.inner.buffer[tail & self.inner.mask];
        // SAFETY: Producer exclusively owns `tail` when buffer is not full.
        unsafe { (*slot.get()).write(value) };
        self.inner
            .tail
            .store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

impl<T> SpscConsumer<T> {
    #[inline]
    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.inner.buffer.len()
    }

    /// Whether there was nothing to dequeue at this moment.
    #[inline]
    #[nonblocking]
    pub fn is_empty(&self) -> bool {
        self.inner.head.load(Ordering::Relaxed) == self.inner.tail.load(Ordering::Acquire)
    }

    /// Attempts to dequeue the next item without blocking or allocating.
    #[inline]
    #[nonblocking]
    pub fn try_pop(&mut self) -> Option<T> {
        let head = self.inner.head.load(Ordering::Relaxed);
        let mut tail = self.cached_tail.get();
        if head == tail {
            tail = self.inner.tail.load(Ordering::Acquire);
            self.cached_tail.set(tail);
            if head == tail {
                return None;
            }
        }
        let slot = &self.inner.buffer[head & self.inner.mask];
        // SAFETY: Consumer exclusively owns `head` when buffer is not empty;
        // Acquire load on `tail` synchronizes-with producer's Release store.
        let value = unsafe { (*slot.get()).assume_init_read() };
        self.inner
            .head
            .store(head.wrapping_add(1), Ordering::Release);
        Some(value)
    }
}

struct MpscSlot<T> {
    sequence: AtomicUsize,
    value: UnsafeCell<MaybeUninit<T>>,
}

struct MpscInner<T> {
    slots: Box<[MpscSlot<T>]>,
    mask: usize,
    enqueue_pos: CachePadded<AtomicUsize>,
    dequeue_pos: CachePadded<AtomicUsize>,
}

// SAFETY: Slot ownership transitions strictly through Acquire/Release updates
// on `sequence`; `T: Send` permits safe cross-thread ownership transfer.
unsafe impl<T: Send> Send for MpscInner<T> {}
unsafe impl<T: Send> Sync for MpscInner<T> {}

impl<T> Drop for MpscInner<T> {
    fn drop(&mut self) {
        let mut pos = self.dequeue_pos.load(Ordering::Relaxed);
        loop {
            let slot = &self.slots[pos & self.mask];
            let seq = slot.sequence.load(Ordering::Acquire);
            if seq == pos.wrapping_add(1) {
                // SAFETY: Slot contains an initialized, unconsumed item.
                unsafe { (*slot.value.get()).assume_init_drop() };
                pos = pos.wrapping_add(1);
            } else {
                break;
            }
        }
    }
}

/// Cloneable producer endpoint for Dmitry Vyukov's bounded lock-free MPSC ring.
pub struct MpscProducer<T> {
    inner: Arc<MpscInner<T>>,
}

impl<T> Clone for MpscProducer<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// Single wait-free consumer endpoint intended for the real-time audio thread.
pub struct MpscConsumer<T> {
    inner: Arc<MpscInner<T>>,
}

unsafe impl<T: Send> Send for MpscProducer<T> {}
unsafe impl<T: Send> Sync for MpscProducer<T> {}
unsafe impl<T: Send> Send for MpscConsumer<T> {}

/// Allocates a bounded, sequence-stamped lock-free MPSC ring buffer.
///
/// The producer side is lock-free and non-blocking (`try_push`); the single
/// consumer side (`try_pop`) is wait-free with zero spinning or allocation.
pub fn mpsc_channel<T>(capacity: usize) -> (MpscProducer<T>, MpscConsumer<T>) {
    let cap = capacity.max(2).next_power_of_two();
    let slots: Box<[MpscSlot<T>]> = (0..cap)
        .map(|i| MpscSlot {
            sequence: AtomicUsize::new(i),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        })
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let inner = Arc::new(MpscInner {
        slots,
        mask: cap - 1,
        enqueue_pos: CachePadded::new(AtomicUsize::new(0)),
        dequeue_pos: CachePadded::new(AtomicUsize::new(0)),
    });
    (
        MpscProducer {
            inner: Arc::clone(&inner),
        },
        MpscConsumer { inner },
    )
}

impl<T> MpscProducer<T> {
    #[inline]
    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.inner.slots.len()
    }

    /// Attempts to enqueue `value` without locking, spinning when full, or
    /// allocating. Returns `Err(value)` if the ring is full.
    #[inline]
    #[nonblocking]
    pub fn try_push(&self, value: T) -> Result<(), T> {
        let mut pos = self.inner.enqueue_pos.load(Ordering::Relaxed);
        loop {
            let slot = &self.inner.slots[pos & self.inner.mask];
            let seq = slot.sequence.load(Ordering::Acquire);
            let diff = seq as isize - pos as isize;
            if diff == 0 {
                match self.inner.enqueue_pos.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        // SAFETY: CAS granted this producer exclusive write
                        // ownership of `slot` for ticket `pos`.
                        unsafe { (*slot.value.get()).write(value) };
                        slot.sequence.store(pos.wrapping_add(1), Ordering::Release);
                        return Ok(());
                    }
                    Err(actual) => pos = actual,
                }
            } else if diff < 0 {
                return Err(value);
            } else {
                pos = self.inner.enqueue_pos.load(Ordering::Relaxed);
            }
        }
    }
}

impl<T> MpscConsumer<T> {
    #[inline]
    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.inner.slots.len()
    }

    /// Wait-free pop intended for the CoreAudio render callback thread.
    /// Never spins, blocks, or allocates.
    #[inline]
    #[nonblocking]
    pub fn try_pop(&mut self) -> Option<T> {
        let pos = self.inner.dequeue_pos.load(Ordering::Relaxed);
        let slot = &self.inner.slots[pos & self.inner.mask];
        let seq = slot.sequence.load(Ordering::Acquire);
        let diff = seq as isize - pos.wrapping_add(1) as isize;
        if diff == 0 {
            // SAFETY: Single consumer holds exclusive read ownership once
            // `slot.sequence == pos + 1` is observed with Acquire ordering.
            let value = unsafe { (*slot.value.get()).assume_init_read() };
            slot.sequence
                .store(pos.wrapping_add(self.inner.mask + 1), Ordering::Release);
            self.inner
                .dequeue_pos
                .store(pos.wrapping_add(1), Ordering::Relaxed);
            Some(value)
        } else {
            None
        }
    }
}
