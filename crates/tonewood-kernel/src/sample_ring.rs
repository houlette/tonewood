//! Bulk wait-free SPSC ring buffer of `f32` samples for disk streaming and
//! capture (audio thread <-> disk thread). Slice-based reads/writes avoid
//! per-sample atomics.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rtsan_standalone::nonblocking;

use crate::cache_padded::CachePadded;

struct Inner {
    buf: Box<[UnsafeCell<f32>]>,
    mask: usize,
    head: CachePadded<AtomicUsize>, // read counter (consumer)
    tail: CachePadded<AtomicUsize>, // write counter (producer)
}

// SAFETY: producer writes only free slots, consumer reads only filled slots;
// ownership is transferred with Release/Acquire on head/tail.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

pub struct SampleRingProducer {
    inner: Arc<Inner>,
}

pub struct SampleRingConsumer {
    inner: Arc<Inner>,
}

/// Allocates a ring able to hold `capacity.next_power_of_two()` samples.
pub fn sample_ring(capacity: usize) -> (SampleRingProducer, SampleRingConsumer) {
    let cap = capacity.max(2).next_power_of_two();
    let buf: Box<[UnsafeCell<f32>]> = (0..cap).map(|_| UnsafeCell::new(0.0)).collect();
    let inner = Arc::new(Inner {
        buf,
        mask: cap - 1,
        head: CachePadded::new(AtomicUsize::new(0)),
        tail: CachePadded::new(AtomicUsize::new(0)),
    });
    (
        SampleRingProducer {
            inner: Arc::clone(&inner),
        },
        SampleRingConsumer { inner },
    )
}

impl Inner {
    #[inline]
    fn capacity(&self) -> usize {
        self.buf.len()
    }
}

impl SampleRingProducer {
    #[inline]
    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    /// Free space in samples.
    #[inline]
    #[nonblocking]
    pub fn available_write(&self) -> usize {
        let head = self.inner.head.load(Ordering::Acquire);
        let tail = self.inner.tail.load(Ordering::Relaxed);
        self.inner.capacity() - tail.wrapping_sub(head)
    }

    /// Writes as many samples from `src` as fit; returns the count written.
    #[nonblocking]
    pub fn write(&mut self, src: &[f32]) -> usize {
        let n = src.len().min(self.available_write());
        let tail = self.inner.tail.load(Ordering::Relaxed);
        for (i, &s) in src[..n].iter().enumerate() {
            let slot = &self.inner.buf[(tail.wrapping_add(i)) & self.inner.mask];
            // SAFETY: slot is free (between tail and head + capacity).
            unsafe { *slot.get() = s };
        }
        self.inner
            .tail
            .store(tail.wrapping_add(n), Ordering::Release);
        n
    }
}

impl SampleRingConsumer {
    #[inline]
    #[nonblocking]
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    /// Filled samples ready to read.
    #[inline]
    #[nonblocking]
    pub fn available_read(&self) -> usize {
        let tail = self.inner.tail.load(Ordering::Acquire);
        let head = self.inner.head.load(Ordering::Relaxed);
        tail.wrapping_sub(head)
    }

    /// Reads up to `dst.len()` samples; returns the count read.
    #[nonblocking]
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let n = dst.len().min(self.available_read());
        let head = self.inner.head.load(Ordering::Relaxed);
        for (i, d) in dst[..n].iter_mut().enumerate() {
            let slot = &self.inner.buf[(head.wrapping_add(i)) & self.inner.mask];
            // SAFETY: slot is filled (between head and tail).
            *d = unsafe { *slot.get() };
        }
        self.inner
            .head
            .store(head.wrapping_add(n), Ordering::Release);
        n
    }

    /// Discards up to `n` samples; returns the count discarded.
    #[nonblocking]
    pub fn skip(&mut self, n: usize) -> usize {
        let n = n.min(self.available_read());
        let head = self.inner.head.load(Ordering::Relaxed);
        self.inner
            .head
            .store(head.wrapping_add(n), Ordering::Release);
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_preserves_order() {
        let (mut tx, mut rx) = sample_ring(8);
        let mut next = 0.0_f32;
        let mut expect = 0.0_f32;
        let mut buf = [0.0_f32; 5];
        for _ in 0..100 {
            let src: Vec<f32> = (0..5).map(|i| next + i as f32).collect();
            let w = tx.write(&src);
            next += w as f32;
            let r = rx.read(&mut buf[..3]);
            for &v in &buf[..r] {
                assert_eq!(v, expect);
                expect += 1.0;
            }
        }
        assert!(tx.available_write() + rx.available_read() == 8);
    }

    #[test]
    fn cross_thread_stream_is_lossless() {
        let (mut tx, mut rx) = sample_ring(1024);
        let total = 200_000;
        let producer = std::thread::spawn(move || {
            let mut i = 0;
            while i < total {
                let chunk: Vec<f32> = (i..(i + 300).min(total)).map(|v| v as f32).collect();
                let mut off = 0;
                while off < chunk.len() {
                    off += tx.write(&chunk[off..]);
                    std::hint::spin_loop();
                }
                i += chunk.len();
            }
        });
        let mut got = 0;
        let mut buf = [0.0_f32; 256];
        while got < total {
            let n = rx.read(&mut buf);
            for (j, &v) in buf[..n].iter().enumerate() {
                assert_eq!(v, (got + j) as f32);
            }
            got += n;
        }
        producer.join().unwrap();
    }
}
