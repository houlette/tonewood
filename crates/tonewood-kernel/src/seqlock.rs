//! A small value shared by one writer and any number of readers without locks:
//! the writer never waits, and a reader never sees half of two writes.
//!
//! Every word is an atomic, so a read that races a write is not undefined
//! behaviour; the sequence number only tells the reader to discard it.

use std::sync::atomic::{fence, AtomicU64, Ordering};

use rtsan_standalone::nonblocking;

/// Reads that lose to the writer this often give up.
const ATTEMPTS: usize = 1024;

/// `N` words written by **one** thread at a time.
#[derive(Debug)]
pub struct SeqCell<const N: usize> {
    /// Odd while a write is in progress.
    sequence: AtomicU64,
    words: [AtomicU64; N],
}

impl<const N: usize> Default for SeqCell<N> {
    fn default() -> Self {
        Self {
            sequence: AtomicU64::new(0),
            words: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl<const N: usize> SeqCell<N> {
    /// Wait-free. Concurrent writers would mix their words.
    #[inline]
    #[nonblocking]
    pub fn write(&self, value: [u64; N]) {
        let sequence = self.sequence.load(Ordering::Relaxed);
        self.sequence.store(sequence | 1, Ordering::Relaxed);
        // The odd number must be visible before any new word is.
        fence(Ordering::Release);
        for (word, value) in self.words.iter().zip(value) {
            word.store(value, Ordering::Relaxed);
        }
        self.sequence
            .store((sequence | 1).wrapping_add(1), Ordering::Release);
    }

    /// The last value written, or `None` if the writer kept interfering (for
    /// example, preempted halfway).
    #[inline]
    #[nonblocking]
    pub fn read(&self) -> Option<[u64; N]> {
        for _ in 0..ATTEMPTS {
            let before = self.sequence.load(Ordering::Acquire);
            if before & 1 == 0 {
                let mut value = [0; N];
                for (value, word) in value.iter_mut().zip(&self.words) {
                    *value = word.load(Ordering::Relaxed);
                }
                // Pairs with the writer's fence: a word from a later write
                // means the sequence below has moved.
                fence(Ordering::Acquire);
                if self.sequence.load(Ordering::Relaxed) == before {
                    return Some(value);
                }
            }
            std::hint::spin_loop();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    #[test]
    fn readers_never_see_a_torn_value() {
        let cell = Arc::new(SeqCell::<8>::default());
        let done = Arc::new(AtomicBool::new(false));
        let pattern = |n: u64| std::array::from_fn(|i| n.wrapping_mul(i as u64 + 1));
        let readers: Vec<_> = (0..3)
            .map(|_| {
                let (cell, done) = (Arc::clone(&cell), Arc::clone(&done));
                std::thread::spawn(move || {
                    let (mut reads, mut last) = (0_u64, 0);
                    while !done.load(Ordering::Relaxed) || reads == 0 {
                        if let Some(value) = cell.read() {
                            assert_eq!(value, std::array::from_fn(|i| value[0] * (i as u64 + 1)));
                            assert!(value[0] >= last, "went back in time");
                            last = value[0];
                            reads += 1;
                        }
                    }
                })
            })
            .collect();
        for n in 1..200_000 {
            cell.write(pattern(n));
        }
        done.store(true, Ordering::Relaxed);
        for reader in readers {
            reader.join().expect("reader");
        }
        assert_eq!(cell.read(), Some(pattern(199_999)));
    }
}
