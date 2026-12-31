//! Lock-free RCU-style pointer swapping for real-time objects.
//!
//! The non-real-time side builds a new object (e.g. a [`crate::CompiledGraph`])
//! and publishes it as a `Box<T>` through a lock-free SPSC queue. At the top
//! of the next audio block the real-time side swaps the pointer in with a
//! single move and pushes the previous object onto a *retire* queue. The
//! non-real-time side drains that queue and drops (deallocates) retired
//! objects. The audio thread therefore never allocates, frees, locks or
//! blocks, and never observes a half-built object.

use rtsan_standalone::nonblocking;

use crate::queue::{spsc_channel, SpscConsumer, SpscProducer};

/// Default number of objects that may be in flight between threads.
pub const DEFAULT_SWAP_CAPACITY: usize = 8;

/// Non-real-time publishing handle.
pub struct SwapPublisher<T> {
    incoming: SpscProducer<Box<T>>,
    retired: SpscConsumer<Box<T>>,
    in_flight: usize,
    capacity: usize,
    retired_total: u64,
}

/// Real-time receiving handle.
pub struct SwapReceiver<T> {
    incoming: SpscConsumer<Box<T>>,
    retired: SpscProducer<Box<T>>,
}

/// Creates a publisher/receiver pair able to hold `capacity` in-flight objects.
///
/// Invariant: objects in `incoming ∪ retired` never exceed `capacity`, so the
/// audio thread's retire push can never fail.
pub fn swap_channel<T>(capacity: usize) -> (SwapPublisher<T>, SwapReceiver<T>) {
    let capacity = capacity.max(1);
    let (in_tx, in_rx) = spsc_channel(capacity);
    let (ret_tx, ret_rx) = spsc_channel(capacity);
    let capacity = in_tx.capacity().min(ret_tx.capacity()).min(capacity);
    (
        SwapPublisher {
            incoming: in_tx,
            retired: ret_rx,
            in_flight: 0,
            capacity,
            retired_total: 0,
        },
        SwapReceiver {
            incoming: in_rx,
            retired: ret_tx,
        },
    )
}

impl<T> SwapPublisher<T> {
    /// Publishes `value` for pickup at the next audio block. Returns the value
    /// back if too many objects are still in flight (call
    /// [`SwapPublisher::collect_garbage`] and retry).
    pub fn publish(&mut self, value: T) -> Result<(), T> {
        self.collect_garbage();
        if self.in_flight >= self.capacity {
            return Err(value);
        }
        match self.incoming.try_push(Box::new(value)) {
            Ok(()) => {
                self.in_flight += 1;
                Ok(())
            }
            Err(boxed) => Err(*boxed),
        }
    }

    /// Drops every object retired by the audio thread. Returns how many were
    /// reclaimed. Must be called from a non-real-time thread.
    pub fn collect_garbage(&mut self) -> usize {
        let mut n = 0;
        while let Some(old) = self.retired.try_pop() {
            drop(old);
            n += 1;
        }
        self.in_flight -= n;
        self.retired_total += n as u64;
        n
    }

    /// Objects published but not yet reclaimed.
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Total objects reclaimed since creation.
    pub fn retired_total(&self) -> u64 {
        self.retired_total
    }
}

impl<T> SwapReceiver<T> {
    /// Whether [`Self::take_latest`] would do nothing now.
    #[nonblocking]
    pub fn is_empty(&self) -> bool {
        self.incoming.is_empty()
    }

    /// Swaps in the newest published object (if any), retiring the previous
    /// current object and any skipped intermediates. Returns swaps applied.
    #[nonblocking]
    pub fn take_latest(&mut self, current: &mut Box<T>) -> u32 {
        let mut swaps = 0;
        while let Some(next) = self.incoming.try_pop() {
            let old = std::mem::replace(current, next);
            self.retire(old);
            swaps += 1;
        }
        swaps
    }

    /// As [`Self::take_latest`], but hands the previous current object back
    /// instead of retiring it, for [`Self::retire`] once it is done with.
    /// `None` if there was nothing newer.
    #[nonblocking]
    pub fn take_latest_keeping(&mut self, current: &mut Box<T>) -> Option<Box<T>> {
        let next = self.incoming.try_pop()?;
        let kept = std::mem::replace(current, next);
        self.take_latest(current);
        Some(kept)
    }

    /// Hands an object that came from here back to be freed.
    #[nonblocking]
    pub fn retire(&mut self, old: Box<T>) {
        if let Err(old) = self.retired.try_push(old) {
            // Unreachable by the capacity invariant; never free on the audio
            // thread.
            debug_assert!(false, "retire queue overflow");
            std::mem::forget(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_current_can_be_kept_for_a_while() {
        let (mut tx, mut rx) = swap_channel::<u32>(2);
        let mut current = Box::new(0);
        assert!(rx.take_latest_keeping(&mut current).is_none());
        for round in 0..10 {
            let first = 2 * round;
            tx.publish(first + 1).unwrap();
            tx.publish(first + 2).unwrap();
            assert_eq!(tx.publish(99), Err(99), "full");
            let kept = rx.take_latest_keeping(&mut current).unwrap();
            assert_eq!((*kept, *current), (first, first + 2));
            // Only the one that was skipped so far.
            assert_eq!(tx.collect_garbage(), 1);
            rx.retire(kept);
            assert_eq!(tx.collect_garbage(), 1);
            assert_eq!(tx.in_flight(), 0);
        }
    }

    #[test]
    fn swaps_newest_and_retires_old_off_thread() {
        let (mut tx, mut rx) = swap_channel::<Vec<u32>>(4);
        let mut current = Box::new(vec![0]);
        tx.publish(vec![1]).unwrap();
        tx.publish(vec![2]).unwrap();
        assert_eq!(rx.take_latest(&mut current), 2);
        assert_eq!(*current, vec![2]);
        assert_eq!(tx.in_flight(), 2);
        assert_eq!(tx.collect_garbage(), 2);
        assert_eq!(tx.in_flight(), 0);
        assert_eq!(rx.take_latest(&mut current), 0);
    }

    #[test]
    fn publish_backpressure_never_overflows_retire_queue() {
        let (mut tx, mut rx) = swap_channel::<u32>(2);
        let cap = tx.capacity;
        let mut current = Box::new(0);
        for i in 0..cap {
            tx.publish(i as u32).unwrap();
        }
        assert!(tx.publish(99).is_err());
        rx.take_latest(&mut current);
        // Retired objects still count until collected.
        for i in 0..cap {
            let _ = tx.publish(100 + i as u32);
            rx.take_latest(&mut current);
        }
        tx.collect_garbage();
        assert_eq!(tx.in_flight(), 0);
    }
}
